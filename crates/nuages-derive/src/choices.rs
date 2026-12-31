//! Unit variants map to stable stored strings. Keep labels out of SQL and
//! preserve the wire spelling when a variant is renamed with an explicit value.
use super::{
    BTreeSet, DeriveInput, Error, Fields, LitStr, Result, Tokens, framework, option_name, quote,
};
use syn::DataEnum;

pub(super) fn expand(input: &DeriveInput, data: &DataEnum) -> Result<Tokens> {
    let model = &input.ident;
    if !input.generics.params.is_empty() || data.variants.is_empty() {
        return Err(Error::new_spanned(
            model,
            "expected a nonempty, concrete choice enum",
        ));
    }
    if let Some(attr) = input
        .attrs
        .iter()
        .find(|a| a.path().is_ident("model_field"))
    {
        return Err(Error::new_spanned(
            attr,
            "declare value and label on individual variants",
        ));
    }
    let mut choices = Vec::new();
    let mut read = Vec::new();
    let mut wire = Vec::new();
    let mut unique = BTreeSet::new();
    for variant in &data.variants {
        let name = &variant.ident;
        if !matches!(variant.fields, Fields::Unit) || variant.discriminant.is_some() {
            return Err(Error::new_spanned(
                variant,
                "a text choice must be a unit variant without a discriminant",
            ));
        }
        let mut value = LitStr::new(&name.to_string(), name.span());
        let mut label = value.clone();
        let mut seen = BTreeSet::new();
        for attr in variant
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("model_field"))
        {
            attr.parse_nested_meta(|meta| {
                match option_name(&meta, &mut seen)?.as_str() {
                    "value" => value = meta.value()?.parse()?,
                    "label" => label = meta.value()?.parse()?,
                    _ => return Err(meta.error("expected a text value or label")),
                }
                Ok(())
            })?;
        }
        if value.value().trim().is_empty()
            || value.value().contains('\0')
            || !unique.insert(value.value())
        {
            return Err(Error::new_spanned(
                value,
                "each choice requires a distinct nonempty storage value",
            ));
        }
        if label.value().trim().is_empty() || label.value().contains('\0') {
            return Err(Error::new_spanned(label, "a choice needs a visible label"));
        }
        choices.push(quote!((#value,#label)));
        read.push(quote!(#value => Ok(Self::#name)));
        wire.push(quote!(Self::#name => #value));
    }
    let root = framework(None)?;
    let rt = quote!(#root::data);
    Ok(quote! {
        impl #rt::ModelField for #model {
            type Storage = ::std::string::String;
        }
        impl #rt::paths::OptionalValue for #model {
            type Optional = ::core::option::Option<Self>;
        }
        impl #rt::Store for #model {
            const KIND: #rt::Kind = #rt::Kind::Text;
            const TEXT_RULE: Option<#rt::TextRule> = Some(
                #rt::TextRule::new(None, false, None, None)
                    .with_format(#rt::TextFormat::Choices(&[#(#choices),*]))
            );
            fn read(row: &#rt::Row, column: &str) -> #rt::Result<Self> {
                let text = <::std::string::String as #rt::Store>::read(row, column)?;
                match text.as_str() {
                    #(#read,)*
                    _ => Err(#root::Error::Storage),
                }
            }
            fn scalar(self) -> #rt::Scalar {
                #rt::Scalar::Text(match self { #(#wire,)* }.into())
            }
            fn json(&self) -> #rt::Json {
                #rt::Json::String(match self { #(#wire,)* }.into())
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_ambiguous_or_unrepresentable_variants() {
        for variants in [
            "First(String)",
            "First = 42",
            "",
            r#"#[model_field(value="one")] A, #[model_field(value="one")] B"#,
            r#"#[model_field(value="")] None"#,
            r#"#[model_field(label=" ")] Bad"#,
        ] {
            let declaration: DeriveInput =
                syn::parse_str(&format!("enum Status {{ {variants} }}")).unwrap();
            assert!(crate::field_value(declaration).is_err(), "{variants}");
        }
    }
}
