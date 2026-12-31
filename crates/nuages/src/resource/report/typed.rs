//! Typed reads for a prepared resource. The selection already owns the
//! actor's row scope, organization and additional local predicates.
use super::{Field, Policy, ResourceQuery, Selection};
use crate::PageRequest;
use crate::resource::scope::ValueWindow;
use crate::{
    Error, Result,
    data::{
        BoundMeasures, CursorKey, CursorPage, Groups, Measures, Model, Page, Projection,
        Selection as Columns,
    },
    db::Conn,
};

fn fields<M: Model>(selection: impl Columns<M>) -> Result<Vec<&'static Field>> {
    let mut fields = Vec::new();
    selection.fields(&mut fields)?;
    Ok(fields)
}

impl<M: Policy<Site>, Site: 'static> Selection<'_, M, Site> {
    // A row mask can hide even a non-NULL field for a single record.
    // Returning NULL or silently dropping the record would change the
    // result. The projected JSON paths retain their dynamic behavior.
    pub(super) fn check_fields(
        &self,
        aggregate: bool,
    ) -> Result<impl Fn(&'static Field) -> Result<()> + '_> {
        let dynamic =
            || Error::Invalid("typed resource reads require row-independent field access");
        if M::ROW_ACCESS.is_some() || self.inputs.row_rule::<M, Site>().is_some() {
            return Err(dynamic());
        }
        let access = M::fields(self.actor);
        Ok(move |field| {
            Self::require_scalar(self.resource, &access, self.columns.as_deref(), field)?;
            if crate::resource::mask::affects::<M, Site>(field) {
                return Err(dynamic());
            }
            if aggregate && access.no_aggregate.contains(field.name) {
                return Err(Error::Forbidden);
            }
            Ok(())
        })
    }

    pub(super) fn project<S: Columns<M>>(&self, columns: S) -> Result<Projection<'_, M, S>> {
        self.checked_projection(columns, false)
    }

    fn checked_projection<S: Columns<M>>(
        &self,
        columns: S,
        aggregate: bool,
    ) -> Result<Projection<'_, M, S>> {
        let check = self.check_fields(aggregate)?;
        for field in fields(columns)? {
            check(field)?;
        }
        Ok(self.query.project(columns))
    }

    fn value_source(mut self, distinct: bool) -> Self {
        // A resource's default row order may include the primary key. A
        // distinct tuple instead uses the selected values as tie-breakers.
        // Explicit caller ordering must be selected and is still validated.
        if distinct && !self.explicit_order {
            self.query = self.query.clear_ordering();
        }
        self
    }

    pub(in crate::resource) async fn project_values<S: Columns<M>>(
        self,
        conn: &mut Conn,
        columns: S,
        distinct: bool,
        window: ValueWindow,
    ) -> Result<Page<S::Output>> {
        let source = self.value_source(distinct);
        let projection = source.checked_projection(columns, distinct)?;
        let window = window.checked(source.resource.size)?;
        projection
            .window_on(&source.query, conn, window, distinct)
            .await
    }

    pub(in crate::resource) async fn project_cardinality<S: Columns<M>>(
        self,
        conn: &mut Conn,
        columns: S,
        distinct: bool,
        probe: bool,
    ) -> Result<i64> {
        let source = self.value_source(distinct);
        source
            .checked_projection(columns, true)?
            .cardinality_on(conn, distinct, probe)
            .await
    }

    pub(super) fn bind<'a, A: Measures<M>>(
        &self,
        measures: &'a A,
    ) -> Result<BoundMeasures<'a, M, A>> {
        let check = self.check_fields(true)?;
        let bound = BoundMeasures::new(measures);
        bound.visit_fields(check)?;
        Ok(bound)
    }

    pub(in crate::resource) async fn project_many<S: Columns<M>, V: Send>(
        mut self,
        db: &mut Conn,
        columns: S,
        distinct: bool,
        ids: &[M::Id],
        build: fn(S::Output) -> V,
    ) -> Result<Vec<Option<V>>> {
        // Even an omitted key is an input. Apply its visibility guards as
        // for a filtered get before checking the fixed projection's fields.
        self.resource
            .require_lookup_key(self.actor, self.columns.as_deref())?;
        self.inputs
            .require::<M, Site>(&mut self.query, vec![M::field("id")?]);
        self.value_source(distinct)
            .checked_projection(columns, distinct)?
            .get_many_on(db, ids, distinct, build)
            .await
    }

    pub(in crate::resource) async fn project_cursor<S: Columns<M>>(
        &self,
        conn: &mut Conn,
        columns: S,
        key: &CursorKey,
        after: Option<&str>,
    ) -> Result<CursorPage<S::Output>> {
        let projection = self.project(columns)?;
        let cursor = self.query.resource_cursor(
            key,
            after,
            self.resource.size,
            (self.resource.name, self.actor.map(|actor| actor.id)),
            self.check_fields(false)?,
        )?;
        cursor.typed(conn, projection).await
    }

    pub(in crate::resource) async fn aggregate<A: Measures<M>>(
        &self,
        db: &mut Conn,
        measures: A,
    ) -> Result<A::Output> {
        self.query.reduce(db, self.bind(&measures)?).await
    }

    pub(in crate::resource) async fn groups<K: Columns<M>, A: Measures<M>>(
        &self,
        db: &mut Conn,
        group: Groups<M, K, (), A>,
        page: Option<PageRequest>,
    ) -> Result<Page<(K::Output, A::Output)>> {
        let check = self.check_fields(true)?;
        for field in fields(group.source.keys)? {
            check(field)?;
        }
        let bound = BoundMeasures::new(&group.source.measures);
        bound.visit_fields(&check)?;
        // Every predicate and ordering metric participates in a result,
        // even when it does not appear in the output tuple.
        group.check_modifiers(check)?;
        match page {
            Some(request) => {
                let window = request.window(self.resource.size)?;
                group
                    .page_on(&self.query, db, bound, window.number, window.size)
                    .await
            }
            None => Ok(Page::exact_range(
                group.read_on(&self.query, db, &bound).await?,
            )),
        }
    }
}

impl<M: Policy<Site>, Site: 'static> ResourceQuery<'_, M, Site> {
    pub(in crate::resource) async fn project_values<S: Columns<M>>(
        &mut self,
        columns: S,
        distinct: bool,
        window: ValueWindow,
    ) -> Result<Page<S::Output>> {
        let (db, selected) = self.prepare_for(window.mode()).await?;
        selected.project_values(db, columns, distinct, window).await
    }

    pub(in crate::resource) async fn project_cardinality<S: Columns<M>>(
        &mut self,
        columns: S,
        distinct: bool,
        probe: bool,
    ) -> Result<i64> {
        let (db, selected) = self.prepare().await?;
        selected
            .project_cardinality(db, columns, distinct, probe)
            .await
    }

    pub(in crate::resource) async fn project_many<S: Columns<M>, V: Send>(
        &mut self,
        columns: S,
        distinct: bool,
        ids: &[M::Id],
        build: fn(S::Output) -> V,
    ) -> Result<Vec<Option<V>>> {
        let (db, selected) = self.prepare_for(super::ReadMode::Keys).await?;
        selected
            .project_many(db, columns, distinct, ids, build)
            .await
    }

    pub(in crate::resource) async fn project_cursor<S: Columns<M>>(
        &mut self,
        columns: S,
        key: &CursorKey,
        after: Option<&str>,
    ) -> Result<CursorPage<S::Output>> {
        let (db, selected) = self.prepare().await?;
        selected.project_cursor(db, columns, key, after).await
    }

    /// Visit only the selected local columns, in order, on this transaction.
    /// The visitor runs with the connection held. Masked inputs and outputs
    /// cannot be streamed as plain scalar values.
    pub async fn stream<S: Columns<M>, F: Future<Output = Result<()>>>(
        &mut self,
        columns: S,
        visit: impl FnMut(S::Output) -> F,
    ) -> Result<u64> {
        let (db, selected) = self.prepare().await?;
        selected.project(columns)?.stream_on(db, visit).await
    }

    crate::data::aggregate_selector!(pub for M, mut);

    /// Reduce this selection without paging. Every metric input, including
    /// conditional expressions, must be visible and allowed for aggregation.
    /// Per-record masks on any participating field block this SQL reduction.
    pub async fn aggregate_expr<A: Measures<M>>(&mut self, measures: A) -> Result<A::Output> {
        let (db, selected) = self.prepare().await?;
        selected.aggregate(db, measures).await
    }

    pub(in crate::resource) async fn groups<K: Columns<M>, A: Measures<M>>(
        &mut self,
        group: Groups<M, K, (), A>,
        page: Option<PageRequest>,
    ) -> Result<Page<(K::Output, A::Output)>> {
        let (db, selected) = self.prepare().await?;
        selected.groups(db, group, page).await
    }
}
