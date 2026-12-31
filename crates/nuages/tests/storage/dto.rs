//! Consumer-side contracts: schemas and Serde must agree in both directions.
use nuages::{dto, prelude::*};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// Typed keys must not require the referenced model to expose a JSON schema.
struct Product;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Line {
    product: Key<Product>,
    #[schemars(with = "dto::PositiveInteger")]
    quantity: String,
    price: Decimal<6, 2>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Order {
    lines: Vec<Line>,
    #[serde(rename(serialize = "received", deserialize = "requested"))]
    day: Date,
    #[serde(default)]
    urgent: bool,
    #[serde(skip_serializing)]
    checkout_note: String,
    #[serde(skip_deserializing)]
    #[schemars(with = "dto::NonNegativeInteger")]
    total: String,
}

#[test]
fn declared_request_and_response_follow_both_serde_contracts() -> Result<()> {
    let input = dto::request::<Order>();
    let output = dto::response::<Order>();
    for document in [&input, &output] {
        assert!(document.get("$schema").is_none());
        assert!(document.get("$defs").is_none());
        let fields = &document["properties"]["lines"]["items"]["properties"];
        assert_eq!(fields["product"]["type"], "string");
        assert_eq!(fields["product"]["maxLength"], 19);
        assert_eq!(fields["quantity"]["type"], "string");
        assert_eq!(fields["price"]["x-scale"], 2);
        assert_eq!(fields["price"]["x-precision"], 6);
    }
    let page_input = jsonschema::draft202012::new(&dto::request::<Page<Order>>()).unwrap();
    let page_output = jsonschema::draft202012::new(&dto::response::<Page<Order>>()).unwrap();
    let accepts = jsonschema::draft202012::new(&input).unwrap();
    let emits = jsonschema::draft202012::new(&output).unwrap();
    let request = json!({
        "lines":[{"product":"9007199254740993","price":"12.5","quantity":"2"}],
        "requested":"2028-02-29", "checkout_note":"request only"
    });
    assert!(accepts.is_valid(&request));
    let mut order: Order = serde_json::from_value(request.clone())?;
    assert_eq!(order.checkout_note, "request only");
    assert_eq!(order.lines[0].product.get(), 9_007_199_254_740_993);
    order.total = "0".into();
    let mut response = serde_json::to_value(order)?;
    assert_eq!(response["urgent"], false);
    assert_eq!(response["received"], "2028-02-29");
    assert!(response.get("checkout_note").is_none());
    assert_eq!(response["lines"][0]["price"], "12.50");
    assert!(emits.is_valid(&response));
    assert!(!emits.is_valid(&request));
    assert!(!accepts.is_valid(&response));

    // Items keep the parent generator's serialization direction, including
    // the date alias, the decimal scale and the request-only field.
    let page = |item: &Value| json!({"items":[item],"page":1,"has_next":true});
    assert!(page_input.is_valid(&page(&request)));
    assert!(!page_output.is_valid(&page(&request)));
    assert!(page_output.is_valid(&page(&response)));
    assert!(!page_input.is_valid(&page(&response)));
    let mut extra = page(&response);
    extra["total"] = json!(10);
    assert!(!page_output.is_valid(&extra));

    response.as_object_mut().unwrap().remove("urgent");
    assert!(!emits.is_valid(&response));
    response["urgent"] = false.into();
    response["lines"][0]["price"] = "12.5".into();
    assert!(!emits.is_valid(&response));
    for (name, invalid) in [
        ("quantity", json!("0")),
        ("quantity", json!("01")),
        ("product", json!(123)),
        ("price", json!("-0.00")),
        ("price", json!("1.239")),
        ("price", json!("10000")),
        ("extra", json!(true)),
    ] {
        let mut bad = request.clone();
        bad["lines"][0][name] = invalid;
        assert!(!accepts.is_valid(&bad), "{name}");
    }
    Ok(())
}

#[test]
fn checked_counts_keep_string_contracts_and_reject_noncanonical_input() -> Result<()> {
    use dto::{Count, PositiveCount};
    let count = dto::response::<Count>();
    let positive = dto::response::<PositiveCount>();
    assert_eq!(count, dto::response::<dto::NonNegativeInteger>());
    assert_eq!(positive, dto::response::<dto::PositiveInteger>());
    assert_eq!(count, dto::request::<Count>());
    assert_eq!(positive, dto::request::<PositiveCount>());
    let zero_or_more = jsonschema::draft202012::new(&count).unwrap();
    let one_or_more = jsonschema::draft202012::new(&positive).unwrap();
    let wide = "9".repeat(80);
    for raw in ["1", "9007199254740993", &wide] {
        let wire = json!(raw);
        assert!(zero_or_more.is_valid(&wire) && one_or_more.is_valid(&wire));
        assert_eq!(json!(raw.parse::<Count>()?), wire);
        assert_eq!(
            json!(serde_json::from_value::<PositiveCount>(wire.clone())?),
            wire
        );
    }
    assert_eq!(Count::new(u64::MAX)?.as_str(), "18446744073709551615");
    assert_eq!(
        PositiveCount::new(i64::MAX)?.as_str(),
        "9223372036854775807"
    );
    assert_eq!(json!(Count::new(0)?), "0");
    assert!(Count::new(-1).is_err());
    assert!(PositiveCount::new(-1).is_err());
    assert!(PositiveCount::new(0).is_err());
    assert!(serde_json::from_value::<PositiveCount>(json!("0")).is_err());
    assert!(zero_or_more.is_valid(&json!("0")) && !one_or_more.is_valid(&json!("0")));
    let absent: Option<Count> = serde_json::from_value(Value::Null)?;
    assert_eq!(json!(absent), Value::Null);
    for wire in [
        json!(""),
        json!("01"),
        json!("-0"),
        json!("-1"),
        json!("+1"),
        json!("1.0"),
        json!(" 1"),
        json!("１"),
        json!(1),
        json!(false),
        Value::Null,
    ] {
        assert!(!zero_or_more.is_valid(&wire) && !one_or_more.is_valid(&wire));
        assert!(serde_json::from_value::<Count>(wire.clone()).is_err());
        assert!(serde_json::from_value::<PositiveCount>(wire).is_err());
    }
    Ok(())
}

#[test]
fn scalar_contracts_keep_wire_formats_and_wide_counts() {
    let accepted = |schema: Value, value: Value| {
        jsonschema::draft202012::new(&schema)
            .unwrap()
            .is_valid(&value)
    };
    let uuid = json!("01234567-89ab-4cde-8fab-0123456789ab");
    assert!(accepted(dto::response::<UuidKey<Product>>(), uuid.clone()));
    assert!(accepted(dto::request::<UuidRef<Product>>(), uuid.clone()));
    assert!(accepted(dto::request::<ObjectId>(), uuid));
    assert!(accepted(dto::response::<ObjectId>(), json!("42")));
    assert!(!accepted(dto::request::<Revision>(), json!("1")));
    assert!(!accepted(
        dto::response::<Revision>(),
        json!(9_007_199_254_740_992_i64)
    ));
    assert_eq!(dto::request::<Date>()["format"], "date");
    assert_eq!(dto::response::<UtcDateTime>()["format"], "date-time");
    assert!(accepted(dto::request::<LocalTime>(), json!("19:30")));
    assert!(!accepted(dto::request::<LocalTime>(), json!("24:00")));
    assert!(accepted(
        dto::response::<dto::NonNegativeInteger>(),
        json!("900719925474099300000")
    ));
    assert!(!accepted(
        dto::response::<dto::NonNegativeInteger>(),
        json!("-1")
    ));
    assert!(!accepted(dto::request::<Decimal<1, 2>>(), json!("0.00")));
}

#[test]
fn references_only_round_trip_the_typed_key() -> Result<()> {
    // The target deliberately implements no Serde or schema traits.
    #[derive(Deserialize, Serialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Links {
        product: Ref<Product>,
        replacement: Option<Ref<Product>>,
        partner: UuidRef<Product>,
    }
    let input = dto::request::<Links>();
    let output = dto::response::<Links>();
    let accepts = jsonschema::draft202012::new(&input).unwrap();
    let emits = jsonschema::draft202012::new(&output).unwrap();
    let wire = json!({
        "product": "9223372036854775807", "replacement": null,
        "partner": "01234567-89ab-4cde-8fab-0123456789ab"
    });
    let links: Links = serde_json::from_value(wire.clone())?;
    assert_eq!(links.product.id().get(), i64::MAX);
    assert!(links.replacement.is_none());
    assert_eq!(json!(links), wire);
    assert!(accepts.is_valid(&wire) && emits.is_valid(&wire));

    for invalid in [
        json!({"id":"1"}),
        json!("01"),
        json!("0"),
        json!(42),
        json!("9223372036854775808"),
        Value::Null,
    ] {
        let mut bad = wire.clone();
        bad["product"] = invalid;
        assert!(!accepts.is_valid(&bad) && !emits.is_valid(&bad));
        assert!(serde_json::from_value::<Links>(bad).is_err());
    }
    Ok(())
}

#[test]
fn signed_storage_bound_is_exact_for_string_keys_and_quantities() {
    let schemas = [
        dto::request::<Key<Product>>(),
        dto::request::<dto::PositiveI64>(),
        dto::response::<dto::PositiveI64>(),
    ];
    let validators = schemas
        .iter()
        .map(|s| jsonschema::draft202012::new(s).unwrap())
        .collect::<Vec<_>>();
    let check = |raw: &str| {
        let expected = raw.parse::<Key<Product>>().is_ok();
        for validator in &validators {
            assert_eq!(validator.is_valid(&json!(raw)), expected, "{raw}");
        }
    };
    let maximum = i64::MAX.to_string();
    check(&maximum);
    // The first unshared digit can be anywhere in a 19-digit number.
    for i in 0..maximum.len() {
        for digit in 0..=9 {
            let mut value = maximum.clone();
            value.replace_range(i..=i, &digit.to_string());
            check(&value);
        }
    }
    for raw in [
        "0",
        "01",
        "-1",
        "999999999999999999",
        "9223372036854775808",
        "10000000000000000000",
    ] {
        check(raw);
    }
    let wider = json!("9223372036854775808");
    assert!(
        jsonschema::draft202012::new(&dto::response::<dto::PositiveInteger>())
            .unwrap()
            .is_valid(&wider)
    );
    assert!(
        !jsonschema::draft202012::new(&dto::request::<ObjectId>())
            .unwrap()
            .is_valid(&wider)
    );
}

#[cfg(feature = "sqlite")]
#[test]
fn route_uses_the_same_documents_for_openapi() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = App::new("Orders")
        .accounts(Accounts::username())
        .route(Route::post(
            "orders.submit",
            "/submit/",
            dto::request::<Order>,
            dto::response::<Order>,
            |mut ctx| async move {
                let mut order: Order = ctx.input()?;
                order.total = "0".into();
                ctx.json(order)
            },
        ))
        .project(dir.path())?;
    let operation = &project.describe()["paths"]["/submit/"]["post"];
    assert_eq!(
        operation["requestBody"]["content"]["application/json"]["schema"],
        dto::request::<Order>()
    );
    assert_eq!(
        operation["responses"]["200"]["content"]["application/json"]["schema"],
        dto::response::<Order>()
    );
    Ok(())
}

#[cfg(feature = "sqlite")]
mod references;
#[cfg(feature = "sqlite")]
mod typed;

#[test]
fn typed_routes_share_new_model_wire_types_and_decimal_limits() -> Result<()> {
    #[derive(Deserialize, Serialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Offer {
        user: OneToOne<User>,
        amount: WideDecimal<38, 12>,
        token: Uuid,
        packet: Binary,
        delay: TimeDelta,
        email: Email,
        page: Url,
        section: Slug,
        topic: UnicodeSlug,
        template: FilePath,
        tags: PgArray<i64>,
        sizes: PgRange<i32>,
    }

    let input = json!({
        "user":"1", "amount":"12345678901234567890123456.5",
        "packet":"00ff", "delay":"-1", "email":"shop@example.com", "page":"https://example.com/",
        "token":"01234567-89ab-4cde-8fab-0123456789ab", "section":"books", "topic":"도서",
        "template":"offers/new.html", "tags":["9007199254740993"], "sizes":[2, 5]
    });
    let accepts = jsonschema::draft202012::new(&dto::request::<Offer>()).unwrap();
    let emits = jsonschema::draft202012::new(&dto::response::<Offer>()).unwrap();
    assert!(accepts.is_valid(&input));
    assert!(!emits.is_valid(&input));
    let offer: Offer = serde_json::from_value(input.clone())?;
    let output = serde_json::to_value(offer)?;
    assert_eq!(output["amount"], "12345678901234567890123456.500000000000");
    assert_eq!(output["tags"], input["tags"]);
    assert!(emits.is_valid(&output));
    for (name, value) in [
        ("amount", json!("123456789012345678901234567.00")),
        ("user", json!(1)),
        ("tags", json!([1])),
        ("sizes", json!(["2", "5"])),
        ("packet", json!("f")),
        ("delay", json!(-1)),
        ("section", json!("a/b")),
    ] {
        let mut invalid = input.clone();
        invalid[name] = value;
        assert!(!accepts.is_valid(&invalid), "{name}");
        assert!(serde_json::from_value::<Offer>(invalid).is_err(), "{name}");
    }

    let form = Form::new().field(Input::wide_decimal::<38, 12>("amount").non_negative());
    assert_eq!(form.schema()?["properties"]["amount"]["x-precision"], 38);
    form.encoded(b"amount=12345678901234567890123456.500000000001")?;
    assert!(form.json(br#"{"amount":"-0.000000000001"}"#).is_err());
    assert!(
        Form::new()
            .field(Input::wide_decimal::<39, 0>("bad"))
            .schema()
            .is_err()
    );
    assert!(
        Form::new()
            .field(Input::wide_decimal::<1, 2>("bad"))
            .schema()
            .is_err()
    );
    Ok(())
}
