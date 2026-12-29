use super::migrations::backfill::{Action as BackfillAction, request as backfill_request};
use super::*;
use crate::prelude::*;

fn make_migration(files: &Migrations, args: &[&str]) -> Result<String> {
    migrations::Make::parse(args)?.run(files)
}

async fn backfill(
    project: &crate::Project,
    request: &Backfill,
    op: &str,
    args: &[&str],
) -> Result<serde_json::Value> {
    BackfillAction::parse(op, args)?.run(project, request).await
}

#[test]
fn install_modules_in_dependency_order_and_report_missing_or_cyclic_edges() -> Result<()> {
    use std::{cell::RefCell, rc::Rc};
    let log = Rc::new(RefCell::new(Vec::new()));
    let module = |name| {
        let log = log.clone();
        AppModule::new(name, move |app| {
            log.borrow_mut().push(name);
            app
        })
    };
    let base = || App::new("Office").module("accounts", |app| app);
    let root = tempfile::tempdir()?;
    base()
        .modules([
            module("reports").requires("desk").requires("accounts"),
            module("sales"),
            module("desk").requires("accounts"),
        ])
        .project(root.path())?;
    assert_eq!(*log.borrow(), ["sales", "desk", "reports"]);
    for (modules, message) in [
        (
            vec![module("early"), module("reports").requires("desk")],
            "requires missing module desk",
        ),
        (
            vec![
                module("early"),
                module("a").requires("b"),
                module("b").requires("a"),
            ],
            "a -> b -> a",
        ),
        (vec![module("accounts")], "duplicate"),
        (vec![module("early"), module("early")], "duplicate"),
    ] {
        let failure = base().modules(modules).project(root.path());
        assert!(matches!(failure, Err(Error::Schema(s)) if s.contains(message)));
    }
    assert_eq!(log.borrow().len(), 3);
    Ok(())
}

#[test]
fn cli_app_migration_preview_and_publication_share_prerequisites() -> Result<()> {
    #[derive(Model)]
    #[model(name = "desk.Notice", table = "desk_notice")]
    struct Notice {
        id: Key<Self>,
        title: String,
    }
    let root = tempfile::tempdir()?;
    let files = Migrations::new(root.path())
        .module("receipts", "CREATE TABLE receipts (id INTEGER PRIMARY KEY)")
        .model::<Notice>();
    let framework = ["--name", "storage", "--app", "nuages"];
    for invalid in [
        &["--app", "desk"][..],
        &["--name", "initial"],
        &["--join"],
        &["--depends", "nuages.storage"],
        &["--app", "../desk", "--name", "initial"],
    ] {
        assert!(make_migration(&files, invalid).is_err());
    }
    make_migration(&files, &framework)?;
    let options = [
        "--app",
        "desk",
        "--name",
        "initial",
        "--depends",
        "nuages.storage",
        "--dry-run",
    ];
    let preview = make_migration(&files, &options)?;
    assert!(!root.path().join("apps/desk").exists());
    make_migration(&files, &options[..6])?;
    files.check_history()?;
    let graph = files.graph()?;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&preview)?,
        serde_json::to_value(&graph.nodes[1])?
    );
    assert_eq!(graph.nodes[1].dependencies, [graph.nodes[0].id.clone()]);
    Ok(())
}

#[test]
fn cli_nullability_confirms_the_new_declaration_before_writing() -> Result<()> {
    #[derive(Model)]
    #[model(name = "library.Quote", table = "price_quote")]
    struct Bridge {
        id: Key<Self>,
        #[column(native)]
        price: Option<Decimal<18, 4>>,
    }
    #[derive(Model)]
    #[model(name = "library.Quote", table = "price_quote")]
    struct Contract {
        id: Key<Self>,
        #[column(native)]
        price: Decimal<18, 4>,
    }
    let root = tempfile::tempdir()?;
    let bridge = Migrations::new(root.path()).model::<Bridge>();
    let contract = Migrations::new(root.path()).model::<Contract>();
    bridge.make()?;
    let apply = ["--nullability", Contract::NAME, "price", "required"];
    for invalid in [
        &[][..],
        &apply[..3],
        &["--nullability", "Quote", "price", "required"],
        &["--nullability", Contract::NAME, "unknown", "required"],
        &["--nullability", Contract::NAME, "price", "optional"],
        &["--nullability", Contract::NAME, "price", "yes"],
    ] {
        assert!(make_migration(&contract, invalid).is_err());
    }
    let preview = make_migration(
        &contract,
        &[
            "--dry-run",
            "--nullability",
            Contract::NAME,
            "price",
            "required",
        ],
    )?;
    let expected = contract
        .preview_with(&[Upgrade::nullability::<Contract>("price")])?
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&preview)?,
        serde_json::to_value(expected)?
    );
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    make_migration(&contract, &apply)?;
    contract.check_history()?;
    make_migration(
        &bridge,
        &["--nullability", Bridge::NAME, "price", "optional"],
    )?;
    bridge.check_history()
}

#[test]
fn removal_cli_requires_an_exact_single_confirmation() -> Result<()> {
    #[derive(Model)]
    #[model(name = "example.Venue", table = "legacy_venue")]
    struct Venue {
        id: Key<Self>,
        address: String,
    }
    #[derive(Model)]
    #[model(name = "example.Venue", table = "legacy_venue")]
    struct Shorter {
        id: Key<Self>,
    }
    let dir = tempfile::tempdir()?;
    let empty = Migrations::new(dir.path());
    empty.clone().model::<Venue>().make()?.unwrap();
    let current = empty.clone().model::<Shorter>();
    let remove = ["--drop-column", "example.Venue", "address"];
    assert!(make_migration(&current, &[]).is_err());
    assert!(make_migration(&current, &["--drop-column", "Venue", "address"]).is_err());
    assert!(make_migration(&current, &["--drop-table", "example.Venue"]).is_err());
    let preview: serde_json::Value = serde_json::from_str(&make_migration(
        &current,
        &["--dry-run", "--drop-column", "example.Venue", "address"],
    )?)?;
    assert_eq!(preview["reversible"], false);
    assert_eq!(preview["changes"][0]["op"], "drop_column");
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    make_migration(&current, &remove)?;
    assert!(make_migration(&empty, &["--drop-table", "legacy_venue"]).is_err());
    make_migration(&empty, &["--drop-table", "example.Venue"])?;
    empty.check_history()?;
    Ok(())
}

#[test]
fn fill_cli_shares_typed_history_and_keeps_literals_out_of_diagnostics() -> Result<()> {
    #[derive(Model)]
    #[model(name = "store.Item", table = "store_item")]
    struct Before {
        id: Key<Self>,
        code: String,
    }
    #[derive(Model)]
    #[model(name = "store.Item", table = "store_item")]
    struct After {
        id: Key<Self>,
        code: String,
        #[column(max_len = 32, default = "future-default")]
        label: String,
        #[column(min = -10, default = 42)]
        quantity: i64,
        #[column(default = false)]
        checked: bool,
    }
    let root = tempfile::tempdir()?;
    let old = Migrations::new(root.path()).model::<Before>();
    let original = old.make()?.unwrap();
    let before = std::fs::read(&original)?;
    let next = Migrations::new(root.path()).model::<After>();
    let model = After::NAME;
    let literal = r#""기존 \"상품\"""#;
    let marker = "기존";
    let review = make_migration(&next, &["--dry-run", "--review"])?;
    assert!(review.contains("--fill store.Item label <JSON string>"));
    assert!(review.contains("--fill store.Item quantity <signed 64-bit integer>"));
    assert!(review.contains("--fill store.Item checked <true or false>"));
    assert!(review.contains("existing rows only") && review.contains("future inserts"));
    let json = make_migration(&next, &["--dry-run", "--review", "--json"])?;
    assert_eq!(json, serde_json::to_string_pretty(&next.review_draft()?)?);
    for output in [&json, &review] {
        assert!(!output.contains("future-default") && !output.contains("42"));
    }
    let failure = |args: &[&str]| {
        let error = make_migration(&next, args).unwrap_err().to_string();
        assert!(!error.contains(marker) && !error.contains("future-default"));
        error
    };
    assert!(failure(&[]).contains("--fill store.Item label"));
    assert!(failure(&["--fill", "Item", "label", literal]).contains("unregistered model Item"));
    assert!(failure(&["--fill", model, "labelled", literal]).contains("store.Item.labelled"));
    assert!(failure(&["--fill", model, "label", literal]).contains("--fill store.Item quantity"));
    for invalid in [
        &["--review"][..],
        &["--json"],
        &["--review", "--json"],
        &["--review", "--dry-run", "--review"],
        &["--review", "--dry-run", "--data", "app.prepare", "1"],
        &["--review", "--dry-run", "--fill", model, "label", literal],
        &["--fill", model, "label"],
        &["--fill", model, "label", "--dry-run"],
        &["--fill", model, "code", literal],
        &["--fill", model, "checked", literal],
        &["--fill", model, "label", r#""기존\u0000""#],
        &[
            "--fill",
            model,
            "label",
            r#""기존123456789012345678901234567890123""#,
        ],
        &[
            "--fill", model, "label", literal, "--fill", model, "label", literal,
        ],
        &[
            "--fill",
            model,
            "label",
            literal,
            "--data",
            "app.prepare",
            "1",
        ],
    ] {
        failure(invalid);
    }
    for invalid in [
        "기존",
        "null",
        "[]",
        "{}",
        "1.5",
        "1e2",
        "-11",
        "9223372036854775808",
        "-9223372036854775809",
        r#"{"$serde_json::private::Number":"7"}"#,
    ] {
        let error = failure(&["--fill", model, "quantity", invalid]);
        assert!(error.contains("store.Item.quantity"));
        assert!(!error.contains(invalid), "{error}");
    }
    let args = [
        "--fill",
        model,
        "label",
        literal,
        "--fill",
        model,
        "quantity",
        "-6",
        "--fill",
        model,
        "checked",
        "true",
        "--dry-run",
    ];
    let typed = [
        Upgrade::fill::<After>("label", "기존 \"상품\""),
        Upgrade::fill_integer::<After>("quantity", -6),
        Upgrade::fill_bool::<After>("checked", true),
    ];
    let preview = make_migration(&next, &args)?;
    assert_eq!(
        preview,
        serde_json::to_string_pretty(&next.preview_with(&typed)?)?
    );
    assert!(
        !preview.contains(marker) && !preview.contains("future-default") && !preview.contains("-6")
    );
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    assert_eq!(std::fs::read(&original)?, before);

    let reference = tempfile::tempdir()?;
    Migrations::new(reference.path()).model::<Before>().make()?;
    let expected = Migrations::new(reference.path())
        .model::<After>()
        .make_with(&typed)?
        .unwrap();
    let write = &args[..args.len() - 1];
    make_migration(&next, write)?;
    next.check_history()?;
    failure(write);
    assert_eq!(std::fs::read(&original)?, before);
    assert_eq!(
        std::fs::read(root.path().join("000002.json"))?,
        std::fs::read(expected)?
    );
    assert_eq!(std::fs::read_dir(root.path())?.count(), 2);
    Ok(())
}

#[test]
fn foreign_key_cli_previews_and_records_only_the_requested_retarget() -> Result<()> {
    #[derive(Model)]
    #[model(name = "example.Venue", table = "old_venue")]
    struct Venue {
        id: Key<Self>,
    }
    #[derive(Model)]
    #[model(name = "example.Hall", table = "new_hall")]
    struct Hall {
        id: Key<Self>,
    }
    #[derive(Model)]
    #[model(name = "example.Event", table = "event_record", index(venue))]
    struct Before {
        id: Key<Self>,
        #[column(on_delete=Restrict)]
        venue: Ref<Venue>,
    }
    #[derive(Model)]
    #[model(name = "example.Event", table = "event_record", index(venue))]
    struct After {
        id: Key<Self>,
        #[column(on_delete=Restrict)]
        venue: Ref<Hall>,
    }
    let dir = tempfile::tempdir()?;
    let models = || Migrations::new(dir.path()).model::<Venue>().model::<Hall>();
    let initial = models().model::<Before>().make()?.unwrap();
    let bytes = std::fs::read(&initial)?;
    let after = models().model::<After>();
    let edit = ["--foreign-key", After::NAME, "venue_id"];
    for invalid in [
        &edit[..2],
        &["--foreign-key", "Event", "venue_id"],
        &["--foreign-key", After::NAME, "venue"],
        &["--foreign-key", After::NAME, "--dry-run"],
        &[
            "--foreign-key",
            After::NAME,
            "venue_id",
            "--foreign-key",
            After::NAME,
            "venue_id",
        ],
    ] {
        assert!(make_migration(&after, invalid).is_err());
    }
    let preview: serde_json::Value = serde_json::from_str(&make_migration(
        &after,
        &["--dry-run", "--foreign-key", After::NAME, "venue_id"],
    )?)?;
    assert_eq!(
        preview,
        serde_json::json!({
            "id": 2,
            "version": 3,
            "reversible": false,
            "changes": [{
                "op":"retarget_foreign_key", "model":After::NAME, "column":"venue_id",
                "from":"old_venue", "to":"new_hall"
            }]
        })
    );
    assert!(!dir.path().join("000002.json").exists());
    make_migration(&after, &edit)?;
    after.check_history()?;
    assert_eq!(std::fs::read(&initial)?, bytes);
    Ok(())
}

#[test]
fn author_data_file_without_running_the_application_callback() -> Result<()> {
    #[derive(Model)]
    #[model(name = "test.Entry", table = "cli_entry")]
    struct Entry {
        id: Key<Self>,
    }
    let migration = DataMigration::new("test.backfill", 1, &["test.Entry"], |_| {
        Box::pin(async { Err(Error::Storage) })
    });
    let dir = tempfile::tempdir()?;
    let project = App::new("Records")
        .model::<Entry>()
        .data_migration(migration)
        .project(dir.path())?;
    let m = project.migrations();
    m.make()?;
    for args in [
        &["--data", "test.backfill"][..],
        &["--data", "test.backfill", "0"],
        &[
            "--data",
            "test.backfill",
            "1",
            "--rename",
            "test.Entry",
            "a",
            "b",
        ],
        &["--data", "unknown", "1"],
    ] {
        assert!(make_migration(m, args).is_err());
    }
    let args = ["--data", "test.backfill", "1", "--dry-run"];
    let preview: serde_json::Value = serde_json::from_str(&make_migration(m, &args)?)?;
    assert_eq!(preview["changes"][0]["op"], "data");
    assert_eq!(
        preview["changes"][0]["models"],
        serde_json::json!(["test.Entry"])
    );
    assert!(!dir.path().join("migrations/000002.json").exists());
    make_migration(m, &args[..3])?;
    assert_eq!(make_migration(m, &args)?, "null");
    m.check_history()
}

#[test]
fn model_rename_cli_previews_the_logical_and_physical_mapping() -> Result<()> {
    #[derive(Model)]
    #[model(name = "catalog.Item", table = "catalog_item")]
    struct Item {
        id: Key<Self>,
    }

    #[derive(Model)]
    #[model(name = "catalog.Product", table = "products")]
    struct Product {
        id: Key<Self>,
    }

    let path = tempfile::tempdir()?;
    crate::data::Migrations::new(path.path())
        .model::<Item>()
        .make()?;
    let current = crate::data::Migrations::new(path.path()).model::<Product>();
    let review = make_migration(&current, &["--dry-run", "--review"])?;
    assert!(review.contains("--rename-model catalog.Item catalog.Product"));
    assert!(review.contains("catalog_item to products"));
    let args = [
        "--rename-model",
        "catalog.Item",
        "catalog.Product",
        "--dry-run",
    ];
    let preview: serde_json::Value = serde_json::from_str(&make_migration(&current, &args)?)?;
    assert_eq!(
        preview["changes"][0],
        serde_json::json!({
            "op": "rename_model", "from": "catalog.Item", "to": "catalog.Product",
            "from_table": "catalog_item", "to_table": "products"
        })
    );
    assert!(make_migration(&current, &args[..2]).is_err());
    assert!(
        make_migration(
            &current,
            &["--rename-model", "catalog.Item", "catalog.Wrong"]
        )
        .is_err()
    );
    assert!(!path.path().join("000002.json").exists());
    make_migration(&current, &args[..3])?;
    current.check_history()?;
    Ok(())
}

#[test]
fn a_backfill_operator_is_part_of_the_reviewed_request() -> Result<()> {
    let model = "example.Line";
    for (op, expected) in [
        (
            "--product",
            Backfill::named_product(model, "price", "units", "total"),
        ),
        (
            "--sum",
            Backfill::named_sum(model, "price", "units", "total"),
        ),
    ] {
        let args = [
            op, "price", "units", "total", "--plan", "hash", "--limit", "7",
        ];
        let (request, options) = backfill_request(model, &args)?;
        assert_eq!(request, expected);
        assert_eq!(options, &args[4..]);
        assert!(backfill_request(model, &args[..3]).is_err());
    }
    assert!(backfill_request(model, &["--sql", "price", "units", "total"]).is_err());
    Ok(())
}

#[tokio::test]
async fn backfill_cli_checks_the_reviewed_plan_and_continuation() -> Result<()> {
    #[derive(Model)]
    #[model(name = "example.Receipt", table = "example_receipt")]
    struct Receipt {
        id: UuidKey<Self>,
        cents: i64,
        archived: Option<String>,
    }
    let dir = tempfile::tempdir()?;
    let p = App::new("receipts")
        .model::<Receipt>()
        .project(dir.path())?;
    p.migrations().make()?;
    let (task, rest) = backfill_request(Receipt::NAME, &["cents", "archived"])?;
    assert!(rest.is_empty());
    let preview = backfill(&p, &task, "plan", &[]).await?;
    assert!(!p.database_path().unwrap().exists());
    let hash = preview["plan"].as_str().unwrap();
    p.migration_command("apply").await?;
    let app = p.start().await?;
    let mut tx = app.transaction().await?;
    tx.insert_many(vec![
        vec![Receipt::CENTS.set(5)],
        vec![Receipt::CENTS.set(-73)],
    ])
    .await?;
    tx.commit().await?;
    app.close().await;
    for args in [
        vec!["--plan", "stale", "--limit", "1"],
        vec!["--plan", hash, "--limit", "0"],
        vec!["--plan", hash, "--limit", "2", "--after", "1"],
    ] {
        assert!(backfill(&p, &task, "step", &args).await.is_err());
    }
    assert_eq!(backfill(&p, &task, "status", &[]).await?["pending"], 2);
    let first = backfill(&p, &task, "step", &["--plan", hash, "--limit", "1"]).await?;
    assert_eq!(first["filled"], 1);
    let cursor = first["next"].as_str().unwrap();
    let second = backfill(
        &p,
        &task,
        "step",
        &["--plan", hash, "--limit", "2", "--after", cursor],
    )
    .await?;
    assert_eq!(second["filled"], 1);
    assert!(second["next"].is_null());
    let state = backfill(&p, &task, "status", &[]).await?;
    assert_eq!(state["complete"], true);
    assert_eq!(state["total"], 2);
    assert_eq!(state["mismatched"], 0);
    assert_eq!(state["matched"], 2);
    for args in [
        [
            "--plan",
            "stale",
            "--checkpoint",
            "receipts",
            "--limit",
            "1",
        ],
        ["--plan", hash, "--checkpoint", "../escape", "--limit", "1"],
        ["--plan", hash, "--after", cursor, "--limit", "1"],
    ] {
        assert!(backfill(&p, &task, "resume", &args).await.is_err());
    }
    let start = backfill(
        &p,
        &task,
        "resume",
        &["--plan", hash, "--checkpoint", "receipts", "--limit", "1"],
    )
    .await?;
    assert_eq!(start["scanned"], 1);
    assert_eq!(start["filled"], 0);
    assert_eq!(start["complete"], false);
    let end = backfill(
        &p,
        &task,
        "resume",
        &["--plan", hash, "--limit", "2", "--checkpoint", "receipts"],
    )
    .await?;
    assert_eq!(end["pass"], 1);
    assert_eq!(end["scanned"], 1);
    assert_eq!(end["complete"], true);
    Ok(())
}

#[test]
fn migration_syntax_selects_settings_once_and_keeps_private_values_out_of_errors() -> Result<()> {
    use super::migrations::{Configured, Request, Target};
    fn syntax<'a>(args: &'a [&'a str]) -> Result<parse::Command<'a>> {
        parse::Command::parse(args, &Extensions::default())
    }
    assert!(matches!(
        syntax(&["migrations", "graph", "--target", "library.books"])?,
        parse::Command::Migrations(Request::Files(_))
    ));
    assert!(matches!(
        syntax(&["migrations", "backfill", "plan", "Order", "amount", "old"])?,
        parse::Command::Migrations(Request::Files(_))
    ));
    assert!(matches!(
        syntax(&["migrations", "status", "--json"])?,
        parse::Command::Migrations(Request::Configured(Configured::Status))
    ));
    let request = syntax(&["migrations", "plan", "--unapply", "orders.index"])?;
    assert!(
        matches!(request,parse::Command::Migrations(Request::Configured(
        Configured::Execute("plan-reverse", Target::App(id)))) if id.to_string()=="orders.index")
    );
    for (args, hint) in [
        (
            &["migrations", "revert", "--target", "private.value"][..],
            "--unapply",
        ),
        (
            &["migrations", "merge", "private.value", "--apps", "--write"],
            "--reviewed",
        ),
        (
            &[
                "migrations",
                "backfill",
                "step",
                "Order",
                "amount",
                "old",
                "--plan",
                "private.value",
                "--limit",
                "-1",
            ],
            "--limit",
        ),
        (
            &["manage", "staff", "private.value", "editors", "publish"],
            "--group",
        ),
        (&["run", "private.value"], "--no-workers"),
    ] {
        let message = parse::Command::parse(args, &Extensions::default())
            .err()
            .unwrap()
            .to_string();
        assert!(
            message.contains(hint) && !message.contains("private.value"),
            "{message}"
        );
    }
    Ok(())
}

#[test]
fn deploy_reports_server_admission_without_requiring_accounts() -> Result<()> {
    let report = |app: App| -> Result<serde_json::Value> {
        let args = ["check", "--deploy", "--format", "json"];
        let request = parse::Command::parse(&args, &app.registry.extensions)?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        request.run(app)?.write(&mut stdout, &mut stderr)?;
        assert!(stderr.is_empty());
        Ok(serde_json::from_slice(&stdout)?)
    };
    let catalog = || App::new("Catalog");
    let plain = report(catalog())?;
    assert_eq!(
        plain["request_admission"].get("active"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(plain["request_admission"]["write_reserve"], 0);
    assert!(plain.get("password_capacity").is_none());

    let constrained = report(
        catalog()
            .request_capacity(5, 9)
            .request_read_reserve(1)
            .request_write_reserve(2)
            .request_wait_timeout(std::time::Duration::new(2, 30)),
    )?;
    assert_eq!(
        constrained["request_admission"],
        serde_json::json!({
            "active": 5, "queued": 9, "read_reserve": 1, "write_reserve": 2,
            "wait_timeout": {"secs": 2, "nanos": 30},
        })
    );
    assert!(constrained.get("password_capacity").is_none());
    Ok(())
}

#[test]
fn deployment_capacity_covers_mixed_credentials_without_exposing_account_settings() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = || App::new("Catalog");
    assert!(site().project(root.path())?.password_capacity()?.is_none());

    let inherited = site()
        .accounts(Accounts::username().password_workers(3))
        .project(root.path())?;
    assert_eq!(
        serde_json::to_value(inherited.password_capacity()?)?,
        serde_json::json!({
            "workers": 3, "queue_capacity": null, "max_wait": null,
            "peak_argon2_mib": 57,
        })
    );

    // The write profile does not change the readers enabled during an upgrade.
    let accounts = Accounts::username()
        .password_profile(PasswordProfile::Pbkdf2Sha256)
        .password_memory_budget_mib(64)
        .password_capacity(2, 0)
        .password_max_wait(std::time::Duration::new(1, 25));
    let project = site().accounts(accounts).project(root.path())?;
    assert_eq!(
        serde_json::to_value(project.password_capacity()?)?,
        serde_json::json!({
            "workers": 2, "queue_capacity": 0,
            "max_wait": {"secs": 1, "nanos": 25},
            "peak_argon2_mib": 38,
        })
    );
    assert!(root.path().read_dir()?.next().is_none());
    Ok(())
}

#[test]
fn json_check_delivers_one_report_before_returning_failure() -> Result<()> {
    let invalid =
        App::new("Invalid").management("migrations", &[], "Reserved", async |_, _| Ok(()));
    let request =
        parse::Command::parse(&["check", "--format", "json"], &invalid.registry.extensions)?;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let result = request.run(invalid)?.write(&mut stdout, &mut stderr);
    assert!(result.is_err() && stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&stdout)?;
    assert_eq!(report["ok"], false);
    assert_eq!(report["database"], "not_requested");
    assert!(
        report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["code"] == "nuages.command.definition")
    );
    Ok(())
}

#[test]
fn invalid_operator_arguments_are_rejected_before_project_startup() {
    for args in [
        &["tasks", "resolve", "private-argument", "1"][..],
        &["tasks", "list", "--after", "private-argument"],
        &["tasks", "list", "--limit", "0"],
        &["tasks", "list", "--request-id", "private-argument"],
        &[
            "manage",
            "rights",
            "private-argument",
            "book.Item",
            "view,view",
        ],
        &["manage", "rights", "private-argument", "--manager", "true"],
        &["manage", "staff", "private-argument", "owners"],
    ] {
        let error = parse::Command::parse(args, &Extensions::default())
            .err()
            .unwrap();
        assert!(!error.to_string().contains("private-argument"));
    }
    let action =
        operator::Operator::parse(&["manage", "rights", "clerk", "book.Item", "view,change"])
            .unwrap();
    assert!(
        matches!(action, operator::Operator::Local(operator::Local::Rights{grants,..}) if grants == [Permission::View,Permission::Change])
    );
}

#[tokio::test]
async fn task_list_streams_metadata_and_propagates_a_closed_writer() -> Result<()> {
    use crate::tasks::{Missed, Outcome, Retry, Schedule, Task, TaskCommand, TaskKey};
    use std::time::Duration;
    let key = TaskKey::new("collect", 1);
    let retry = Retry::new(3, Duration::from_secs(20), Duration::from_secs(30));
    let daily = Schedule::daily("morning", key, "UTC", "00:00".parse()?, Missed::Latest)
        .starting("2000-01-01".parse()?);
    let app = App::new("Operator")
        .api_only()
        .task(Task::idempotent(key, retry, |_| async { Outcome::Done }))
        .schedule(daily)
        .test()
        .await?;
    let tasks = app.tasks();
    assert_eq!(tasks.schedule_due().await?, 1);
    let mut stdout = Vec::new();
    TaskCommand::parse(&["list"])?
        .run(&tasks, &mut stdout)
        .await?;
    let entry: serde_json::Value = serde_json::from_slice(&stdout)?;
    assert_eq!(entry["name"], "collect");
    assert!(entry.get("payload").is_none());
    let mut closed: &mut [u8] = &mut [];
    assert!(matches!(
        TaskCommand::parse(&["list"])?
            .run(&tasks, &mut closed)
            .await,
        Err(Error::Io(_))
    ));
    stdout.clear();
    TaskCommand::parse(&["list", "--limit", "1"])?
        .run(&tasks, &mut stdout)
        .await?;
    let page: serde_json::Value = serde_json::from_slice(&stdout)?;
    assert_eq!(page["items"][0]["id"], entry["id"]);
    app.close().await
}

#[test]
fn review_preserves_app_ownership_and_widen_uses_the_explicit_writer() -> Result<()> {
    #[derive(Model)]
    #[model(name = "desk.Note", table = "desk_note")]
    struct Short {
        id: Key<Self>,
        #[column(max_len = 80)]
        title: String,
    }
    #[derive(Model)]
    #[model(name = "desk.Note", table = "desk_note")]
    struct Longer {
        id: Key<Self>,
        title: String,
    }
    #[derive(Model)]
    #[model(name = "other.Note", table = "other_note")]
    struct Other {
        id: Key<Self>,
    }
    let root = tempfile::tempdir()?;
    let base = || Migrations::new(root.path());
    let first = base()
        .model::<Short>()
        .make_app(&AppMigration::new("desk", "initial"))?
        .unwrap();
    let bytes = std::fs::read(&first)?;
    let next = base().model::<Longer>().model::<Other>();
    let review = ["--app", "desk", "--name", "longer", "--dry-run", "--review"];
    let human = make_migration(&next, &review)?;
    assert!(human.contains("--widen desk.Note title") && human.contains("80 to unlimited"));
    assert!(!human.contains("other.Note"));
    let mut args = review.to_vec();
    args.push("--json");
    let json: serde_json::Value = serde_json::from_str(&make_migration(&next, &args)?)?;
    assert_eq!(
        json["decisions"],
        serde_json::json!([
            { "op": "widen", "model": "desk.Note", "field": "title", "from": 80, "to": null }
        ])
    );
    assert!(json["blocker"].is_string());
    assert_eq!(json["automatic"], serde_json::json!([]));
    assert!(next.review_draft().is_err());
    assert!(
        next.review_app_draft(&AppMigration::new("desk", "longer").depends_on("other", "missing"))
            .is_err()
    );
    assert!(
        next.review_app_draft(&AppMigration::new("desk", "initial"))
            .is_err()
    );
    assert!(
        next.review_app_draft(
            &AppMigration::new("desk", "longer").upgrade(Upgrade::widen::<Longer>("title"))
        )
        .is_err()
    );
    let scope = &review[..4];
    // Copy the suggested command into the same CLI. Without the app
    // identifiers this would enter the numbered-only reader.
    let target = [scope, &["--depends", "desk.initial"]].concat();
    for suffix in [&[][..], &["--dry-run"]] {
        let error = make_migration(&next, &[&target[..], suffix].concat()).unwrap_err();
        let Error::Schema(reason) = error else {
            panic!("expected a schema decision")
        };
        let (_, flags) = reason
            .rsplit_once("nuages migrations make ")
            .expect("review hint");
        let args: Vec<_> = flags.split_whitespace().collect();
        assert!(args.ends_with(&target));
        let review = make_migration(&next, &args)?;
        assert!(review.contains("--widen desk.Note title"));
        let preview = review
            .lines()
            .find_map(|s| s.strip_prefix("Next: nuages migrations make "))
            .unwrap();
        let mut args: Vec<_> = preview.split_whitespace().collect();
        assert!(args.ends_with(&target));
        args.extend(["--widen", "desk.Note", "title"]);
        let planned: serde_json::Value = serde_json::from_str(&make_migration(&next, &args)?)?;
        assert!(!planned.is_null());
    }
    for invalid in [&["--depends", "other.missing"][..], &["--join"]] {
        let message = make_migration(&next, &[scope, invalid].concat())
            .unwrap_err()
            .to_string();
        assert!(!message.contains("--review"));
    }
    for options in [
        &["--dry-run", "--review", "--widen", Longer::NAME, "title"][..],
        &["--widen", "Note", "title"],
        &["--widen", Longer::NAME, "missing"],
        &["--widen", Longer::NAME, "--dry-run"],
        &[
            "--widen",
            Longer::NAME,
            "title",
            "--widen",
            Longer::NAME,
            "title",
        ],
    ] {
        assert!(make_migration(&next, &[scope, options].concat()).is_err());
    }
    let flags = ["--widen", Longer::NAME, "title", "--dry-run"];
    let preview = make_migration(&next, &[scope, &flags].concat())?;
    let spec = AppMigration::new("desk", "longer").upgrade(Upgrade::widen::<Longer>("title"));
    assert_eq!(
        preview,
        serde_json::to_string_pretty(&next.preview_app(&spec)?)?
    );
    assert_eq!(std::fs::read_dir(first.parent().unwrap())?.count(), 1);
    make_migration(&next, &[scope, &flags[..3]].concat())?;
    assert_eq!(std::fs::read(first)?, bytes);
    assert_eq!(next.graph()?.nodes.len(), 2);
    let sibling = AppMigration::new("other", "initial");
    assert_eq!(
        next.review_app_draft(&sibling)?.automatic,
        next.preview_app(&sibling)?.unwrap().changes
    );
    assert!(!root.path().join("apps/other").exists());
    Ok(())
}

#[test]
fn blocked_review_keeps_independent_key_changes_in_text_and_json() -> Result<()> {
    #[derive(Model)]
    #[model(name = "desk.Note", table = "note")]
    struct Before {
        id: Key<Self>,
        #[column(max_len = 80)]
        title: String,
        #[column(max_len = 40)]
        slug: String,
        code: i64,
    }
    #[derive(Model)]
    #[model(name = "desk.Note", table = "note", unique(slug))]
    struct After {
        id: Key<Self>,
        #[column(max_len = 160)]
        title: String,
        #[column(max_len = 40)]
        slug: String,
        #[column(unique)]
        code: i64,
    }
    let root = tempfile::tempdir()?;
    Migrations::new(root.path()).model::<Before>().make()?;
    let next = Migrations::new(root.path()).model::<After>();
    let blocked = make_migration(&next, &[]).unwrap_err();
    let Error::Schema(reason) = blocked else {
        panic!("expected a schema decision")
    };
    assert!(reason.ends_with("nuages migrations make --dry-run --review"));
    let text = make_migration(&next, &["--dry-run", "--review"])?;
    let json: serde_json::Value = serde_json::from_str(&make_migration(
        &next,
        &["--dry-run", "--review", "--json"],
    )?)?;
    assert!(text.contains("--widen desk.Note title") && text.contains("separately"));
    assert_eq!(json["decisions"][0]["op"], "widen");
    assert!(json["blocker"].as_str().unwrap().contains("separately"));
    let changes = json["automatic"].as_array().unwrap();
    for field in ["slug", "code"] {
        assert!(text.contains(&format!("add unique key on desk.Note({field})")));
        assert!(changes.contains(&serde_json::json!({
            "op":"alter_key", "model":"desk.Note", "columns":[field], "unique":true, "add":true,
        })));
    }
    assert!(next.make_with(&[Upgrade::widen::<After>("title")]).is_err());
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    Ok(())
}

#[test]
fn review_lists_each_module_and_distinguishes_defaults_without_showing_literals() -> Result<()> {
    #[derive(Model)]
    #[model(name = "desk.Task", table = "desk_task")]
    struct Before {
        id: Key<Self>,
        rank: i64,
    }
    #[derive(Model)]
    #[model(name = "desk.Task", table = "desk_task")]
    struct After {
        id: Key<Self>,
        #[column(default = 91827364)]
        rank: i64,
        #[column(default = "private-note")]
        note: Option<String>,
        #[column(default = "private-state")]
        state: String,
    }
    let root = tempfile::tempdir()?;
    let first = Migrations::new(root.path())
        .module(
            "retired",
            "CREATE TABLE old_internal (id INTEGER PRIMARY KEY)",
        )
        .module(
            "ledger",
            "CREATE TABLE ledger_internal (id INTEGER PRIMARY KEY)",
        )
        .model::<Before>()
        .make()?
        .unwrap();
    let original = std::fs::read(&first)?;
    let next = Migrations::new(root.path())
        .module(
            "ledger",
            "CREATE TABLE ledger_internal (id INTEGER PRIMARY KEY, note TEXT)",
        )
        .module(
            "added",
            "CREATE TABLE new_internal (id INTEGER PRIMARY KEY)",
        )
        .model::<After>();
    let text = make_migration(&next, &["--dry-run", "--review"])?;
    let json = make_migration(&next, &["--dry-run", "--review", "--json"])?;
    for output in [&text, &json] {
        for hidden in [
            "CREATE TABLE",
            "_internal",
            "private-note",
            "private-state",
            "91827364",
        ] {
            assert!(
                !output.contains(hidden),
                "review exposed an SQL or default value"
            );
        }
    }
    let data: serde_json::Value = serde_json::from_str(&json)?;
    assert_eq!(
        data["automatic"],
        serde_json::json!([{"op":"add_module","name":"added"}])
    );
    let decisions = data["decisions"].as_array().unwrap();
    for (name, removed) in [("ledger", false), ("retired", true)] {
        assert!(text.contains(&format!("module {name}:")));
        assert!(
            decisions
                .contains(&serde_json::json!({"op":"manual_module","name":name,"removed":removed}))
        );
    }
    for field in ["rank", "note"] {
        assert!(decisions.iter().any(|d| d["op"] == "manual"
            && d["field"] == field
            && d["reason"].as_str().unwrap().contains("future inserts")));
    }
    assert!(
        decisions
            .iter()
            .any(|d| d["op"] == "fill" && d["field"] == "state" && d["has_default"] == true)
    );
    assert!(next.make().is_err());
    assert_eq!(std::fs::read(&first)?, original);
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    Ok(())
}
