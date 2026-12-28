use std::collections::BTreeSet;

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::{
    Error, Ident, Path, Result, Token, Visibility, parenthesized,
    parse::{Parse, ParseStream},
};

mod kw {
    syn::custom_keyword!(fields);
    syn::custom_keyword!(read_only);
}

pub(super) struct Projection {
    visibility: Visibility,
    name: Ident,
    model: Path,
    fields: Vec<Ident>,
}

impl Parse for Projection {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let visibility = input.parse()?;
        let name = input.parse()?;
        input.parse::<Token![for]>()?;
        let model = input.parse()?;
        input.parse::<Token![,]>()?;
        input.parse::<kw::fields>()?;
        let content;
        parenthesized!(content in input);
        let fields = content.parse_terminated(Ident::parse, Token![,])?;
        if fields.is_empty() {
            return Err(content.error("select at least one readable field"));
        }
        let mut seen = BTreeSet::new();
        for field in &fields {
            let key = field.to_string();
            if !key.is_ascii() || key.starts_with("r#") {
                return Err(Error::new_spanned(
                    field,
                    "use a plain ASCII field identifier",
                ));
            }
            if !seen.insert(key.to_ascii_uppercase()) {
                return Err(Error::new_spanned(
                    field,
                    format!("duplicate projection field `{key}`"),
                ));
            }
        }
        input.parse::<Token![,]>()?;
        input.parse::<kw::read_only>()?;
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        Ok(Self {
            visibility,
            name,
            model,
            fields: fields.into_iter().collect(),
        })
    }
}

impl Projection {
    pub(super) fn expand(self) -> Result<TokenStream> {
        let Self {
            visibility,
            name,
            model,
            fields,
        } = self;
        let rt = super::runtime(None)?;
        let selected = fields
            .iter()
            .map(|field| descriptor(&rt, &model, field, false))
            .collect::<Vec<_>>();
        let schema = read_schema(&rt, &name, &model, &selected);
        Ok(quote! {
            #visibility struct #name;
            #schema
        })
    }
}

// Both declaration forms resolve through the typed handle and validate
// exact case. A flat DTO must never silently turn a relation into a raw ID.
pub(super) fn descriptor(rt: &TokenStream, model: &Path, field: &Ident, flat: bool) -> TokenStream {
    let key = field.to_string();
    let handle = format_ident!("{}", key.to_ascii_uppercase(), span = field.span());
    let bytes = key.as_bytes();
    let invalid = format!("unknown or non-readable projection field `{key}`");
    let scalar = format!("shared projection field `{key}` must be a local scalar");
    quote_spanned! {field.span()=>
        {
            let descriptor = #rt::Column::<#model, _>::field(<#model>::#handle);
            assert!(
                descriptor.readable && matches!(descriptor.name.as_bytes(), [#(#bytes),*]),
                #invalid
            );
            assert!(!#flat || !descriptor.kind.is_ref(), #scalar);
            descriptor
        }
    }
}

pub(super) fn read_schema(
    rt: &TokenStream,
    name: &Ident,
    model: &Path,
    selected: &[TokenStream],
) -> TokenStream {
    quote! {
        impl #rt::ReadSchema<#model> for #name {
            const FIELDS: &'static [&'static str] = &[#((#selected).name),*];
        }
        // Validate even if the resource has not been mounted yet.
        const _: &[&str] = <#name as #rt::ReadSchema<#model>>::FIELDS;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nonempty_read_only_field_sets_are_accepted() {
        for invalid in [
            "View for Tag, fields(), read_only",
            "View for Tag, fields(id), write_only",
            "View for Tag, fields(id), read_only, create_input(note: String)",
        ] {
            assert!(syn::parse_str::<Projection>(invalid).is_err());
        }
        let duplicate = "View for Tag, fields(id, title, title), read_only";
        let error = syn::parse_str::<Projection>(duplicate).err().unwrap();
        assert_eq!(
            error.span().start().column,
            duplicate.rfind("title").unwrap()
        );
    }
}
