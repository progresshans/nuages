//! HTML receives only the fields and named URLs authorized for this request.
//! Templates are application code. Neither their names nor their source come
//! from the HTTP request, and rendering never reads the filesystem.
mod filters;
pub(crate) use filters::Filter;
mod inline;
mod labels;
#[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
mod social;

use std::collections::BTreeMap;

use minijinja::{AutoEscape, Environment};
use serde_json::{Value, json};

use crate::error::{Error, Result};

pub(crate) const CSS: &[u8] = include_bytes!("nuages.css");

// Each provider can override its own page or inherit the shared design.
// Extending nuages/<provider>.html still resolves the original shared page.
#[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
const PROVIDER_PAGE: &str = r#"{% extends "./social.html" %}"#;

const TEMPLATES: &[(&str, &str)] = &[
    ("base.html", include_str!("base.html")),
    ("parts.html", include_str!("parts.html")),
    ("list.html", include_str!("list.html")),
    (
        "admin_permissions.html",
        include_str!("admin_permissions.html"),
    ),
    ("admin_home.html", include_str!("admin_home.html")),
    ("admin.html", include_str!("admin.html")),
    ("admin_edit_list.html", include_str!("admin_edit_list.html")),
    ("admin_history.html", include_str!("admin_history.html")),
    ("admin_detail.html", include_str!("admin_detail.html")),
    ("admin_action.html", include_str!("admin_action.html")),
    // Share one form without applying a project's admin override to public lists.
    ("admin_filters.html", include_str!("list_filters.html")),
    ("list_filters.html", include_str!("list_filters.html")),
    ("detail.html", include_str!("detail.html")),
    ("cover.html", include_str!("cover.html")),
    ("attachments.html", include_str!("attachments.html")),
    ("form.html", include_str!("form.html")),
    ("admin_inlines.html", include_str!("admin_inlines.html")),
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    ("social.html", include_str!("social.html")),
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    ("methods.html", include_str!("methods.html")),
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    ("recover.html", include_str!("recover.html")),
    #[cfg(feature = "github")]
    ("github.html", PROVIDER_PAGE),
    #[cfg(feature = "google")]
    ("google.html", PROVIDER_PAGE),
    #[cfg(feature = "microsoft")]
    ("microsoft.html", PROVIDER_PAGE),
    ("email_sent.html", include_str!("email_sent.html")),
    ("fields.html", include_str!("fields.html")),
    ("picker.html", include_str!("picker.html")),
    ("error.html", include_str!("error.html")),
];

#[derive(Clone)]
pub(crate) struct Renderer {
    env: Environment<'static>,
}

impl Renderer {
    #[cfg(feature = "i18n")]
    pub(crate) fn localized(mut self, catalog: crate::i18n::Catalog) -> Self {
        labels::install(&mut self.env, catalog.clone());
        catalog.install(&mut self.env);
        self
    }

    pub(crate) fn for_site(
        overrides: BTreeMap<String, String>,
        templates: Vec<(String, String, String)>,
        assets: crate::assets::Assets,
    ) -> Result<Self> {
        let mut named = BTreeMap::new();
        for (namespace, name, source) in templates {
            if !valid_namespace(&namespace) {
                return Err(Error::Schema(
                    "invalid or reserved template namespace".into(),
                ));
            }
            let qualified = format!("{namespace}/{name}");
            if named.insert(qualified.clone(), source).is_some() {
                return Err(Error::Schema(format!("duplicate template {qualified}")));
            }
        }
        // Project overrides have the same priority regardless of which
        // order reusable apps were installed in.
        named.extend(overrides);
        let mut renderer = Self::new(&named)?;
        renderer.env.add_function("asset_url", move |name: &str| {
            // The registry admits only local paths with URL-safe bytes.
            assets
                .url(name)
                .map(minijinja::value::Value::from_safe_string)
                .map_err(|_| {
                    minijinja::Error::new(
                        minijinja::ErrorKind::InvalidOperation,
                        "unknown public asset",
                    )
                })
        });
        Ok(renderer)
    }

    pub(crate) fn new(overrides: &BTreeMap<String, String>) -> Result<Self> {
        let mut env = Environment::new();
        // Every template in this environment emits HTML, even an override
        // named "articles/detail" or a fragment with no file extension.
        env.set_auto_escape_callback(|_| AutoEscape::Html);
        env.set_trim_blocks(true);
        env.set_lstrip_blocks(true);
        env.add_function("t", labels::translate);
        env.add_function("field_label", labels::field_label);
        env.add_function("field_help", |_: &str, fallback: &str| fallback.to_owned());
        env.add_function("choice_label", |_: &str, _: &str, fallback: &str| {
            fallback.to_owned()
        });
        env.add_function("label_or", |_: &str, fallback: &str| fallback.to_owned());
        env.add_filter("local_url", local_url);
        env.set_path_join_callback(|name, parent| {
            if let Some(local) = name.strip_prefix("./") {
                if let Some((dir, _)) = parent.rsplit_once('/') {
                    return format!("{dir}/{local}").into();
                }
                return local.into();
            }
            name.into()
        });

        for &(name, source) in TEMPLATES {
            env.add_template(name, source)
                .map_err(|err| Error::Schema(format!("template {name}: {err}")))?;
            env.add_template_owned(format!("nuages/{name}"), source)
                .map_err(|err| Error::Schema(format!("template nuages/{name}: {err}")))?;
        }
        for (name, source) in overrides {
            if name.starts_with("nuages/")
                || name.contains('\\')
                || name.chars().any(char::is_control)
                || name.split('/').any(|s| matches!(s, "" | "." | ".."))
            {
                return Err(Error::Schema("invalid or reserved template name".into()));
            }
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
        let context = match name.strip_prefix("nuages/").unwrap_or(name) {
            "form.html" | "admin_action.html" => {
                form = bind_form(context)?;
                &form
            }
            "admin_edit_list.html" => {
                let mut list = context.clone();
                let rejected = has_errors(context);
                for row in list["rows"].as_array_mut().ok_or(Error::Internal)? {
                    *row = bind_controls(row, rejected || has_errors(row))?;
                }
                form = list;
                &form
            }
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            page @ ("social.html" | "github.html" | "google.html" | "microsoft.html"
            | "methods.html" | "recover.html") => {
                form = social::bind(page, context)?;
                &form
            }
            _ => context,
        };
        // A rendering failure can include context values. Keep it out of
        // response bodies and application logs.
        template
            .render(HtmlValue(context))
            .map_err(|_| Error::Internal)
    }
}

pub(crate) fn valid_namespace(name: &str) -> bool {
    !name.is_empty()
        && !name.eq_ignore_ascii_case("nuages")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

// serde_json's arbitrary-precision numbers serialize via an internal tagged
// struct. MiniJinja treats that as a mapping. Pass ordinary numeric primitives
// to templates and keep the original text when narrowing would lose digits.
struct HtmlValue<'a>(&'a Value);

impl serde::Serialize for HtmlValue<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self.0 {
            Value::Object(map) => s.collect_map(map.iter().map(|(key, v)| (key, HtmlValue(v)))),
            Value::Array(items) => s.collect_seq(items.iter().map(HtmlValue)),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    return s.serialize_i64(i);
                }
                if let Some(u) = n.as_u64() {
                    return s.serialize_u64(u);
                }
                if let Some(x) = n.as_f64()
                    && serde_json::Number::from_f64(x).as_ref() == Some(n)
                {
                    return s.serialize_f64(x);
                }
                s.serialize_str(n.as_str())
            }
            other => other.serialize(s),
        }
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

fn account_fields(kind: &str, confirmation_required: bool, email_login: bool) -> Result<Value> {
    let username = json!({"name": "username", "required": true, "autocomplete": "username"});
    let email = json!({
        "name":"email", "widget":"email", "required":true,
        "autocomplete": if kind == "login" { "username" } else { "email" }
    });
    let login = if email_login { &email } else { &username };
    let password = json!({
        "name": "password", "widget": "password", "required": true,
        "autocomplete": if matches!(kind, "login" | "email_change" | "email_confirm" | "current_password") { "current-password" } else { "new-password" }
    });
    let confirm = json!({
        "name": "password_confirm", "widget": "password", "required": true,
        "autocomplete": "new-password"
    });
    Ok(match kind {
        "login" => json!([login, password]),
        "signup" => {
            let mut fields = vec![username];
            if email_login {
                fields.push(email);
            }
            fields.push(password);
            if confirmation_required {
                fields.push(confirm);
            }
            Value::Array(fields)
        }
        "reset" => json!([login]),
        "confirm" | "set_password" => json!([password, confirm]),
        "email_change" => json!([email, password]),
        "email_confirm" | "current_password" => json!([password]),
        "recover" => json!([
            {"name":"recovery_key","widget":"password","required":true,"autocomplete":"off"},
            password, confirm,
        ]),
        _ => return Err(Error::Schema("missing form fields".into())),
    })
}

// Database values are booleans or NULL. Failed form submissions carry
// strings instead. An invalid submission must not silently select a value.
fn tristate(value: &Value) -> Value {
    match value {
        Value::Null => "".into(),
        Value::Bool(true) => "1".into(),
        Value::Bool(false) => "0".into(),
        Value::String(s) => match s.as_str() {
            "" => "".into(),
            "1" | "true" | "on" => "1".into(),
            "0" | "false" => "0".into(),
            _ => Value::Null,
        },
        _ => Value::Null,
    }
}

/// Bind only declared inputs. An empty field list is explicit, never a
/// request to restore default fields. A submitted checkbox may be absent.
fn bind_form(context: &Value) -> Result<Value> {
    let rejected = has_errors(context)
        || context["inlines"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|group| group["rows"].as_array().into_iter().flatten())
            .any(has_errors);
    bind_controls(context, rejected)
}

fn has_errors(context: &Value) -> bool {
    context["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
}

fn bind_controls(context: &Value, rejected: bool) -> Result<Value> {
    let mut form = context.clone();
    if form.get("fields").is_none() {
        form["fields"] = account_fields(
            form["kind"].as_str().ok_or(Error::Internal)?,
            form["confirmation_required"] != false,
            form["email_login"] == true,
        )?;
        if matches!(form["kind"].as_str(), Some("signup" | "email_confirm"))
            && let Some(Value::Array(inputs)) = form
                .as_object_mut()
                .and_then(|map| map.remove("signup_inputs"))
        {
            form["fields"]
                .as_array_mut()
                .ok_or(Error::Internal)?
                .extend(inputs);
        }
        if form["passwordless"] == true
            && matches!(
                form["kind"].as_str(),
                Some("email_change" | "email_confirm")
            )
        {
            form["fields"]
                .as_array_mut()
                .ok_or(Error::Internal)?
                .retain(|f| f["name"] != "password");
        }
        if form["kind"] == "login" && form["staff_mfa"] == true {
            form["fields"].as_array_mut().ok_or(Error::Internal)?.push(json!({
               "name":"factor","widget":"password","autocomplete":"one-time-code","required":false,"write_only":true
            }));
        }
    }
    let english = context["lang"] == "en";
    let kind = context["kind"].as_str();
    let account = matches!(
        kind,
        Some(
            "login"
                | "signup"
                | "reset"
                | "confirm"
                | "email_change"
                | "email_confirm"
                | "current_password"
                | "set_password"
                | "recover"
        )
    );
    let generic = context["generic"] == true && !account;
    let submitted = context["values"].as_object();
    let mut safe_values = serde_json::Map::new();
    for field in form["fields"].as_array_mut().ok_or(Error::Internal)? {
        let name = field["name"].as_str().ok_or(Error::Internal)?.to_owned();
        let label_key = if matches!(kind, Some("confirm" | "set_password" | "recover"))
            && name == "password"
        {
            "new_password"
        } else if kind == Some("current_password") && name == "password" {
            "current_password"
        } else if kind == Some("signup") && name == "username" && context["email_login"] == true {
            "display_name"
        } else {
            &name
        };
        let label = field["label"].as_str();
        let translated = if !generic
            && !account
            && let Some(roles) = context.get("editorial")
        {
            labels::editorial_label(&name, label, english, |role| roles[role] == name)
        } else {
            labels::label_for(label_key, label, english, generic)
        };
        field["label"] = translated.into();
        let secret = field["widget"] == "password"
            || matches!(name.as_str(), "password" | "password_confirm" | "token");
        if secret || field["write_only"] == true {
            // A boolean with a secret-looking alias still needs its typed
            // choices. Its current and submitted values are stripped below.
            if secret && !(field["write_only"] == true && field["widget"] == "tristate") {
                field["widget"] = "password".into();
            }
            field["initial"] = Value::Null;
            field["value"] = Value::Null;
            let metadata = field.as_object_mut().ok_or(Error::Internal)?;
            metadata.remove("blank_name");
            metadata.remove("blank_mode");
            // Only an opted-in resource intake control can be repeated,
            // from this rejected submission. Never fall back to initial.
            if !secret
                && !account
                && metadata.remove("redisplay_input") == Some(Value::Bool(true))
                && rejected
                && let Some(Value::String(value)) = submitted.and_then(|data| data.get(&name))
            {
                safe_values.insert(name, Value::String(value.clone()));
            }
            continue;
        }

        let widget = field["widget"].as_str().unwrap_or("text");
        if let Some(blank) = field["blank_name"].as_str() {
            if blank != format!("{name}:blank")
                || field["nullable"] == false
                || !matches!(widget, "text" | "textarea")
            {
                return Err(Error::Schema("invalid blank field selector".into()));
            }
            let initial = if field["blank_mode"] == "empty" {
                "empty"
            } else {
                "null"
            };
            let mode = submitted
                .and_then(|values| values.get(blank))
                .and_then(Value::as_str)
                .filter(|mode| matches!(*mode, "null" | "empty"))
                .unwrap_or(initial);
            safe_values.insert(blank.to_owned(), mode.into());
        }

        // Missing optional inputs keep their original values on redisplay.
        // A binary checkbox is omitted when the user unchecks it.
        let nullable =
            field["nullable"] == true || widget == "tristate" || field["blank_name"].is_string();
        let value = match submitted {
            Some(values) if widget == "checkbox" || (!nullable && field["defaulted"] != true) => {
                values.get(&name).unwrap_or(&Value::Null)
            }
            Some(values) => values.get(&name).unwrap_or(&field["initial"]),
            None => &field["initial"],
        };
        let value = match widget {
            "tristate" => tristate(value),
            "checkbox" => {
                Value::Bool(value == true || matches!(value.as_str(), Some("on" | "1" | "true")))
            }
            _ => value.clone(),
        };
        safe_values.insert(name, value);
    }
    // This also applies when the project replaces fields.html.
    form["values"] = Value::Object(safe_values);
    if form.get("inlines").is_some_and(|groups| !groups.is_null()) {
        inline::bind(&mut form, rejected)?;
    }
    Ok(form)
}

#[cfg(test)]
mod tests;
