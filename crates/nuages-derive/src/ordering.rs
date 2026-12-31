//! Only local, readable columns can define reusable default row ordering.
use super::{Error, Ident, Result, Tokens, Type, unknown_field};
use quote::{format_ident, quote, quote_spanned};
use std::collections::BTreeSet;
use syn::{FieldsNamed, Token, parse::ParseStream};

pub(super) struct Term {
    field: Ident,
    descending: bool,
    nulls_first: bool,
}

pub(super) fn parse(input: ParseStream<'_>, fields: &FieldsNamed) -> Result<Vec<Term>> {
    let content;
    syn::bracketed!(content in input);
    let mut seen = BTreeSet::new();
    if content.is_empty() {
        return Err(content.error("list at least one field in ordering"));
    }
    let mut terms = Vec::new();
    while !content.is_empty() {
        let field: Ident = content.parse()?;
        if !fields
            .named
            .iter()
            .any(|f| f.ident.as_ref() == Some(&field))
        {
            return Err(Error::new_spanned(
                &field,
                unknown_field("ordering", &field.to_string(), fields),
            ));
        }
        if seen.contains("id") {
            return Err(Error::new_spanned(
                &field,
                "the primary key must be last in ordering",
            ));
        }
        if !seen.insert(field.to_string()) {
            return Err(Error::new_spanned(&field, "repeated field in ordering"));
        }
        let mut descending = None;
        let mut nulls_first = None;
        while content.peek(Token![.]) {
            content.parse::<Token![.]>()?;
            let modifier: Ident = content.parse()?;
            if (modifier == "asc" || modifier == "desc")
                && descending.is_none()
                && nulls_first.is_none()
            {
                descending = Some(modifier == "desc");
            } else if (modifier == "nulls_first" || modifier == "nulls_last")
                && nulls_first.is_none()
            {
                nulls_first = Some(modifier == "nulls_first");
            } else {
                return Err(Error::new_spanned(
                    modifier,
                    "use a local field, then asc() or desc() and optional nulls_first() or nulls_last()",
                ));
            }
            let args;
            syn::parenthesized!(args in content);
            if !args.is_empty() {
                return Err(args.error("ordering modifiers take no arguments"));
            }
        }
        terms.push(Term {
            field,
            descending: descending.unwrap_or(true),
            nulls_first: nulls_first.unwrap_or(false),
        });
        if !content.is_empty() {
            content.parse::<Token![,]>()?;
        }
    }
    Ok(terms)
}

pub(super) fn expand(
    rt: &Tokens,
    terms: &[Term],
    readable: &[(&Ident, Type, usize)],
) -> Result<Tokens> {
    if terms.is_empty() {
        return Ok(Tokens::new());
    }
    let mut order = Vec::new();
    for term in terms {
        let field = &term.field;
        let Some((_, ty, _)) = readable.iter().find(|(id, _, _)| *id == field) else {
            return Err(Error::new_spanned(
                field,
                "model ordering requires a readable field",
            ));
        };
        let column = format_ident!(
            "{}",
            field.to_string().to_ascii_uppercase(),
            span = field.span()
        );
        let direction = if term.descending {
            quote!(desc)
        } else {
            quote!(asc)
        };
        let nulls = term.nulls_first.then(|| quote!(.nulls_first()));
        order.push(quote_spanned! {field.span()=> {
            assert!(!matches!(<#ty as #rt::Store>::KIND, #rt::Kind::Document),
                "model ordering does not support JSON documents");
            Self::#column.#direction() #nulls
        }});
    }
    Ok(quote! {
        const DEFAULT_ORDER: &'static [#rt::Order<Self>] = &[#(#order),*];
    })
}

#[cfg(test)]
mod tests {
    use crate::expand;

    #[test]
    fn invalid_keys_and_ambiguous_modifiers_are_rejected_at_the_declaration() {
        for order in [
            "",
            "name, name.desc()",
            "id, name",
            "name.asc().desc()",
            "name.nulls_first().asc()",
            "name.nulls_last().nulls_first()",
            "name.asc(1)",
            "owner.name",
            "secret",
            "draft",
            "token",
        ] {
            let src = format!(
                r#"
                #[model(name="items.Row",table="row",crate="nuages", ordering=[{order}])]
                #[schema(fields(id, name, owner, token(write_only)))]
                struct Row {{ id:Key<Self>, name:String, owner:String, draft:bool, token:String,
                    #[column(private)] secret:String }}
            "#
            );
            assert!(expand(syn::parse_str(&src).unwrap()).is_err(), "{order}");
        }
    }
}
