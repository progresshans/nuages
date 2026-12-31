use crate::{
    Result,
    ui::{Renderer, bind_form},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn draft() -> Value {
    let fields = json!([
        {"name":"title","initial":"Stored name","required":true,"widget":"text"},
        {"name":"published","initial":true,"widget":"checkbox"},
        {"name":"attending","widget":"tristate","nullable":true,"initial":true},
        {"name":"notes","widget":"textarea","nullable":true,"blank_name":"notes:blank","blank_mode":"null"},
        {"name":"entry","widget":"password","write_only":true,"initial":"private-initial"},
    ]);
    json!({
        "urls":{}, "kind":"change", "action":"/admin/events/4/change/", "version":7,
        "csrf":"csrf-token", "lang":"en", "generic":true, "fields":[
            {"name":"title","required":true,"initial":"Event"}
        ],
        "values":{"title":"Event", "inline.talks.0.entry":"private-flat"},
        "inlines":[{"name":"talks","label":"Talks <A>", "rows":[
            {"index":0,"id":"17","version":3, "fields":fields,
             "values":{"title":"<Unsaved>", "attending":"0","notes":"","notes:blank":"empty",
                       "entry":"private-input","unknown":"private-undeclared","version":"99"},
             "errors":[
                {"path":["title"],"code":"required"},
                {"path":["notes:blank"],"code":"invalid_value"},
                {"path":["entry"],"code":"invalid_value","message":"private-message","params":{"max":"private-limit"}},
                {"path":["private-field"],"code":"invalid_value","message":"private-detail"}
             ]},
            {"index":1,"id":null,"version":null,"fields":fields},
            {"index":2,"id":null,"version":null,"fields":fields,
             "values":{"title":"Second","attending":"1","published":"1"}}
        ]}]
    })
}

#[test]
fn field_messages_survive_only_on_public_inline_controls_and_translations_win() -> Result<()> {
    let renderer = Renderer::new(&BTreeMap::new())?;
    let mut data = draft();
    let errors = &mut data["inlines"][0]["rows"][0]["errors"];
    errors[0]["params"] = json!({"message":"Use pairs <only>"});
    errors[2]["params"]["message"] = "private-note".into();
    let page = renderer.render("form.html", &data)?;
    assert!(page.matches("Use pairs &lt;only&gt;").count() >= 2);
    assert!(!page.contains("private-"));
    let error = json!({"urls":{},"lang":"en","status":422,"code":"validation_failed",
        "errors":[{"path":["title"],"code":"pairs","message":"Translated explanation",
        "params":{"message":"Default explanation"}}]});
    let html = renderer.render("error.html", &error)?;
    assert!(html.contains("Translated explanation") && !html.contains("Default explanation"));
    Ok(())
}

#[test]
fn child_controls_preserve_local_values_identity_and_error_destinations() -> Result<()> {
    let context = draft();
    let html = Renderer::new(&BTreeMap::new())?.render("form.html", &context)?;
    assert_eq!(html.matches("<form ").count(), 1);
    assert_eq!(html.matches("name=\"csrf\"").count(), 1);
    assert!(html.contains("Talks &lt;A&gt;"));
    assert!(html.contains("name=\"inline.talks.0.id\" value=\"17\""));
    assert!(html.contains("name=\"inline.talks.0.version\" value=\"3\""));
    assert!(html.contains("name=\"version\" value=\"7\""));
    assert!(html.contains("name=\"inline.talks.0.title\" required"));
    assert!(html.contains("value=\"&lt;Unsaved&gt;\""));
    assert!(html.contains("value=\"0\" selected"));
    assert!(html.contains("name=\"inline.talks.0.notes:blank\""));
    assert!(html.contains("value=\"empty\" selected"));
    assert!(html.contains("href=\"#field-inline.talks.0.notes-blank\""));
    assert!(html.contains("aria-describedby=\"field-inline.talks.0.title-info\""));
    assert!(html.contains("data-path=\"inline.talks.0.title\""));
    assert!(html.contains("This field is required."));
    assert!(!html.contains("private-"));

    let blank = html
        .split_once("id=\"inline.talks.1\"")
        .unwrap()
        .1
        .split_once("</fieldset>")
        .unwrap()
        .0;
    for absent in [
        "inline.talks.1.id",
        "inline.talks.1.version",
        " required",
        " checked",
        "Stored name",
    ] {
        assert!(!blank.contains(absent));
    }
    assert!(blank.contains("name=\"inline.talks.1.title\""));
    assert_eq!(html.matches(" checked").count(), 1);
    assert!(html.contains("name=\"inline.talks.2.title\" value=\"Second\""));
    Ok(())
}

#[test]
fn child_data_is_sanitized_before_overrides_and_unavailable_rows_are_absent() -> Result<()> {
    let mut context = draft();
    context["lang"] = "ko".into();
    context["inlines"][0]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "index":3,"id":"hidden-id","version":9,"fields":[],"values":{"title":"hidden-name"}
        }));
    let safe = bind_form(&context)?;
    let exposed = safe.to_string();
    assert!(!exposed.contains("private-") && !exposed.contains("hidden-"));
    let rows = &safe["inlines"][0]["rows"];
    assert_eq!(rows[0]["values"]["published"], false);
    assert_eq!(rows[1]["values"]["attending"], "");
    assert_eq!(rows[2]["values"]["attending"], "1");
    let renderer = Renderer::new(&BTreeMap::from([(
        "admin_inlines.html".into(),
        "{{ inlines[0].rows[0].values.entry }}{{ inlines[0].rows[0].fields[4].initial }}".into(),
    )]))?;
    let html = renderer.render("form.html", &context)?;
    assert!(html.contains("필수 항목입니다."));
    assert!(!html.contains("private-"));
    Ok(())
}

#[test]
fn nested_rejection_redisplays_only_the_matching_rows_own_intake() -> Result<()> {
    let mut context = draft();
    let intake = json!({"name":"tag","widget":"text","write_only":true,
        "redisplay_input":true,"initial":"private-database"});
    context["fields"]
        .as_array_mut()
        .unwrap()
        .push(intake.clone());
    context["values"]["tag"] = "parent input".into();
    let rows = context["inlines"][0]["rows"].as_array_mut().unwrap();
    for row in rows.iter_mut() {
        row["fields"].as_array_mut().unwrap().push(intake.clone());
    }
    rows[0]["values"]["tag"] = "line input".into();
    let rejected = bind_form(&context)?;
    assert_eq!(rejected["values"]["tag"], "parent input");
    assert_eq!(
        rejected["inlines"][0]["rows"][0]["values"]["tag"],
        "line input"
    );
    assert!(rejected["inlines"][0]["rows"][1]["values"]["tag"].is_null());
    assert!(!rejected.to_string().contains("private-"));
    context["inlines"][0]["rows"][0]["errors"] = json!([]);
    context["errors"] = json!([{"path":["title"],"code":"required"}]);
    assert_eq!(
        bind_form(&context)?["inlines"][0]["rows"][0]["values"]["tag"],
        "line input"
    );
    Ok(())
}
