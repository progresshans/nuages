//! Supply the model, result and metric handles together. Only ordinary
//! typed expressions reach the runtime; no strings are compiled as SQL.
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::{Data, DeriveInput, Error, Expr, Fields, Meta, Result, ext::IdentExt, spanned::Spanned};

// Larger lists share the existing tuple implementation without imposing a
// separate width limit on a named result. Use the same layout for patterns.
fn tuple(values: &[TokenStream]) -> TokenStream {
    if values.len() <= 6 {
        return quote!((#(#values,)*));
    }
    let (first, rest) = values.split_at(5);
    let tail = tuple(rest);
    quote!((#(#first,)* #tail))
}

pub fn expand(input: DeriveInput) -> Result<TokenStream> {
    let name = &input.ident;
    let vis = &input.vis;
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            name,
            "Annotations requires a named struct",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(name, "name the model and each measure"));
    };
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(name, "use a concrete annotation record"));
    }
    let mut parent = None;
    let mut measures = Vec::new();
    let handles = format_ident!("__nuages_handles", span = Span::mixed_site());
    for field in &fields.named {
        let mut attrs = field.attrs.iter().filter(|a| {
            ["source", "count", "sum", "avg", "measure"]
                .iter()
                .any(|key| a.path().is_ident(key))
        });
        let Some(attr) = attrs.next() else {
            return Err(Error::new_spanned(
                field,
                "expected #[source] or a relationship measure such as #[count(replies)]",
            ));
        };
        if let Some(extra) = attrs.next() {
            return Err(Error::new_spanned(
                extra,
                "use a single source or measure per field",
            ));
        }
        if attr.path().is_ident("source") {
            if !matches!(attr.meta, Meta::Path(_)) || parent.replace(field).is_some() {
                return Err(Error::new_spanned(
                    attr,
                    "declare exactly one #[source] model field",
                ));
            }
            continue;
        }
        let path: Expr = attr.parse_args()?;
        let method = attr.path();
        let expr = if method.is_ident("measure") {
            quote_spanned! {attr.span()=> #handles.#path }
        } else {
            quote_spanned! {attr.span()=> #handles.#path.#method() }
        };
        measures.push((field, expr));
    }
    let parent =
        parent.ok_or_else(|| Error::new_spanned(name, "mark the model field with #[source]"))?;
    if measures.is_empty() {
        return Err(Error::new_spanned(
            name,
            "add at least one relationship measure",
        ));
    }
    let rt = super::runtime(None)?;
    let model = &parent.ty;
    let source = parent.ident.as_ref().expect("named field");
    let columns = format_ident!("__Nuages{}Metrics", name.unraw());
    let mut members = Vec::new();
    let mut keys = Vec::new();
    let mut types = Vec::new();
    let mut fields = Vec::new();
    let mut terms = Vec::new();
    let mut labels = vec![source.unraw().to_string()];
    for (field, expr) in measures {
        let id = field.ident.as_ref().expect("named field");
        let visibility = &field.vis;
        let ty = &field.ty;
        let key = quote!(#rt::Metric<#model,#name,#ty>);
        members.push(quote!(#visibility #id: #key));
        keys.push(key);
        types.push(quote!(#ty));
        fields.push(quote!(#id));
        terms.push(expr);
        labels.push(id.unraw().to_string());
    }
    let keys = tuple(&keys);
    let types = tuple(&types);
    let pattern = tuple(&fields);
    let terms = tuple(&terms);
    let row = format_ident!("__nuages_record", span = Span::mixed_site());

    Ok(quote! {
        #[doc(hidden)]
        #vis struct #columns {
            #(#members,)*
        }

        impl ::core::ops::Deref for #columns {
            type Target=<#model as #rt::HasColumns>::Filters;
            fn deref(&self) -> &Self::Target {
                <#model as #rt::HasColumns>::filter_columns()
            }
        }

        impl ::core::ops::Deref for #name {
            type Target=#model;
            fn deref(&self)->&Self::Target { &self.#source }
        }

        impl #rt::AnnotationRecord<#model> for #name {
            type Values=#types;
            type Keys=#keys;
            type Columns=#columns;
            const LABELS:&'static [&'static str]=&[#(#labels,)*];

            fn measures()->impl #rt::RecordMetrics<#model,Self> {
                let #handles=<#model as #rt::HasColumns>::filter_columns();
                #terms
            }
            fn columns(keys:Self::Keys)->Self::Columns {
                let #pattern=keys;
                #columns { #(#fields,)* }
            }
            fn assemble(#row:#model, values:Self::Values)->Self{
                let #pattern=values;
                Self{ #source:#row, #(#fields,)* }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::expand;
    use syn::parse_quote;

    #[test]
    fn diagnostics_reject_unbound_or_ambiguous_metrics() {
        let missing = expand(parse_quote! {
            struct Stats { #[count(replies)] n:i64 }
        })
        .unwrap_err();
        assert!(missing.to_string().contains("#[source]"));
        let repeated = expand(parse_quote! {
            struct Stats { #[source] first:Post, #[source] second:Post, #[count(replies)] n:i64 }
        })
        .unwrap_err();
        assert!(repeated.to_string().contains("exactly one"));
        let duplicate = expand(parse_quote! {
            struct Stats { #[source] post:Post, #[count(replies)] #[sum(replies.score)] n:i64 }
        })
        .unwrap_err();
        assert!(duplicate.to_string().contains("single source or measure"));
    }
}
