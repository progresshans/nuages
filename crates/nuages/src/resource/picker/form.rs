//! A lookup button submits the current draft using the existing protected
//! form. Only the picker name and page appear in its URL.
use super::{Conn, Context, Error, ObjectId, Policy, Resource, Result};
use crate::{resource::bind::expected, web};
use serde_json::{Value, json};

fn search_url(ctx: &Context, name: &str, page: u32) -> String {
    let page = page.to_string();
    let query = web::encode([("pick", name), ("page", page.as_str())]);
    format!("{}?{query}#field-{name}", ctx.path)
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(in crate::resource) async fn picker_fields(
        &self,
        ctx: &Context,
        db: &mut Conn,
        layout: &mut Value,
        edit: bool,
    ) -> Result<()> {
        let actor = ctx.require_user()?;
        let mut fields = layout["fields"].take();
        let controls = fields.as_array_mut().ok_or(Error::Internal)?;
        let requested = ctx.query.get("pick").and_then(Value::as_str);
        if let Some(name) = requested {
            // Use exactly the controls permitted by the parent row's current
            // write policy, including its create-only and edit-only inputs.
            if !self
                .pickers()
                .iter()
                .any(|p| self.rules.name(p.field) == name)
                || !controls.iter().any(|f| f["name"] == name)
            {
                return Err(Error::Forbidden);
            }
            if !ctx.read_only && edit {
                expected(&ctx.data, true, Self::revision().map(|_| "version"))?;
            }
            for lang in ["ko", "en"] {
                // GET searches may retain their query. Never put submitted
                // form data in a language switch, referrer or browser history.
                let query = ctx
                    .query
                    .iter()
                    .filter(|_| ctx.read_only)
                    .map(|(k, v)| (k.as_str(), v.as_str().unwrap_or_default()))
                    .chain([("lang", lang)]);
                layout["urls"][lang] = format!("{}?{}", ctx.path, web::encode(query)).into();
            }
        }
        let mut submitted = layout.get_mut("values").and_then(Value::as_object_mut);
        for picker in self.pickers() {
            let name = self.rules.name(picker.field);
            let Some(field) = controls.iter_mut().find(|f| f["name"] == name) else {
                continue;
            };
            let active = requested == Some(name);
            let number = if active { ctx.page()? } else { 1 };
            let search = format!("{name}:q");
            let term = if active && ctx.read_only {
                ctx.query.get("q")
            } else {
                ctx.data.get(&search)
            }
            .and_then(Value::as_str)
            .unwrap_or_default();
            if term.contains('\0') {
                return Err(Error::Invalid("relation search"));
            }
            let raw = submitted
                .as_ref()
                .and_then(|values| values.get(name))
                .unwrap_or(&field["initial"])
                .as_str();
            let selected = raw.and_then(|value| value.parse::<ObjectId>().ok());
            let page = picker
                .choices
                .page(db, actor, term, number, selected)
                .await?;
            let keep = edit && !self.rules.options(picker.field).required(false);
            let safe = match selected {
                Some(id) if page.items.iter().any(|(key, _)| *key == id) => json!(id),
                _ if keep && raw != Some("") => json!("keep"),
                _ => json!(""),
            };
            // Neither a stale stored key nor a forged submission belongs
            // in an option, an override's initial value, or a retry field.
            if let Some(values) = submitted.as_mut() {
                values.insert(name.into(), safe.clone());
            }
            field["initial"] = safe;
            field["widget"] = "select".into();
            field["options"] = page
                .items
                .into_iter()
                .map(|(key, label)| json!({"value":key, "label":label}))
                .collect::<Vec<_>>()
                .into();
            let previous = (number > 1).then(|| search_url(ctx, name, number - 1));
            let next = number
                .checked_add(1)
                .filter(|_| page.has_next)
                .map(|n| search_url(ctx, name, n));
            field["picker"] = json!({
                "keep":keep, "name":search, "q":term, "page":number,
                "prev":previous, "next":next,
                "search":search_url(ctx, name, 1),
            });
        }
        layout["fields"] = fields;
        Ok(())
    }
}
