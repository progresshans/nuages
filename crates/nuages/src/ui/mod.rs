//! HTML receives only the fields and named URLs authorized for this request.
//! Templates are application code. Neither their names nor their source come
//! from the HTTP request, and rendering never reads the filesystem.
mod labels;

use std::collections::BTreeMap;

use minijinja::{AutoEscape, Environment};
use serde_json::{Value, json};

use crate::error::{Error, Result};

pub(crate) const CSS: &[u8] = include_bytes!("nuages.css");

const TEMPLATES: &[(&str, &str)] = &[
    ("base.html", include_str!("base.html")),
    ("parts.html", include_str!("parts.html")),
    ("list.html", include_str!("list.html")),
    ("admin.html", include_str!("admin.html")),
    ("detail.html", include_str!("detail.html")),
    ("cover.html", include_str!("cover.html")),
    ("form.html", include_str!("form.html")),
    ("fields.html", include_str!("fields.html")),
    ("error.html", include_str!("error.html")),
];

#[derive(Clone)]
pub(crate) struct Renderer {
    env: Environment<'static>,
}

impl Renderer {
    pub(crate) fn new(overrides: &BTreeMap<String, String>) -> Result<Self> {
        let mut env = Environment::new();
        // Every template in this environment emits HTML, even an override
        // named "articles/detail" or a fragment with no file extension.
        env.set_auto_escape_callback(|_| AutoEscape::Html);
        env.set_trim_blocks(true);
        env.set_lstrip_blocks(true);
        env.add_function("t", labels::translate);
        env.add_function("field_label", labels::field_label);
        env.add_filter("local_url", local_url);

        for &(name, source) in TEMPLATES {
            env.add_template(name, source)
                .map_err(|err| Error::Schema(format!("template {name}: {err}")))?;
        }
        for (name, source) in overrides {
            env.add_template_owned(name.clone(), source.clone())
                .map_err(|err| Error::Schema(format!("template {name}: {err}")))?;
        }
        Ok(Self { env })
    }

    pub(crate) fn check(&self, name: &str) -> Result<()> {
        self.env
            .get_template(name)
            .map(|_| ())
            .map_err(|_| Error::Schema(format!("missing or invalid template {name}")))
    }

    pub(crate) fn render(&self, name: &str, context: &Value) -> Result<String> {
        let template = self.env.get_template(name).map_err(|_| Error::Internal)?;
        let form;
        let context = if name == "form.html" {
            form = bind_form(context)?;
            &form
        } else {
            context
        };
        // A rendering failure can include context values. Keep it out of
        // response bodies and application logs.
        template.render(context).map_err(|_| Error::Internal)
    }
}

// HTML escaping protects attribute syntax, but not the URL scheme or host.
// Form submissions, images and links in the built-in UI stay on the app.
fn local_url(url: &str) -> std::result::Result<String, minijinja::Error> {
    if !url.starts_with(['/', '?'])
        || url.starts_with("//")
        || url.contains('\\')
        || url.chars().any(char::is_control)
    {
        return Err(minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            "expected a local route",
        ));
    }
    Ok(url.to_owned())
}

fn account_fields(kind: &str, confirmation_required: bool) -> Result<Value> {
    let username = json!({"name": "username", "required": true, "autocomplete": "username"});
    let password = json!({
        "name": "password", "widget": "password", "required": true,
        "autocomplete": if kind == "login" { "current-password" } else { "new-password" }
    });
    let confirm = json!({
        "name": "password_confirm", "widget": "password", "required": true,
        "autocomplete": "new-password"
    });
    Ok(match kind {
        "login" => json!([username, password]),
        "signup" if !confirmation_required => json!([username, password]),
        "signup" => json!([username, password, confirm]),
        "reset" => json!([username]),
        "confirm" => json!([password, confirm]),
        _ => return Err(Error::Schema("missing form fields".into())),
    })
}

/// Bind only declared inputs. An empty field list is explicit, never a
/// request to restore default fields. A submitted checkbox may be absent.
fn bind_form(context: &Value) -> Result<Value> {
    let mut form = context.clone();
    if form.get("fields").is_none() {
        form["fields"] = account_fields(
            form["kind"].as_str().ok_or(Error::Internal)?,
            form["confirmation_required"] != false,
        )?;
    }
    let english = context["lang"] == "en";
    let kind = context["kind"].as_str();
    let account = matches!(kind, Some("login" | "signup" | "reset" | "confirm"));
    let generic = context["generic"] == true && !account;
    let submitted = context["values"].as_object();
    let mut safe_values = serde_json::Map::new();
    for field in form["fields"].as_array_mut().ok_or(Error::Internal)? {
        let name = field["name"].as_str().ok_or(Error::Internal)?.to_owned();
        let label_key = if kind == Some("confirm") && name == "password" {
            "new_password"
        } else {
            &name
        };
        field["label"] =
            labels::label_for(label_key, field["label"].as_str(), english, generic).into();
        if field["widget"] == "password"
            || matches!(name.as_str(), "password" | "password_confirm" | "token")
        {
            field["widget"] = "password".into();
            field["initial"] = Value::Null;
            field["value"] = Value::Null;
            continue;
        }
        let value = match submitted {
            Some(values) => values.get(&name).unwrap_or(&Value::Null),
            None => &field["initial"],
        };
        let value = if field["widget"] == "checkbox" {
            Value::Bool(value == true || matches!(value.as_str(), Some("on" | "1" | "true")))
        } else {
            value.clone()
        };
        safe_values.insert(name, value);
    }
    // This also applies when the project replaces fields.html.
    form["values"] = Value::Object(safe_values);
    Ok(form)
}

#[cfg(test)]
mod tests;
