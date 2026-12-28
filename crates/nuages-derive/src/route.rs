use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Error, Fields, Result, ext::IdentExt};

pub fn expand(input: DeriveInput) -> Result<TokenStream> {
    let name = &input.ident;
    let rt = super::framework(None)?;
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(name, "RouteParams requires a struct"));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(
            name,
            "name the fields after their path parameters",
        ));
    };
    if fields.named.is_empty() || !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            name,
            "declare concrete Key or UuidKey fields for a named route",
        ));
    }
    let mut names = vec![];
    let mut parse = vec![];
    let mut format = vec![];
    for field in &fields.named {
        let ident = field.ident.as_ref().expect("named field");
        let key = ident.unraw().to_string();
        let ty = &field.ty;
        names.push(quote!((#key, <#ty as #rt::RouteKey>::UUID)));
        parse.push(
            quote!(#ident: ctx.param(#key)?.parse::<#ty>().map_err(|_| #rt::Error::NotFound)?),
        );
        format.push(quote!((#key, self.#ident.to_string())));
    }
    Ok(quote! {
        impl #rt::RouteParams for #name {
            const KEYS: &'static [(&'static str, bool)] = &[#(#names),*];
            fn from_path(ctx: &#rt::Context) -> #rt::Result<Self> {
                Ok(Self { #(#parse,)* })
            }
            fn path_pairs(&self) -> ::std::vec::Vec<(&'static str, ::std::string::String)> {
                ::std::vec![#(#format),*]
            }
        }
    })
}
