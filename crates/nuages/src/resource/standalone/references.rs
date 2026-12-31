//! Staff labels have a finite, declared target. Bind the typed reference
//! once and fetch only its selected text for the current page's distinct IDs.
use super::{
    AdminRegistration, EditorKey, Field, HasColumns, Model, Policy, RecordKey, Resource, StaffRow,
};
use crate::{
    Error, ObjectId, Permission, Result,
    auth::Actor,
    data::{
        Filter, Ordered, Projected, QuerySet,
        paths::{FieldPath, LabelPath, Path},
        read_column,
    },
    db::Conn,
    resource::picker::Picker,
    resource::read::Visible,
};
use futures_util::future::BoxFuture;
use serde_json::Value;
use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet},
};

type Values = BTreeMap<ObjectId, Value>;

pub(in crate::resource) struct Reference {
    pub path: LabelPath,
    pub(super) picker: Option<Picker>,
    pub target: TypeId,
    pub target_name: &'static str,
    pub allowed: fn(&Actor) -> bool,
    read: for<'a> fn(
        &'a mut Conn,
        &'static Field,
        BTreeSet<ObjectId>,
    ) -> BoxFuture<'a, Result<Values>>,
}

impl<M: HasColumns> AdminRegistration<'_, M> {
    /// Include one related text value in the staff list and detail. Search
    /// with `q`, filter and sort by the local reference name. The related
    /// model needs its own independent editor and the operator must have
    /// View on both models. Fetch only the key and label from the target.
    pub fn related<P, T, const I: usize>(
        self,
        select: impl FnOnce(&M::Filters) -> FieldPath<P, T, I>,
    ) -> Self
    where
        P: Path<Root = M>,
        T: Ordered<Bound = String> + 'static,
        FieldPath<P, T, I>: Projected<M>,
    {
        self.options
            .references
            .push(reference(select(M::filter_columns())));
        self
    }
}

impl<M: HasColumns> AdminRegistration<'_, M>
where
    M::Id: EditorKey<M>,
{
    /// Display, search and assign a related model through its staff label.
    /// The target needs an independent editor and the operator must have
    /// View on both models. Selection is rechecked under lock on submission.
    pub fn autocomplete<P, T, const I: usize>(
        self,
        select: impl FnOnce(&M::Filters) -> FieldPath<P, T, I>,
    ) -> Self
    where
        P: Path<Root = M>,
        T: Ordered<Bound = String> + 'static,
        FieldPath<P, T, I>: Projected<M>,
        <P::Target as Model>::Id: EditorKey<P::Target>,
    {
        let result = reference(select(M::filter_columns())).and_then(|mut link| {
            let field = StaffRow::<M>::field(link.path.via.name)?;
            let label = StaffRow::<P::Target>::field(link.path.label.name)?;
            link.picker = Some(Picker::staff::<StaffRow<P::Target>>(field, label));
            Ok(link)
        });
        self.options.references.push(result);
        self
    }
}

fn reference<P, T, const I: usize>(path: FieldPath<P, T, I>) -> Result<Reference>
where
    P: Path,
    T: Ordered<Bound = String> + 'static,
    FieldPath<P, T, I>: Projected<P::Root>,
{
    let path = LabelPath::new(path).map_err(|_| {
        Error::Schema(format!(
            "{}: related requires a visible text field on a single unscoped foreign key",
            P::Root::NAME
        ))
    })?;
    Ok(Reference {
        path,
        picker: None,
        target: TypeId::of::<P::Target>(),
        target_name: P::Target::NAME,
        allowed: |actor| actor.can_model::<P::Target>(Permission::View),
        read: read::<P::Target, T>,
    })
}

fn read<'a, T: Model, V: Ordered<Bound = String> + 'static>(
    db: &'a mut Conn,
    field: &'static Field,
    ids: BTreeSet<ObjectId>,
) -> BoxFuture<'a, Result<Values>> {
    Box::pin(async move {
        let keys = ids
            .iter()
            .copied()
            .map(T::Id::from_object_id)
            .collect::<Result<Vec<_>>>()?;
        let query = QuerySet::<T>::new(Filter::all())
            .order_by_expr(crate::data::Order::<T>::new(T::field("id")?, false)?);
        let labels = query
            .get_many_on(db, &keys, [field].into_iter(), |row| {
                read_column::<V>(row, field.column)
            })
            .await?;
        Ok(ids
            .into_iter()
            .zip(labels)
            .filter_map(|(id, label)| label.map(|value| (id, value)))
            .collect())
    })
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(in crate::resource) fn references(&self) -> &[Reference] {
        self.standalone
            .as_ref()
            .map_or(&[], |owner| owner.references.as_slice())
    }

    pub(in crate::resource) async fn related_labels(
        &self,
        db: &mut Conn,
        actor: Option<&Actor>,
        items: &mut [Visible<M>],
    ) -> Result<()> {
        for reference in self.references() {
            if !actor.is_some_and(reference.allowed) {
                return Err(Error::Forbidden);
            }
            let via = reference.path.via;
            let mut ids = BTreeSet::new();
            let mut owners = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if !item.access.permits(via) {
                    continue;
                }
                let value = item.row.value(via);
                if value.is_null() {
                    continue;
                }
                let id = serde_json::from_value(value).map_err(|_| Error::Storage)?;
                ids.insert(id);
                owners.push((index, id));
            }
            if ids.is_empty() {
                continue;
            }
            let labels = (reference.read)(db, reference.path.label, ids).await?;
            for (index, id) in owners {
                if let Some(label) = labels.get(&id) {
                    items[index].nested.insert(via.name, label.clone());
                }
            }
        }
        Ok(())
    }
}
