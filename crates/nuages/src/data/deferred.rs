//! Deferred values use the same validated projections as values(). The
//! cohort belongs to the returned slice. It is never part of a reusable
//! query plan, a model's foreign key, a serialized row or an application cache.
use super::{
    Column, FromQuery, HasColumns, Model, Page, Projected, ProjectionSpan, ProjectionWindow,
    QuerySet, Selected, Transaction,
    current::{self, Origin},
    paths::{FieldPath, Path},
};
use crate::{Error, Result, db::TxMode::Snapshot};
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    ops::Deref,
    sync::{Arc, Mutex},
};
use tokio::sync::OnceCell;

/// Choose how explicit deferred reads use the current result. Neither field
/// access nor serialization can start database work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FetchMode {
    /// Read only the requested row on first use.
    #[default]
    Single,
    /// Read the same field for the current result slice on its first use.
    Peers,
    /// Reject additional reads from this result. Prefer with() or values().
    Strict,
}

/// One typed scalar reached through a chain of forward references.
/// Collections have no unambiguous scalar value.
pub trait DeferredField<M: Model>: Projected<M> + Copy + 'static {
    #[doc(hidden)]
    fn column_name(self) -> &'static str;
    #[doc(hidden)]
    fn extra_binds(self) -> usize;
}

impl<M: Model, P: Path<Root = M>, T: 'static, const I: usize> DeferredField<M>
    for FieldPath<P, T, I>
where
    Self: Projected<M>,
{
    fn column_name(self) -> &'static str {
        self.column().field().column
    }
    fn extra_binds(self) -> usize {
        let mut path = Vec::new();
        P::edges(&mut path);
        // Each scoped join may add an organization parameter.
        path.len()
    }
}

pub(super) async fn single<M: HasColumns, F: DeferredField<M>>(
    id: M::Id,
    field: F,
) -> Result<F::Output> {
    let key = Column::<M, M::Id>::__new(M::field("id")?);
    let mut rows = M::query()
        .filter_expr(key.eq(id))
        .values(|_| field)
        .all()
        .await?;
    rows.pop().ok_or(Error::NotFound)
}

impl<M: HasColumns> QuerySet<M> {
    /// Hold a group of rows for deferred field selection. Loading a field
    /// never broadens this query or includes the page's lookahead row.
    pub fn fetch_mode(mut self, mode: FetchMode) -> Selected<M, Deferred<M>> {
        self.source.fetch_mode = mode;
        self.select()
    }
}

type Values = Arc<dyn Any + Send + Sync>;
type Flight = Arc<OnceCell<Values>>;

struct Cache<K> {
    version: u64,
    fields: HashMap<(TypeId, &'static str, Option<K>), Flight>,
}

struct Cohort<M: Model> {
    origin: Origin,
    query: QuerySet<M>,
    keys: Vec<M::Id>,
    cache: Mutex<Cache<M::Id>>,
}

/// A storage row and its result-local loading policy. Plain values are
/// available through Deref. Use load() for a fallible asynchronous read.
pub struct Deferred<M: Model> {
    row: M,
    cohort: Arc<Cohort<M>>,
}

impl<M: Model> Deref for Deferred<M> {
    type Target = M;
    fn deref(&self) -> &M {
        &self.row
    }
}

impl<M: HasColumns> Deferred<M> {
    /// Return the plain model and release this row's interest in its peers.
    pub fn into_model(self) -> M {
        self.row
    }

    /// Fetch a field once in this generation. Only successful reads are
    /// retained. An abandoned initializer never publishes a partial result.
    pub async fn load<F: DeferredField<M>>(
        &self,
        field: impl FnOnce(&M::Filters) -> F,
    ) -> Result<F::Output>
    where
        F::Output: Clone + Sync,
    {
        let group = &self.cohort;
        let key = self.row.id();
        let individual = match group.query.source.fetch_mode {
            FetchMode::Strict => {
                return Err(Error::Invalid("strict fetch mode disallows deferred reads"));
            }
            FetchMode::Single => Some(key),
            FetchMode::Peers => None,
        };
        let version = group.origin.version()?;
        let field = field(M::filter_columns());
        let flight = {
            let mut cache = group.cache.lock().map_err(|_| Error::Internal)?;
            if cache.version != version {
                cache.fields.clear();
                cache.version = version;
            }
            cache
                .fields
                .entry((TypeId::of::<F>(), field.column_name(), individual))
                .or_default()
                .clone()
        };
        let values = flight
            .get_or_try_init(|| async {
                let keys = individual
                    .as_ref()
                    .map_or(group.keys.as_slice(), std::slice::from_ref);
                let rows = group.values(keys, field).await?;
                if group.origin.version()? != version {
                    return Err(Error::Invalid("result changed while loading a field"));
                }
                Ok::<Values, Error>(Arc::new(rows))
            })
            .await?;
        if group.origin.version()? != version {
            return Err(Error::Invalid("result changed while loading a field"));
        }
        current::ready()?;
        values
            .downcast_ref::<HashMap<M::Id, F::Output>>()
            .ok_or(Error::Internal)?
            .get(&key)
            .cloned()
            .ok_or(Error::NotFound)
    }
}

impl<M: HasColumns> Cohort<M> {
    async fn values<F: DeferredField<M>>(
        &self,
        ids: &[M::Id],
        field: F,
    ) -> Result<HashMap<M::Id, F::Output>> {
        current::access(Snapshot, async |tx| {
            let source = tx.prepare(&self.query)?;
            let width = source.key_capacity(tx.connection_mut().dialect(), field.extra_binds())?;
            let key = Column::<M, M::Id>::__new(M::field("id")?);
            let mut result = HashMap::with_capacity(ids.len());
            let columns = (key, field);
            for batch in ids.chunks(width) {
                let query = source.refine(key.is_in(batch.iter().copied()));
                let rows = query
                    .storage_values(&columns, tx)
                    .window_on(
                        &query,
                        tx.connection_mut(),
                        ProjectionWindow::rows(Default::default()),
                        false,
                    )
                    .await?;
                result.extend(rows.items);
            }
            Ok(result)
        })
        .await
    }
}

impl<M: HasColumns> FromQuery<M> for Deferred<M> {
    fn __validate(query: &QuerySet<M>, tx: &mut Transaction) -> Result<()> {
        // A field is not selected until load(). There are no declared
        // child joins on the row, but its own storage scope still applies.
        tx.prepare(query).map(drop)
    }

    async fn __page(
        query: &QuerySet<M>,
        tx: &mut Transaction,
        window: ProjectionWindow,
        require_one: bool,
    ) -> Result<Page<Self>> {
        let origin = Origin::capture(tx)?;
        let source = tx.prepare(query)?;
        let page = match window.0 {
            ProjectionSpan::Page(number, size) => {
                source.page_on(tx.connection_mut(), number, size).await?
            }
            ProjectionSpan::Rows(bounds) => {
                Page::exact_range(source.read_all(tx.connection_mut(), bounds).await?)
            }
        };
        if require_one && (page.has_next || page.items.len() > 1) {
            return Err(Error::MultipleObjects);
        }
        let keys = if query.source.fetch_mode == FetchMode::Peers {
            page.items.iter().map(Model::id).collect()
        } else {
            Vec::new()
        };
        let cohort = Arc::new(Cohort {
            origin,
            query: query.clone().clear_ordering(),
            keys,
            cache: Mutex::new(Cache {
                version: 0,
                fields: HashMap::new(),
            }),
        });
        Ok(page.map(|row| Self {
            row,
            cohort: cohort.clone(),
        }))
    }
}
