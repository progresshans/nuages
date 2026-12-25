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
