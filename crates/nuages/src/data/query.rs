//! Model-scoped predicates are independent of SQL. Only the SQLite compiler
//! below turns them into quoted identifiers, SQL operators and bind values.
use std::{
    any::TypeId,
    collections::{BTreeSet, HashSet},
    marker::PhantomData,
};

use sqlx::{QueryBuilder, Row as _, Sqlite, SqliteConnection};

use super::{Entity, Field, Json, Key, Kind, Model, Ref, Revision, Row, Store, types::Scalar};
use crate::error::{Error, Result};

type Marker<M> = PhantomData<fn() -> M>;

pub struct Column<M, T>(&'static Field, Marker<(M, T)>);
impl<M, T> Copy for Column<M, T> {}
impl<M, T> Clone for Column<M, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M, T> Column<M, T> {
    #[doc(hidden)]
    pub const fn __new(field: &'static Field) -> Self {
        Self(field, PhantomData)
    }
    pub const fn field(self) -> &'static Field {
        self.0
    }
    pub fn asc(self) -> Order<M> {
        Order(self.0, false, PhantomData)
    }
    pub fn desc(self) -> Order<M> {
        Order(self.0, true, PhantomData)
    }
}

impl<M, T: Store> Column<M, T> {
    pub fn eq(self, value: T) -> Filter<M> {
        Filter::new(Expr::Eq(self.0, value.scalar()))
    }

    pub fn is_in(self, values: impl IntoIterator<Item = T>) -> Filter<M> {
        Filter::new(Expr::In(
            self.0,
            values.into_iter().map(Store::scalar).collect(),
        ))
    }

    pub fn set(self, value: T) -> Assignment<M> {
        Assignment(self.0, value.scalar(), PhantomData)
    }
}

impl<M, T> Column<M, Option<T>> {
    pub fn is_null(self) -> Filter<M> {
        Filter::new(Expr::Eq(self.0, Scalar::Null))
    }
}

impl<M> Column<M, String> {
    pub fn contains(self, value: &str) -> Filter<M> {
        Filter::new(Expr::Contains(self.0, value.to_owned()))
    }
}

impl<M, T: Entity> Column<M, Ref<T>> {
    pub fn belongs_to(self, key: Key<T>) -> Filter<M> {
        self.eq(Ref::new(key))
    }
}

fn registered<M: Model>(field: &Field) -> Result<&'static Field> {
    let actual = M::field(field.name)?;
    if actual != field {
        return Err(Error::Invalid("field"));
    }
    Ok(actual)
}

fn scalar(field: &Field, value: Json) -> Result<Scalar> {
    match (field.kind, value) {
        (_, Json::Null) if field.nullable => Ok(Scalar::Null),
        (Kind::Ref | Kind::Key, Json::String(id)) => Ok(id.parse::<Key<()>>()?.scalar()),
        (Kind::Text, Json::String(text)) => {
            field.validate_text(&text)?;
            Ok(Scalar::Text(text))
        }
        (Kind::Bool, Json::Bool(b)) => Ok(Scalar::Bool(b)),
        (Kind::Revision, Json::Number(n)) => {
            Ok(Revision::new(n.as_i64().ok_or(Error::Invalid(field.name))?)?.scalar())
        }
        _ => Err(Error::Invalid(field.name)),
    }
}

/// An internal storage change. The resource must authorize client-supplied
/// names separately before merging its server-supplied fields.
pub struct Assignment<M>(&'static Field, Scalar, Marker<M>);

impl<M: Model> Assignment<M> {
    pub(super) fn from_json(field: &Field, value: Json) -> Result<Self> {
        let field = registered::<M>(field)?;
        if matches!(field.kind, Kind::Key | Kind::Revision) {
            return Err(Error::Invalid(field.name));
        }
        Ok(Self(field, scalar(field, value)?, PhantomData))
    }

    pub fn field(&self) -> &'static Field {
        self.0
    }
}

pub struct Order<M>(&'static Field, bool, Marker<M>);

impl<M> Copy for Order<M> {}
impl<M> Clone for Order<M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M> Order<M> {
    pub fn field(self) -> &'static Field {
        self.0
    }
    pub fn descending(self) -> bool {
        self.1
    }
}
impl<M: Model> Order<M> {
    pub fn new(field: &Field, descending: bool) -> Result<Self> {
        Ok(Self(registered::<M>(field)?, descending, PhantomData))
    }
}

#[derive(Clone)]
enum Expr {
    Constant(bool),
    Eq(&'static Field, Scalar),
    In(&'static Field, Vec<Scalar>),
    Contains(&'static Field, String),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Related {
        model: TypeId,
        table: &'static str,
        via: &'static Field,
        predicate: Box<Expr>,
    },
}

pub struct Filter<M>(Expr, Marker<M>);

impl<M> Clone for Filter<M> {
    fn clone(&self) -> Self {
        Self::new(self.0.clone())
    }
}

impl<M> Filter<M> {
    fn new(expr: Expr) -> Self {
        Self(expr, PhantomData)
    }

    pub fn all() -> Self {
        Self::new(Expr::Constant(true))
    }
    pub fn none() -> Self {
        Self::new(Expr::Constant(false))
    }
    pub fn and(self, other: Self) -> Self {
        Self::new(Expr::And(Box::new(self.0), Box::new(other.0)))
    }
    pub fn or(self, other: Self) -> Self {
        Self::new(Expr::Or(Box::new(self.0), Box::new(other.0)))
    }

    /// Keep each parent once if any child in the supplied scope exists.
    pub fn related<Child: Model>(via: Column<Child, Ref<M>>, scope: Filter<Child>) -> Self {
        Self::new(Expr::Related {
            model: TypeId::of::<Child>(),
            table: Child::TABLE,
            via: via.0,
            predicate: Box::new(scope.0),
        })
    }
}

impl<M> std::ops::Not for Filter<M> {
    type Output = Self;

    fn not(self) -> Self {
        Self::new(Expr::Not(Box::new(self.0)))
    }
}

impl<M: Model> Filter<M> {
    pub fn eq(field: &Field, value: Json) -> Result<Self> {
        let field = registered::<M>(field)?;
        Ok(Self::new(Expr::Eq(field, scalar(field, value)?)))
    }

    pub fn contains(field: &Field, text: &str) -> Result<Self> {
        let field = registered::<M>(field)?;
        if field.kind != Kind::Text || text.contains('\0') {
            return Err(Error::Invalid(field.name));
        }
        Ok(Self::new(Expr::Contains(field, text.to_owned())))
    }
}

pub struct Page<T> {
    pub items: Vec<T>,
    pub has_next: bool,
}

/// The mandatory scope is always ANDed with subsequent predicates. The
/// builder owns its conditions and never caches rows or borrows a connection.
pub struct Query<M> {
    scope: Filter<M>,
    filters: Vec<Filter<M>>,
    order: Vec<Order<M>>,
}

impl<M> Clone for Query<M> {
    fn clone(&self) -> Self {
        Self {
            scope: self.scope.clone(),
            filters: self.filters.clone(),
            order: self.order.clone(),
        }
    }
}

impl<M: Entity> Query<M> {
    pub fn new(scope: Filter<M>) -> Self {
        Self {
            scope,
            filters: Vec::new(),
            order: Vec::new(),
        }
    }
    pub fn filter(mut self, condition: Filter<M>) -> Self {
        self.filters.push(condition);
        self
    }
    pub fn order_by(mut self, order: Order<M>) -> Self {
        self.order.push(order);
        self
    }

    // Even an EXISTS nested under OR or NOT can reveal protected rows.
    pub(super) fn permits_relations(&self, storage: &HashSet<TypeId>) -> bool {
        fn allowed(expr: &Expr, storage: &HashSet<TypeId>) -> bool {
            match expr {
                Expr::Related {
                    model, predicate, ..
                } => storage.contains(model) && allowed(predicate, storage),
                Expr::And(a, b) | Expr::Or(a, b) => allowed(a, storage) && allowed(b, storage),
                Expr::Not(child) => allowed(child, storage),
                Expr::Constant(_) | Expr::Eq(..) | Expr::In(..) | Expr::Contains(..) => true,
            }
        }
        allowed(&self.scope.0, storage) && self.filters.iter().all(|f| allowed(&f.0, storage))
    }

    fn predicates(&self, sql: &mut Sql) {
        sql.push(" WHERE ");
        predicate(sql, &self.scope.0, 0);
        for filter in &self.filters {
            sql.push(" AND ");
            predicate(sql, &filter.0, 0);
        }
    }

    fn order(&self, sql: &mut Sql) {
        sql.push(" ORDER BY ");
        for Order(field, desc, _) in &self.order {
            sql.push("q0.").push(ident(field.column)).push(if *desc {
                " DESC NULLS LAST"
            } else {
                " ASC NULLS LAST"
            });
            if field.kind == Kind::Key {
                return;
            }
            sql.push(", ");
        }
        sql.push("q0.id ASC");
    }

    fn select(&self, projection: &'static str) -> Sql {
        let mut sql = Sql::new(projection);
        sql.push(" FROM ").push(ident(M::TABLE)).push(" AS q0");
        self.predicates(&mut sql);
        sql
    }

    pub(crate) async fn count(&self, conn: &mut SqliteConnection) -> Result<i64> {
        Ok(self
            .select("SELECT COUNT(*)")
            .build_query_scalar()
            .fetch_one(conn)
            .await?)
    }

    pub(crate) async fn exists(&self, conn: &mut SqliteConnection) -> Result<bool> {
        Ok(self
            .select("SELECT EXISTS(SELECT 1")
            .push(")")
            .build_query_scalar()
            .fetch_one(conn)
            .await?)
    }

    pub(crate) async fn keys(&self, conn: &mut SqliteConnection) -> Result<Vec<Key<M>>> {
        let mut sql = self.select("SELECT q0.id");
        self.order(&mut sql);
        sql.build_query_scalar()
            .fetch_all(conn)
            .await?
            .into_iter()
            .map(Key::new)
            .collect()
    }
}

type Sql = QueryBuilder<Sqlite>;

pub(super) fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn bind(sql: &mut Sql, value: &Scalar) {
    match value {
        Scalar::Null => sql.push_bind(None::<String>),
        Scalar::Integer(n) => sql.push_bind(*n),
        Scalar::Text(s) => sql.push_bind(s.as_str()),
        Scalar::Bool(b) => sql.push_bind(*b),
    };
}

fn predicate(sql: &mut Sql, expr: &Expr, level: usize) {
    let col = |field: &Field| format!("q{level}.{}", ident(field.column));
    sql.push("(");
    match expr {
        Expr::Constant(b) => {
            sql.push(if *b { "1" } else { "0" });
        }
        Expr::Eq(field, Scalar::Null) => {
            sql.push(col(field)).push(" IS NULL");
        }
        Expr::Eq(field, value) => {
            sql.push(col(field)).push(" = ");
            bind(sql, value);
        }
        Expr::In(_, values) if values.is_empty() => {
            sql.push("0");
        }
        Expr::In(field, values) => {
            sql.push(col(field)).push(" IN (");
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    sql.push(",");
                }
                bind(sql, v);
            }
            sql.push(")");
        }
        Expr::Contains(field, value) => {
            // instr is a literal, case-sensitive substring operation, including '%' and '_'.
            sql.push("instr(")
                .push(col(field))
                .push(",")
                .push_bind(value.as_str())
                .push(") > 0");
        }
        Expr::And(a, b) | Expr::Or(a, b) => {
            predicate(sql, a, level);
            sql.push(if matches!(expr, Expr::And(..)) {
                " AND "
            } else {
                " OR "
            });
            predicate(sql, b, level);
        }
        Expr::Not(child) => {
            sql.push("NOT ");
            predicate(sql, child, level);
        }
        Expr::Related {
            table,
            via,
            predicate: child,
            ..
        } => {
            let next = level + 1;
            sql.push("EXISTS (SELECT 1 FROM ")
                .push(ident(table))
                .push(format!(
                    " AS q{next} WHERE q{next}.{} = q{level}.id AND ",
                    ident(via.column)
                ));
            predicate(sql, child, next);
            sql.push(")");
        }
    }
    sql.push(")");
}

fn validate<M: Model>(values: &[Assignment<M>], insert: bool) -> Result<()> {
    let mut seen = BTreeSet::new();
    for Assignment(field, value, _) in values {
        registered::<M>(field)?;
        if !seen.insert(field.name) || matches!(field.kind, Kind::Key | Kind::Revision) {
            return Err(Error::Invalid(field.name));
        }
        match (field.kind, value) {
            (_, Scalar::Null) if field.nullable => (),
            (Kind::Text, Scalar::Text(text)) => field.validate_text(text)?,
            (Kind::Bool, Scalar::Bool(_)) => (),
            (Kind::Ref, Scalar::Integer(n)) if *n > 0 => (),
            _ => return Err(Error::Invalid(field.name)),
        }
    }
    if insert {
        for f in M::FIELDS {
            if !seen.contains(f.name)
                && f.required_on_create()
                && !matches!(f.kind, Kind::Key | Kind::Revision)
            {
                return Err(Error::Invalid(f.name));
            }
        }
    } else if values.is_empty() && !M::FIELDS.iter().any(|f| f.kind == Kind::Revision) {
        return Err(Error::Invalid("empty update"));
    }
    Ok(())
}

pub(crate) async fn insert<M: Model>(
    conn: &mut SqliteConnection,
    values: Vec<Assignment<M>>,
) -> Result<M> {
    validate(&values, true)?;
    let mut sql = Sql::new("INSERT INTO ");
    sql.push(ident(M::TABLE));
    if values.is_empty() {
        sql.push(" DEFAULT VALUES");
    } else {
        sql.push(" (")
            .push(
                values
                    .iter()
                    .map(|a| ident(a.0.column))
                    .collect::<Vec<_>>()
                    .join(","),
            )
            .push(") VALUES (");
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                sql.push(",");
            }
            bind(&mut sql, &value.1);
        }
        sql.push(")");
    }
    sql.push(" RETURNING *");
    M::decode(&Row(sql.build().fetch_one(conn).await?))
}

fn paging(number: u32, size: u32) -> Result<(i64, i64)> {
    if number == 0 || size == 0 {
        return Err(Error::Invalid("page"));
    }
    let offset = i64::from(number - 1)
        .checked_mul(i64::from(size))
        .ok_or(Error::Invalid("page"))?;
    Ok((i64::from(size) + 1, offset))
}

impl<M: Model> Query<M> {
    fn rows(
        &self,
        join: Option<(&Field, &str)>,
        id: Option<Key<M>>,
        limit: Option<(i64, i64)>,
    ) -> Result<Sql> {
        let mut sql = Sql::new("SELECT ");
        sql.push(
            M::FIELDS
                .iter()
                .map(|f| format!("q0.{}", ident(f.column)))
                .collect::<Vec<_>>()
                .join(","),
        );
        if let Some((field, projection)) = join {
            let field = registered::<M>(field)?;
            if field.kind != Kind::Ref
                || field.nullable
                || !field.related.contains(&projection)
                || !field.target_columns.contains(&projection)
            {
                return Err(Error::Invalid("projection"));
            }
            // Decode the extra cell by position. An alias outside the model
            // identifier grammar prevents a related name from shadowing the
            // model's own column in SQLx's lookup by column name.
            if projection == "id" {
                sql.push(", CAST(rel.id AS TEXT)");
            } else {
                sql.push(", rel.").push(ident(projection));
            }
            sql.push(r#" AS "$relation""#);
        }
        sql.push(" FROM ").push(ident(M::TABLE)).push(" AS q0");
        if let Some((field, _)) = join {
            let target = field.target.ok_or(Error::Invalid("relation"))?;
            sql.push(" JOIN ")
                .push(ident(target))
                .push(" AS rel ON q0.")
                .push(ident(field.column))
                .push(" = rel.id");
        }
        self.predicates(&mut sql);
        if let Some(id) = id {
            sql.push(" AND q0.id = ").push_bind(id.get());
        } else {
            self.order(&mut sql);
        }
        if let Some((n, offset)) = limit {
            sql.push(" LIMIT ")
                .push_bind(n)
                .push(" OFFSET ")
                .push_bind(offset);
        }
        Ok(sql)
    }

    pub(crate) async fn get(&self, conn: &mut SqliteConnection, id: Key<M>) -> Result<M> {
        M::decode(&Row(self
            .rows(None, Some(id), None)?
            .build()
            .fetch_one(conn)
            .await?))
    }

    pub(crate) async fn get_with(
        &self,
        conn: &mut SqliteConnection,
        id: Key<M>,
        relation: &Field,
        projection: &str,
    ) -> Result<(M, String)> {
        let mut sql = self.rows(Some((relation, projection)), Some(id), None)?;
        decode_join(&Row(sql.build().fetch_one(conn).await?))
    }

    pub(crate) async fn one(&self, conn: &mut SqliteConnection) -> Result<M> {
        let mut rows = self
            .rows(None, None, Some((2, 0)))?
            .build()
            .fetch_all(conn)
            .await?;
        if rows.len() > 1 {
            return Err(Error::MultipleObjects);
        }
        M::decode(&Row(rows.pop().ok_or(Error::NotFound)?))
    }

    pub(crate) async fn first(&self, conn: &mut SqliteConnection) -> Result<Option<M>> {
        self.rows(None, None, Some((1, 0)))?
            .build()
            .fetch_optional(conn)
            .await?
            .map(|row| M::decode(&Row(row)))
            .transpose()
    }

    pub(crate) async fn all(&self, conn: &mut SqliteConnection) -> Result<Vec<M>> {
        self.rows(None, None, None)?
            .build()
            .fetch_all(conn)
            .await?
            .into_iter()
            .map(|r| M::decode(&Row(r)))
            .collect()
    }

    pub(crate) async fn page(
        &self,
        conn: &mut SqliteConnection,
        number: u32,
        size: u32,
    ) -> Result<Page<M>> {
        self.read_page(conn, number, size, None, M::decode).await
    }

    pub(crate) async fn page_with(
        &self,
        conn: &mut SqliteConnection,
        number: u32,
        size: u32,
        relation: &Field,
        projection: &str,
    ) -> Result<Page<(M, String)>> {
        self.read_page(
            conn,
            number,
            size,
            Some((relation, projection)),
            decode_join::<M>,
        )
        .await
    }

    async fn read_page<T>(
        &self,
        conn: &mut SqliteConnection,
        number: u32,
        size: u32,
        join: Option<(&Field, &str)>,
        decode: fn(&Row) -> Result<T>,
    ) -> Result<Page<T>> {
        let mut sql = self.rows(join, None, Some(paging(number, size)?))?;
        let rows = sql.build().fetch_all(conn).await?;
        let has_next = rows.len() > size as usize;
        let items = rows
            .into_iter()
            .take(size as usize)
            .map(|row| decode(&Row(row)))
            .collect::<Result<_>>()?;
        Ok(Page { items, has_next })
    }

    fn mutation(&self, sql: &mut Sql, id: Key<M>, expected: Option<Revision>) -> Result<()> {
        self.predicates(sql);
        sql.push(" AND q0.id = ").push_bind(id.get());
        match (
            M::FIELDS.iter().find(|f| f.kind == Kind::Revision),
            expected,
        ) {
            (Some(version), Some(rev)) => {
                sql.push(" AND q0.")
                    .push(ident(version.column))
                    .push(" = ")
                    .push_bind(rev.get());
            }
            (None, None) => (),
            _ => return Err(Error::Invalid("version")),
        }
        Ok(())
    }

    async fn missing<T>(
        &self,
        conn: &mut SqliteConnection,
        id: Key<M>,
        expected: Option<Revision>,
    ) -> Result<T> {
        if let Some(rev) = expected {
            let current = self.get(conn, id).await?;
            if current.revision() != Some(rev) {
                return Err(Error::StaleVersion);
            }
        }
        Err(Error::NotFound)
    }

    pub(crate) async fn update(
        &self,
        conn: &mut SqliteConnection,
        id: Key<M>,
        expected: Option<Revision>,
        values: Vec<Assignment<M>>,
    ) -> Result<M> {
        validate(&values, false)?;
        let mut sql = Sql::new("UPDATE ");
        sql.push(ident(M::TABLE)).push(" AS q0 SET ");
        for (i, Assignment(field, value, _)) in values.iter().enumerate() {
            if i > 0 {
                sql.push(",");
            }
            sql.push(ident(field.column)).push(" = ");
            bind(&mut sql, value);
        }
        if let Some(v) = M::FIELDS.iter().find(|f| f.kind == Kind::Revision) {
            if expected.is_some_and(|r| r.get() == Revision::MAX) {
                return Err(Error::Invalid("version"));
            }
            let column = ident(v.column);
            if !values.is_empty() {
                sql.push(", ");
            }
            sql.push(format!("{column} = {column} + 1"));
        }
        self.mutation(&mut sql, id, expected)?;
        sql.push(" RETURNING *");
        match sql.build().fetch_optional(&mut *conn).await? {
            Some(row) => M::decode(&Row(row)),
            None => self.missing(conn, id, expected).await,
        }
    }

    pub(crate) async fn delete(
        &self,
        conn: &mut SqliteConnection,
        id: Key<M>,
        expected: Option<Revision>,
    ) -> Result<()> {
        let mut sql = Sql::new("DELETE FROM ");
        sql.push(ident(M::TABLE)).push(" AS q0");
        self.mutation(&mut sql, id, expected)?;
        if sql.build().execute(&mut *conn).await?.rows_affected() == 0 {
            return self.missing(conn, id, expected).await;
        }
        Ok(())
    }
}

fn decode_join<M: Model>(row: &Row) -> Result<(M, String)> {
    Ok((M::decode(row)?, row.0.try_get(M::FIELDS.len())?))
}
