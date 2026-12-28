use nuages::prelude::*;
use serde_json::json;

fn localized() -> App {
    App::new("Festival")
        .locale(
            Locale::new("en", "English")
                .message("common", "Tickets")
                .plural(
                    "remaining",
                    [("one", "{count} seat"), ("other", "{count} seats")],
                ),
        )
        .locale(
            Locale::new("fr", "Français")
                .message("page", "Places <disponibles>")
                .plural(
                    "remaining",
                    [("one", "{count} place"), ("other", "{count} places")],
                ),
        )
        .locale(Locale::new("pl", "Polski").plural(
            "remaining",
            [
                ("one", "{count} miejsce"),
                ("few", "{count} miejsca"),
                ("other", "{count} miejsc"),
            ],
        ))
}

#[tokio::test]
async fn negotiation_preserves_wire_values_and_knows_the_display_timezone() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app=localized().api_only().route(Route::get("show","/show/",||json!({"type":"object"}),|ctx:Context|async move {
        let loc=ctx.locale();
        let url=ctx.url_for_query("show",&[],&[("lang",ctx.language())])?;
        assert!(ctx.url_for_query("show",&[],&[("lang","missing")]).is_err());
        let instant="2026-12-31T23:30:00Z".parse::<UtcDateTime>()?;
        let day="2026-12-31".parse::<Date>()?;
        let amount="12345.60".parse::<Decimal<12,2>>()?;
        ctx.json(json!({
            "url":url,"amount":amount,"day":day,"instant":instant,"display":loc.number(amount)?,
            "one":loc.plural("remaining",1)?,"few":loc.plural("remaining",2)?,
            "common":loc.message("common")?,"dayLabel":loc.date(day)?,
            "east":loc.instant(instant,"Asia/Seoul")?, "west":loc.instant(instant,"America/New_York")?
        }))
    }).public());
    let site = app.project(root.path())?;
    let report = site.translation_report("fr")?;
    assert!(
        report
            .iter()
            .any(|r| r.key == "remaining" && r.plural && r.locale == Some("fr"))
    );
    assert!(
        report
            .iter()
            .any(|r| r.key == "common" && !r.plural && r.locale == Some("en"))
    );
    site.migrations().make()?;
    site.migration_command("apply").await?;
    let app = site.start().await?;
    let mut browser = app.client();
    let spec = browser.get("/openapi.json").await?.json()?;
    assert_eq!(
        spec["paths"]["/show/"]["get"]["parameters"][0]["schema"]["enum"],
        json!(["ko", "en", "fr", "pl"])
    );
    let best = browser
        .raw(
            "GET",
            "/show/",
            &[("accept-language", "ko;q=0, en;q=0.4, fr-CA;q=0.9")],
            b"",
        )
        .await?
        .expect_status(200);
    assert_eq!(best.header("content-language"), Some("fr"));
    assert!(best.header("set-cookie").is_none());
    let fr = best.json()?;
    assert_eq!(fr["url"], "/show/?lang=fr");
    assert_eq!(fr["display"], "12\u{202f}345,60");
    assert_eq!(fr["one"], "1 place");
    assert_eq!(fr["common"], "Tickets");
    let en = browser
        .get("/show/?lang=en")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(en["few"], "2 seats");
    assert!(en["east"].as_str().unwrap().contains("2027"));
    assert!(en["west"].as_str().unwrap().contains("2026"));
    assert!(en["dayLabel"].as_str().unwrap().contains("2026"));
    for key in ["amount", "day", "instant"] {
        assert_eq!(fr[key], en[key]);
    }
    assert_eq!(
        browser.get("/show/?lang=pl").await?.json()?["few"],
        "2 miejsca"
    );
    browser.get("/show/?lang=unknown").await?.expect_status(400);
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn app_template_escapes_translations_and_persists_only_explicit_choices() -> Result<()> {
    let root = tempfile::tempdir()?;
    let p = localized()
        .template(
            "festival.html",
            r#"{% extends "base.html" %}{% block main %}
        {{ tr("page") }} {{ plural("remaining", 2) }} {{ "23:30:00"|local_time }}
        {{ "2026-12-31"|local_date }} {{ "2026-12-31T23:30:00Z"|local_instant("Asia/Seoul") }}
        {{ "1000.50"|local_number }}
    {% endblock %}"#,
        )
        .route(
            Route::page("show", "/show/", |ctx: Context| async move {
                ctx.template("festival.html", json!({}))
            })
            .public(),
        )
        .project(root.path())?;
    p.migrations().make()?;
    p.migration_command("apply").await?;
    let app = p.start().await?;
    let mut browser = app.client();
    let result = browser.get("/show/?lang=fr").await?.expect_status(200);
    let html = result.text()?;
    assert!(html.contains("Places &lt;disponibles&gt;") && html.contains("2 places"));
    assert!(html.contains("23:30") && html.contains("2027") && html.contains("1\u{202f}000,50"));
    assert!(html.contains(r#"<html lang="fr">"#));
    assert!(
        result
            .header("set-cookie")
            .unwrap()
            .starts_with("nuages_lang=fr;")
    );
    assert_eq!(
        browser.get("/show/").await?.header("content-language"),
        Some("fr")
    );
    Ok(())
}

#[test]
fn invalid_languages_or_plural_rules_fail_before_serving() {
    for locale in [
        Locale::new("fr; insecure", "x"),
        Locale::new("fr", "x").plural("seat", [("one", "single")]),
        Locale::new("en", "x"),
        Locale::new("es", "x")
            .message("seat", "a")
            .message("seat", "b"),
    ] {
        assert!(matches!(
            localized().locale(locale).project("."),
            Err(Error::Schema(_))
        ));
    }
}

#[cfg(feature = "html")]
#[tokio::test]
async fn app_and_admin_share_buttons_labels_and_validation_messages() -> Result<()> {
    #[derive(Model)]
    #[model(name = "catalog.Book", table = "i18n_book")]
    #[schema(fields(id, title, version))]
    struct Book {
        id: Key<Self>,
        #[column(max_len = 5)]
        title: String,
        version: Revision,
    }
    impl Policy for Book {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
        fn can_create(actor: &Actor) -> bool {
            actor.is_staff()
        }
        fn can_admin(actor: &Actor) -> bool {
            actor.is_staff()
        }
    }
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CHOICES: AtomicUsize = AtomicUsize::new(0);
    let form = Form::new()
        .field(
            Input::text("title")
                .label("Book format")
                .help("Submission method")
                .required()
                .choices(&[("mail", "By post"), ("desk", "In person")]),
        )
        .field(
            Input::text("branch")
                .label("Library branch")
                .choices_for(|_| {
                    CHOICES.fetch_add(1, Ordering::Relaxed);
                    vec![("private".into(), "Branch <1>".into())]
                }),
        );
    let wire = form.schema()?;
    let fr = Locale::new("fr", "Français")
        .message("form.returns", "Retours")
        .message("help.catalog.Book.title", "Au plus cinq caractères.")
        .message("field.returns.title", "Dépôt")
        .message("help.returns.title", "Méthode <publique>")
        .message("choice.returns.title.mail", "Par <courrier>")
        .message("choice.branch.private", "Do not translate dynamic records")
        .message("error.returns.title.invalid_value", "Mode <inconnu>")
        .message("save", "Enregistrer")
        .message("new", "Nouveau livre")
        .message("admin", "Bibliothèque")
        .message("admin.catalog.Book", "Livres <en stock>")
        .message("add", "Ajouter")
        .message("field.title", "Titre <court>")
        .message("error.validation_failed", "Entrée incorrecte")
        .message("error.too_long", "Trop long <cinq>");
    let root = tempfile::tempdir()?;
    let project = App::new("Books")
        .accounts(Accounts::username())
        .locale(fr)
        .locale(
            Locale::new("fr-CA", "Français canadien")
                .message("new", "Nouvel ouvrage")
                .message("field.catalog.Book.title", "Titre canadien"),
        )
        .form(
            FormView::new(
                "returns",
                form,
                || json!({"type":"object"}),
                |ctx, values| async move { ctx.json(json!({"title": values.text("title")?})) },
            )
            .page("/returns/", "Returns")
            .api("/api/returns/"),
        )
        .template("start.html", r#"{{ tr("save") }} · {{ t("save") }}"#)
        .route(
            Route::page("start", "/start/", |ctx| async move {
                ctx.template("start.html", json!({}))
            })
            .public(),
        )
        .mount(
            Resource::<Book>::new()
                .pages("/books/")
                .api("/api/books/")
                .with_schema(Schema::new().field(
                    Book::TITLE,
                    FieldOptions::new().help("Up to five characters."),
                ))
                .admin(Admin::at("/admin/books/").label("Books")),
        )
        .project(root.path())?;
    let report = project.translation_report("fr-CA")?;
    let item = |key: &str| report.iter().find(|row| row.key == key).unwrap();
    assert_eq!(item("field.catalog.Book.title").locale, Some("fr-CA"));
    assert_eq!(item("choice.returns.title.mail").locale, Some("fr"));
    assert_eq!(item("choice.returns.title.desk").locale, None);
    assert_eq!(
        item("error.catalog.Book.title.too_long")
            .resolved_key
            .as_deref(),
        Some("error.too_long")
    );
    assert!(
        !report
            .iter()
            .any(|row| row.key.starts_with("choice.returns.branch."))
    );
    assert!(project.translation_report("missing").is_err());
    assert_eq!(CHOICES.load(Ordering::Relaxed), 0);
    let spec = project.describe();
    assert_eq!(
        spec["paths"]["/api/returns/"]["post"]["requestBody"]["content"]["application/json"]["schema"],
        wire
    );
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user("librarian", &password).await?;
    app.auth()?.set_staff(actor.id, true).await?;
    let mut browser = app.client();
    browser
        .post_json(
            "/api/auth/login/",
            json!({"username":"librarian","password":password}),
        )
        .await?
        .expect_status(200);
    let start = browser.get("/start/?lang=fr-CA").await?.expect_status(200);
    assert!(start.text()?.contains("Enregistrer · Enregistrer"));
    for (url, heading, label) in [
        ("/books/new/?lang=fr-CA", "Nouvel ouvrage", "Titre canadien"),
        (
            "/admin/books/add/?lang=fr",
            "Ajouter",
            "Titre &lt;court&gt;",
        ),
    ] {
        let response = browser.get(url).await?.expect_status(200);
        let text = response.text()?;
        assert!(text.contains(heading) && text.contains("Enregistrer"));
        assert!(text.contains(label) && text.contains("Au plus cinq caractères."));
    }
    let form = browser
        .get("/returns/?lang=fr-CA")
        .await?
        .expect_status(200);
    let text = form.text()?;
    assert!(text.contains("Retours") && text.contains("Dépôt"));
    assert!(text.contains("Méthode &lt;publique&gt;"));
    assert!(text.contains(r#"value="mail">Par &lt;courrier&gt;"#));
    assert!(text.contains(r#"value="desk">In person"#));
    assert!(text.contains("Branch &lt;1&gt;") && text.contains("Library branch"));
    assert!(!text.contains("Do not translate dynamic records"));
    let plain = browser.get("/returns/?lang=en").await?.expect_status(200);
    assert!(plain.text()?.contains("Book format") && plain.text()?.contains("Submission method"));
    let invalid = browser
        .post_form("/returns/?lang=fr", &[("title", "other")])
        .await?
        .expect_status(422);
    assert!(invalid.text()?.contains("Mode &lt;inconnu&gt;"));
    let problem = browser
        .post_json("/api/returns/?lang=fr", json!({"title":"other"}))
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(problem["errors"][0]["code"], "invalid_value");
    assert_eq!(problem["errors"][0]["message"], "Mode <inconnu>");
    let response = browser
        .post_json("/api/returns/?lang=fr", json!({"title":"mail"}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(response, json!({"title":"mail"}));
    assert!(
        browser
            .get("/admin/books/?lang=fr")
            .await?
            .expect_status(200)
            .text()?
            .contains("Livres &lt;en stock&gt;")
    );
    let invalid = browser
        .post_form("/admin/books/add/?lang=fr", &[("title", "invalid")])
        .await?
        .expect_status(422);
    assert!(invalid.text()?.contains("Trop long &lt;cinq&gt;"));
    assert!(!invalid.text()?.contains("Trop long <cinq>"));
    let api = browser
        .post_json("/api/books/?lang=fr", json!({"title":"invalid"}))
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(api["title"], "Entrée incorrecte");
    assert_eq!(api["errors"][0]["message"], "Trop long <cinq>");
    assert_eq!(api["errors"][0]["path"], json!(["title"]));
    assert_eq!(api["errors"][0]["code"], "too_long");
    assert_eq!(api["errors"][0]["params"]["max"], 5);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn account_links_and_app_mail_follow_the_request_locale() -> Result<()> {
    let mailer = nuages::mail::Mailer::local();
    let root = tempfile::tempdir()?;
    let project = App::new("Contacts")
        .api_only()
        .locale(
            Locale::new("fr", "Français")
                .message("mail.verify.subject", "Vérifier votre adresse")
                .message(
                    "mail.verify.body",
                    "Lien de vérification\n{link}\nUsage unique.",
                )
                .message("mail.reset.subject", "Mot de passe oublié")
                .message("mail.reset.body", "Voici le lien\n{link}")
                .message("mail.receipt.subject", "Inscription")
                .message("mail.receipt.body", "Vous êtes inscrit."),
        )
        .accounts(
            Accounts::email()
                .signup()
                .password_confirmation()
                .verification_url("https://client.example.test/verify")
                .reset_url("https://client.example.test/recover")
                .mailer(mailer.clone()),
        )
        .route(
            Route::get(
                "preview",
                "/preview/",
                || json!({"type":"string"}),
                |ctx| async move {
                    let mail = ctx.locale().mail("receipt", "reader@example.test")?;
                    assert_eq!(mail.subject(), "Inscription");
                    ctx.json(mail.text())
                },
            )
            .public(),
        )
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.client();
    assert_eq!(
        client
            .get("/preview/?lang=fr")
            .await?
            .expect_status(200)
            .json()?,
        "Vous êtes inscrit."
    );
    let password = UuidKey::<()>::new_v4()?.to_string();
    let email = "reader@example.test";
    client
        .post_json(
            "/api/auth/signup/?lang=fr",
            json!({
                "username":"reader","email":email,"password":password,"password_confirm":password
            }),
        )
        .await?
        .expect_status(202);
    let mail = mailer.take().ok_or(Error::Internal)?;
    assert_eq!(mail.subject(), "Vérifier votre adresse");
    let secret = mail
        .text()
        .lines()
        .nth(1)
        .and_then(|line| line.strip_prefix("https://client.example.test/verify?token="))
        .ok_or(Error::Internal)?;
    app.auth()?.confirm_email(secret, &password).await?;
    for (tag, subject) in [("fr", "Mot de passe oublié"), ("en", "Reset your password")] {
        client
            .post_json(
                &format!("/api/auth/password/reset/?lang={tag}"),
                json!({"email":email}),
            )
            .await?
            .expect_status(204);
        let reset = mailer.take().ok_or(Error::Internal)?;
        assert_eq!(reset.subject(), subject);
        assert_eq!(
            reset
                .text()
                .matches("https://client.example.test/recover?token=")
                .count(),
            1
        );
    }
    app.close().await;
    Ok(())
}

#[test]
fn account_copy_must_keep_the_authoritative_link_on_a_line_by_itself() {
    for (subject, body) in [
        ("Broken\nheader", "{link}"),
        ("Reset", "No link"),
        ("Reset", "{link}\n{link}"),
        ("Reset", "other={link}"),
    ] {
        let invalid = Locale::new("fr", "Français")
            .message("mail.reset.subject", subject)
            .message("mail.reset.body", body);
        assert!(matches!(
            App::new("Invalid").locale(invalid).project("."),
            Err(Error::Schema(_))
        ));
    }
}
