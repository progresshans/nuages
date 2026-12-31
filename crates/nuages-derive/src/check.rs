//! Translate only the model CHECK grammar. Never emit an input expression
//! as executable Rust or pass its token text through to a database.
use super::{Error, Ident, Result, Tokens};
use quote::{quote, quote_spanned};
use syn::{BinOp, Expr, FieldsNamed, Lit, UnOp, spanned::Spanned};

pub(super) fn expand(
    expressions: &[Expr],
    model: &Ident,
    fields: &FieldsNamed,
    rt: &Tokens,
    record: &Tokens,
    assertions: &mut Vec<Tokens>,
) -> Result<Tokens> {
    if expressions.is_empty() {
        return Ok(Tokens::new());
    }
    let mut compiler = Compiler {
        model,
        fields,
        rt,
        record,
        assertions,
    };
    let checks = expressions
        .iter()
        .map(|expr| compiler.predicate(expr, false))
        .collect::<Result<Vec<_>>>()?;
    Ok(quote! {
        fn checks() -> ::std::vec::Vec<#rt::CheckExpr> {
            ::std::vec![#(#checks),*]
        }
    })
}

/// Reuse the typed CHECK parser but keep the partial-index predicate
/// deliberately small. Both supported engines store flags as zero or one.
pub(super) fn unique_if(
    declarations: &[(Vec<String>, Expr)],
    model: &Ident,
    fields: &FieldsNamed,
    rt: &Tokens,
    record: &Tokens,
    assertions: &mut Vec<Tokens>,
) -> Result<Tokens> {
    if declarations.is_empty() {
        return Ok(Tokens::new());
    }
    let mut compiler = Compiler {
        model,
        fields,
        rt,
        record,
        assertions,
    };
    let mut entries = Vec::new();
    for (keys, expr) in declarations {
        let operand = match inner(expr) {
            Expr::Unary(v) if matches!(v.op, UnOp::Not(_)) => inner(&v.expr),
            term => term,
        };
        if !matches!(operand, Expr::Path(_) | Expr::MethodCall(_)) {
            return Err(Error::new_spanned(
                expr,
                "unique_if expects a boolean field, its negation, or an is_null()/is_not_null() test",
            ));
        }
        let predicate = compiler.predicate(expr, false)?;
        entries.push(quote!((&[#(#keys),*] as &'static [&'static str], #predicate)));
    }
    Ok(quote! {
        fn conditional_unique() -> ::std::vec::Vec<(&'static [&'static str], #rt::CheckExpr)> {
            ::std::vec![#(#entries),*]
        }
    })
}

struct Compiler<'a> {
    model: &'a Ident,
    fields: &'a FieldsNamed,
    rt: &'a Tokens,
    record: &'a Tokens,
    assertions: &'a mut Vec<Tokens>,
}

fn inner(expr: &Expr) -> &Expr {
    match expr {
        Expr::Paren(p) => inner(&p.expr),
        Expr::Group(g) => inner(&g.expr),
        _ => expr,
    }
}

fn integer(expr: &Expr) -> Result<i64> {
    let (negative, number) = match expr {
        Expr::Unary(v) if matches!(v.op, UnOp::Neg(_)) => (true, inner(&v.expr)),
        _ => (false, expr),
    };
    if let Expr::Lit(lit) = number
        && let Lit::Int(n) = &lit.lit
        && matches!(n.suffix(), "" | "i64")
    {
        let magnitude = n.base10_parse::<u64>()?;
        let value = if negative {
            -i128::from(magnitude)
        } else {
            i128::from(magnitude)
        };
        return i64::try_from(value)
            .map_err(|_| Error::new_spanned(expr, "CHECK integer is outside i64"));
    }
    Err(Error::new_spanned(
        expr,
        "expected a column, i64 or boolean literal in CHECK",
    ))
}

impl Compiler<'_> {
    fn field(&self, expr: &Expr) -> Result<(String, Tokens)> {
        let model = self.model;
        let record = self.record;
        let Expr::Path(path) = inner(expr) else {
            return Err(Error::new_spanned(expr, "CHECK requires a model field"));
        };
        if path.qself.is_some() {
            return Err(Error::new_spanned(
                path,
                "expected an unqualified CHECK field",
            ));
        }
        let name = path.path.require_ident()?;
        let position = self
            .fields
            .named
            .iter()
            .position(|f| f.ident.as_ref() == Some(name))
            .ok_or_else(|| {
                Error::new_spanned(
                    name,
                    super::unknown_field("CHECK", &name.to_string(), self.fields),
                )
            })?;
        Ok((
            name.to_string(),
            quote!(<#model as #record>::FIELDS[#position]),
        ))
    }

    fn predicate(&mut self, expr: &Expr, negate: bool) -> Result<Tokens> {
        let rt = self.rt;
        match inner(expr) {
            Expr::Unary(v) if matches!(v.op, UnOp::Not(_)) => self.predicate(&v.expr, !negate),
            Expr::Binary(v) if matches!(v.op, BinOp::And(_) | BinOp::Or(_)) => {
                // De Morgan's laws also hold for SQL's three-valued logic.
                let all = matches!(v.op, BinOp::And(_)) != negate;
                let left = self.predicate(&v.left, negate)?;
                let right = self.predicate(&v.right, negate)?;
                Ok(quote!(#rt::CheckExpr::combine(#all, #left, #right)))
            }
            Expr::Binary(v) => {
                let op = match v.op {
                    BinOp::Eq(_) => quote!(Eq),
                    BinOp::Ne(_) => quote!(Ne),
                    BinOp::Gt(_) => quote!(Gt),
                    BinOp::Ge(_) => quote!(Gte),
                    BinOp::Lt(_) => quote!(Lt),
                    BinOp::Le(_) => quote!(Lte),
                    _ => {
                        return Err(Error::new_spanned(
                            &v.op,
                            "expected a comparison, && or || in CHECK",
                        ));
                    }
                };
                let mut left = inner(&v.left);
                let mut right = inner(&v.right);
                let swap = !matches!(left, Expr::Path(_));
                if swap {
                    std::mem::swap(&mut left, &mut right);
                }
                let (_, field) = self.field(left)?;
                let (value, kind) = match right {
                    Expr::Path(_) => {
                        let (_, column) = self.field(right)?;
                        (
                            quote!(#rt::CheckValue::Column(#column.column.into())),
                            quote!(#column.kind),
                        )
                    }
                    Expr::Lit(syn::ExprLit {
                        lit: Lit::Bool(b), ..
                    }) => {
                        let value = b.value;
                        (
                            quote!(#rt::CheckValue::Bool(#value)),
                            quote!(#rt::Kind::Bool),
                        )
                    }
                    _ => {
                        let n = integer(right)?;
                        (
                            quote!(#rt::CheckValue::Integer(#n)),
                            quote!(#rt::Kind::Integer),
                        )
                    }
                };
                let relation = quote!(#rt::CheckOp::#op.normalized(#swap, #negate));
                self.assertions.push(quote_spanned! {expr.span()=>
                    const _: () = assert!(#relation.allows(#field.kind, #kind),
                        "CHECK requires comparable fields of the same storage kind");
                });
                Ok(quote!(#rt::CheckExpr::Compare {
                    column: #field.column.into(), relation: #relation, right: #value
                }))
            }
            Expr::MethodCall(call)
                if call.args.is_empty()
                    && call.turbofish.is_none()
                    && (call.method == "is_null" || call.method == "is_not_null") =>
            {
                let (_, field) = self.field(&call.receiver)?;
                let negated = (call.method == "is_not_null") != negate;
                self.assertions.push(quote_spanned! {expr.span()=>
                    const _: () = assert!(#rt::CheckExpr::permits_null_test(#field.kind, #field.nullable),
                        "CHECK null test requires an optional scalar field");
                });
                Ok(quote!(#rt::CheckExpr::Null { column: #field.column.into(), negated: #negated }))
            }
            Expr::Path(_) => {
                let (_, field) = self.field(expr)?;
                let value = !negate;
                self.assertions.push(quote_spanned! {expr.span()=>
                    const _: () = assert!(matches!(#field.kind, #rt::Kind::Bool),
                        "a bare CHECK field must be boolean");
                });
                Ok(quote!(#rt::CheckExpr::Compare {
                    column: #field.column.into(), relation: #rt::CheckOp::Eq, right: #rt::CheckValue::Bool(#value)
                }))
            }
            _ => Err(Error::new_spanned(
                expr,
                "expected a model comparison, boolean or null test in CHECK",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::expand;

    #[test]
    fn conditional_keys_accept_only_explicit_fields_and_local_predicates() {
        for rule in [
            "",
            "active",
            "code, code, active",
            "missing, active",
            "code, missing",
            "code, 1",
            "code, left > 0",
            "code, active && active",
            "code, active.call()",
        ] {
            let source = format!(
                r#"#[model(name="app.Stock", table="stock", crate="app", unique_if({rule}))]
                struct Stock {{ id: Key<Self>, code: String, active: bool, left: i64 }}"#
            );
            assert!(expand(syn::parse_str(&source).unwrap()).is_err(), "{rule}");
        }
    }

    #[test]
    fn rejects_untyped_fragments_and_bad_operands() {
        for expr in [
            "",
            "false",
            "\"1 = 1\"",
            "missing >= 0",
            "value == other::field",
            "value == <Other>::limit",
            "value + 1 <= limit",
            "value < adjust(limit)",
            "value.is_null(0)",
            "value <= 1.5",
            "value < 9223372036854775808",
            "value > -9223372036854775809",
            "value >= 0, limit > 1",
            "true == false",
            "value == 1_u32",
        ] {
            let source = format!(
                r#"#[model(name="app.Stock", table="stock", crate="app", check({expr}))]
                struct Stock {{ id: Key<Self>, value: i64, limit: i64 }}"#
            );
            assert!(expand(syn::parse_str(&source).unwrap()).is_err(), "{expr}");
        }
    }
}
