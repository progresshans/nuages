//! Declare a directional link once. Reading still uses the registered query
//! planner and editing still uses the transactional through-table checks.
use super::{
    BatchProjection, Column, Model, QuerySet, RecordKey, RelatedPage, Transaction, reference,
};
use crate::{
    Result,
    data::{Filter, Through},
};

type Reference<M> = <<M as Model>::Id as RecordKey<M>>::Reference;

/// A reusable pair of required foreign keys on a generated or explicit link model.
///
/// Use the same declaration in a named projection
/// (`#[from_query(many = Tag, through = Product::TAGS)]`),
/// a filter and an edit. Integer and UUID references are inferred from
/// each endpoint. A link with its own business data can be read but must
/// be changed through the application's own command.
///
/// ```no_run
/// use nuages::{data::ManyToMany, prelude::*};
/// #[derive(Model)]
/// #[model(name = "graph.Person", table = "person")]
/// struct Person { id: UuidKey<Self> }
/// #[derive(Model)]
/// #[model(name = "graph.Follow", table = "follow", unique(source, target))]
/// struct Follow {
///     id: Key<Self>,
///     #[column(on_delete = Restrict)] source: UuidRef<Person>,
///     #[column(on_delete = Restrict)] target: UuidRef<Person>,
/// }
/// const FRIENDS: ManyToMany<Person, Follow, Person> =
///     ManyToMany::new(Follow::SOURCE, Follow::TARGET);
/// async fn add(tx: &mut Transaction, me: UuidKey<Person>, other: UuidKey<Person>) -> Result<()> {
///     FRIENDS.edit(tx, me)?.add(&[other]).await?;
///     Ok(())
/// }
/// ```
pub struct ManyToMany<P: Model, L: Model, T: Model> {
    pub(in crate::data::query) from: Column<L, Reference<P>>,
    pub(in crate::data::query) to: Column<L, Reference<T>>,
}

impl<P: Model, L: Model, T: Model> Copy for ManyToMany<P, L, T> {}
impl<P: Model, L: Model, T: Model> Clone for ManyToMany<P, L, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P: Model, L: Model, T: Model> ManyToMany<P, L, T> {
    pub const fn new(from: Column<L, Reference<P>>, to: Column<L, Reference<T>>) -> Self {
        Self { from, to }
    }

    /// Traverse and edit the same link table from the opposite endpoint.
    pub const fn reverse(self) -> ManyToMany<T, L, P> {
        ManyToMany::new(self.to, self.from)
    }

    /// Query the link model itself, including any payload fields.
    pub fn links(self) -> QuerySet<L> {
        L::query()
    }

    /// Query this parent's link records, preserving their own keys and data.
    /// As with any direct link query, the caller must authorize the parent
    /// separately when the parent is a mounted resource.
    pub fn links_for(self, id: P::Id) -> Result<QuerySet<L>> {
        reference::<L, P>(self.from)?;
        Ok(self.links().filter_expr(self.from.eq(id.reference())))
    }

    /// Match each parent once when at least one link leads to a target.
    pub fn matching(self, targets: &QuerySet<T>) -> Result<Filter<P>> {
        self.matching_in(&self.links(), targets)
    }

    /// Restrict the links as well as the targets. Both queries retain
    /// their filters and the active organization.
    pub fn matching_in(self, links: &QuerySet<L>, targets: &QuerySet<T>) -> Result<Filter<P>> {
        links
            .refine(targets.referenced_by(self.to)?)
            .related(self.from)
    }

    /// Bind this set using the active transaction's organization.
    /// For restricted endpoints use [Self::edit_filtered] instead.
    pub fn edit(self, tx: &mut Transaction, id: P::Id) -> Result<Through<'_, P, L, T>> {
        self.edit_filtered(tx, &P::query(), id, &T::query())
    }

    /// Both sides are checked under lock, including retained links during a
    /// replacement. Payload columns, audited links and non-unique pairs are
    /// rejected under the same rules as [Transaction::through].
    pub fn edit_filtered<'a>(
        self,
        tx: &'a mut Transaction,
        parents: &QuerySet<P>,
        id: P::Id,
        targets: &QuerySet<T>,
    ) -> Result<Through<'a, P, L, T>> {
        tx.through(parents, id, self.from, self.to, targets)
    }
}

impl<'t, 'q, P: Model, V> RelatedPage<'t, 'q, P, V> {
    /// Batch the targets of a reusable declaration for the current page.
    pub async fn prefetch_many<L: Model, T: Model, S: BatchProjection<T>>(
        self,
        relation: ManyToMany<P, L, T>,
        links: &QuerySet<L>,
        targets: S,
    ) -> Result<RelatedPage<'t, 'q, P, (V, Vec<S::Output>)>> {
        self.prefetch_through(links, relation.from, relation.to, targets)
            .await
    }
}
