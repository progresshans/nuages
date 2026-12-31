//! Presentation choices are explicit. A model with a similar field name
//! does not opt into publishing, its labels, or its status aggregation.
use super::{
    Action, Actor, Column, Context, Field, Filter, Kind, Operation, Policy, Resource, Rules,
};
use crate::{Error, Result, db::Conn};
use serde_json::{Value, json};

/// Bind an HTML reader to model columns. A layout only uses values in
/// the caller's projection. It never changes the JSON representation.
pub struct Editorial<M> {
    heading: Column<M, String>,
    body: Column<M, String>,
    byline: Option<&'static Field>,
    aside: Option<&'static Field>,
    publication: Option<(Column<M, bool>, Action)>,
}

impl<M> Editorial<M> {
    /// Select the displayed title and the body used for excerpts and detail.
    pub fn new(heading: Column<M, String>, body: Column<M, String>) -> Self {
        Self {
            heading,
            body,
            byline: None,
            aside: None,
            publication: None,
        }
    }

    /// Show a projected account name. The reference must select username.
    pub fn byline<T>(mut self, field: Column<M, T>) -> Self {
        self.byline = Some(field.field());
        self
    }

    /// Show a visible text field on the detail page, never in the excerpt.
    pub fn aside<T>(mut self, field: Column<M, T>) -> Self {
        self.aside = Some(field.field());
        self
    }

    /// Bind draft/published labels to a boolean and a registered action.
    /// A filter on this flag also enables the authorized admin draft count.
    pub fn publication(mut self, flag: Column<M, bool>, action: Action) -> Self {
        self.publication = Some((flag, action));
        self
    }
}

pub(super) enum Layout<M> {
    Fields,
    Editorial(Editorial<M>),
}

impl<M> Layout<M> {
    pub(super) fn caption(&self, projected: &Value, admin: bool, rules: &Rules) -> Option<Value> {
        if admin {
            return None;
        }
        let name = match self {
            Self::Fields => return None,
            Self::Editorial(config) => rules.name(config.heading.field()),
        };
        Some(projected.get(name).cloned().unwrap_or_default())
    }

    pub(super) fn is_status(&self, field: &Field) -> bool {
        field.kind == Kind::Bool
            && match self {
                Self::Fields => false,
                Self::Editorial(config) => config
                    .publication
                    .is_some_and(|(flag, _)| flag.field() == field),
            }
    }

    pub(super) fn publishes(&self, op: &Operation<M>) -> bool {
        match self {
            Self::Fields => false,
            Self::Editorial(config) => config
                .publication
                .is_some_and(|(_, action)| action == op.action),
        }
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Select the editorial list and detail templates using model columns.
    /// Fields use their configured wire aliases. Omitted roles stay absent.
    pub fn editorial(mut self, config: Editorial<M>) -> Self {
        self.presentation = Layout::Editorial(config);
        self
    }

    pub(super) fn validate_presentation(&self) -> Result<()> {
        let Layout::Editorial(config) = &self.presentation else {
            return Ok(());
        };
        let mut selected = std::collections::BTreeSet::new();
        let mut require = |field: &'static Field, compatible: bool| -> Result<()> {
            if M::field(field.name)? != field || !self.readable(field) || !compatible {
                return Err(Error::Schema(format!(
                    "{}: incompatible or unreadable editorial field {}",
                    self.name, field.name
                )));
            }
            if !selected.insert(field.name) {
                return Err(Error::Schema(format!(
                    "{}: duplicate editorial field {}",
                    self.name, field.name
                )));
            }
            Ok(())
        };
        for field in [config.heading.field(), config.body.field()]
            .into_iter()
            .chain(config.aside)
        {
            require(field, field.kind == Kind::Text)?;
        }
        if let Some(field) = config.byline {
            require(
                field,
                field.kind.is_ref() && field.related.contains(&"username"),
            )?;
        }
        if let Some((flag, action)) = config.publication {
            require(flag.field(), flag.field().kind == Kind::Bool)?;
            self.operation(action)?;
        }
        Ok(())
    }

    pub(super) fn present_actions(&self, layout: &mut Value, actor: Option<&Actor>) {
        layout["generic"] = matches!(self.presentation, Layout::Fields).into();
        if let Layout::Editorial(config) = &self.presentation {
            // The template gets wire keys, not fresh model reads. Per-row
            // masks still decide which keys exist in each projected record.
            let fields = M::fields(actor);
            let key = |f: &Field| fields.permits(f).then(|| self.rules.name(f));
            let aside = config.aside.filter(|f| fields.permits(f));
            layout["editorial"] = json!({
                "heading": key(config.heading.field()),
                "body": key(config.body.field()),
                "byline": config.byline.and_then(key),
                "status": config.publication.and_then(|(flag, _)| key(flag.field())),
                "aside": aside.map(|f| self.rules.name(f)),
                "aside_label": aside.map(|f| self.rules.label(f)),
            });
        }
        if self.transitions.len() == 1 {
            let op = &self.transitions[0];
            layout["action_label"] = json!(self.action_label(op));
            layout["publishing"] = self.publishing(op).into();
        }
    }

    pub(super) async fn present_summary(
        &self,
        layout: &mut Value,
        ctx: &Context,
        flag: &Field,
        db: &mut Conn,
    ) -> Result<()> {
        if self.presentation.is_status(flag) {
            let base = M::fields(ctx.actor());
            if base.no_aggregate.contains(flag.name) {
                return Ok(());
            }
            let mut query = self
                .query(ctx.actor())?
                .filter_expr(Filter::eq(flag, json!(false))?);
            if let Some(guard) = super::mask::visibility::<M, Site>(&[flag]) {
                query = query.filter_expr(guard);
            }
            // present_listing only returns actor-visible filters.
            let count = if let Some(rule) =
                super::mask::rule::<M, Site>().filter(|_| super::mask::needs_row::<M, Site>(flag))
            {
                query
                    .permitted_count(db, |row| {
                        let access = base.with_row(row, ctx.actor(), rule);
                        access.permits(flag) && !access.no_aggregate.contains(flag.name)
                    })
                    .await?
            } else {
                query.count_on(db).await?
            };
            layout["draft_count"] = count.into();
        }
        Ok(())
    }
}

#[cfg(feature = "i18n")]
impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn translation_keys(&self, keys: &mut crate::i18n::Inventory) {
        if self.admin.is_some() {
            keys.heading("admin", self.name);
        }
        for field in M::FIELDS {
            if self.readable(field) {
                keys.label(self.name, self.rules.name(field));
            }
            let options = self.rules.options(field);
            if self.read_only || !(options.writable(field, true) || options.writable(field, false))
            {
                continue;
            }
            let input = options.descriptor(field, false, self.is_nested(field));
            let required = options.required(true)
                || options.required(false)
                || (options.writable(field, true) && input.required_on_create());
            keys.input(
                self.name,
                self.input_name(field),
                &options.control,
                required,
                input.max_len.is_some(),
            );
        }
        for (name, _) in self.rules.computed_texts() {
            keys.label(self.name, name);
        }
        if !self.read_only {
            for form in [self.rules.inputs(true), self.rules.inputs(false)]
                .into_iter()
                .flatten()
            {
                form.translation_keys(self.name, keys);
            }
        }
    }
}
