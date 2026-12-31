//! A short declaration for a named read. The compiler resolves the field
//! types in the model's crate. FromQuery owns all query code generation.
use super::projection::{descriptor, read_schema};
use proc_macro2::{TokenStream, TokenTree};
use quote::{format_ident, quote, quote_spanned};
use std::collections::BTreeSet;
use syn::{
    Attribute, Error, Field, Ident, Meta, Path, Result, Token, Type, Visibility, braced,
    ext::IdentExt,
    parse::{Parse, ParseStream, Parser},
    punctuated::Punctuated,
};

// A type parameter can shadow an application type even when it was
// introduced by a macro. Account for aliases and nested type arguments.
pub(super) fn value_parameter(types: TokenStream) -> Ident {
    fn contains(types: TokenStream, name: &Ident) -> bool {
        types.into_iter().any(|token| match token {
            TokenTree::Ident(ident) => ident.unraw() == *name,
            TokenTree::Group(group) => contains(group.stream(), name),
            _ => false,
        })
    }
    let mut name = format_ident!("__NuagesValue");
    while contains(types.clone(), &name) {
        name = format_ident!("{name}_");
    }
    name
}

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
    let types = fields.iter().map(|(_, ty, _)| ty);
    let parameter = value_parameter(quote!(#model #(#types)*));
    let names = fields.iter().map(|(name, _, index)| {
        quote! { #[doc(hidden)] pub const #name: usize = #index; }
    });
    let values = fields.iter().map(|(_, ty, index)| {
        quote! {
            impl<#parameter> #rt::ProjectionSlot<#index> for #columns
            where
                #rt::Column<#model, #ty>: #rt::Projected<#model, Output = #parameter>,
            {
                type Value = #parameter;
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

mod kw {
    syn::custom_keyword!(via);
    syn::custom_keyword!(through);
}

impl Parse for Member {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let mut attrs = Attribute::parse_outer(input)?;
        let source = input.parse()?;
        let alias = if input.peek(Token![as]) {
            input.parse::<Token![as]>()?;
            Some(input.parse()?)
        } else {
            None
        };
        let relation = if input.peek(Token![:]) {
            input.parse::<Token![:]>()?;
            let ty = input.parse()?;
            if input.peek(kw::via) {
                input.parse::<kw::via>()?;
                let key: Ident = input.parse()?;
                attrs.push(syn::parse_quote!(#[from_query(via = #key)]));
            } else if input.peek(kw::through) {
                input.parse::<kw::through>()?;
                let path = input.call(Path::parse_mod_style)?;
                attrs.push(syn::parse_quote!(#[from_query(through = #path)]));
            }
            Some(ty)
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
        let types = fields.iter().filter_map(|field| field.relation.as_ref());
        let parameter = value_parameter(quote!(#name #model #(#types)*));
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
            let options = super::named::Options::shorthand(&mut field, relation.as_ref())?;
            let mut wire = None;
            let mut attributes = Vec::new();
            for attr in field.attrs {
                if attr.path().is_ident("projection") {
                    if !sharing.dto || !options.display {
                        return Err(Error::new_spanned(
                            &attr,
                            "wire requires a displayed DTO field",
                        ));
                    }
                    attr.parse_nested_meta(|meta| {
                        if !meta.path.is_ident("wire") || wire.is_some() {
                            return Err(meta.error("expected a single wire = SchemaType"));
                        }
                        wire = Some(meta.value()?.parse::<Type>()?);
                        Ok(())
                    })?;
                } else {
                    attributes.push(attr);
                }
            }
            field.attrs = attributes;
            let related = options.one.is_some() || options.many.is_some();
            if sharing.read || sharing.dto {
                if related && sharing.read {
                    return Err(Error::new_spanned(
                        output,
                        "a resource read schema requires local scalar fields; use projection(dto) for a nested result and bind the resource's nested policy explicitly",
                    ));
                }
                if sharing.read && (options.column.is_some() || options.display) {
                    return Err(Error::new_spanned(
                        output,
                        "a resource read schema needs direct model field names without aliases or display conversions",
                    ));
                }
                let column = options.column.as_ref().unwrap_or(&source);
                for ident in [column, output] {
                    if !ident.to_string().is_ascii() || ident.to_string().starts_with("r#") {
                        return Err(Error::new_spanned(
                            ident,
                            "use a plain ASCII field identifier",
                        ));
                    }
                }
                shared.push(ResponseField {
                    column: column.clone(),
                    output: output.clone(),
                    display: options.display,
                    relation: relation.clone(),
                    wire,
                });
            }
            let mut slot = None;
            field.ty = match relation {
                Some(ty) => ty,
                None if related => {
                    return Err(Error::new_spanned(
                        output,
                        "specify View or Option<View> for one, or Vec<View> for many",
                    ));
                }
                None if options.display => syn::parse_quote!(::std::string::String),
                None => {
                    let key = options.column.as_ref().unwrap_or(&source);
                    let index = quote_spanned! {key.span()=> { <#columns>::#key } };
                    slot = Some(quote!(#columns: #rt::ProjectionSlot<#index, Value = #parameter>));
                    syn::parse2(quote_spanned! {key.span()=>
                        <#columns as #rt::ProjectionSlot<#index>>::Value
                    })?
                }
            };
            members.push((field, slot));
        }
        let sharing = sharing.expand(&rt, &name, &model, &shared, &attributes);
        let declaration = quote! {
            #[derive(#rt::__NuagesProjection)]
            #[from_query(#model)]
            #(#attributes)*
            #vis struct #name
        };
        // rustc 1.100.1 can recurse during codegen for an owned Vec iterator
        // when the struct tail is the slot's associated type. Give that
        // field a parameter pinned to the exact same slot. The equality
        // also infers the type in struct literals, including `.into()`.
        let mut declarations = TokenStream::new();
        let mut fallback = TokenStream::new();
        while let Some((mut last, slot)) = members.pop() {
            let conditions = last
                .attrs
                .iter()
                .filter_map(|a| condition(&a.meta).transpose())
                .collect::<Result<Vec<_>>>()?;
            let enabled = (!conditions.is_empty()).then(|| quote!(#[cfg(all(#(#conditions),*))]));
            let generics = slot.map(|bound| {
                let value = std::mem::replace(&mut last.ty, syn::parse_quote!(#parameter));
                quote!(<#parameter = <#value as #rt::ProjectionDefault>::Value> where #bound)
            });
            let preceding = members.iter().map(|(field, _)| field);
            declarations.extend(quote! {
                #fallback #enabled #declaration #generics { #(#preceding,)* #last, }
            });
            if conditions.is_empty() {
                break;
            }
            // A conditional field may leave the preceding field last.
            fallback.extend(quote!(#[cfg(not(all(#(#conditions),*)))]));
            if members.is_empty() {
                declarations.extend(quote!(#fallback #declaration {}));
            }
        }
        Ok(quote!(#declarations #sharing))
    }
}

fn condition(meta: &Meta) -> Result<Option<TokenStream>> {
    let direct = meta.path().is_ident("cfg");
    if !direct && !meta.path().is_ident("cfg_attr") {
        return Ok(None);
    }
    meta.require_list()?.parse_args_with(|input: ParseStream| {
        let test: syn::Expr = input.parse()?;
        if direct {
            input.parse::<Option<Token![,]>>()?;
            return Ok(Some(quote!(#test)));
        }
        input.parse::<Token![,]>()?;
        let nested = input
            .parse_terminated(Meta::parse, Token![,])?
            .iter()
            .filter_map(|arg| condition(arg).transpose())
            .collect::<Result<Vec<_>>>()?;
        Ok((!nested.is_empty()).then(|| quote!(any(not(#test), all(#(#nested),*)))))
    })
}

struct ResponseField {
    column: Ident,
    output: Ident,
    display: bool,
    relation: Option<Type>,
    wire: Option<Type>,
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
        fields: &[ResponseField],
        attrs: &[Attribute],
    ) -> TokenStream {
        if fields.is_empty() {
            return TokenStream::new();
        }
        let selected = fields
            .iter()
            .filter(|f| f.relation.is_none())
            .map(|f| {
                if self.read {
                    return descriptor(rt, model, &f.column, true);
                }
                // DTO-only reads can be backed by a storage model without a
                // resource schema. Slots exist only for projectable columns;
                // require one even for display and wire-schema overrides.
                let id = &f.column;
                quote_spanned! {id.span()=> {
                    let index = <<#model as #rt::HasColumns>::Columns>::#id;
                    let field = &<#model as #rt::Model>::FIELDS[index];
                    assert!(!field.kind.is_ref(), "a DTO relation needs a nested result type");
                    assert!(field.readable || !<#model as #rt::Model>::READ_ALL,
                        "read_all did not expose this DTO field");
                    field
                }}
            })
            .collect::<Vec<_>>();
        // Shared responses also meet the resource's field constraints.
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
            let outputs: Vec<_> = fields.iter().map(|field| &field.output).collect();
            let mut index = 0usize;
            let schema = fields.iter().map(|field| {
                let name = &field.output;
                let value = if let Some(ty) = &field.relation {
                    quote!(#dto::nested::<#ty>(__generator))
                } else {
                    let display = field.display;
                    let i = index;
                    index += 1;
                    if let Some(ty) = &field.wire {
                        quote!(#dto::nested::<#ty>(__generator))
                    } else {
                        quote!(#dto::scalar(__NUAGES_FIELDS[#i], #display))
                    }
                };
                quote!((stringify!(#name), #value))
            });
            let values = fields.iter().map(|field| {
                let name = &field.output;
                if field.relation.is_some() {
                    // Serialize the typed child result, never the parent's FK.
                    quote!(&self.#name)
                } else {
                    quote!(&#rt::Store::json(&self.#name))
                }
            });
            quote! {
                impl #dto::Serialize for #name {
                    fn serialize<__S: #dto::Serializer>(&self, serializer: __S)
                        -> ::core::result::Result<__S::Ok, __S::Error> {
                        let mut record = serializer.serialize_struct(stringify!(#name), #len)?;
                        #(
                            #dto::SerializeStruct::serialize_field(
                                &mut record, stringify!(#outputs), #values,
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
                    fn json_schema(__generator: &mut #dto::SchemaGenerator) -> #dto::Schema {
                        #dto::schema([#(#schema),*])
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
