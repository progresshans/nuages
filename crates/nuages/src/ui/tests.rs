use super::*;

#[test]
fn template_numbers_keep_their_type_or_exact_digits() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::from([(
        "amounts.html".into(),
        "{{ page + 1 }} {{ items[0].version }} {{ rate * 2 }} {{ exact }} {{ huge }}".into(),
    )]))?;
    let input: Value = serde_json::from_str(
        r#"{"page":2,"items":[{"version":9007199254740991}],"rate":1.25,"exact":0.123456789012345678901,"huge":18446744073709551616}"#,
    )?;
    assert_eq!(
        renderer.render("amounts.html", &input)?,
        "3 9007199254740991 2.5 0.123456789012345678901 18446744073709551616"
    );
    Ok(())
}

#[test]
fn translated_form_keeps_error_paths_and_safe_values() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = json!({
        "urls": {}, "action": "/prefix/save/", "csrf": "csrf-value", "kind": "edit", "version": 3,
        "fields": [
            {"name":"title","required":true},
            {"name":"colors","label":"Colors","widget":"select","multiple":true,
             "options":[{"value":"blue","label":"Blue"}]},
            {"name":"body","widget":"textarea"}
        ],
        "values": {"title":"A\" <B>", "body":"</textarea><script>oops</script>", "colors":["blue"]},
        "errors":[{"path":["colors",0],"code":"invalid_value"},{"path":[],"code":"stale_version"}]
    });
    for (lang, message) in [
        ("ko", "올바른 값을 입력하세요."),
        ("en", "Enter a valid value."),
    ] {
        ctx["lang"] = lang.into();
        let html = renderer.render("form.html", &ctx)?;
        assert!(html.contains(message));
        assert!(html.contains(r#"data-code="invalid_value" data-path="colors.0""#));
        assert!(html.contains(r##"href="#field-colors""##));
        assert!(html.contains(r#"aria-describedby="field-colors-info""#));
        assert!(html.contains(r#"value="blue" selected"#));
        assert!(html.contains(r#"name="version" value="3""#));
        assert!(html.contains("A&quot; &lt;B&gt;"));
        assert!(!html.contains("<script>"));
    }
    Ok(())
}

#[test]
fn form_override_cannot_redisplay_undeclared_or_secret_values() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::from([(
        "fields.html".into(),
        "{{ values.username }} {{ values.password }} {{ values.password_confirm }} {{ values.token }} {{ values.staff }}".into(),
    )]))?;
    let html = renderer.render(
        "form.html",
        &json!({
            "kind":"signup", "action":"/signup/", "urls":{}, "csrf":"csrf-value",
            "values":{"username":"<writer>", "password":"secret-a","password_confirm":"secret-b",
                      "token":"secret-c","staff":"secret-d"}
        }),
    )?;
    assert!(html.contains("&lt;writer&gt;"));
    assert!(!html.contains("secret-"));
    Ok(())
}

#[test]
fn absent_checkbox_is_not_restored_after_submission() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = json!({
        "kind":"edit", "action":"/tags/1/", "urls":{}, "csrf":"token",
        "fields":[{"name":"visible", "widget":"checkbox", "initial":true}]
    });
    assert!(renderer.render("form.html", &ctx)?.contains(" checked"));
    ctx["values"] = json!({});
    assert!(!renderer.render("form.html", &ctx)?.contains(" checked"));
    Ok(())
}

#[test]
fn overrides_always_escape_and_bad_templates_fail_at_setup() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::from([(
        "custom".into(),
        "{% extends 'base.html' %}{% block main %}{{ title }}{% endblock %}".into(),
    )]))?;
    let html = renderer.render(
        "custom",
        &json!({"urls":{}, "title":"<img onerror=alert(1)>"}),
    )?;
    assert!(html.contains("&lt;img onerror=alert(1)&gt;"));
    assert!(matches!(
        Renderer::new(&BTreeMap::from([("bad.html".into(), "{{".into())])),
        Err(Error::Schema(_))
    ));
    Ok(())
}

#[test]
fn approval_forms_keep_revisions_and_csrf_per_action() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let html = renderer.render("admin.html", &json!({
        "urls":{"admin":"/admin/","bulk":"/admin/bulk/"}, "csrf":"csrf-value",
        "generic":false, "publishing":true, "action_label":"publish",
        "editorial":{"heading":"title","byline":"author","status":"published"},
        "columns":[{"name":"title"},{"name":"author"},{"name":"published"}],
        "records":[
            {"key":"7","revision":4,"selectable":true,"links":{"detail":"/7/"},"actions":[{"url":"/7/publish/","publishing":true}],
             "fields":[{"name":"title","value":"<draft>"},{"name":"author","value":{"username":"writer"}},{"name":"published","value":false}]},
            {"key":"2","revision":5,"selectable":false,"links":{"detail":"/2/"},"actions":[],
             "fields":[{"name":"title","value":"Public"},{"name":"published","value":true}]}
        ]
    }))?;
    assert!(html.contains(r#"name="selected" value="7:4""#));
    assert!(!html.contains("2:5"));
    assert!(html.contains(r#"name="version" value="4""#));
    assert_eq!(html.matches(r#"name="csrf" value="csrf-value""#).count(), 2);
    assert!(html.contains("&lt;draft&gt;") && !html.contains("<draft>"));
    assert!(html.contains("writer") && html.contains("게시됨"));
    assert!(html.contains("게시 승인") && html.contains("선택한 초안 게시"));
    Ok(())
}

#[test]
fn generated_links_do_not_leave_app_origin() {
    for link in [
        "javascript:alert(1)",
        "//outside.invalid/",
        "/\\outside.invalid/",
        "/\n/outside.invalid/",
    ] {
        assert!(local_url(link).is_err());
    }
    assert!(local_url("/prefix/blog/?q=blue&page=2").is_ok());
}

#[test]
fn account_policy_controls_confirmation_and_password_help() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let html = renderer.render(
        "form.html",
        &json!({
            "urls": {}, "kind": "signup", "action": "/join/", "csrf": "csrf-value",
            "confirmation_required": false, "min_password": 23, "lang": "en", "generic": true
        }),
    )?;
    assert!(html.contains(r#"name="password""#));
    assert!(!html.contains("password_confirm"));
    assert!(html.contains("Username") && html.contains("Password"));
    assert!(html.contains("23 characters"));
    Ok(())
}

#[cfg(all(feature = "google", feature = "microsoft"))]
#[test]
fn social_logins_submit_only_the_selected_action_and_show_the_pending_identity() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = json!({
        "urls":{}, "kind":"login", "lang":"en", "action":"/auth/login/", "csrf":"local-token",
        "social_providers":[
            {"slug":"google","label":"Google","settings":"/google/","start":"/google/start/","login_prefix":""},
            {"slug":"microsoft","label":"Microsoft","settings":"/microsoft/","start":"/microsoft/start/","login_prefix":""}
        ]
    });
    let login = renderer.render("form.html", &ctx)?.replace("&#x2f;", "/");
    for name in ["google", "microsoft"] {
        let start = format!(r#"action="/{name}/start/""#);
        let form = login
            .split_once(&start)
            .unwrap()
            .1
            .split_once("</form>")
            .unwrap()
            .0;
        assert!(form.contains(r#"name="action" value="login""#));
        assert!(form.contains(r#"name="csrf" value="local-token""#));
        assert!(!form.contains("password"));
    }
    ctx["user"] = json!({"username":"local"});
    ctx["provider"] = ctx["social_providers"][1].clone();
    ctx["lang"] = "ko".into();
    ctx["pending"] = json!({"action":"link","ticket":"one-use","login":"<display name>"});
    ctx["confirm"] = "/microsoft/confirm/".into();
    let page = renderer
        .render("microsoft.html", &ctx)?
        .replace("&#x2f;", "/");
    for path in ["/google/", "/microsoft/"] {
        assert!(page.contains(&format!(r#"href="{path}""#)));
    }
    assert!(page.contains("Microsoft 계정 연결"));
    assert!(page.contains("&lt;display name&gt;") && !page.contains("<display name>"));
    assert!(!page.contains("@&lt;"));
    assert!(page.contains(r#"action="/microsoft/confirm/""#));
    assert!(page.contains(r#"name="ticket" value="one-use""#));
    assert!(page.contains(r#"autocomplete="current-password""#));
    Ok(())
}

#[test]
fn compiled_social_pages_inherit_shared_overrides_or_extend_the_original() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::from([(
        "social.html".into(),
        "shared {{ provider.label }}".into(),
    )]))?;
    for (name, enabled) in [
        ("github.html", cfg!(feature = "github")),
        ("google.html", cfg!(feature = "google")),
        ("microsoft.html", cfg!(feature = "microsoft")),
    ] {
        let builtin = format!("nuages/{name}");
        if !enabled {
            assert!(renderer.check(&builtin).is_err());
            continue;
        }
        let ctx = json!({
            "urls":{}, "provider":{"label":"Example","slug":"example","start":"/start/"},
            "authorization_url":"https://provider.invalid/"
        });
        assert_eq!(renderer.render(name, &ctx)?, "shared Example");
        let site = Renderer::new(&BTreeMap::from([(
            name.into(),
            format!(r#"{{% extends "{builtin}" %}}{{% block head %}}custom{{% endblock %}}"#),
        )]))?;
        let page = site.render(name, &ctx)?;
        assert!(page.contains("custom") && page.contains("Example"));
    }
    Ok(())
}

#[test]
fn nullable_fields_and_application_labels_survive_translation() -> Result<()> {
    let view = bind_form(&json!({
        "lang":"en", "kind":"change", "fields":[
            {"name":"title","label":"제목"},
            {"name":"content","label":"Editorial copy"},
            {"name":"review_note","initial":null}
        ]
    }))?;
    assert_eq!(view["fields"][0]["label"], "Title");
    assert_eq!(view["fields"][1]["label"], "Editorial copy");
    assert!(view["values"]["review_note"].is_null());
    Ok(())
}

#[test]
fn admin_uses_only_configured_columns_and_keeps_actions_independent() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let html = renderer.render("admin.html", &json!({
        "lang":"en", "generic":true, "urls":{"admin":"/catalog/","bulk":"/catalog/bulk/"},
        "filter_name":"available", "filter_value":"false", "searchable":false,
        "publishing":false, "action_label":"Archive <stock> & wait",
        "results":[{"id":"1","code":"stale_version"},{"id":"2","code":"completed"}],
        "columns":[{"name":"owner","label":"Contact"},{"name":"available","label":"In stock"},{"name":"slug","label":"Code"}],
        "records":[
            {"key":"1","revision":2,"selectable":true,"links":{"edit":"/catalog/1/edit/"},"actions":[],
             "record":{"title":"hidden-title","edit_url":"/hidden-url","author":{"username":"hidden-name"}}, "caption":"hidden-label",
             "fields":[
               {"name":"slug","value":"apple&pear"},
               {"name":"owner","value":{"username":"<guest>","secret":"hidden-secret"}},
               {"name":"title","value":"hidden-column"},
               {"name":"available","value":false}
             ]},
            {"key":"2","revision":9,"selectable":false,"links":{},"actions":[{"url":"/catalog/2/archive/","label":"Archive <stock> & wait"}],
             "fields":[{"name":"slug","value":"second"}]}
        ]
    }))?;
    assert!(!html.contains("hidden-"));
    assert!(html.contains(r#"name="available""#) && html.contains(r#"value="false" selected"#));
    assert!(!html.contains(r#"name="q""#) && !html.contains(r#"name="published""#));
    let row = html.split_once("<tbody>").unwrap().1;
    let owner = row.find("&lt;guest&gt;").unwrap();
    let flag = row.find(">No<").unwrap();
    let slug = row.find("apple&amp;pear").unwrap();
    assert!(owner < flag && flag < slug);
    assert!(html.contains(r#"name="selected" value="1:2""#));
    assert!(!html.contains("2:9"));
    assert!(html.contains(r#"name="version" value="9""#));
    assert!(html.contains("Archive &lt;stock&gt; &amp; wait"));
    assert!(!html.contains("<stock>"));
    assert!(html.contains("Completed") && html.contains("View latest record"));
    assert!(!html.contains("Publish") && !html.contains("draft"));
    Ok(())
}

#[test]
fn generic_list_and_detail_escape_supplied_fields_without_repeating_the_heading() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let item = json!({
        "caption":"<Cloud>", "links":{"detail":"/tags/8/"}, "actions":[], "media":{},
        "fields":[{"name":"name","label":"Name","value":"<Cloud>","heading":true},
                          {"name":"slug","label":"Slug <code>","value":"rain & sun"},
                          {"name":"active","label":"Active","value":true}],
        "record":{"content":"unconfigured text", "author":{"username":"unconfigured user"}}
    });
    let mut context = item.clone();
    context.as_object_mut().unwrap().extend([
        ("lang".into(), json!("en")),
        ("generic".into(), json!(true)),
        ("urls".into(), json!({"list":"/tags/"})),
        ("records".into(), json!([item])),
    ]);
    for name in ["list.html", "detail.html"] {
        let html = renderer.render(name, &context)?;
        let main = html.split_once("<main").unwrap().1;
        assert_eq!(main.matches("&lt;Cloud&gt;").count(), 1);
        assert!(main.contains("Slug &lt;code&gt;") && main.contains("rain &amp; sun"));
        assert!(main.contains(">Yes<"));
        assert!(!html.contains("unconfigured"));
        assert!(!html.contains("role=\"search\""));
    }
    Ok(())
}

#[test]
fn generic_field_names_and_action_slugs_are_not_translation_keys() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut view = json!({
        "generic":true, "publishing":false, "lang":"ko", "urls":{"list":"/catalog/"},
        "search_name":"title", "searchable":true, "filter_name":"publish",
        "records":[], "csrf":"csrf-value", "kind":"change", "action":"/catalog/2/edit/",
        "fields":[{"name":"publish","widget":"checkbox"}],
        "errors":[{"path":["publish"],"code":"invalid_value"}],
        "article":{"id":"2","version":3, "display_label":"Sample",
            "action_url":"/catalog/2/resolve/", "cover_url":"/catalog/2/cover/"}
    });
    let list = renderer.render("list.html", &view)?;
    assert!(list.contains(r#"name="publish""#));
    assert!(list.contains("아직 항목이 없습니다"));
    assert!(!list.contains("제목으로 검색") && !list.contains("게시"));
    let edit = renderer.render("form.html", &view)?;
    assert!(edit.contains("이미지 첨부") && !edit.contains("글 수정"));
    assert!(edit.contains("publish") && !edit.contains("게시"));
    // The record's own fields cannot add links to the structured form.
    view["record"] = json!({"id":"2","cover_url":"/catalog/2/untrusted/"});
    view["links"] = json!({"cover":"/catalog/2/authorized-upload/"});
    view["revision"] = json!(3);
    let form = renderer.render("form.html", &view)?;
    assert!(form.contains("authorized-upload") && !form.contains("untrusted"));
    view["errors"] = json!([]);
    view["links"] = json!({});
    view["media"] = json!({});
    view["actions"] = json!([{"url":"/catalog/2/resolve/", "label":""}]);
    let detail = renderer.render("detail.html", &view)?;
    assert!(detail.contains("실행"));
    assert!(!detail.contains("게시"));
    // A supplied slug is literal, even when it collides with an internal key.
    view["actions"][0]["label"] = "publish".into();
    let named = renderer.render("detail.html", &view)?;
    assert!(named.contains("publish") && !named.contains("게시"));
    Ok(())
}

#[test]
fn editorial_layout_keeps_the_resource_action_when_it_is_not_publishing() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let html = renderer.render(
        "detail.html",
        &json!({
            "generic":false, "publishing":false, "links":{}, "media":{},
            "editorial":{"heading":"title","status":"published"}, "caption":"Story",
            "urls":{}, "csrf":"csrf-value",
            "record":{"id":"4", "title":"Story","published":false},
            "actions":[{"label":"보관 <완료>", "url":"/4/archive/"}]
        }),
    )?;
    assert!(html.contains("초안") && html.contains("보관 &lt;완료&gt;"));
    assert!(!html.contains("게시 승인"));
    Ok(())
}

#[test]
fn optional_booleans_keep_all_three_states_on_edit_and_retry() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = json!({
        "kind":"edit","generic":true,"urls":{},"action":"/events/1/","csrf":"token",
        "fields":[
            {"name":"approved","widget":"tristate","nullable":true,"initial":false},
            {"name":"seats","widget":"text","nullable":true,"initial":"0"}
        ]
    });
    for (initial, expected) in [(json!(false), "0"), (json!(true), "1"), (Value::Null, "")] {
        ctx["fields"][0]["initial"] = initial;
        let html = renderer.render("form.html", &ctx)?;
        assert!(html.contains(&format!(r#"value="{expected}" selected"#)));
        assert_eq!(html.matches(" selected").count(), 1);
    }
    ctx["fields"][0]["initial"] = true.into();
    ctx["errors"] = json!([{"path":["seats"],"code":"invalid_value"}]);
    for (submitted, expected) in [
        ("0", "0"),
        ("1", "1"),
        ("", ""),
        ("false", "0"),
        ("true", "1"),
    ] {
        ctx["values"] = json!({"approved":submitted,"seats":"oops"});
        let html = renderer.render("form.html", &ctx)?;
        assert!(html.contains(&format!(r#"value="{expected}" selected"#)));
        assert!(html.contains(r#"value="oops""#));
    }
    ctx["values"] = json!({});
    let bound = bind_form(&ctx)?;
    assert_eq!(bound["values"]["approved"], "1");
    assert_eq!(bound["values"]["seats"], "0");
    Ok(())
}

#[test]
fn blank_selectors_keep_valid_choices_and_link_to_the_failing_control() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = json!({
        "kind":"change","lang":"en","generic":true,"urls":{},"action":"/staff/1/","csrf":"token",
        "fields":[
            {"name":"note","label":"Note","widget":"textarea","nullable":true,
             "blank_name":"note:blank","blank_mode":"null","initial":null},
            {"name":"alias","widget":"text","nullable":true,
             "blank_name":"alias:blank","blank_mode":"empty","initial":""}
        ]
    });
    let bound = bind_form(&ctx)?;
    assert_eq!(bound["values"]["note:blank"], "null");
    assert_eq!(bound["values"]["alias:blank"], "empty");
    ctx["values"] = json!({
        "note":"<keep>","note:blank":"empty","alias":"","alias:blank":"null","unknown:blank":"empty"
    });
    let bound = bind_form(&ctx)?;
    assert_eq!(bound["values"]["note:blank"], "empty");
    assert_eq!(bound["values"]["alias:blank"], "null");
    assert!(bound["values"].get("unknown:blank").is_none());
    ctx["values"]["alias:blank"] = "invalid-marker".into();
    ctx["errors"] = json!([{"path":["alias:blank"],"code":"invalid_value"}]);
    let html = renderer.render("form.html", &ctx)?;
    assert!(!html.contains("invalid-marker"));
    assert!(html.contains("&lt;keep&gt;"));
    assert!(html.contains(r#"name="alias:blank""#));
    assert!(html.contains(r##"href="#field-alias-blank""##));
    assert!(html.contains(r#"for="field-alias-blank""#));
    assert!(html.contains(r#"aria-describedby="field-alias-blank-info""#));
    assert!(html.contains(r#"aria-invalid="true""#));
    assert_eq!(bind_form(&ctx)?["values"]["alias:blank"], "empty");
    Ok(())
}

#[test]
fn write_only_optional_controls_do_not_echo_secrets_or_blank_metadata() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut ctx = json!({
        "kind":"change","generic":true,"urls":{},"action":"/staff/1/","csrf":"csrf-value",
        "fields":[
            {"name":"private_flag","widget":"tristate","nullable":true,"write_only":true,"initial":true,"keep_if_blank":true},
            {"name":"password","widget":"tristate","write_only":true,"required":true,"initial":false},
            {"name":"token","widget":"text","nullable":true,"initial":"stored-marker",
             "blank_name":"token:blank","blank_mode":"empty"}
        ],
        "values":{"private_flag":"1","password":"0","token":"submitted-marker","token:blank":"empty"}
    });
    let bound = bind_form(&ctx)?;
    assert!(bound["values"].as_object().unwrap().is_empty());
    assert!(!bound.to_string().contains("marker"));
    assert_eq!(bound["fields"][1]["widget"], "tristate");
    assert!(bound["fields"][2].get("blank_name").is_none());
    assert!(bound["fields"][2].get("blank_mode").is_none());
    let edit = renderer.render("form.html", &ctx)?;
    assert!(edit.contains("기존 값 유지"));
    for option in [r#"value="1" selected"#, r#"value="0" selected"#] {
        assert!(!edit.contains(option));
    }
    ctx["kind"] = "add".into();
    let create = renderer.render("form.html", &ctx)?;
    assert!(create.contains("미결정"));
    assert!(!create.contains("기존 값 유지"));
    Ok(())
}
