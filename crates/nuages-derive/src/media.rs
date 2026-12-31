//! Keep logical upload slots out of storage, query handles, generated input
//! structs and schema inference. The ordinary model decoder binds their owner.
use super::{Error, Ident, Result, Tokens, option_name};
use quote::{format_ident, quote};
use std::{borrow::Cow, collections::BTreeSet};
use syn::{Attribute, Expr, FieldsNamed, LitStr, Meta};

fn is_media(a: &Attribute) -> bool {
    a.path().is_ident("image") || a.path().is_ident("file")
}

#[derive(Default)]
pub struct Media<'a> {
    slots: Vec<(&'a Ident, &'a Attribute)>,
}

pub fn split(fields: &FieldsNamed) -> Result<(Cow<'_, FieldsNamed>, Media<'_>)> {
    if !fields.named.iter().any(|f| f.attrs.iter().any(is_media)) {
        return Ok((Cow::Borrowed(fields), Media::default()));
    }
    let mut media = Media::default();
    let mut stored = FieldsNamed {
        brace_token: fields.brace_token,
        named: Default::default(),
    };
    let mut image = false;
    for field in &fields.named {
        let mut attrs = field.attrs.iter().filter(|a| is_media(a));
        let Some(attr) = attrs.next() else {
            stored.named.push(field.clone());
            continue;
        };
        if attrs.next().is_some() || field.attrs.iter().any(|a| a.path().is_ident("column")) {
            return Err(Error::new_spanned(
                field,
                "use just one of #[file(...)], #[image] or #[column(...)]",
            ));
        }
        if attr.path().is_ident("image") && std::mem::replace(&mut image, true) {
            return Err(Error::new_spanned(attr, "a model has one display image"));
        }
        let key = field.ident.as_ref().expect("named field");
        if key == "id" || !key.to_string().is_ascii() || key.to_string().starts_with("r#") {
            return Err(Error::new_spanned(
                key,
                "use a plain ASCII field name other than id",
            ));
        }
        media.slots.push((key, attr));
    }
    Ok((Cow::Owned(stored), media))
}

impl Media<'_> {
    pub fn present(&self) -> bool {
        !self.slots.is_empty()
    }

    pub fn expand(
        &self,
        rt: &Tokens,
        model: &Ident,
        constants: &mut BTreeSet<String>,
        handles: &mut Vec<Tokens>,
        read: &mut Vec<Tokens>,
    ) -> Result<Tokens> {
        if !self.present() {
            return Ok(Tokens::new());
        }
        let path = quote!(#rt::media_fields);
        let mut install = Vec::new();
        for &(ident, attr) in &self.slots {
            let key = ident.to_string();
            let handle = format_ident!("{}", key.to_ascii_uppercase(), span = ident.span());
            if !constants.insert(handle.to_string()) {
                return Err(Error::new_spanned(ident, "duplicate model field handle"));
            }
            let marker = if attr.path().is_ident("image") {
                let mut options: Option<syn::Path> = None;
                if !matches!(attr.meta, Meta::Path(_)) {
                    attr.parse_nested_meta(|meta| {
                        if !meta.path.is_ident("options") || options.is_some() {
                            return Err(
                                meta.error("expected #[image] or #[image(options = function)]")
                            );
                        }
                        options = Some(meta.value()?.parse()?);
                        Ok(())
                    })?;
                }
                let options =
                    options.map_or_else(|| quote!(#path::ImageOptions::default), |p| quote!(#p));
                install.push(quote!(.cover(Self::#handle.__configuration())));
                quote!(#path::ImageField::__new(#key, #options))
            } else {
                install.push(quote!(.attachment(Self::#handle.__configuration())));
                document(&path, ident, attr)?
            };
            let field = if attr.path().is_ident("image") {
                quote!(#path::ImageField)
            } else {
                quote!(#path::FileField)
            };
            handles.push(quote!(pub const #handle: #field<Self> = #marker;));
            read.push(quote!(#ident: Self::#handle.__bind(__nuages_owner)));
        }
        Ok(quote! {
            impl #path::ModelMedia for #model {
                fn __install_media<__Site: 'static>(resource: #path::Resource<Self, __Site>) -> #path::Resource<Self, __Site>
                where Self: #path::Policy<__Site> {
                    resource #(#install)*
                }
            }
        })
    }
}

fn document(path: &Tokens, name: &Ident, attr: &Attribute) -> Result<Tokens> {
    let mut seen = BTreeSet::new();
    let mut limit: Option<Expr> = None;
    let mut count = quote!(1);
    let mut read = quote!(|_, _| true);
    let mut slot = LitStr::new(&name.to_string(), name.span());
    let mut options = Vec::new();
    if !matches!(attr.meta, Meta::Path(_)) {
        attr.parse_nested_meta(|meta| {
            let option = option_name(&meta, &mut seen)?;
            if option == "slot" {
                slot = meta.value()?.parse()?;
                return Ok(());
            }
            let value: Expr = meta.value()?.parse()?;
            match option.as_str() {
                "max_bytes" => limit = Some(value),
                "max_count" => count = quote!(#value),
                "read" => read = quote!(#value),
                "label" => options.push(quote!(.label(#value))),
                "write" => options.push(quote!(.allow_write(#value))),
                "validate" => options.push(quote!(.validate(#value))),
                "validate_reader" => options.push(quote!(.validate_reader(#value))),
                _ => return Err(meta.error("unknown file option")),
            }
            Ok(())
        })?;
    }
    let limit = limit.ok_or_else(|| {
        Error::new_spanned(
            attr,
            "set the per-file byte limit with #[file(max_bytes = ...)]",
        )
    })?;
    Ok(
        quote!(#path::FileField::__new(#slot, || #path::Attachment::<Self>::new(#slot, #count, #limit, #read) #(#options)*)),
    )
}
