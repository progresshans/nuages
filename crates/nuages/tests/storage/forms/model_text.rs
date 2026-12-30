use nuages::prelude::*;
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq, ModelField)]
#[model_field(trim, normalize = str::to_ascii_uppercase, validate = Sku::validate, raw_max_len = 8)]
struct Sku(String);

impl Sku {
    fn validate(value: &str) -> std::result::Result<(), &'static str> {
        if !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric()) {
            Ok(())
        } else {
            Err("invalid_sku")
        }
    }
}

#[derive(Model)]
#[model(name = "stock.Item", table = "stock_item")]
#[schema(fields(id, code, alternate, version))]
struct Item {
    id: Key<Self>,
    #[column(max_len = 4, unique)]
    code: Sku,
    alternate: Option<Sku>,
    #[column(private)]
    secret: Option<Sku>,
    version: Revision,
}

impl Policy for Item {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
}

#[test]
fn input_bounds_precede_transforms_and_view_checks_follow_them() -> Result<()> {
    let form = Form::new()
        .field(
            Input::for_create(Item::CODE)
                .alias("sku")
                .pattern("^[A-Z0-9]+$"),
        )
        .field(Input::for_update(Item::ALTERNATE));
    let schema = form.schema()?;
    let sku = &schema["properties"]["sku"];
    assert_eq!(sku["maxLength"], 8);
    assert_eq!(sku["x-normalized-schema"]["maxLength"], 4);
    assert_eq!(sku["x-normalized-schema"]["pattern"], "^[A-Z0-9]+$");
    assert_eq!(sku["x-custom-validation"], true);
    let validate = jsonschema::draft202012::new(&schema).unwrap();
    let raw = json!({"sku":"　ab12　", "alternate":null});
    assert!(validate.is_valid(&raw));
    assert!(!validate.is_valid(&json!({"sku":"      ab1"})));
    let cleaned = form.json(&serde_json::to_vec(&raw)?)?;
    assert_eq!(cleaned.text("sku")?, "AB12");
    assert_eq!(cleaned.get("alternate"), Some(&Value::Null));
    let html = form.encoded(b"sku=+ab12+")?;
    assert_eq!(html.text("sku")?, "AB12");
    assert!(html.get("alternate").is_none());
    assert!(
        Form::new()
            .field(Input::for_update(Item::CODE))
            .encoded(b"code=+++++++++")
            .is_err()
    );
    for (raw, expected) in [
        ("      ab1", "raw_too_long"),
        (" a1234 ", "too_long"),
        ("a/b", "invalid_sku"),
        ("a\0b", "invalid_value"),
    ] {
        let bad = form.json(&serde_json::to_vec(&json!({"sku":raw}))?);
        let Err(Error::Validation(errors)) = bad else {
            panic!("accepted invalid code")
        };
        assert_eq!(errors[0].path, ["sku"]);
        assert_eq!(errors[0].code, expected);
    }
    assert!(
        Form::new()
            .field(Input::for_create(Item::SECRET))
            .schema()
            .is_err()
    );
    assert!(
        Form::new()
            .field(Input::for_create(Item::CODE).choices(&[("aa", "A")]))
            .schema()
            .is_err()
    );
    assert!(
        Form::new()
            .field(Input::for_create(Item::CODE).choices(&[(" AA1 ", "A")]))
            .schema()
            .is_err()
    );
    let secret = Form::new().field(Input::for_create(Item::CODE).secret());
    assert_eq!(secret.encoded(b"code=+ab12+")?.text("code")?, "AB12");
    Ok(())
}

#[test]
fn model_trimming_keeps_an_independent_limit_on_untrimmed_text() -> Result<()> {
    #[derive(ModelField)]
    #[model_field(trim, raw_max_len = 6)]
    struct Label(String);
    #[derive(Model)]
    #[model(name = "stock.Bin", table = "stock_bin")]
    #[schema(fields(id, label, short))]
    struct Bin {
        id: Key<Self>,
        label: Label,
        #[column(max_len = 3)]
        short: Label,
    }
    let form = Form::new().field(Input::for_create(Bin::LABEL)).field(
        Input::for_create(Bin::SHORT)
            .pattern("^[a-z]+$")
            .non_blank(),
    );
    let schema = form.schema()?;
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let good = json!({"label":"　한글　","short":" abc "});
    assert!(validator.is_valid(&good));
    let values = form.json(&serde_json::to_vec(&good)?)?;
    assert_eq!(values.text("label")?, "한글");
    assert_eq!(values.text("short")?, "abc");
    for (field, text) in [
        ("label", "    e  "),
        ("short", "    e  "),
        ("short", "abcd"),
        ("short", "   "),
    ] {
        let mut invalid = good.clone();
        invalid[field] = text.into();
        assert!(!validator.is_valid(&invalid), "{invalid}");
        assert!(form.json(&serde_json::to_vec(&invalid)?).is_err());
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn adopting_new_rules_does_not_rewrite_legacy_keys_or_defaults() -> Result<()> {
    #[derive(Model)]
    #[model(name = "stock.Keyed", table = "stock_keyed")]
    struct Legacy {
        id: Key<Self>,
        #[column(unique)]
        code: String,
    }
    #[derive(Model)]
    #[model(name = "stock.Keyed", table = "stock_keyed")]
    struct Keyed {
        id: Key<Self>,
        #[column(unique)]
        code: Sku,
    }
    #[derive(Model)]
    #[model(name = "stock.BadDefault", table = "stock_default")]
    struct BadDefault {
        id: Key<Self>,
        #[column(default = "aa")]
        code: Sku,
    }
    let temp = tempfile::tempdir()?;
    let old = App::new("Stock").model::<Legacy>().project(temp.path())?;
    old.migrations().make()?;
    old.migration_command("apply").await?;
    let app = old.start().await?;
    let mut tx = app.transaction().await?;
    tx.insert_many(vec![
        vec![Legacy::CODE.set("a".into())],
        vec![Legacy::CODE.set("A".into())],
    ])
    .await?;
    tx.commit().await?;
    app.close().await;

    let new = App::new("Stock").model::<Keyed>().project(temp.path())?;
    assert!(new.migrations().preview()?.is_none());
    let app = new.start().await?;
    let mut tx = app.transaction().await?;
    assert!(matches!(tx.all(&Keyed::query()).await, Err(Error::Storage)));
    tx.rollback().await?;
    app.close().await;

    let app = old.start().await?;
    let mut tx = app.transaction().await?;
    let rows = Legacy::query()
        .order_by(|c| c.id.asc())
        .project(Legacy::CODE)
        .all(&mut tx)
        .await?;
    assert_eq!(rows, ["a", "A"]);
    tx.commit().await?;
    app.close().await;

    assert!(matches!(
        App::new("Stock")
            .model::<BadDefault>()
            .project(temp.path())
            .and_then(|p| p.migrations().preview()),
        Err(Error::Schema(_))
    ));
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn stored_values_and_exact_lookups_agree_before_and_after_a_resource_is_mounted() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let storage = App::new("Stock")
        .accounts(Accounts::username())
        .model::<Item>();
    #[cfg(not(feature = "html"))]
    let storage = storage.api_only();
    let project = storage.project(temp.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let row = tx
        .insert(vec![
            Item::CODE.set(Sku(" aa1 ".to_owned())),
            Item::assignment(Item::ALTERNATE.field(), json!(" bb1 "))?,
        ])
        .await?;
    assert_eq!(row.code.0, "AA1");
    assert_eq!(row.alternate.unwrap().0, "BB1");
    let query = Item::filter(|c| c.code.eq(Sku("  aa1".into())))
        .filter_expr(Item::CODE.is_in([Sku("Aa1".into())]))
        .filter_expr(Filter::eq(Item::ALTERNATE.field(), json!("  bB1 "))?);
    assert_eq!(tx.count(&query).await?, 1);
    let invalid = Item::filter(|c| c.code.eq(Sku("a/b".into())));
    assert!(tx.preview_all(&invalid).is_err());
    assert!(
        tx.insert(vec![Item::CODE.set(Sku("      ab1".into()))])
            .await
            .is_err()
    );
    // Never run a SQL expression whose result would skip Rust validation.
    let storage_code = Item::CODE.storage();
    for change in [
        storage_code.set("aa".into()),
        storage_code.set_expr(storage_code.expr()),
    ] {
        assert!(
            tx.update(&query, row.id, Some(row.version), vec![change])
                .await
                .is_err()
        );
    }
    tx.commit().await?;
    app.close().await;

    let resource = Resource::<Item>::new()
        .api("/api/items/")
        .pages("/items/")
        .filter_by(Item::CODE)
        .admin(
            Admin::at("/admin/items/")
                .column(Item::CODE)
                .search_exact_if(Item::CODE.storage(), Actor::is_staff),
        )
        .with_schema(Schema::new().field(Item::CODE, FieldOptions::new().alias("sku")))
        .on_create(|v| async move {
            assert_eq!(v.input().text("sku")?, "CC3");
            v.save().await
        });
    let site = App::new("Stock")
        .accounts(Accounts::username())
        .mount(resource);
    #[cfg(not(feature = "html"))]
    let site = site.api_only();
    let project = site.project(temp.path())?;
    assert!(project.migrations().preview()?.is_none());
    let spec = project.describe();
    let schema = &spec["paths"]["/api/items/"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert!(
        jsonschema::draft202012::new(schema)
            .unwrap()
            .is_valid(&json!({"sku":"  cc3  "}))
    );
    assert_eq!(schema["properties"]["sku"]["x-custom-normalization"], true);
    assert!(schema["properties"].get("secret").is_none());
    let app = project.start().await?;
    let user = app.test_user("inventory").await?;
    app.auth()?.set_staff(user.id(), true).await?;
    let mut client = user.login().await?;
    let base = "/api/items/";
    client
        .post_json(base, json!({"sku":"!","secret":"hidden"}))
        .await?
        .expect_status(403);
    let invalid = client
        .post_json(base, json!({"sku":"!"}))
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(invalid["errors"][0]["path"], json!(["sku"]));
    assert_eq!(invalid["errors"][0]["code"], "invalid_sku");
    let saved = client
        .post_json(base, json!({"sku":"  cc3  "}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(saved["sku"], "CC3");
    let item = "/api/items/1/";
    let first = client.get(item).await?.expect_status(200).json()?;
    assert_eq!(first["sku"], "AA1");
    assert!(first.get("secret").is_none());
    let listed = client
        .get("/api/items/?sku=+aa1+")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(listed["items"], json!([first]));
    client.get("/api/items/?sku=%21").await?.expect_status(400);
    let empty = client
        .get("/api/items/?sku:blank=empty")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(empty["items"], json!([]));
    #[cfg(feature = "html")]
    for (q, expected) in [("AA1", true), ("aa1", false), ("!", false)] {
        let page = client
            .get(&format!("/admin/items/?q={q}"))
            .await?
            .expect_status(200);
        assert_eq!(
            page.text()?
                .replace("&#x2f;", "/")
                .contains("href=\"/admin/items/1/\""),
            expected
        );
    }
    let updated = client
        .patch_json(item, json!({"version":1,"sku":" Dd4 ","alternate":null}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(updated["sku"], "DD4");
    assert!(updated["alternate"].is_null());
    #[cfg(feature = "html")]
    {
        let editor = "/admin/items/1/change/";
        assert!(
            client
                .get(editor)
                .await?
                .expect_status(200)
                .text()?
                .contains("DD4")
        );
        client
            .post_form(editor, &[("version", "2"), ("sku", "  ee5  ")])
            .await?
            .expect_status(303);
        assert_eq!(client.get(item).await?.json()?["sku"], "EE5");
        let public = "/items/1/edit/";
        assert!(
            client
                .get(public)
                .await?
                .expect_status(200)
                .text()?
                .contains("EE5")
        );
        client
            .post_form(public, &[("version", "3"), ("sku", "  ff6  ")])
            .await?
            .expect_status(303);
        assert_eq!(client.get(item).await?.json()?["sku"], "FF6");
    }
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn an_expanded_spelling_round_trips_only_when_explicitly_enabled() -> Result<()> {
    // Unicode uppercasing of one letter can produce two letters.
    #[derive(Debug, Clone, ModelField)]
    #[model_field(normalize=str::to_uppercase, raw_max_len=1, canonical_input_max_len=2)]
    struct Mark(String);
    #[derive(ModelField)]
    #[model_field(normalize=str::to_uppercase, raw_max_len=1)]
    struct Strict(String);
    #[derive(Model)]
    #[model(name = "stamp.Label", table = "stamp_label")]
    #[schema(fields(id, mark, strict, version))]
    struct Label {
        id: Key<Self>,
        #[column(max_len = 2)]
        mark: Mark,
        #[column(max_len = 2)]
        strict: Option<Strict>,
        version: Revision,
    }
    impl Policy for Label {
        const STAFF_PERMISSIONS: bool = true;
    }
    let form = Form::new()
        .field(Input::for_create(Label::MARK))
        .field(Input::for_update(Label::STRICT));
    let spec = form.schema()?;
    assert_eq!(spec["properties"]["mark"]["maxLength"], 2);
    assert_eq!(spec["properties"]["mark"]["x-raw-max-length"], 1);
    assert_eq!(spec["properties"]["strict"]["maxLength"], 1);
    assert_eq!(form.encoded(b"mark=%C3%9F")?.text("mark")?, "SS");
    assert_eq!(form.encoded(b"mark=SS")?.text("mark")?, "SS");
    for invalid in [
        r#"{"mark":"ss"}"#,
        r#"{"mark":"SSS"}"#,
        r#"{"mark":"SS","strict":"SS"}"#,
    ] {
        let Err(Error::Validation(errors)) = form.json(invalid.as_bytes()) else {
            panic!("unexpected input success")
        };
        assert_eq!(errors[0].code, "raw_too_long");
    }
    let db = App::new("Stamps").model::<Label>().test().await?;
    let mut tx = db.transaction().await?;
    let first = tx.insert(vec![Label::MARK.set(Mark("ß".into()))]).await?;
    assert_eq!(first.mark.0, "SS");
    let query = Label::filter(|c| c.mark.eq(first.mark.clone()));
    assert_eq!(tx.count(&query).await?, 1);
    tx.update(
        &query,
        first.id,
        Some(first.version),
        vec![Label::MARK.set(first.mark)],
    )
    .await?;
    tx.commit().await?;
    db.close().await?;
    let api = App::new("Labels").accounts(Accounts::username()).mount(
        Resource::<Label>::new()
            .name("stamp.labels")
            .api("/api/labels/")
            .filter_by(Label::MARK)
            .admin(Admin::at("/admin/stamps/").column(Label::MARK)),
    );
    #[cfg(not(feature = "html"))]
    let api = api.api_only();
    let api = api.test().await?;
    let mut client = api.staff::<Label>("operator", &Permission::ALL).await?;
    let row = client
        .post_json("/api/labels/", json!({"mark":"ß"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(row["mark"], "SS");
    let filtered = client
        .get("/api/labels/?mark=SS")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(filtered["items"], json!([row]));
    client
        .patch_json("/api/labels/1/", json!({"mark":"ss","version":1}))
        .await?
        .expect_status(422);
    client
        .patch_json("/api/labels/1/", json!({"mark":"SS","version":1}))
        .await?
        .expect_status(200);
    #[cfg(feature = "html")]
    client
        .post_form(
            "/admin/stamps/1/change/",
            &[("version", "2"), ("mark", "SS")],
        )
        .await?
        .expect_status(303);
    api.close().await
}
