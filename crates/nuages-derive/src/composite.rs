//! Resolve key members in declared primary-key order, independently of the
//! struct's field order and the physical column names used by migrations.
use super::paths::Paths;
use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::{Error, Ident, Index, Result};

pub(super) fn key(
    rt: &TokenStream,
    model: &Ident,
    primary: &[String],
    paths: &Paths,
) -> Result<(TokenStream, TokenStream)> {
    let mut names = vec![];
    let mut types = vec![];
    let mut checks = vec![];
    let mut positions = vec![];
    for (i, key) in primary.iter().enumerate() {
        let (name, ty, ..) = paths
            .fields
            .iter()
            .find(|(name, ..)| name == key)
            .ok_or_else(|| Error::new_spanned(model, "unresolved primary key field"))?;
        names.push(name);
        types.push(ty);
        positions.push(Index::from(i));
        checks.push(quote_spanned! {name.span()=>
            const { assert!(!<#ty as #rt::Store>::NULLABLE, "primary key fields cannot be nullable"); }
        });
    }
    let model_key = quote! {
        type PrimaryKey = (#(#types,)*);
        fn pk(&self) -> Self::PrimaryKey {
            (#(self.#names.clone(),)*)
        }
        fn parts(key: Self::PrimaryKey) -> ::std::vec::Vec<#rt::Scalar> {
            #(#checks)*
            ::std::vec![#(#rt::Store::scalar(key.#positions)),*]
        }
    };
    let input = quote! {
        impl #rt::CompositeKeys<#model> for (#(#types,)*) {
            type Output = #model;
            fn keys(self) -> ::std::vec::Vec<Self> { ::std::vec![self] }
            fn finish(mut rows: ::std::vec::Vec<Option<#model>>) -> #rt::Result<#model> {
                rows.pop().flatten().ok_or(#rt::Error::NotFound)
            }
        }
    };
    Ok((model_key, input))
}

#[test]
fn composite_keys_cannot_be_generated_or_silently_ignore_calendar_rules() {
    for (key, payload) in [
        ("default_fn = next_code", ""),
        ("default = 1", ""),
        ("db_default = now()", ""),
        ("", "unique_for_date = date"),
        ("", "unique_for_month = date"),
        ("", "unique_for_year = date"),
    ] {
        let key = if key.is_empty() {
            String::new()
        } else {
            format!("#[column({key})]")
        };
        let payload = if payload.is_empty() {
            String::new()
        } else {
            format!("#[column({payload})]")
        };
        let definition = format!(
            r#"
            #[model(name = "stock.Tag", table = "tag", crate = "nuages", primary_key(code, batch))]
            struct Tag {{ {key} code: i64, batch: i64, {payload} label: String, date: Date }}
        "#
        );
        assert!(super::expand(syn::parse_str(&definition).unwrap()).is_err());
    }
}
