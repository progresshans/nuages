//! All components are caller-supplied on insert and immutable thereafter.
//! No last-insert IDs, guessed identities or scalar revision slots.
use super::super::Node;
use super::*;
use std::collections::BTreeSet;

fn match_key<M: CompositeModel>(
    sql: &mut Sql,
    dialect: Dialect,
    fields: &[&Field],
    key: &[Scalar],
) -> Result<()> {
    sql.push(" WHERE (").push(columns(fields)).push(") = ");
    bind_row::<M>(sql, dialect, fields, key)
}

fn mutation<M: CompositeModel>(
    dialect: Dialect,
    key: Option<Vec<Scalar>>,
    values: &[Assignment<M>],
) -> Result<(Sql, Vec<Scalar>)> {
    let mut seen = BTreeSet::new();
    let mut fields = Vec::with_capacity(values.len());
    let mut literals = Vec::with_capacity(values.len());
    for Assignment(field, node, _) in values {
        registered::<M>(field)?;
        if field.generated.is_some()
            || !seen.insert(field.name)
            || key.is_some() && M::PRIMARY.contains(&field.name)
        {
            return Err(Error::Invalid(field.name));
        }
        let Node::Literal(value) = node else {
            return Err(Error::Invalid(
                "composite writes require literal assignments",
            ));
        };
        validate_literal(
            field,
            value,
            M::text_rule(field.name),
            M::validator(field.name),
        )?;
        fields.push(*field);
        literals.push(value);
    }
    let primary = primary::<M>()?;
    if let Some(key) = key {
        if fields.is_empty() {
            return Err(Error::Invalid("empty update"));
        }
        let mut sql = db::query("UPDATE ");
        sql.push(ident(M::TABLE)).push(" SET ");
        for (i, (&field, value)) in fields.iter().zip(literals).enumerate() {
            if i > 0 {
                sql.push(", ");
            }
            sql.push(ident(field.column)).push(" = ");
            bind(&mut sql, dialect, field, value)?;
        }
        match_key::<M>(&mut sql, dialect, &primary, &key)?;
        return Ok((sql, key));
    }
    super::super::validate_omissions(M::FIELDS, &seen, M::validator)?;
    let key = primary
        .iter()
        .map(|field| {
            let i = fields
                .iter()
                .position(|f| f.name == field.name)
                .ok_or(Error::Invalid(field.name))?;
            Ok(literals[i].clone())
        })
        .collect::<Result<Vec<_>>>()?;
    let mut sql = db::query("INSERT INTO ");
    sql.push(ident(M::TABLE))
        .push(" (")
        .push(columns(&fields))
        .push(") VALUES (");
    for (i, (&field, value)) in fields.iter().zip(literals).enumerate() {
        if i > 0 {
            sql.push(", ");
        }
        bind(&mut sql, dialect, field, value)?;
    }
    sql.push(")");
    Ok((sql, key))
}

pub(super) async fn save<M: CompositeModel>(
    key: Option<Vec<Scalar>>,
    mut values: Vec<Assignment<M>>,
) -> Result<M> {
    access(TxMode::Write, async move |tx| {
        authorize::<M>(tx)?;
        tx.require_write()?;
        let updating = key.is_some();
        if !updating {
            super::super::apply_factories(&mut values, M::FIELDS, M::insert_default)?;
        }
        let (sql, key) = mutation(tx.connection_mut().dialect(), key, &values)?;
        match sql.execute(tx.connection_mut()).await?.rows_affected() {
            0 if updating => return Err(Error::NotFound),
            1 => (),
            _ => {
                tx.rollback_only = true;
                return Err(Error::Storage);
            }
        }
        // A decode error must not silently commit a partially observed write.
        tx.rollback_only = true;
        let row = M::query()
            .lookup(tx.connection_mut(), &[key])
            .await?
            .pop()
            .flatten()
            .ok_or(Error::Storage)?;
        tx.rollback_only = false;
        Ok(row)
    })
    .await
}

pub(super) async fn delete<M: CompositeModel>(key: Vec<Scalar>) -> Result<()> {
    access(TxMode::Write, async move |tx| {
        authorize::<M>(tx)?;
        tx.require_write()?;
        let db = tx.connection_mut();
        let mut sql = db::query("DELETE FROM ");
        sql.push(ident(M::TABLE));
        match_key::<M>(&mut sql, db.dialect(), &primary::<M>()?, &key)?;
        match sql.execute(db).await?.rows_affected() {
            1 => Ok(()),
            0 => Err(Error::NotFound),
            _ => {
                tx.rollback_only = true;
                Err(Error::Storage)
            }
        }
    })
    .await
}
