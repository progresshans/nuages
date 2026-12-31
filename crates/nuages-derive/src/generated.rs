//! Accept a portable integer operation over named scalar columns. Keep SQL
//! syntax, physical names and dialect-specific overflow handling in the runtime.
use super::{Error, Ident, Result, Tokens, unknown_field};
use quote::quote;
use syn::{BinOp, Expr, FieldsNamed, Lit, UnOp};

fn plain(expr: &Expr) -> &Expr {
    match expr {
        Expr::Group(group) => plain(&group.expr),
        Expr::Paren(group) => plain(&group.expr),
        _ => expr,
    }
}

pub fn expand(
    rt: &Tokens,
    fields: &FieldsNamed,
    destination: &Ident,
    expression: Option<&Expr>,
) -> Result<Tokens> {
    let Some(expression) = expression else {
        return Ok(quote!(None));
    };
    let invalid = || {
        Error::new_spanned(
            expression,
            "use one integer operation, e.g. generated = unit_price * quantity",
        )
    };
    let Expr::Binary(binary) = plain(expression) else {
        return Err(invalid());
    };
    let operator = match binary.op {
        BinOp::Add(_) => quote!(Add),
        BinOp::Sub(_) => quote!(Subtract),
        BinOp::Mul(_) => quote!(Multiply),
        _ => return Err(invalid()),
    };
    let mut uses_field = false;
    let mut operand = |input: &Expr| -> Result<Tokens> {
        let value = plain(input);
        if let Expr::Path(path) = value
            && path.qself.is_none()
            && let Some(ident) = path.path.get_ident()
        {
            if ident == destination {
                return Err(Error::new_spanned(
                    ident,
                    "a generated field cannot reference itself",
                ));
            }
            let name = ident.to_string();
            let field = fields
                .named
                .iter()
                .find(|field| field.ident.as_ref() == Some(ident))
                .ok_or_else(|| {
                    Error::new_spanned(ident, unknown_field("generated", &name, fields))
                })?;
            if super::Column::parse(field)?.generated.is_some() {
                return Err(Error::new_spanned(
                    ident,
                    "a generated field cannot use another generated field",
                ));
            }
            uses_field = true;
            return Ok(quote!(#rt::GeneratedOperand::Column(#name)));
        }
        let (sign, value) = match value {
            Expr::Unary(unary) if matches!(unary.op, UnOp::Neg(_)) => ("-", plain(&unary.expr)),
            _ => ("", value),
        };
        if let Expr::Lit(value) = value
            && let Lit::Int(n) = &value.lit
        {
            let n: i64 = format!("{sign}{}", n.base10_digits())
                .parse()
                .map_err(|_| Error::new_spanned(n, "expected a signed 64-bit integer"))?;
            return Ok(quote!(#rt::GeneratedOperand::Integer(#n)));
        }
        Err(invalid())
    };
    let left = operand(&binary.left)?;
    let right = operand(&binary.right)?;
    if !uses_field {
        return Err(Error::new_spanned(
            expression,
            "a generated field must reference a column",
        ));
    }
    Ok(quote!(Some(#rt::GeneratedExpression {
        left: #left, right: #right, operator: #rt::GeneratedOperator::#operator
    })))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reject_ambiguous_sources_and_input_controls() {
        let declaration = |options: &str| {
            let source = format!(
                r#"#[model(name="shop.Line",table="shop_line",crate="nuages")]
                    struct Line {{
                        id: Key<Self>, units: i64, day: Date,
                        #[column(generated = units + 1)] first: i64,
                        #[column(generated = {options})] total: i64,
                    }}"#
            );
            crate::expand(syn::parse_str(&source).unwrap())
        };
        assert!(declaration("units * 4").is_ok());
        for value in [
            "units * first",
            "units * total",
            "units * unknown",
            "units / 2",
            "units + 1, default = 3",
            "units + 1, default_fn = choose",
            "units + 1, db_default = now()",
            "units + 1, unique_for_date = day",
            "units + 1, editable = true",
            "units + 1, validate = check",
        ] {
            assert!(declaration(value).is_err(), "{value}");
        }
    }
}
