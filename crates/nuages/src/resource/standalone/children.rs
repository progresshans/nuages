//! Both registration styles compile to the normal parent transaction,
//! version checks and child permission checks. A model-only child has no
//! independent route, so its parent key always comes from a locked parent.
use super::{AdminRegistration, EditorKey, Model, Options, Resource, StaffRow, editor};
use crate::{
    ChildWrites, Error, Policy, Result,
    data::{Column, Field, RecordKey, Relation, Store},
    resource::inline::{self, Plan},
};

impl<M: Model, K> AdminRegistration<'_, M, K> {
    /// Infer the single required reference from a standalone child to
    /// this parent. Both models need a revision. The child's table name
    /// identifies the group, with one extra row for new records.
    pub fn inline<C: Model>(self) -> Self
    where
        C::Id: EditorKey<C>,
    {
        self.options.inlines.push(infer::<M, C>());
        self
    }

    /// Specify the parent reference, group name and child operations for
    /// a standalone inline. The staff grant on the child is independent
    /// of permission to edit the parent. No public routes are added.
    pub fn inline_named<C: Model>(
        self,
        name: &'static str,
        via: Column<C, impl Relation<M> + Store + 'static>,
        writes: ChildWrites,
    ) -> Self
    where
        C::Id: EditorKey<C>,
    {
        self.options.inlines.push(if via.references::<M>() {
            standalone::<M, C>(name, via.field(), writes)
        } else {
            Err(Error::Schema(format!(
                "{} needs a reference to {}",
                C::NAME,
                M::NAME
            )))
        });
        self
    }

    /// Install a child with its own policy, routes, and writable administrator.
    /// Use this for scoped relationships and existing child business rules.
    pub fn inline_with<C: Policy<Site>, Site: 'static>(
        self,
        name: &'static str,
        via: Column<C, impl Relation<M> + Store + 'static>,
        child: Resource<C, Site>,
        writes: ChildWrites,
    ) -> Self {
        self.options.inlines.push(Ok(inline::plan::<M, C, Site>(
            name, via, child, writes, true,
        )));
        self
    }
}

fn infer<M: Model, C: Model>() -> Result<Plan>
where
    C::Id: EditorKey<C>,
{
    let mut links = C::FIELDS.iter().filter(|field| {
        field.target == Some(M::TABLE)
            && field.kind.is_ref()
            && !field.nullable
            && !field.from_actor
            && field.related.is_empty()
            && C::COLUMNS.contains(&field.column)
    });
    let (Some(link), None) = (links.next(), links.next()) else {
        return Err(Error::Schema(format!(
            "inline {} needs one required reference to {}. Choose inline_named for ambiguous references",
            C::NAME,
            M::NAME
        )));
    };
    standalone::<M, C>(C::TABLE, link, ChildWrites::new().create().update())
}

fn standalone<M: Model, C: Model>(
    name: &'static str,
    field: &'static Field,
    writes: ChildWrites,
) -> Result<Plan>
where
    C::Id: EditorKey<C>,
{
    let parent = StaffRow::<C>::field(field.name)?;
    let child = editor::<C>(Options::default(), Some(parent))?;
    let via = Column::<StaffRow<C>, <M::Id as RecordKey<M>>::Reference>::__new(parent);
    Ok(inline::plan::<M, StaffRow<C>, ()>(
        name, via, child, writes, true,
    ))
}
