//! A short declaration for a named read. The compiler resolves the field
//! types in the model's crate. FromQuery owns all query code generation.
use super::projection::{descriptor, read_schema};
use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use std::collections::BTreeSet;
use syn::{
    Attribute, Error, Field, Ident, Path, Result, Token, Type, Visibility, braced,
    parse::{Parse, ParseStream, Parser},
    punctuated::Punctuated,
};

/// Keep slots on the existing anonymous column set so model imports, aliases
/// and fields from a different crate all work. Projected::Output is the same
/// type our decoder returns. Do not publish a model's private wrapper type
/// as a concrete associated type on a public model.
pub(super) fn slots(
    rt: &TokenStream,
    model: &Ident,
    columns: &Ident,
    fields: &[(&Ident, Type, usize)],
) -> TokenStream {
    let names = fields.iter().map(|(name, _, index)| {
        quote! { #[doc(hidden)] pub const #name: usize = #index; }
    });
    let values = fields.iter().map(|(_, ty, index)| {
        quote! {
            impl<__NuagesValue> #rt::ProjectionSlot<#index> for #columns
            where
                #rt::Column<#model, #ty>: #rt::Projected<#model, Output = __NuagesValue>,
            {
                type Value = __NuagesValue;
            }
        }
    });
    quote! {
        #[allow(non_upper_case_globals)]
        impl #columns { #(#names)* }
        #(#values)*
    }
}

pub(super) struct Projection {
    attrs: Vec<Attribute>,
    vis: Visibility,
    name: Ident,
    model: Path,
    fields: Punctuated<Member, Token![,]>,
}

struct Member {
    attrs: Vec<Attribute>,
    source: Ident,
    alias: Option<Ident>,
    relation: Option<Type>,
}

impl Parse for Member {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let attrs = Attribute::parse_outer(input)?;
        let source = input.parse()?;
        let alias = if input.peek(Token![as]) {
            input.parse::<Token![as]>()?;
            Some(input.parse()?)
        } else {
            None
        };
        let relation = if input.peek(Token![:]) {
            input.parse::<Token![:]>()?;
            Some(input.parse()?)
        } else {
            None
        };
        Ok(Self {
            attrs,
            source,
            alias,
            relation,
        })
    }
}

impl Parse for Projection {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let attrs = Attribute::parse_outer(input)?;
        let vis = input.parse()?;
        let name = input.parse()?;
        input.parse::<Token![for]>()?;
        let model = input.call(Path::parse_mod_style)?;
        let fields;
        braced!(fields in input);
        let fields = fields.parse_terminated(Member::parse, Token![,])?;
        if fields.is_empty() {
            return Err(input.error("select at least one model column"));
        }
        Ok(Self {
            attrs,
            vis,
            name,
            model,
            fields,
        })
    }
}

impl Projection {
    pub(super) fn expand(self) -> Result<TokenStream> {
        let Self {
            attrs,
            vis,
            name,
            model,
            fields,
        } = self;
        let mut sharing = Sharing::default();
        let mut attributes = Vec::new();
        for attr in attrs {
            if attr.path().is_ident("projection") {
                sharing.parse(&attr)?;
            } else {
                attributes.push(attr);
            }
        }
        let rt = super::runtime(None)?;
        let mut shared = Vec::new();
        let columns = quote!(<#model as #rt::HasColumns>::Columns);
        let mut names = BTreeSet::new();
        let mut members = Vec::new();
        for Member {
            attrs,
            source,
            alias,
            relation,
        } in fields
        {
            if (sharing.read || sharing.dto)
                && let Some(attr) = attrs
                    .iter()
                    .find(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"))
            {
                return Err(Error::new_spanned(
                    attr,
                    "apply cfg to the whole shared projection so its fields and public schema agree",
                ));
            }
            let output = alias.as_ref().unwrap_or(&source);
            if !names.insert(output.to_string()) {
                return Err(Error::new_spanned(output, "duplicate result field"));
            }
            let rename = alias
                .as_ref()
                .map(|_| quote!(#[from_query(column = #source)]));
            // Parse the exact options used by FromQuery, including invalid
            // combinations. A relationship's output shape is always explicit.
            let mut field = Field::parse_named.parse2(quote! {
                #(#attrs)* #rename #vis #output: ()
            })?;
            let options = super::named::Options::parse(&field)?;
            if sharing.read || sharing.dto {
                if options.column.is_some()
                    || options.display
                    || options.one.is_some()
                    || options.many.is_some()
                {
                    return Err(Error::new_spanned(
                        output,
                        "shared projections use direct model field names without aliases, display conversions or joins",
                    ));
                }
                if !source.to_string().is_ascii() || source.to_string().starts_with("r#") {
                    return Err(Error::new_spanned(
                        &source,
                        "use a plain ASCII field identifier",
                    ));
                }
                shared.push(source.clone());
            }
            let related = options.one.is_some() || options.many.is_some();
            field.ty = match relation {
                Some(ty) if related => ty,
                Some(ty) => {
                    return Err(Error::new_spanned(
                        ty,
                        "omit the type for a model column, or use #[from_query(one = ...)] or #[from_query(many = ...)] for a relationship",
                    ));
                }
                None if related => {
                    return Err(Error::new_spanned(
                        output,
                        "specify Option<View> for one or Vec<View> for many",
                    ));
                }
                None if options.display => syn::parse_quote!(::std::string::String),
                None => {
                    let key = options.column.as_ref().unwrap_or(&source);
                    syn::parse2(quote_spanned! {key.span()=>
                        <#columns as #rt::ProjectionSlot<{ <#columns>::#key }>>::Value
                    })?
                }
            };
            members.push(field);
        }
        let sharing = sharing.expand(&rt, &name, &model, &shared, &attributes);
        Ok(quote! {
            #[derive(#rt::FromQuery)]
            #[from_query(#model)]
            #(#attributes)*
            #vis struct #name { #(#members,)* }
            #sharing
        })
    }
}

#[derive(Default)]
struct Sharing {
    read: bool,
    dto: bool,
}

impl Sharing {
    fn parse(&mut self, attr: &Attribute) -> Result<()> {
        attr.parse_nested_meta(|meta| {
            let option = if meta.path.is_ident("read") {
                &mut self.read
            } else if meta.path.is_ident("dto") {
                &mut self.dto
            } else {
                return Err(meta.error("expected read or dto"));
            };
            if *option {
                return Err(meta.error("duplicate projection option"));
            }
            *option = true;
            Ok(())
        })
    }

    fn expand(
        &self,
        rt: &TokenStream,
        name: &Ident,
        model: &Path,
        fields: &[Ident],
        attrs: &[Attribute],
    ) -> TokenStream {
        if fields.is_empty() {
            return TokenStream::new();
        }
        let selected = fields
            .iter()
            .map(|f| descriptor(rt, model, f, true))
            .collect::<Vec<_>>();
        // Both opt-ins use the same checked descriptors, even when the
        // projection is shared between a resource and a custom response.
        let read = self.read.then(|| {
            let positions = (0..selected.len())
                .map(|i| quote!(__NUAGES_FIELDS[#i]))
                .collect::<Vec<_>>();
            read_schema(rt, name, model, &positions)
        });
        let conditions = attrs.iter().filter(|a| a.path().is_ident("cfg"));
        let dto = self.dto.then(|| {
            let dto = quote!(#rt::projection_dto);
            let len = fields.len();
            quote! {
                impl #dto::Serialize for #name {
                    fn serialize<__S: #dto::Serializer>(&self, serializer: __S)
                        -> ::core::result::Result<__S::Ok, __S::Error> {
                        let mut record = serializer.serialize_struct(stringify!(#name), #len)?;
                        #(
                            #dto::SerializeStruct::serialize_field(
                                &mut record, stringify!(#fields), &#rt::Store::json(&self.#fields),
                            )?;
                        )*
                        #dto::SerializeStruct::end(record)
                    }
                }
                impl #dto::JsonSchema for #name {
                    fn schema_name() -> ::std::borrow::Cow<'static, str> {
                        stringify!(#name).into()
                    }
                    fn schema_id() -> ::std::borrow::Cow<'static, str> {
                        concat!(module_path!(), "::", stringify!(#name)).into()
                    }
                    fn json_schema(_: &mut #dto::SchemaGenerator) -> #dto::Schema {
                        #dto::schema(__NUAGES_FIELDS)
                    }
                }
            }
        });
        quote! {
            #(#conditions)*
            const _: () = {
                const __NUAGES_FIELDS: &[&#rt::Field] = &[#(#selected),*];
                #read
                #dto
            };
        }
    }
}
