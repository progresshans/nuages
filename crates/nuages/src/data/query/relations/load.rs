//! A load plan is a named projection whose output type is determined by the
//! chosen paths. It shares Selected's execution, branching and cardinality
//! checks. Only the decoded result owns any records.
use super::{JoinedQuery, Model, Row, Transaction};
use crate::{
    Error, Result,
    data::{FromQuery, HasColumns, Page, ProjectionWindow, QuerySet, Selected},
};
use std::{marker::PhantomData, ops::Deref, pin::Pin, slice::Iter};

mod input;
#[doc(hidden)]
pub use input::Full;
use input::Input;
mod plan;
pub use plan::{ChildQuery, Configured, Plan, Single, Target};
mod selection;
pub use selection::{Auto, Batch, Empty, Forward, Place, Request, Reverse};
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
    type Input: Input<M>;
    type Prepared: Send + 'static;
    type Draft: Send + 'static;
    type Row: Send + Sync + 'static;
    const BATCH: bool;
    const NEEDS_KEY_ALIAS: bool;
    fn key(draft: &Self::Draft, row: &Row) -> Result<M::Id>;
    fn prepare(source: &QuerySet<M>, tx: &mut Transaction) -> Result<Self::Prepared>;
    fn join(
        plan: JoinedQuery<'_, M, <Self::Input as Input<M>>::Value>,
    ) -> Result<JoinedQuery<'_, M, Self::Draft>>;
    fn expand<'a>(
        tx: &'a mut Transaction,
        source: &'a QuerySet<M>,
        prepared: Self::Prepared,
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
impl<M: Model, S: Layout<M>> Loaded<M, S>
where
    S::Row: LoadedRow<M>,
{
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

fn record<M: LoadModel, S: Layout<M>>(
    query: &QuerySet<M>,
    level: usize,
) -> Result<JoinedQuery<'_, M, S::Draft>> {
    S::join(S::Input::project(query, level)?)
}

fn prepare_target<M: LoadModel, S: Layout<M>>(
    query: &QuerySet<M>,
    tx: &mut Transaction,
) -> Result<S::Prepared> {
    // Bind and check the declared source even on an empty parent slice.
    // The inline or batch plan compiles its exact predicates before I/O.
    tx.prepare(query)?;
    query.validate_child()?;
    S::Input::check(query, tx)?;
    S::prepare(query, tx)
}

impl<M: LoadModel, S: Layout<M>> FromQuery<M> for Loaded<M, S> {
    fn __validate(query: &QuerySet<M>, tx: &mut Transaction) -> Result<()> {
        // Count and existence skip execution, but must still check all
        // batched and inline joins, including hidden nested predicates.
        S::prepare(query, tx)?;
        record::<M, S>(query, 0)?.__check_batches(tx)?;
        Ok(())
    }

    async fn __page(
        query: &QuerySet<M>,
        tx: &mut Transaction,
        window: ProjectionWindow,
        require_one: bool,
    ) -> Result<Page<Self>> {
        // Every batch is validated before the parent SELECT. Inline joins
        // are validated when this very statement is compiled.
        let prepared = S::prepare(query, tx)?;
        let mut page = record::<M, S>(query, 0)?.__window(tx, window).await?;
        if require_one && (page.has_next || page.items.len() > 1) {
            return Err(Error::MultipleObjects);
        }
        if S::BATCH && !page.items.is_empty() {
            S::expand(tx, query, prepared, page.items.iter_mut().collect()).await?;
        }
        page.try_map(|row| Ok(Self(S::finish(row)?, PhantomData)))
    }
}

impl<M: LoadModel, S: Layout<M>> crate::data::KeyedProjection<M> for Loaded<M, S> {
    async fn __by_keys(
        query: &QuerySet<M>,
        tx: &mut Transaction,
        ids: &[M::Id],
    ) -> Result<Vec<Option<Self>>> {
        let prepared = S::prepare(query, tx)?;
        let mut slots = record::<M, S>(query, 0)?
            .__keys(tx, ids)
            .await?
            .__into_slots();
        if S::BATCH && slots.iter().any(Option::is_some) {
            S::expand(tx, query, prepared, slots.iter_mut().flatten().collect()).await?;
        }
        slots
            .into_iter()
            .map(|slot| {
                slot.map(|draft| Ok(Self(S::finish(draft)?, PhantomData)))
                    .transpose()
            })
            .collect()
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
            Selected::from_source(query)
        }

        /// Load the requested relationships in separate batches, even for a
        /// single reference. Repeated paths share a single load operation.
        pub fn prefetch<P: Request<M, $shape, Batch>>(
            self,
            paths: impl FnOnce(&M::Filters) -> P,
        ) -> Selected<M, Loaded<M, P::Output>> {
            let mut query: QuerySet<M> = $query(self);
            paths(M::filter_columns()).register(&mut query.source.loads);
            Selected::from_source(query)
        }
    };
}
impl<M: LoadModel> QuerySet<M> {
    load_methods!(M::Empty, |query| query);
}
impl<M: LoadModel, S: Layout<M>> Selected<M, Loaded<M, S>> {
    load_methods!(S, |selected: Self| selected.source);
}
