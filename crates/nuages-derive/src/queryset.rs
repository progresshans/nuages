//! Named queries keep the incoming source. A model terminal may use all
//! storage operations, but can never receive a resource as a storage query.

use super::{Error, Path, Result, Tokens, Type, quote, runtime};
use quote::ToTokens;
use syn::{
    FnArg, GenericArgument, Ident, ImplItem, ImplItemFn, ItemImpl, Pat, PathArguments, ReturnType,
    ext::IdentExt,
};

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
    let visibility = &method(first)?.0.vis;
    let expected = visibility.to_token_stream().to_string();
    let runtime = runtime(None)?;
    let mut methods = Tokens::new();
    let mut starters = Tokens::new();
    for item in &block.items {
        let (method, operation) = method(item)?;
        let vis = &method.vis;
        if vis.to_token_stream().to_string() != expected {
            return Err(Error::new_spanned(
                &method.sig.ident,
                "use the same visibility for methods in one queryset block",
            ));
        }

        let attrs: Vec<_> = method
            .attrs
            .iter()
            .filter(|a| !a.path().is_ident("aggregate"))
            .collect();
        let signature = &method.sig;
        let function = &signature.ident;
        if let Some(error) = name_error(function) {
            // Let rustc evaluate the same feature gates as the original method.
            let gates = attrs
                .iter()
                .filter(|attr| attr.path().is_ident("cfg") || attr.path().is_ident("cfg_attr"));
            let diagnostic = error.into_compile_error();
            methods.extend(quote! { #(#gates)* #diagnostic });
            continue;
        }
        let must_use = (signature.asyncness.is_none()
            && !attrs.iter().any(|attr| attr.path().is_ident("must_use")))
        .then(|| quote!(#[must_use]));
        let body = &method.block;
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
        let query = quote!(#runtime::QuerySet<#model>);
        let call = quote! {
            <#query as #name>::#function(<#model as #runtime::Model>::query(), #(#arguments),*)
        };
        let (member, result) = match operation {
            Operation::Condition => (quote!(#signature #body), quote!(-> #query)),
            Operation::Projection(selected) => {
                let mut member = signature.clone();
                member.output = syn::parse_quote!(-> #selected);
                let output = &signature.output;
                (
                    quote!(#member where Self: #runtime::named_read::NamedRead<#model> #body),
                    quote!(#output),
                )
            }
            Operation::Terminal | Operation::Aggregate => {
                let ReturnType::Type(_, output) = &signature.output else {
                    unreachable!()
                };
                let future =
                    quote!(-> impl ::core::future::Future<Output = #output> + ::core::marker::Send);
                let receiver = signature.receiver().unwrap();
                let this = &receiver.self_token;
                let parameters = &signature.inputs;
                let member = if matches!(operation, Operation::Aggregate) {
                    quote! {
                        fn #function(#parameters) #future
                            where Self: #runtime::named_read::NamedRead<#model>
                        { async move #body }
                    }
                } else {
                    // Bind the user's original `self` to its concrete query. A
                    // local trait keeps self hygienic even in nested macros.
                    quote! {
                        fn #function(#this, #(#inputs),*) #future
                            where Self: ::core::convert::Into<#query>
                        {
                            trait __NuagesTerminal {
                                fn run(self, #(#inputs),*) #future;
                            }
                            impl __NuagesTerminal for #query {
                                async fn run(#parameters) -> #output #body
                            }
                            <#query as __NuagesTerminal>::run(
                                ::core::convert::Into::into(#this), #(#arguments),*
                            )
                        }
                    }
                };
                (member, future)
            }
        };
        methods.extend(quote!(#(#attrs)* #must_use #member));
        starters.extend(quote! {
            #(#attrs)* #must_use
            #vis fn #function(#(#inputs),*) #result { #call }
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

// A starter can hide a Model function. On QueryScope receivers a by-value
// extension can win over a borrowed method (including Clone), or be ambiguous
// on a generic source. List one owner per name, including the operations
// shared by Selected and QuerySet. QuerySet::new has no receiver and cannot collide.
// Check existing #[queryset] declarations when adding a new operation here.
fn name_error(ident: &Ident) -> Option<Error> {
    let name = ident.unraw().to_string();
    let owner = match name.as_str() {
        "query" | "cols" | "load" | "fetch_mode" | "with" | "create" | "get_or_create"
        | "update_or_create" | "field" | "assignment" | "id" | "revision" | "value" => "Model",
        "filter" | "filter_expr" | "exclude" | "exclude_expr" | "order_by" | "order_by_expr"
        | "clear_ordering" => "QueryScope",
        "refine" | "get" | "one" | "first" | "all" | "count" | "exists" | "keys" | "page"
        | "page_as" | "cursor_page" | "limit" | "offset" | "select" | "values" | "values_expr"
        | "distinct" | "project" | "project_with" | "annotate" | "annotate_expr" | "aggregate"
        | "aggregate_expr" | "group_by" | "group_by_expr" | "subquery" | "related"
        | "referenced_by" | "related_count" | "related_first" | "related_measure" | "update"
        | "for_update" | "update_where" | "update_where_expr" | "delete" => "QuerySet",
        "branch" | "get_many" | "load_page" | "prefetch" | "aggregate_for" => "ReadScope",
        "alias" | "alias_expr" | "annotate_as" | "filter_metric" | "order_by_metric" => "Annotated",
        "narrow" | "for_parent" => "Objects",
        "in_organization" | "stream" => "ResourceQuery",
        "clone" => "Clone",
        _ => return None,
    };
    Some(Error::new_spanned(
        ident,
        format!(
            "queryset method `{name}` is reserved for `{owner}::{name}`. Try a distinct name such as `with_{name}`"
        ),
    ))
}

enum Operation {
    Condition,
    Projection(Type),
    Terminal,
    Aggregate,
}

fn method(item: &ImplItem) -> Result<(&ImplItemFn, Operation)> {
    let ImplItem::Fn(method) = item else {
        return Err(Error::new_spanned(item, "a queryset contains only methods"));
    };
    let sig = &method.sig;
    if method.defaultness.is_some()
        || sig.constness.is_some()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
    {
        return Err(Error::new_spanned(
            sig,
            "expected a queryset method without type parameters or a where clause",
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
    let mut shared = false;
    for attr in method
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("aggregate"))
    {
        if sig.asyncness.is_none() || shared || !matches!(&attr.meta, syn::Meta::Path(_)) {
            return Err(Error::new_spanned(
                attr,
                "use #[aggregate] once on an async function",
            ));
        }
        shared = true;
    }
    if let ReturnType::Type(_, ty) = &sig.output
        && let Type::Path(path) = &**ty
        && let Some(last) = path.path.segments.last()
    {
        if sig.asyncness.is_some() {
            if last.ident == "Result" && matches!(&last.arguments, PathArguments::AngleBracketed(_))
            {
                return Ok((
                    method,
                    if shared {
                        Operation::Aggregate
                    } else {
                        Operation::Terminal
                    },
                ));
            }
        } else if path.path.is_ident("Self") {
            return Ok((method, Operation::Condition));
        } else if last.ident == "Selected"
            && let PathArguments::AngleBracketed(args) = &last.arguments
            && args.args.len() == 2
            && args
                .args
                .iter()
                .all(|arg| matches!(arg, GenericArgument::Type(_)))
        {
            let mut selected = path.clone();
            let PathArguments::AngleBracketed(args) =
                &mut selected.path.segments.last_mut().unwrap().arguments
            else {
                unreachable!()
            };
            args.args.push(syn::parse_quote!(Self));
            return Ok((method, Operation::Projection(Type::Path(selected))));
        }
    }
    Err(Error::new_spanned(
        sig,
        "return Self for a condition, Selected<Model, View> for a projection, or Result<T> for an async read",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identify_conflicts_at_the_declaration_and_suggest_a_usable_name() {
        for name in [
            "count",
            "r#count",
            "query",
            "cols",
            "get",
            "filter",
            "filter_expr",
            "one",
            "page",
            "get_many",
            "for_update",
            "update_where",
            "update_where_expr",
            "annotate",
            "annotate_expr",
            "alias_expr",
            "alias",
            "annotate_as",
            "filter_metric",
            "order_by_metric",
            "aggregate",
            "aggregate_expr",
            "group_by",
            "group_by_expr",
            "values",
            "values_expr",
            "distinct",
            "limit",
            "offset",
            "load",
            "fetch_mode",
            "branch",
            "select",
            "order_by",
            "refine",
            "stream",
            "narrow",
            "clone",
        ] {
            let source = format!("pub fn {name}(self) -> Self {{ self }}");
            let item: ImplItemFn = syn::parse_str(&source).unwrap();
            let error = name_error(&item.sig.ident).unwrap();
            assert_eq!(error.span().start().column, source.find(name).unwrap());
            assert_eq!(error.span().end().column, source.find('(').unwrap());
            let name = name.trim_start_matches("r#");
            let suggestion = format!("with_{name}");
            assert!(error.to_string().contains(&format!("::{name}")));
            assert!(error.to_string().contains(&suggestion));
            assert!(name_error(&syn::parse_str(&suggestion).unwrap()).is_none());
        }
    }

    #[test]
    fn allow_non_conflicting_names_and_operations_on_unrelated_receivers() {
        for name in [
            "stocked",
            "by_count",
            "counted",
            "new",
            "distinct_categories",
            "insert_many",
            "r#type",
        ] {
            assert!(
                name_error(&syn::parse_str(name).unwrap()).is_none(),
                "{name}"
            );
        }
    }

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
            syn::parse_quote!(
                fn reset(self) -> Selected<Product, Card, QuerySet<Product>> {
                    Product::select::<Card>()
                }
            ),
            syn::parse_quote!(
                #[aggregate]
                fn reset(self) -> Self {
                    self
                }
            ),
        ] {
            assert!(method(&item).is_err());
        }
    }
}
