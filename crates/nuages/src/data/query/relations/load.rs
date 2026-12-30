//! A load plan is a named projection whose output type is determined by the
//! chosen paths. It shares Selected's execution, branching and cardinality
//! checks. Only the decoded result owns any records.
use super::{JoinedQuery, Model, Row, SelectedFields, Transaction};
use crate::{
    Error, Result,
    data::{FromQuery, HasColumns, Page, ProjectionWindow, QuerySet, Selected},
};
use std::{marker::PhantomData, ops::Deref, pin::Pin, slice::Iter};

mod plan;
pub use plan::{ChildQuery, Configured, Plan};
mod selection;
pub use selection::{Auto, Batch, Forward, Place, Request, Reverse};
mod slots;
pub use slots::{CollectionSource, Slot};

/// A relationship not included in this result. This value has no I/O
/// capability. The original FK remains available on the model.
#[derive(Clone, Copy, Debug)]
pub struct Missing;

#[doc(hidden)]
pub fn alias<'a>(aliases: &mut Iter<'a, String>) -> Result<&'a str> {
    aliases.next().map(String::as_str).ok_or(Error::Storage)
}

#[doc(hidden)]
pub trait LoadModel: HasColumns {
    type Empty: Layout<Self>;
    fn __decode_loaded(row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self>;
}

#[doc(hidden)]
pub type Expansion<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

#[doc(hidden)]
pub trait Layout<M: Model>: 'static {
    type Draft: Send + 'static;
    type Row: LoadedRow<M> + Send + Sync + 'static;
    const BATCH: bool;
    fn check(source: &QuerySet<M>, tx: &mut Transaction) -> Result<()>;
    fn join(plan: JoinedQuery<'_, M, M>) -> Result<JoinedQuery<'_, M, Self::Draft>>;
    fn expand<'a>(
        tx: &'a mut Transaction,
        source: &'a QuerySet<M>,
        rows: Vec<&'a mut Self::Draft>,
    ) -> Expansion<'a>;
    fn finish(row: Self::Draft) -> Result<Self::Row>;
}

/// Access the complete stored model, including its original foreign keys.
pub trait LoadedRow<M> {
    fn model(&self) -> &M;
    fn into_model(self) -> M;
}

/// A fully decoded row with fields for the requested relationships. Reading
/// fields never borrows a connection or fetches additional rows. The stored
/// model retains its keys and can be recovered with [Self::into_model].
pub struct Loaded<M: Model, S: Layout<M>>(S::Row, PhantomData<fn() -> M>);

impl<M: Model, S: Layout<M>> Deref for Loaded<M, S> {
    type Target = S::Row;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<M: Model, S: Layout<M>> Loaded<M, S> {
    pub fn model(&self) -> &M {
        self.0.model()
    }
    pub fn into_model(self) -> M {
        self.0.into_model()
    }
    pub fn into_row(self) -> S::Row {
        self.0
    }
}

// This internal selection reads every field of a storage row. Only the
// directly authorized root has ordinary whole-model visibility. A target
// also needs every column selectable; use a named subset otherwise.
fn record<M: LoadModel, S: Layout<M>>(
    query: &QuerySet<M>,
    level: usize,
) -> Result<JoinedQuery<'_, M, S::Draft>> {
    let fields = SelectedFields::new(level, &format!("load{level}_"), M::FIELDS.iter().collect());
    S::join(JoinedQuery::from_fields(
        query,
        super::Selected {
            fields,
            decode: M::__decode_loaded,
        },
    ))
}

fn check_target<M: LoadModel, S: Layout<M>>(
    query: &QuerySet<M>,
    tx: &mut Transaction,
) -> Result<()> {
    let checked = tx.prepare(query)?;
    // Validate caller terms, scopes and nested readers before a missing FK,
    // an empty page or a parent-only count can skip the child statement.
    query.validate_child()?;
    let mut sql = crate::db::query("");
    checked.predicates(&mut sql, tx.connection_mut().dialect())?;
    for field in M::FIELDS {
        super::super::change::readable::<M>(field)?;
    }
    S::check(query, tx)
}

impl<M: LoadModel, S: Layout<M>> FromQuery<M> for Loaded<M, S> {
    fn __validate(query: &QuerySet<M>, tx: &mut Transaction) -> Result<()> {
        S::check(query, tx)
    }

    async fn __page(
        query: &QuerySet<M>,
        tx: &mut Transaction,
        window: ProjectionWindow,
        require_one: bool,
    ) -> Result<Page<Self>> {
        Self::__validate(query, tx)?;
        let mut page = record::<M, S>(query, 0)?.__window(tx, window).await?;
        if require_one && (page.has_next || page.items.len() > 1) {
            return Err(Error::MultipleObjects);
        }
        if S::BATCH && !page.items.is_empty() {
            S::expand(tx, query, page.items.iter_mut().collect()).await?;
        }
        page.try_map(|row| Ok(Self(S::finish(row)?, PhantomData)))
    }
}

macro_rules! load_methods {
    ($shape:ty, $query:expr) => {
        /// Join single references and batch collections after the parent slice.
        pub fn with<P: Request<M, $shape, Auto>>(
            self,
            paths: impl FnOnce(&M::Filters) -> P,
        ) -> Selected<M, Loaded<M, P::Output>> {
            let mut query: QuerySet<M> = $query(self);
            paths(M::filter_columns()).register(&mut query.source.loads);
            Selected::new(query)
        }

        /// Load the requested relationships in separate batches, even for a
        /// single reference. Repeated paths share a single load operation.
        pub fn prefetch<P: Request<M, $shape, Batch>>(
            self,
            paths: impl FnOnce(&M::Filters) -> P,
        ) -> Selected<M, Loaded<M, P::Output>> {
            let mut query: QuerySet<M> = $query(self);
            paths(M::filter_columns()).register(&mut query.source.loads);
            Selected::new(query)
        }
    };
}
impl<M: LoadModel> QuerySet<M> {
    load_methods!(M::Empty, |query| query);
}
impl<M: LoadModel, S: Layout<M>> Selected<M, Loaded<M, S>> {
    load_methods!(S, |selected: Self| selected.source);
}
