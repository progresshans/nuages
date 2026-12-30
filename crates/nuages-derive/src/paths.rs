//! Relation names belong to the parent model. The compiler resolves the
//! actual column and through handle in that model's crate.
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::collections::BTreeSet;
use syn::{
    Error, Ident, Path, Result, Token, Type, Visibility, meta::ParseNestedMeta, parenthesized,
};

pub(super) enum Source {
    Reverse(Path),
    Through(Path),
}

#[derive(Default)]
pub(super) struct Paths {
    names: BTreeSet<String>,
    pub(super) collections: Vec<(Ident, Path, Source)>,
    pub(super) fields: Vec<(Ident, Type, Ident, bool)>,
}

impl Paths {
    pub(super) fn parse(&mut self, meta: ParseNestedMeta<'_>) -> Result<()> {
        let input;
        parenthesized!(input in meta.input);
        let name = input.parse::<Ident>()?;
        if !self.names.insert(name.to_string()) {
            return Err(Error::new_spanned(name, "duplicate relationship name"));
        }
        input.parse::<Token![=]>()?;
        let mut target = input.parse::<Path>()?;
        let relation = if meta.path.is_ident("has_many") {
            if target.segments.len() < 2 {
                return Err(Error::new_spanned(target, "expected Child::PARENT_COLUMN"));
            }
            let expr = Source::Reverse(target.clone());
            target.segments.pop();
            target.segments.pop_punct();
            expr
        } else {
            input.parse::<Token![,]>()?;
            let key = input.parse::<Ident>()?;
            if key != "through" {
                return Err(Error::new_spanned(key, "expected through = relation"));
            }
            input.parse::<Token![=]>()?;
            let handle = input.parse::<Path>()?;
            Source::Through(handle)
        };
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
        }
        if !input.is_empty() {
            return Err(input.error("declare each collection in its own model option"));
        }
        self.collections.push((name, target, relation));
        Ok(())
    }

    pub(super) fn field(
        &mut self,
        name: &Ident,
        ty: &Type,
        handle: &Ident,
        reference: bool,
    ) -> Result<()> {
        if self.names.contains(&name.to_string()) {
            return Err(Error::new_spanned(
                name,
                "relationship name collides with model field",
            ));
        }
        self.fields
            .push((name.clone(), ty.clone(), handle.clone(), reference));
        Ok(())
    }

    pub(super) fn expand(
        &self,
        rt: &TokenStream,
        model: &Ident,
        vis: &Visibility,
        columns: &Ident,
    ) -> (TokenStream, TokenStream) {
        let filters = format_ident!("__Nuages{}Filters", model);
        let nested = format_ident!("__Nuages{}PathColumns", model);
        let root = quote!(#rt::paths::Root<#model>);
        let types = self.fields.iter().map(|(_, ty, _, _)| ty);
        let targets = self.collections.iter().map(|(_, ty, _)| ty);
        let path = super::shorthand::value_parameter(quote!(#model #(#types)* #(#targets)*));
        let mut direct_fields = Vec::new();
        let mut direct_values = Vec::new();
        let mut nested_fields = Vec::new();
        let mut nested_values = Vec::new();
        let mut declarations = Vec::new();
        for (index, (name, ty, handle, reference)) in self.fields.iter().enumerate() {
            let value = quote!(#name: #rt::paths::FieldPath::__new(#model::#handle));
            nested_fields.push(quote!(pub #name: #rt::paths::FieldPath<#path, #ty, #index>));
            nested_values.push(value.clone());
            if *reference {
                direct_fields.push(quote!(pub #name: #rt::paths::FieldPath<#root, #ty, #index>));
                direct_values.push(value);
                declarations.push(quote! {
                    impl #rt::paths::Slot<#ty, #index> for #model {
                        const COLUMN: #rt::Column<Self, #ty> = #model::#handle;
                        fn reference_value(&self) -> #ty { self.#name }
                    }
                });
            }
        }
        for (index, (name, target, relation)) in self.collections.iter().enumerate() {
            let target = if target.is_ident("Self") {
                quote!(#model)
            } else {
                quote!(#target)
            };
            let source = match relation {
                Source::Reverse(via) => quote! { let __link: #rt::Column<#target, _> = #via; },
                Source::Through(handle) => {
                    quote! { let __link: #rt::ManyToMany<Self, _, #target> = #handle; }
                }
            };
            let value = quote!(#name: #rt::paths::Collection::__new());
            nested_fields.push(quote!(pub #name: #rt::paths::Collection<#path, #target, #index>));
            nested_values.push(value.clone());
            direct_fields.push(quote!(pub #name: #rt::paths::Collection<#root, #target, #index>));
            direct_values.push(value);
            declarations.push(quote! {
                impl #rt::paths::Declared<#target, #index> for #model {
                    fn source() -> impl #rt::load::CollectionSource<Self, #target> {
                        #source
                        __link
                    }
                }
            });
        }
        let bound = quote!(#path: #rt::paths::Path<Target = #model>);
        let sets = quote! {
            #vis struct #filters { #(#direct_fields),* }
            impl ::core::ops::Deref for #filters {
                type Target = #columns;
                fn deref(&self) -> &Self::Target {
                    <#model as #rt::HasColumns>::column_set()
                }
            }
            #vis struct #nested<#bound> { #(#nested_fields),* }
            #(#declarations)*
        };
        let columns = quote! {
            type Filters = #filters;
            fn filter_columns() -> &'static Self::Filters {
                const { &#filters { #(#direct_values),* } }
            }
            type PathColumns<#bound> = #nested<#path>;
            fn path_columns<#bound>() -> &'static Self::PathColumns<#path> {
                const { &#nested { #(#nested_values),* } }
            }
        };
        (sets, columns)
    }
}
