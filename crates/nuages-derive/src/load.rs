//! One generic row per model. A requested path replaces one slot, leaving
//! all other slots (and the stored model itself) intact. This does not
//! enumerate combinations of fields or expand a target's relationships.
use super::paths::Paths;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Ident, Visibility};

pub(super) fn expand(
    rt: &TokenStream,
    model: &Ident,
    vis: &Visibility,
    paths: &Paths,
    media: &[TokenStream],
) -> TokenStream {
    let load = quote!(#rt::load);
    let row = format_ident!("__Nuages{}Loaded", model);
    let mut record = format_ident!("__nuages_record");
    while paths.fields.iter().any(|(name, ..)| *name == record)
        || paths.collections.iter().any(|(name, ..)| *name == record)
    {
        record = format_ident!("{record}_");
    }
    let slots: Vec<_> = paths
        .fields
        .iter()
        .enumerate()
        .filter(|(_, (_, _, _, reference))| *reference)
        .map(|(i, (name, ..))| (i, name, quote!(#load::Forward<#i>)))
        .chain(
            paths
                .collections
                .iter()
                .enumerate()
                .map(|(i, (name, ..))| (i, name, quote!(#load::Reverse<#i>))),
        )
        .collect();
    let parameters: Vec<_> = (0..slots.len())
        .map(|i| format_ident!("__Nuages{model}Slot{i}"))
        .collect();
    let fields: Vec<_> = slots.iter().map(|(_, name, _)| *name).collect();
    let slot_ids: Vec<_> = slots.iter().map(|(i, ..)| i).collect();
    let names: Vec<_> = (0..slots.len())
        .map(|i| format_ident!("__nuages_slot{i}"))
        .collect();
    let generics = (!slots.is_empty()).then(|| quote!(<#(#parameters),*>));
    let places = slots.iter().enumerate().map(|(index, (_, _, key))| {
        let current = &parameters[index];
        let replacement = format_ident!("__Nuages{model}Next");
        let mut updated = parameters.clone();
        updated[index] = replacement.clone();
        quote! {
            impl #generics #load::Place<#key> for #row #generics {
                type Current = #current;
                type Replace<#replacement> = #row<#(#updated),*>;
            }
        }
    });
    // Joined data is read in SQL alias order. Save the identifier at
    // its physical position, then bind every virtual field to that value.
    let owner = (!media.is_empty()).then(|| quote!(let __nuages_owner;));
    let decoded = paths.fields.iter().map(|(name, ty, ..)| {
        let value = quote!(<#ty as #rt::Store>::read(__row, #rt::load::alias(__aliases)?)?);
        if name == "id" && !media.is_empty() {
            quote!(#name: { __nuages_owner = #value; __nuages_owner })
        } else {
            quote!(#name: #value)
        }
    });
    let empty: Vec<_> = slots.iter().map(|_| quote!(#load::Missing)).collect();
    let joined = names
        .iter()
        .fold(quote!(__model), |prior, name| quote!((#prior, #name)));
    quote! {
        #vis struct #row #generics {
            #record: #model,
            #(pub #fields: #parameters,)*
        }
        impl #generics ::core::ops::Deref for #row #generics {
            type Target = #model;
            fn deref(&self) -> &Self::Target { &self.#record }
        }
        impl #generics #load::LoadedRow<#model> for #row #generics {
            fn model(&self) -> &#model { &self.#record }
            fn into_model(self) -> #model { self.#record }
        }
        #(#places)*
        impl #load::Empty for #row<#(#empty),*> {}
        impl #load::LoadModel for #model {
            type Empty = #row<#(#empty),*>;
            fn __decode_loaded(
                __row: &#rt::Row,
                __aliases: &mut ::core::slice::Iter<'_, ::std::string::String>,
            ) -> #rt::Result<Self> {
                #owner
                Ok(Self { #(#decoded,)* #(#media),* })
            }
        }
        impl<#(#parameters: #load::Slot<#model, #slot_ids>),*> #load::Layout<#model>
            for #row #generics
        {
            type Input = #load::Full;
            type Prepared = (#(#parameters::Prepared,)*);
            type Draft = #row<#(#parameters::Draft),*>;
            type Row = #row<#(#parameters::Output),*>;
            const BATCH: bool = false #(|| #parameters::BATCH)*;
            const NEEDS_KEY_ALIAS: bool = false;
            fn key(__draft: &Self::Draft, _: &#rt::Row) -> #rt::Result<<#model as #rt::Model>::Id> {
                Ok(<#model as #rt::Model>::id(&__draft.#record))
            }
            fn prepare(__source: &#rt::QuerySet<#model>, __tx: &mut #rt::Transaction)
                -> #rt::Result<Self::Prepared> {
                Ok((#(#parameters::prepare(__source, __tx)?,)*))
            }
            fn join(__plan: #rt::JoinedQuery<'_, #model, #model>)
                -> #rt::Result<#rt::JoinedQuery<'_, #model, Self::Draft>>
            {
                #(let __plan = #parameters::join(__plan)?;)*
                Ok(__plan.__map(|#joined| #row { #record: __model, #(#fields: #names,)* }))
            }
            fn expand<'a>(
                __tx: &'a mut #rt::Transaction,
                __source: &'a #rt::QuerySet<#model>,
                __prepared: Self::Prepared,
                mut __rows: ::std::vec::Vec<&'a mut Self::Draft>,
            ) -> #load::Expansion<'a> {
                ::std::boxed::Box::pin(async move {
                    let (#(#names,)*) = __prepared;
                    #(
                        if #parameters::BATCH {
                            let __pairs = __rows.iter_mut()
                                .map(|__row| (&__row.#record, &mut __row.#fields))
                                .collect();
                            #parameters::expand(__tx, __source, #names, __pairs).await?;
                        }
                    )*
                    Ok(())
                })
            }
            fn finish(__row: Self::Draft) -> #rt::Result<Self::Row> {
                Ok(#row {
                    #record: __row.#record,
                    #(#fields: #parameters::finish(__row.#fields)?,)*
                })
            }
        }
    }
}
