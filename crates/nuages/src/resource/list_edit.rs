//! One page, one explicit selection, one transaction. Unchecked controls
//! still arrive from a normal HTML form but can never enter a write hook.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{Action, Actor, Admin, Column, Context, Field, Kind, Model, Policy, Resource, listing};
use crate::{
    Error, ObjectId, RecordKey, Response, Result,
    data::Revision,
    input::{self, Fields},
    web::response,
};

impl<M> Admin<M> {
    /// Add a readable, writable scalar column to the list editor. Each
    /// selected record needs its own revision and passes the usual edit policy.
    pub fn list_edit<T>(mut self, column: Column<M, T>) -> Self {
        self.list_edit.push(column.field());
        self
    }
}

struct Editor {
    id: ObjectId,
    version: Revision,
    caption: Option<Value>,
    fields: Vec<Value>,
}

struct EditPage {
    rows: Vec<Editor>,
    number: u32,
    has_next: bool,
}

type Batch = BTreeMap<ObjectId, Fields>;

impl EditPage {
    fn selected<M: Model>(&self, data: &Fields) -> Result<Batch> {
        let selected = data
            .get("selected")
            .and_then(Value::as_array)
            .filter(|entries| !entries.is_empty())
            .ok_or_else(|| Error::field("selected", "select_records"))?;
        let mut changes = Batch::new();
        for entry in selected {
            let (id, version) = entry
                .as_str()
                .and_then(|s| s.split_once(':'))
                .ok_or(Error::Invalid("selection"))?;
            let id = id.parse::<M::Id>()?.object_id();
            Revision::new(input::positive_int(version)?)?;
            let mut values = Fields::new();
            values.insert("version".into(), version.into());
            if changes.insert(id, values).is_some() {
                return Err(Error::Invalid("duplicate selection"));
            }
            if changes.len() > self.rows.len() {
                return Err(Error::Forbidden);
            }
        }

        // Enumerate the controls this editor is allowed to display. This
        // rejects forged fields even on unchecked rows. Never parse a field
        // name from input and turn it directly into a model assignment.
        let mut accepted = 1; // selected
        let mut matched = 0;
        for row in &self.rows {
            matched += usize::from(changes.contains_key(&row.id));
            for field in &row.fields {
                for control in ["name", "blank_name"] {
                    let Some(name) = field[control].as_str() else {
                        continue;
                    };
                    if let Some(value) = data.get(&format!("row:{}:{name}", row.id)) {
                        accepted += 1;
                        if let Some(values) = changes.get_mut(&row.id) {
                            values.insert(name.to_owned(), value.clone());
                        }
                    }
                }
            }
        }
        if matched != changes.len() || accepted != data.len() {
            return Err(Error::Forbidden);
        }
        if changes.values().any(|values| values.len() == 1) {
            return Err(Error::field("selected", "empty_change"));
        }
        Ok(changes)
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn validate_list_edit(&self, admin: &Admin<M>) -> Result<()> {
        if admin.list_edit.is_empty() {
            return Ok(());
        }
        if !self.admin_writable()
            || Self::revision().is_none_or(|version| !self.readable(version))
            || self
                .rules
                .inputs(false)
                .is_some_and(crate::Form::has_required_inputs)
        {
            return Err(Error::Schema(format!(
                "{}: list editing requires a writable admin, a readable revision and no required extra update inputs",
                self.name
            )));
        }
        let mut seen = BTreeSet::new();
        for &field in &admin.list_edit {
            let reserved = |name: &str| {
                matches!(
                    name,
                    "password" | "password_confirm" | "token" | "version" | "csrf"
                )
            };
            if !seen.insert(field.name)
                || M::field(field.name)? != field
                || !self.readable(field)
                || !self.rules.options(field).writable(field, false)
                || (!admin.columns.is_empty() && !admin.columns.contains(&field))
                || field.from_actor
                || field.target.is_some()
                || Some(field.name) == M::SCOPE
                || reserved(field.name)
                || reserved(self.rules.name(field))
                || !matches!(
                    field.kind,
                    Kind::Text
                        | Kind::Integer
                        | Kind::Bool
                        | Kind::Decimal { .. }
                        | Kind::WideDecimal { .. }
                        | Kind::Float
                        | Kind::Date
                        | Kind::LocalTime
                        | Kind::UtcDateTime
                )
            {
                return Err(Error::Schema(format!(
                    "{}.{} must be a distinct editable scalar admin column",
                    self.name, field.name
                )));
            }
        }
        if let Some(field) = M::FIELDS
            .iter()
            .find(|field| self.rules.options(field).required(false) && !seen.contains(field.name))
        {
            return Err(Error::Schema(format!(
                "{}.{} is required on every edit",
                self.name, field.name
            )));
        }
        Ok(())
    }

    pub(super) fn list_editable(
        &self,
        actor: &Actor,
        row: Option<&M>,
        mask: &super::FieldAccess<M>,
    ) -> bool {
        let (Some(admin), Some(version)) = (&self.admin, Self::revision()) else {
            return false;
        };
        if admin.list_edit.is_empty()
            || !self.manages(Some(actor))
            || (self.standalone.is_some() && !actor.can_model::<M>(super::Permission::Change))
            || row.is_some_and(|row| !row.allows(actor, Action::Edit))
        {
            return false;
        }
        mask.permits(version)
            && admin.list_edit.iter().any(|f| mask.permits_input(f, false))
            && admin
                .list_edit
                .iter()
                .all(|f| !self.rules.options(f).required(false) || mask.permits_input(f, false))
    }

    pub(super) fn listing_link(&self, ctx: &Context, route: &str) -> Result<String> {
        let mut path = self.link(ctx, "admin", route, None)?;
        let query = crate::web::encode(
            ctx.query
                .iter()
                .filter(|(key, _)| key.as_str() != "result")
                .map(|(key, value)| (key.as_str(), value.as_str().unwrap_or_default())),
        );
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query);
        }
        Ok(path)
    }

    async fn edit_page(&self, ctx: &mut Context, columns: &[&Field]) -> Result<EditPage> {
        let mut snapshot = self
            .member_snapshot(ctx, true)
            .await?
            .ok_or(Error::Forbidden)?;
        let actor = ctx.require_user()?;
        if !self.list_editable(actor, None, &M::fields(Some(actor))) {
            return Err(Error::Forbidden);
        }
        let (query, filters) = self.filtered(ctx, true)?;
        let number = ctx.page()?;
        let visible = self
            .listed(
                snapshot.connection_mut(),
                Some(actor),
                &query,
                &filters,
                crate::data::ListWindow::page(number, self.list_size(true))?,
                None,
            )
            .await?;
        drop(snapshot);
        // A desk might edit seats and room while showing a read-only title.
        // Never obtain that title from a hidden or unrelated model column.
        let caption = self
            .columns(Some(actor), true)
            .into_iter()
            .find(|f| f.kind == Kind::Text && !f.multiline && !columns.contains(f));
        let mut rows = Vec::new();
        for item in visible.items {
            let row = &item.row;
            if !self.list_editable(actor, Some(row), &item.access) {
                continue;
            }
            let mut fields = self.form_fields_with(actor, Some(row), &item.access);
            fields.retain(|input| columns.iter().any(|f| input["name"] == self.rules.name(f)));
            for field in &mut fields {
                // Do not interpret a missing checkbox as a request to clear
                // an enabled flag. Each edited boolean submits an explicit value.
                if field["widget"] == "checkbox" {
                    field["widget"] = "tristate".into();
                    field["required"] = true.into();
                }
            }
            rows.push(Editor {
                id: row.id().object_id(),
                version: row.revision().ok_or(Error::Internal)?,
                caption: caption
                    .filter(|f| item.access.permits(f))
                    .map(|field| row.value(field)),
                fields,
            });
        }
        Ok(EditPage {
            rows,
            number,
            has_next: visible.has_next,
        })
    }

    pub(super) async fn edit_list(&self, ctx: &mut Context) -> Result<Response> {
        let columns = &self.admin.as_ref().ok_or(Error::NotFound)?.list_edit;
        let page = self.edit_page(ctx, columns).await?;
        if ctx.read_only {
            return self.render_list_edit(ctx, page, None);
        }
        let changes = page.selected::<M>(&ctx.data)?;
        let done = Response::redirect(&self.listing_link(ctx, "list")?)?;
        let mut tx = ctx.state.transaction().await?;
        // Lock in primary-key order. The page snapshot never authorizes the
        // actual mutation. The command verifies current membership and row
        // access again under the write lock, including the submitted version.
        for (id, values) in changes {
            let key = M::Id::from_object_id(id)?;
            match self
                .stage(
                    tx,
                    ctx,
                    Some(key),
                    super::command::Mutation::ListEdit(&values, columns),
                    true,
                )
                .await
            {
                Ok((next, _)) => tx = next,
                Err(
                    error @ (Error::Validation(_)
                    | Error::StaleVersion
                    | Error::Duplicate
                    | Error::Constraint),
                ) => {
                    // The transaction has been dropped. Recheck all scopes
                    // before redisplaying any submitted values or row errors.
                    let current = self.edit_page(ctx, columns).await?;
                    return self.render_list_edit(ctx, current, Some((id, error)));
                }
                Err(error) => return Err(error),
            }
        }
        tx.commit().await?;
        Ok(done)
    }

    fn render_list_edit(
        &self,
        ctx: &Context,
        page: EditPage,
        failure: Option<(ObjectId, Error)>,
    ) -> Result<Response> {
        let mut layout = self.layout(ctx)?;
        ctx.list_language_links(&mut layout, true);
        layout["action"] = self.listing_link(ctx, "list_update")?.into();
        layout["back"] = self.listing_link(ctx, "list")?.into();
        layout["page"] = page.number.into();
        if page.number > 1 {
            layout["prev_url"] =
                listing::url(ctx, true, "page", &(page.number - 1).to_string()).into();
        }
        if page.has_next
            && let Some(next) = page.number.checked_add(1)
        {
            layout["next_url"] = listing::url(ctx, true, "page", &next.to_string()).into();
        }
        let mut selected = Batch::new();
        let mut status = 200;
        if let Some((id, error)) = failure {
            selected = page.selected::<M>(&ctx.data)?;
            status = error.status();
            layout["failed"] = json!(id);
            layout["errors"] = match &error {
                Error::Validation(_) => response::fields(&error, ctx.ko),
                _ => json!([{"path":[],"code":error.code()}]),
            };
        }
        let mut forms = Vec::with_capacity(page.rows.len());
        for row in page.rows {
            let mut form = json!({
                "id":row.id, "version":row.version, "fields":row.fields,
                "caption":row.caption,
                "generic":layout["generic"], "lang":layout["lang"],"locale":ctx.language(), "kind":"change"
            });
            if let Some(mut values) = selected.remove(&row.id) {
                // Keep the submitted revision even if a newer version exists.
                form["version"] = values.remove("version").ok_or(Error::Internal)?;
                form["values"] = Value::Object(values);
                form["checked"] = true.into();
            }
            forms.push(form);
        }
        layout["rows"] = forms.into();
        ctx.render("admin_edit_list.html", layout, status)
    }
}
