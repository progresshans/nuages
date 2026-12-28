//! Derive a model entry point and one source-preserving extension trait.
//! Bodies are type-checked once against QueryScope, never copied into a
//! storage query and two separate resource implementations.

use super::{Error, Path, Result, Tokens, Type, quote, runtime};
use quote::ToTokens;
use syn::{FnArg, ImplItem, ImplItemFn, ItemImpl, Pat, ReturnType};

pub(super) fn expand(model: Path, block: ItemImpl) -> Result<Tokens> {
    let Type::Path(path) = &*block.self_ty else {
        return Err(Error::new_spanned(
            block.self_ty,
            "expected a query trait name",
        ));
    };
    let name = path
        .path
        .get_ident()
        .ok_or_else(|| Error::new_spanned(path, "use a local identifier such as ProductQueries"))?;
    if block.trait_.is_some()
        || block.unsafety.is_some()
        || block.defaultness.is_some()
        || !block.generics.params.is_empty()
        || block.generics.where_clause.is_some()
    {
        return Err(Error::new_spanned(
            &block,
            "use #[queryset(Product)] on a plain impl ProductQueries block",
        ));
    }
    let Some(first) = block.items.first() else {
        return Err(Error::new_spanned(
            name,
            "a queryset needs at least one method",
        ));
    };
    let visibility = &method(first)?.vis;
    let expected = visibility.to_token_stream().to_string();
    let runtime = runtime(None)?;
    let mut methods = Tokens::new();
    let mut starters = Tokens::new();
    for item in &block.items {
        let method = method(item)?;
        let vis = &method.vis;
        if vis.to_token_stream().to_string() != expected {
            return Err(Error::new_spanned(
                &method.sig.ident,
                "use the same visibility for methods in one queryset block",
            ));
        }

        let attrs = &method.attrs;
        let must_use = (!attrs.iter().any(|attr| attr.path().is_ident("must_use")))
            .then(|| quote!(#[must_use]));
        let signature = &method.sig;
        let body = &method.block;
        let function = &signature.ident;
        let mut inputs = Vec::new();
        let mut arguments = Vec::new();
        for argument in signature.inputs.iter().skip(1) {
            let FnArg::Typed(arg) = argument else {
                return Err(Error::new_spanned(argument, "unexpected receiver"));
            };
            let Pat::Ident(pattern) = &*arg.pat else {
                return Err(Error::new_spanned(&arg.pat, "name this queryset argument"));
            };
            if pattern.by_ref.is_some() || pattern.subpat.is_some() || !arg.attrs.is_empty() {
                return Err(Error::new_spanned(
                    arg,
                    "use a plain argument such as minimum: i64",
                ));
            }
            let id = &pattern.ident;
            let ty = &arg.ty;
            inputs.push(quote!(#id: #ty));
            arguments.push(id);
        }
        methods.extend(quote! {
            #(#attrs)*
            #must_use
            #signature #body
        });
        starters.extend(quote! {
            #(#attrs)*
            #must_use
            #vis fn #function(#(#inputs),*) -> #runtime::QuerySet<#model> {
                <#runtime::QuerySet<#model> as #name>::#function(
                    <#model as #runtime::Model>::query(), #(#arguments),*
                )
            }
        });
    }
    let attrs = &block.attrs;
    let conditions = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg"))
        .collect::<Vec<_>>();
    Ok(quote! {
        #(#attrs)*
        #visibility trait #name: #runtime::QueryScope<#model> {
            #methods
        }
        #(#conditions)*
        impl<__NuagesSource: #runtime::QueryScope<#model>> #name for __NuagesSource {}
        #(#conditions)*
        impl #model {
            #starters
        }
    })
}

fn method(item: &ImplItem) -> Result<&ImplItemFn> {
    let ImplItem::Fn(method) = item else {
        return Err(Error::new_spanned(item, "a queryset contains only methods"));
    };
    let sig = &method.sig;
    if method.defaultness.is_some()
        || sig.asyncness.is_some()
        || sig.constness.is_some()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
    {
        return Err(Error::new_spanned(
            sig,
            "expected a synchronous queryset method without type parameters, fn name(self, ...) -> Self",
        ));
    }
    if !sig
        .receiver()
        .is_some_and(|r| r.reference.is_none() && r.colon_token.is_none())
    {
        return Err(Error::new_spanned(
            sig,
            "take self by value to preserve the query source",
        ));
    }
    if !matches!(&sig.output, ReturnType::Type(_, ty)
        if matches!(&**ty, Type::Path(path) if path.path.is_ident("Self")))
    {
        return Err(Error::new_spanned(
            sig,
            "return Self to keep the original query source",
        ));
    }
    Ok(method)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_methods_that_cannot_return_the_original_source() {
        for item in [
            syn::parse_quote!(
                fn by_id(id: i64) -> Self {
                    todo!()
                }
            ),
            syn::parse_quote!(
                fn by_id(&self, id: i64) -> Self {
                    todo!()
                }
            ),
            syn::parse_quote!(
                fn reset(self) -> QuerySet<Product> {
                    Product::query()
                }
            ),
            syn::parse_quote!(
                async fn load(self) -> Self {
                    self
                }
            ),
        ] {
            assert!(method(&item).is_err());
        }
    }
}
