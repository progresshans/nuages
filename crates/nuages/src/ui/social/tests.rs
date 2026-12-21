use super::super::Renderer;
use super::{Result, Value, json};
use std::collections::BTreeMap;

fn social(action: &str) -> Value {
    json!({
        "lang":"en", "csrf":"local-token", "generic":true,
        "urls":{"login":"/login/", "methods":"/methods/"},
        "provider":{"label":"Example","slug":"example","login_prefix":"","start":"/start/"},
        "pending":{"action":action, "login":"<user>", "ticket":"pending-ticket",
                   "username":"suggested", "email":"name@example.test"},
        "confirm":"/confirm/", "unlink":"/unlink/"
    })
}

fn render(renderer: &Renderer, page: &str, ctx: &Value) -> Result<String> {
    Ok(renderer.render(page, ctx)?.replace("&#x2f;", "/"))
}

#[test]
fn login_distinguishes_enabled_signup_and_recovery_from_link_only() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = json!({
        "lang":"en", "kind":"login", "urls":{}, "action":"/login/", "csrf":"local-token",
        "social_providers":[{"label":"Example","start":"/start/"}]
    });
    let login = render(&renderer, "form.html", &ctx)?;
    assert!(login.contains("Sign in with Example"));
    ctx["social_providers"][0]["signup"] = true.into();
    ctx["urls"]["recover"] = "/recover/".into();
    let join = render(&renderer, "form.html", &ctx)?;
    assert!(join.contains("Continue with Example"));
    assert!(join.contains(r#"href="/recover/""#));
    assert!(join.contains(r#"name="action" value="login""#));
    Ok(())
}

#[test]
fn signup_uses_the_hint_once_then_binds_only_declared_fields() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = social("signup");
    ctx["fields"] = json!([
        {"name":"city","required":true,"label":"City"},
        {"name":"invite","widget":"password","write_only":true,"initial":"private-code"}
    ]);
    let page = render(&renderer, "social.html", &ctx)?;
    for expected in [
        r#"action="/confirm/""#,
        r#"name="csrf" value="local-token""#,
        r#"name="action" value="signup""#,
        r#"name="ticket" value="pending-ticket""#,
        r#"name="username""#,
        r#"value="suggested""#,
        "name@example.test",
        "&lt;user&gt;",
    ] {
        assert!(page.contains(expected));
    }
    assert!(!page.contains("private-") && !page.contains(r#"name="email""#));
    ctx["values"] =
        json!({"username":"", "city":"<City>", "invite":"private-value","staff":"private-role"});
    ctx["errors"] = json!([{"path":["username"],"code":"required"}]);
    let retry = render(&renderer, "social.html", &ctx)?;
    assert!(retry.contains(r##"href="#field-username""##));
    assert!(retry.contains(r#"value="&lt;City&gt;""#));
    assert!(!retry.contains("private-") && !retry.contains("suggested"));
    Ok(())
}

#[test]
fn requesting_verification_and_verifying_the_link_use_separate_proofs() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = social("email");
    let page = render(&renderer, "social.html", &ctx)?;
    assert!(page.contains(r#"name="action" value="email""#));
    assert!(page.contains(r#"name="email""#) && page.contains(r#"value="name@example.test""#));
    ctx["sent"] = true.into();
    let sent = render(&renderer, "social.html", &ctx)?;
    assert!(sent.contains(r#"role="status""#));
    assert!(
        !sent.contains("<form")
            && !sent.contains("pending-ticket")
            && !sent.contains("name@example.test")
    );
    ctx["sent"] = false.into();
    ctx["verify_url"] = "/verify/".into();
    ctx["verification_token"] = "proof".into();
    let verify = render(&renderer, "social.html", &ctx)?;
    assert!(verify.contains(r#"method="post" action="/verify/""#));
    assert!(verify.contains(r#"name="token" value="proof""#) && verify.contains("local-token"));
    assert!(!verify.contains("pending-ticket") && !verify.contains(r#"name="email""#));
    Ok(())
}

#[test]
fn existing_accounts_require_sign_in_and_explicit_connection() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = social("connect");
    let page = render(&renderer, "social.html", &ctx)?;
    assert!(page.contains(r#"href="/login/""#));
    for hidden in [
        "<form",
        "pending-ticket",
        "&lt;user&gt;",
        "name@example.test",
        "suggested",
    ] {
        assert!(!page.contains(hidden));
    }
    ctx["user"] = json!({"username":"local"});
    for action in ["connect", "reauth"] {
        ctx["pending"]["action"] = action.into();
        let page = render(&renderer, "social.html", &ctx)?;
        assert!(page.contains(&format!(r#"name="action" value="{action}""#)));
        assert!(page.contains("pending-ticket") && page.contains("&lt;user&gt;"));
        assert!(!page.contains(r#"name="password""#));
    }
    ctx["pending"]["action"] = "link".into();
    assert!(render(&renderer, "social.html", &ctx)?.contains(r#"autocomplete="current-password""#));
    ctx["passwordless"] = true.into();
    let locked = render(&renderer, "social.html", &ctx)?;
    assert!(locked.contains(r#"href="/methods/""#));
    assert!(!locked.contains("pending-ticket"));
    ctx["recent"] = true.into();
    let page = render(&renderer, "social.html", &ctx)?;
    assert!(page.contains("pending-ticket") && !page.contains(r#"name="password""#));
    ctx["pending"] = Value::Null;
    ctx["linked"] = true.into();
    assert!(render(&renderer, "social.html", &ctx)?.contains(r#"action="/unlink/""#));
    ctx["can_unlink"] = false.into();
    assert!(!render(&renderer, "social.html", &ctx)?.contains(r#"action="/unlink/""#));
    Ok(())
}

#[test]
fn methods_offer_only_the_controls_for_the_current_proof() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = json!({
        "lang":"ko","user":{"username":"member"},"csrf":"local-token","min_password":19,
        "urls":{"methods":"/methods/","set_password":"/password/","recovery_key":"/key/"},
        "methods":{"has_password":false, "recent":false, "has_recovery_key":true,
            "providers":[{"label":"Example","linked":true,"can_unlink":false,"start":"/start/","settings":"/link/"}]}
    });
    let page = render(&renderer, "methods.html", &ctx)?;
    assert!(
        page.contains(r#"action="/start/""#) && page.contains(r#"name="action" value="reauth""#)
    );
    assert!(!page.contains(r#"action="/key/""#) && !page.contains(r#"name="password""#));
    ctx["methods"]["recent"] = true.into();
    let fresh = render(&renderer, "methods.html", &ctx)?;
    assert!(fresh.contains(r#"action="/password/""#) && fresh.contains("19자"));
    assert!(fresh.contains(r#"name="password_confirm""#));
    let issue = fresh
        .split_once(r#"action="/key/""#)
        .unwrap()
        .1
        .split_once("</form>")
        .unwrap()
        .0;
    assert!(issue.contains("local-token") && !issue.contains(r#"name="password""#));
    ctx["recovery_key"] = "one-time-key".into();
    let issued = render(&renderer, "methods.html", &ctx)?;
    assert_eq!(issued.matches("one-time-key").count(), 1);
    assert!(!issued.contains(r#"action="/key/""#));
    ctx["methods"]["has_password"] = true.into();
    ctx["errors"] = json!([{"path":["password"],"code":"invalid_value"}]);
    let retry = render(&renderer, "methods.html", &ctx)?;
    assert!(retry.contains(r#"autocomplete="current-password""#));
    assert!(!retry.contains("one-time-key") && !retry.contains("password_confirm"));
    Ok(())
}

#[test]
fn recovery_never_repopulates_the_key_or_password_even_in_an_override() -> Result<()> {
    let ctx = json!({
        "urls":{"recover":"/recover/","login":"/login/"},"csrf":"local-token",
        "recovery_key":"private-input","values":{"recovery_key":"private-key","password":"private-password","password_confirm":"private-confirm"},
        "errors":[{"path":["recovery_key"],"code":"invalid_value"}]
    });
    let page = render(&Renderer::new(&BTreeMap::new())?, "recover.html", &ctx)?;
    assert!(page.contains(r#"action="/recover/""#) && page.contains("local-token"));
    assert!(page.contains(r#"name="recovery_key""#) && page.contains(r#"aria-invalid="true""#));
    assert!(page.contains(r#"name="password_confirm""#) && !page.contains("private-"));
    let custom = Renderer::new(&BTreeMap::from([(
        "recover.html".into(),
        "{{ recovery_key }} {{ values.recovery_key }} {{ values.password }} {{ values.password_confirm }}".into(),
    )]))?;
    assert!(!render(&custom, "recover.html", &ctx)?.contains("private-"));
    Ok(())
}
