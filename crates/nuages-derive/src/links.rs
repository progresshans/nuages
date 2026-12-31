//! An implicit association is an ordinary derived storage model. Its
//! uniqueness, FK codecs, history and editing rules use the same paths
//! as an application-owned through table.
use super::paths::{Paths, Source};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::BTreeSet;
use syn::{
    Data, DeriveInput, Error, Ident, LitStr, Path, Result, Token, Visibility, parse::ParseStream,
};

#[derive(Default)]
pub(super) struct Auto {
    name: Option<Ident>,
    table: Option<LitStr>,
    from: Option<Ident>,
    to: Option<Ident>,
}

pub(super) fn parse(input: ParseStream<'_>) -> Result<Source> {
    let mut auto = Auto::default();
    let mut seen = BTreeSet::new();
    while !input.is_empty() {
        input.parse::<Token![,]>()?;
        if input.is_empty() {
            break;
        }
        let key = input.parse::<Ident>()?;
        input.parse::<Token![=]>()?;
        if !seen.insert(key.to_string()) {
            return Err(Error::new_spanned(key, "duplicate link option"));
        }
        match key.to_string().as_str() {
            "through" if seen.len() == 1 => {
                let handle = input.parse()?;
                if !input.is_empty() {
                    input.parse::<Token![,]>()?;
                }
                if !input.is_empty() {
                    return Err(input
                        .error("through uses an existing link and cannot declare a second one"));
                }
                return Ok(Source::Through(handle));
            }
            "link" => auto.name = Some(input.parse()?),
            "table" => auto.table = Some(input.parse()?),
            "from" => auto.from = Some(input.parse()?),
            "to" => auto.to = Some(input.parse()?),
            _ => {
                return Err(Error::new_spanned(
                    key,
                    "use through = Owner::LINK or the link, table, from and to options",
                ));
            }
        }
    }
    Ok(Source::Auto(auto))
}

pub(super) struct Columns<'a> {
    pub(super) rt: &'a TokenStream,
    from: &'a Ident,
    to: &'a Ident,
    owner: &'a Ident,
    target: &'a Path,
    scope: Option<usize>,
}

impl Columns<'_> {
    pub(super) fn native(&self, field: &Ident) -> TokenStream {
        let Self {
            rt, owner, target, ..
        } = self;
        if field == self.from {
            quote!(#rt::native_id::<#owner>())
        } else if field == self.to {
            quote!(#rt::native_id::<#target>())
        } else if field != "id"
            && let Some(index) = self.scope
        {
            quote!(<#owner as #rt::Model>::FIELDS[#index].native)
        } else {
            quote!(false)
        }
    }
}

impl Paths {
    pub(super) fn links(
        &self,
        rt: &TokenStream,
        owner: &Ident,
        vis: &Visibility,
        model: &LitStr,
        table: &LitStr,
        scope: Option<&Ident>,
    ) -> Result<(TokenStream, TokenStream)> {
        let mut declarations = TokenStream::new();
        let mut entries = Vec::new();
        let mut handles = self
            .fields
            .iter()
            .map(|(_, _, name, _)| name.to_string())
            .collect::<BTreeSet<_>>();
        for (field, raw_target, source) in &self.collections {
            let Source::Auto(auto) = source else { continue };
            if !field.to_string().is_ascii() || field.to_string().starts_with("r#") {
                return Err(Error::new_spanned(field, "use a plain ASCII link name"));
            }
            let handle = format_ident!("{}", field.to_string().to_ascii_uppercase());
            if !handles.insert(handle.to_string()) {
                return Err(Error::new_spanned(field, "duplicate link or column handle"));
            }
            let target = if raw_target.is_ident("Self") {
                syn::parse_quote!(#owner)
            } else {
                raw_target.clone()
            };
            let link = auto.name.clone().unwrap_or_else(|| {
                let suffix = field
                    .to_string()
                    .split('_')
                    .filter(|s| !s.is_empty())
                    .map(|s| s[..1].to_ascii_uppercase() + &s[1..])
                    .collect::<String>();
                format_ident!("{owner}{suffix}Link")
            });
            let label = model.value().rsplit_once('.').map_or_else(
                || link.to_string(),
                |(namespace, _)| format!("{namespace}.{link}"),
            );
            let link_table = auto
                .table
                .as_ref()
                .map_or_else(|| format!("{}_{field}", table.value()), LitStr::value);
            let from = auto.from.clone().unwrap_or_else(|| format_ident!("source"));
            let to = auto.to.clone().unwrap_or_else(|| format_ident!("target"));
            if from == to
                || from == "id"
                || to == "id"
                || scope.is_some_and(|s| *s == from || *s == to)
            {
                return Err(Error::new_spanned(
                    field,
                    "link endpoints, scope and id must be different fields",
                ));
            }
            let from_handle = format_ident!("{}", from.to_string().to_ascii_uppercase());
            let to_handle = format_ident!("{}", to.to_string().to_ascii_uppercase());
            let mut context = Columns {
                rt,
                owner,
                target: &target,
                from: &from,
                to: &to,
                scope: None,
            };
            let mut declaration = TokenStream::new();
            let mut scope_column = TokenStream::new();
            let mut prefix = TokenStream::new();
            let delete = if let Some(name) = scope {
                let index = self
                    .fields
                    .iter()
                    .position(|(f, ..)| f == name)
                    .ok_or_else(|| Error::new_spanned(name, "unknown link scope"))?;
                let ty = &self.fields[index].1;
                context.scope = Some(index);
                declaration = quote!(scope = #name,);
                scope_column = quote!(#[column(on_delete = Restrict)] pub #name: #ty,);
                prefix = quote!(#name,);
                quote!(Restrict)
            } else {
                quote!(Cascade)
            };
            let mut input: DeriveInput = syn::parse2(quote! {
                #[model(name = #label, table = #link_table, #declaration
                    unique(#prefix #from, #to), index(#prefix #to))]
                #vis struct #link {
                    pub id: #rt::Key<Self>,
                    #scope_column
                    #[column(on_delete = #delete)]
                    pub #from: <<#owner as #rt::Model>::Id as #rt::RecordKey<#owner>>::Reference,
                    #[column(on_delete = #delete)]
                    pub #to: <<#target as #rt::Model>::Id as #rt::RecordKey<#target>>::Reference,
                }
            })?;
            let expanded = super::expand_model(input.clone(), Some(&context))?;
            input.attrs.clear();
            if let Data::Struct(data) = &mut input.data {
                for field in &mut data.fields {
                    field.attrs.clear();
                }
            }
            declarations.extend(quote! {
                #input
                #expanded
                impl #owner {
                    pub const #handle: #rt::ManyToMany<Self, #link, #target> =
                        #rt::ManyToMany::new(#link::#from_handle, #link::#to_handle);
                }
            });
            entries.push(quote!(#rt::LinkModel::of::<Self, #link, #target>()));
        }
        let entries = (!entries.is_empty()).then(|| {
            quote! {
                const LINKS: &'static [#rt::LinkModel] = &[#(#entries),*];
            }
        });
        Ok((declarations, quote!(#entries)))
    }
}
