//! A child row uses the same field binder as a standalone form. Keep its
//! input names local until rendering so the secret and blank rules still
//! recognize them. Never pass the submitted map to an override unchanged.
use super::{Error, Result, Value, bind_controls, json};

// New rows are opt-in. Even a defaulted checkbox must start blank. The
// server checks required values once the user supplies data for this row.
fn blank_fields(fields: &mut [Value], english: bool) {
    for field in fields {
        field["initial"] = Value::Null;
        if field["required"] == true {
            field["conditional_required"] = true.into();
            field["required"] = false.into();
        }
        if field["blank_name"].is_string() {
            field["blank_mode"] = "null".into();
        }
        if field["widget"] == "select"
            && field["multiple"] != true
            && let Some(options) = field["options"].as_array_mut()
            && !options.iter().any(|option| option["value"] == "")
        {
            let label = super::labels::label_for("undecided", None, english, false);
            options.insert(0, json!({"value":"","label":label}));
        }
    }
}

pub(super) fn bind(form: &mut Value, rejected: bool) -> Result<()> {
    let language = form["lang"].clone();
    let mut summary = Vec::new();
    for group in form["inlines"].as_array_mut().ok_or(Error::Internal)? {
        let name = group["name"].as_str().ok_or(Error::Internal)?.to_owned();
        let label = group["label"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&name)
            .to_owned();
        let prefix = if group["formset"] == true {
            ""
        } else {
            "inline."
        };
        let scope = group["translation_scope"].clone();
        let mut has_new = false;
        let rows = group["rows"].as_array_mut().ok_or(Error::Internal)?;
        rows.retain(|row| {
            row["can_delete"] == true
                || row["unavailable"] == true
                || row["fields"]
                    .as_array()
                    .is_some_and(|fields| !fields.is_empty())
        });
        for row in rows {
            let index = row["index"].as_u64().ok_or(Error::Internal)?;
            let number = index.checked_add(1).ok_or(Error::Internal)?;
            let anchor = format!("{prefix}{name}.{index}");
            let new = row["id"].is_null() && row["unavailable"] != true;
            has_new |= new;
            let mut local = json!({
                "lang":language, "generic":true, "kind": if new { "add" } else { "change" },
                "fields":row["fields"], "values":row["values"],
            });
            if new {
                blank_fields(
                    local["fields"].as_array_mut().ok_or(Error::Internal)?,
                    language == "en",
                );
            }
            let mut safe = bind_controls(&local, rejected)?;
            safe["index"] = index.into();
            safe["number"] = number.into();
            safe["anchor"] = anchor.clone().into();
            safe["id"] = row["id"].clone();
            safe["unavailable"] = (row["unavailable"] == true).into();
            if !new {
                safe["version"] = row["version"].clone();
                if row["can_delete"] == true {
                    safe["can_delete"] = true.into();
                    safe["deleting"] = (row["deleting"] == true).into();
                }
            }
            let fields = safe["fields"].as_array().ok_or(Error::Internal)?;
            let mut errors = Vec::new();
            for error in row["errors"].as_array().into_iter().flatten() {
                let key = error["path"][0].as_str();
                let field = key.and_then(|name| {
                    fields
                        .iter()
                        .find(|f| f["name"] == name || f["blank_name"] == name)
                });
                let mut issue = json!({"code":error["code"], "path":[]});
                let mut path = anchor.clone();
                let mut target = anchor.clone();
                if let Some(field) = field {
                    let name = field["name"].as_str().ok_or(Error::Internal)?;
                    let blank = field["blank_name"] == error["path"][0];
                    target = format!("field-{anchor}.{name}{}", if blank { "-blank" } else { "" });
                    issue["path"] = json!([key]);
                    path.push('.');
                    path.push_str(key.ok_or(Error::Internal)?);
                    // A secret error can identify its control and code, but
                    // never retain submitted text in messages or parameters.
                    if field["widget"] != "password" && field["write_only"] != true {
                        issue["path"] = error["path"].clone();
                        if let Some(parts) = issue["path"].as_array() {
                            for part in parts.iter().skip(1) {
                                path.push('.');
                                if let Some(key) = part.as_str() {
                                    path.push_str(key);
                                } else {
                                    path.push_str(&part.to_string());
                                }
                            }
                        }
                        issue["message"] = error["message"].clone();
                        if let Some(message) = error["params"]["message"].as_str() {
                            issue["params"]["message"] = message.into();
                        }
                        for param in ["min", "max"] {
                            let value = &error["params"][param];
                            if value.is_number()
                                || value.as_str().is_some_and(|s| s.parse::<i64>().is_ok())
                            {
                                issue["params"][param] = value.clone();
                            }
                        }
                    }
                }
                // This error also appears outside the child's template block
                // in the top-level summary. Keep the server-selected scope.
                if scope.is_string() {
                    issue["translation_scope"] = scope.clone();
                }
                summary.push(json!({
                    "path":path, "anchor":target, "group":label, "number":number,
                    "field":field.map(|f| &f["label"]), "field_name":field.map(|f| &f["name"]), "issue":issue,
                }));
                errors.push(issue);
            }
            safe["errors"] = errors.into();
            *row = safe;
        }
        group["label"] = label.into();
        group["has_new"] = has_new.into();
    }
    form["inline_issues"] = summary.into();
    Ok(())
}

#[cfg(test)]
mod tests;
