//! Input-only rows share one declaration, including custom rules, across
//! browser slots, JSON positions, typed submissions and the API contract.
use nuages::prelude::*;
use serde_json::{Value, json};

fn line() -> Form {
    Form::new()
        .field(Input::positive_i64("product").required())
        .field(Input::integer("units").min(1).json_u32().required())
        .field(
            Input::text("tags")
                .repeated()
                .choices(&[("a", "A"), ("b", "B")]),
        )
        .field(Input::text("note").trim())
        .field(Input::text("secret").secret())
        .validate_with(|row| {
            if row.integer("units")? > 5 {
                return Err(Error::field("units", "per_order_limit"));
            }
            Ok(())
        })
}

fn order() -> Form {
    Form::new().field(Input::text("reference")).formset(
        FormSet::new("lines", line())
            .label("Products")
            .extra(3)
            .min_rows(1)
            .max_rows(3)
            .validate_with(|rows| {
                let mut products = std::collections::BTreeSet::new();
                let mut total = 0;
                for row in rows {
                    if !products.insert(row.values().integer("product")?) {
                        return Err(row.error("product", "duplicate_product"));
                    }
                    total += row.values().integer("units")?;
                }
                if total > 8 {
                    return Err(Error::field("lines", "cart_limit"));
                }
                Ok(())
            }),
    )
}

fn issue(result: Result<Values>, expected: &[&str], code: &str) {
    let Err(Error::Validation(errors)) = result else {
        panic!("expected validation error {expected:?} {code}");
    };
    assert_eq!(errors[0].path, expected);
    assert_eq!(errors[0].code, code);
}

#[test]
fn cleaned_rows_have_shared_typed_and_openapi_shapes() -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Cart {
        lines: Vec<Line>,
    }
    #[derive(serde::Deserialize)]
    struct Line {
        product: String,
        units: u32,
        tags: Vec<String>,
    }

    let form = order();
    let schema = form.schema()?;
    let lines = &schema["properties"]["lines"];
    assert_eq!(schema["required"], json!(["lines"]));
    assert_eq!(lines["minItems"], 1);
    assert_eq!(lines["maxItems"], 3);
    assert_eq!(lines["items"]["additionalProperties"], false);
    let rule = jsonschema::draft202012::new(&schema).unwrap();
    let valid = json!({"lines":[{"product":"9223372036854775807","units":2,"tags":["a","b"],"note":" blue "}]});
    assert!(rule.is_valid(&valid));
    let json = form.json(&serde_json::to_vec(&valid)?)?;
    let html = form.encoded(b"lines.0.product=&lines.0.units=&lines.0.note=++&lines.7.product=9223372036854775807&lines.7.tags=a&lines.7.units=2&lines.7.tags=b&lines.7.note=+blue+")?;
    assert_eq!(json.list("lines")?, html.list("lines")?);
    assert_eq!(html.list("lines")?[0]["note"], "blue");
    let cart: Cart = html.into_typed()?;
    assert_eq!(cart.lines.len(), 1);
    assert_eq!(cart.lines[0].product, i64::MAX.to_string());
    assert_eq!(cart.lines[0].units, 2);
    assert_eq!(cart.lines[0].tags, ["a", "b"]);
    for bad in [
        json!(42),
        json!("0"),
        json!(""),
        json!("01"),
        json!("9223372036854775808"),
    ] {
        let mut bad_input = valid.clone();
        bad_input["lines"][0]["product"] = bad;
        assert!(!rule.is_valid(&bad_input));
        assert!(form.json(&serde_json::to_vec(&bad_input)?).is_err());
    }
    Ok(())
}

#[test]
fn omitted_optional_group_stays_distinct_from_explicit_empty_input() -> Result<()> {
    let form = Form::new().formset(FormSet::new("lines", line()));
    assert!(form.json(b"{}")?.get("lines").is_none());
    assert!(form.encoded(b"")?.get("lines").is_none());
    assert!(form.json(br#"{"lines":[]}"#)?.list("lines")?.is_empty());
    assert!(
        form.encoded(b"lines.4.units=&lines.4.product=")?
            .list("lines")?
            .is_empty()
    );

    // A failed application check never becomes a successful, missing row,
    // even if the check neglected to return a field-level explanation.
    let reject = Form::new()
        .formset(FormSet::new("rows", line()).validate_with(|_| Err(Error::Validation(vec![]))));
    assert!(reject.json(br#"{"rows":[]}"#).is_err());
    Ok(())
}

#[test]
fn a_blank_textarea_does_not_create_a_row_or_move_later_errors() -> Result<()> {
    let group = |tags| {
        Form::new().formset(FormSet::new(
            "rows",
            Form::new()
                .field(Input::text("title").required())
                .field(tags),
        ))
    };
    let form = group(Input::text("tags").repeated());
    let values =
        form.encoded(b"rows.0.tags=%0D%0A&rows.2.title=ok&rows.2.tags=%0D%0Acloud%0D%0A")?;
    assert_eq!(
        values.list("rows")?,
        &[json!({"title":"ok","tags":["cloud"]})]
    );
    issue(
        form.encoded(b"rows.0.tags=%0A&rows.2.tags=item"),
        &["rows", "2", "title"],
        "required",
    );
    issue(
        form.encoded(b"rows.0.extra="),
        &["rows", "0", "extra"],
        "unknown_field",
    );
    for field in [
        Input::text("tags").repeated().choices(&[("a", "A")]),
        Input::text("tags").repeated().widget("labels.html"),
    ] {
        let result = group(field).encoded(b"rows.0.tags=%0D%0A");
        let Err(Error::Validation(errors)) = result else {
            panic!("a discrete value is present");
        };
        assert!(
            errors
                .iter()
                .any(|issue| issue.path == ["rows", "0", "title"])
        );
    }
    Ok(())
}

#[test]
fn skip_only_blank_html_rows_and_keep_original_slots_for_each_issue() -> Result<()> {
    let form = order();
    for bad in [br#"{}"#.as_slice(), br#"{"lines":[]}"#] {
        issue(form.json(bad), &["lines"], "required");
    }
    issue(
        form.encoded(b"lines.0.product=&lines.0.units="),
        &["lines"],
        "required",
    );
    issue(
        form.json(br#"{"lines":[{}]}"#),
        &["lines", "0", "product"],
        "required",
    );
    issue(form.json(br#"{"lines":{}}"#), &["lines"], "invalid_type");
    issue(
        form.json(br#"{"lines":[null]}"#),
        &["lines", "0"],
        "invalid_type",
    );
    issue(
        form.json(br#"{"lines":[{"product":1,"units":2}]}"#),
        &["lines", "0", "product"],
        "invalid_type",
    );
    issue(
        form.json(br#"{"lines":[{"product":"","units":2}]}"#),
        &["lines", "0", "product"],
        "invalid_value",
    );
    issue(
        form.encoded(b"lines.8.extra="),
        &["lines", "8", "extra"],
        "unknown_field",
    );
    issue(
        form.encoded(b"lines.0.product=&lines.7.product=2"),
        &["lines", "7", "units"],
        "required",
    );
    issue(
        form.encoded(b"lines.1.units=1&lines.1.product=4&lines.1.tags=a&lines.1.tags=bad"),
        &["lines", "1", "tags", "1"],
        "invalid_value",
    );
    issue(
        form.encoded(b"lines.3.product=1&lines.3.units=6"),
        &["lines", "3", "units"],
        "per_order_limit",
    );
    issue(
        form.encoded(b"lines.10.product=1&lines.10.units=1&lines.2.product=1&lines.2.units=2"),
        &["lines", "10", "product"],
        "duplicate_product",
    );
    issue(
        form.json(br#"{"lines":[{"product":"1","units":5},{"product":"2","units":4}]}"#),
        &["lines"],
        "cart_limit",
    );
    issue(form.json(br#"{"lines":[{"product":"1","units":1},{"product":"2","units":1},{"product":"3","units":1},{}]}"#), &["lines"], "too_many_rows");
    for data in [
        "lines.0.units=1&lines.0.units=1",
        "lines.00.units=1",
        "lines.%2B1.units=1",
        "lines.0.units.x=1",
        "lines.9999999999999999999999999.units=1",
        "lines=",
    ] {
        assert!(form.encoded(data.as_bytes()).is_err(), "{data}");
    }
    assert!(matches!(
        form.json(br#"{"lines":[{"product":"1","product":"2","units":1}]}"#),
        Err(Error::Invalid(_))
    ));
    for invalid in [
        order().field(Input::text("lines")),
        order().formset(FormSet::new("lines", line())),
        Form::new().formset(FormSet::new("bad.name", line())),
        Form::new().formset(FormSet::new("a", order())),
        Form::new().formset(FormSet::new("a", line()).min_rows(2).max_rows(1)),
        Form::new().field(Input::positive_i64("id").json_u32()),
    ] {
        assert!(matches!(invalid.schema(), Err(Error::Schema(_))));
    }
    Ok(())
}

#[cfg(all(feature = "sqlite", feature = "html"))]
#[tokio::test]
async fn browser_and_api_map_business_errors_without_replaying_secrets() -> Result<()> {
    let root = tempfile::tempdir()?;
    let view = FormView::new(
        "cart.checkout",
        order(),
        || json!({"type":"object"}),
        |ctx, values| async move {
            let lines: Value = values.into_typed()?;
            if lines["lines"][0]["product"] == "7" {
                // A command sees only submitted rows, so its first index is zero.
                let mut issue = FieldError::new("lines", "stock_changed");
                issue.path.extend(["0".into(), "product".into()]);
                return Err(Error::Validation(vec![issue]));
            }
            #[cfg(feature = "i18n")]
            if lines["lines"][0]["product"] == "9" {
                let issue = |path: &[&str], code| {
                    let mut error = FieldError::new("", code);
                    error.path = path.iter().map(|s| (*s).to_owned()).collect();
                    error
                };
                return Err(Error::Validation(vec![
                    issue(&["lines", "0", "product", "0", "units"], "stock_changed"),
                    issue(&["reference", "0", "product"], "stock_changed"),
                    issue(&["other", "0", "product"], "stock_changed"),
                    issue(&["lines", "00", "product"], "stock_changed"),
                    issue(&["lines", "0"], "stock_changed"),
                    issue(&["lines", "0", "product"], "unknown_field"),
                ]));
            }
            if ctx.is_form() {
                Response::redirect("/cart/")
            } else {
                ctx.json(json!({}))
            }
        },
    )
    .page("/cart/", "Checkout")
    .api("/api/cart/");
    let site = App::new("Shop").accounts(Accounts::username()).form(view);
    #[cfg(feature = "i18n")]
    let site = site.locale(
        Locale::new("en", "English")
            .message("error.stock_changed", "Review the order.")
            .message("error.unknown_field", "Unknown input.")
            .message(
                "error.cart.checkout.product.unknown_field",
                "Wrong field-specific message.",
            )
            .message(
                "error.cart.checkout.product.stock_changed",
                "Choose a replacement.",
            )
            .message(
                "error.cart.checkout.units.stock_changed",
                "Check the quantity.",
            )
            .message(
                "error.cart.checkout.reference.stock_changed",
                "Check the reference.",
            ),
    );
    let project = site.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut c = app.client();
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("shopper", &password).await?;
    c.post_json(
        "/api/auth/login/",
        json!({"username":"shopper","password":password}),
    )
    .await?
    .expect_status(200);
    let page = c.get("/cart/").await?.expect_status(200);
    assert!(page.text()?.contains("name=\"lines.2.product\""));
    assert!(!page.text()?.contains("name=\"lines.3.product\""));
    assert!(!page.text()?.contains("name=\"lines.2.product\" required"));
    for (product, units, path) in [("4", "", "lines.2.units"), ("7", "1", "lines.2.product")] {
        let response = c
            .post_form(
                "/cart/",
                &[
                    ("reference", "<ref>"),
                    ("lines.0.product", ""),
                    ("lines.2.product", product),
                    ("lines.2.units", units),
                    ("lines.2.note", "<ok>"),
                    ("lines.2.secret", "private-input"),
                    ("lines.2.tags", "a"),
                    ("lines.2.tags", "b"),
                ],
            )
            .await?
            .expect_status(422);
        let html = response.text()?;
        assert!(html.contains(&format!("href=\"#field-{path}\"")));
        assert!(html.contains(&format!("data-path=\"{path}\"")));
        assert!(html.contains("&lt;ref&gt;") && html.contains("&lt;ok&gt;"));
        assert!(html.contains("value=\"a\" selected") && html.contains("value=\"b\" selected"));
        assert!(!html.contains("private-input"));
    }
    let api = c
        .post_json("/api/cart/", json!({"lines":[{"product":"7","units":1}]}))
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(api["errors"][0]["path"], json!(["lines", "0", "product"]));
    #[cfg(feature = "i18n")]
    {
        let payload = json!({"lines":[{"product":"9","units":1}]});
        let detail = c
            .post_json("/api/cart/?lang=en", payload)
            .await?
            .expect_status(422)
            .json()?;
        let issues = detail["errors"].as_array().unwrap();
        assert_eq!(
            issues[0]["path"],
            json!(["lines", "0", "product", "0", "units"])
        );
        assert_eq!(issues[0]["message"], "Choose a replacement.");
        assert_eq!(issues[1]["message"], "Check the reference.");
        for issue in &issues[2..5] {
            assert_eq!(issue["message"], "Review the order.");
        }
        assert_eq!(issues[5]["message"], "Unknown input.");
        let response = c
            .post_form(
                "/cart/?lang=en",
                &[("lines.2.product", "9"), ("lines.2.units", "1")],
            )
            .await?
            .expect_status(422);
        let html = response.text()?;
        assert!(html.contains(r#"data-path="lines.2.product.0.units""#));
        assert!(html.contains(r##"href="#field-lines.2.product""##));
        assert_eq!(html.matches("Choose a replacement.").count(), 2);
        assert!(
            !html.contains("Check the quantity.")
                && !html.contains("Wrong field-specific message.")
        );
    }
    c.post_form(
        "/cart/",
        &[("lines.2.product", "8"), ("lines.2.units", "1")],
    )
    .await?
    .expect_status(303);
    app.close().await;
    Ok(())
}
