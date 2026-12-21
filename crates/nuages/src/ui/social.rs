//! Prepare the same field descriptors for the built-in pages and their
//! overrides. Session checks and the available actions belong to the server.
use super::{Error, Result, Value, account_fields, bind_form, json};

pub(super) fn bind(page: &str, context: &Value) -> Result<Value> {
    let mut view = context.clone();
    let extra = view["fields"].take();
    view["fields"] = json!([]);
    // Only the successful issue response carries a key. In particular, a
    // failed recovery POST must never prefill it or pass it to an override.
    if page != "methods.html"
        || view["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty())
        || view["recovery_key"].as_str().is_none_or(str::is_empty)
    {
        view["recovery_key"] = Value::Null;
    }
    match page {
        "recover.html" => credentials(&mut view, "recover")?,
        "methods.html" => {
            let methods = &context["methods"];
            if methods["has_password"] == false
                && methods["recent"] == true
                && context["urls"]["set_password"].is_string()
            {
                credentials(&mut view, "set_password")?;
            } else if methods["has_password"] == true
                && view["recovery_key"].is_null()
                && context["urls"]["recovery_key"].is_string()
            {
                credentials(&mut view, "current_password")?;
            }
        }
        _ => {
            let step = step(context)?;
            view["social_step"] = step.into();
            match step {
                "signup" => {
                    let mut fields = vec![json!({
                        "name":"username", "required":true, "autocomplete":"username",
                        "defaulted":true, "initial":context["pending"]["username"]
                    })];
                    if let Value::Array(extras) = extra {
                        for field in extras {
                            let name = field["name"].as_str().ok_or(Error::Internal)?;
                            if matches!(
                                name,
                                "csrf"
                                    | "action"
                                    | "ticket"
                                    | "username"
                                    | "email"
                                    | "password"
                                    | "password_confirm"
                                    | "recovery_key"
                                    | "token"
                            ) {
                                return Err(Error::Schema("reserved social signup field".into()));
                            }
                            fields.push(field);
                        }
                    }
                    view["fields"] = Value::Array(fields);
                }
                "email" => {
                    view["fields"] = json!([{
                        "name":"email", "widget":"email", "required":true, "autocomplete":"email",
                        "defaulted":true, "initial":context["pending"]["email"]
                    }]);
                }
                "link" | "unlink" if context["passwordless"] != true => {
                    credentials(&mut view, "current_password")?;
                }
                "authenticate" | "verify" | "sent" | "authorize" | "locked" | "keep" => {
                    view["pending"] = Value::Null;
                }
                _ => {}
            }
        }
    }
    bind_form(&view)
}

fn credentials(view: &mut Value, kind: &str) -> Result<()> {
    view["kind"] = kind.into();
    view["fields"] = account_fields(kind, true, false)?;
    Ok(())
}

fn step(view: &Value) -> Result<&'static str> {
    if view["sent"] == true {
        return Ok("sent");
    }
    if view["verify_url"].is_string() && view["verification_token"].is_string() {
        return Ok("verify");
    }
    if view["authorization_url"].is_string() {
        return Ok("authorize");
    }
    let pending = &view["pending"];
    let step = match pending["action"].as_str() {
        Some("signup") => "signup",
        Some("email") => "email",
        Some("connect") if !view["user"].is_object() => "authenticate",
        Some("connect") => "connect",
        Some("reauth") => "reauth",
        Some("login") => "login",
        Some("link") => "link",
        None if pending.is_null() && view["linked"] == true && view["can_unlink"] == false => {
            "keep"
        }
        None if pending.is_null() && view["linked"] == true => "unlink",
        None if pending.is_null() => "start",
        _ => return Err(Error::Internal),
    };
    if matches!(step, "link" | "unlink" | "start")
        && view["passwordless"] == true
        && view["recent"] != true
    {
        return Ok("locked");
    }
    Ok(step)
}

#[cfg(test)]
mod tests;
