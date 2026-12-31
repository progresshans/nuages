//! Authorize a child metric before it can change the order of a staff page.
use super::{Filter, Policy, ResourceHandle, Selection};
use crate::{
    Error, PageRequest, Result,
    data::{Column, HasColumns, Model, Page, Relation, Selection as Columns, Store, Transaction},
    resource::mask,
};

/// A count restricted to one named child admin and one registered parent
/// reference. The selected administration site and actor are checked at read time.
pub struct RelatedCount<C, R, Site = ()> {
    handle: ResourceHandle<C, Site>,
    via: Column<C, R>,
    condition: Filter<C>,
    descending: bool,
}

impl<C: Policy<Site>, Site: 'static> ResourceHandle<C, Site> {
    /// Count children grouped by a nested reference, highest count first.
    /// Use the descriptor in a custom admin page with `rank_by_count`.
    pub fn count_by<R>(self, via: Column<C, R>) -> RelatedCount<C, R, Site> {
        RelatedCount {
            handle: self,
            via,
            condition: Filter::all(),
            descending: true,
        }
    }
}

impl<C: Model, R, Site> RelatedCount<C, R, Site> {
    /// Narrow the visible children before counting. Every input must be
    /// selected by the child admin and allowed for aggregation.
    #[must_use]
    pub fn filter<F: Into<Filter<C>>>(mut self, select: impl FnOnce(&C::Filters) -> F) -> Self
    where
        C: HasColumns,
    {
        self.condition = self.condition.and(select(C::filter_columns()).into());
        self
    }
    #[must_use]
    pub fn asc(mut self) -> Self {
        self.descending = false;
        self
    }
    #[must_use]
    pub fn desc(mut self) -> Self {
        self.descending = true;
        self
    }
}

impl<M: Policy<Site>, Site: 'static> Selection<'_, M, Site> {
    pub(in crate::resource) async fn rank_by_count<C, R, ChildSite, S>(
        &self,
        tx: &mut Transaction,
        count: RelatedCount<C, R, ChildSite>,
        columns: S,
        page: PageRequest,
    ) -> Result<Page<(S::Output, i64)>>
    where
        C: Policy<ChildSite>,
        R: Relation<M> + Store + 'static,
        ChildSite: 'static,
        S: Columns<M>,
    {
        let window = page.window(self.resource.size)?;
        let child = count.handle.read(tx)?.source.resource;
        if self.columns.is_none()
            || !self.resource.admin_allows(self.actor)
            || !child.admin_allows(self.actor)
            || self.resource.organization.is_some()
            || child.organization.is_some()
            || M::SCOPE.is_some()
            || C::SCOPE.is_some()
        {
            return Err(Error::Forbidden);
        }
        // The primary key participates in the correlation and tie breaker
        // even when the returned display fields omit it.
        self.check_fields(true)?(M::field("id")?)?;
        let parents = self.project(columns)?;
        let via = child.parent_column::<M>(count.via)?;
        let mut children = Selection::new(
            &child,
            self.actor,
            &count.condition,
            &[],
            super::ReadMode::Collection,
            Some(child.columns(self.actor, true)),
        )?;
        children.require_parent(via)?;
        if C::fields(self.actor).no_aggregate.contains(via.name)
            || mask::affects::<C, ChildSite>(via)
        {
            return Err(Error::Forbidden);
        }
        {
            let check = children.check_fields(true)?;
            for field in count.condition.local_fields()? {
                check(field)?;
            }
        }
        // The child mount's nested projection may deliberately expose fewer
        // parents than the outer list. It cannot be replaced by a bare FK test.
        let permitted = child.counted_parent::<M, Site>(self.actor, count.via)?;
        let matching = children.query.filter_expr(permitted);
        parents
            .counted_page(
                tx.connection_mut(),
                &matching,
                count.via,
                count.descending,
                window,
            )
            .await
    }
}
