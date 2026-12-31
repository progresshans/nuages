//! Identical consumer flows on a private SQLite file or an isolated server.
//! The ignored test is selected explicitly by ./db verify --types.
use nuages::Client;
use nuages::prelude::*;
use serde_json::json;

use super::isolated;
#[path = "calendar_sql.rs"]
mod calendar_sql;
#[path = "event_submissions.rs"]
mod event_submissions;
#[path = "inquiries.rs"]
mod inquiries;
#[path = "performance_day.rs"]
mod performance_day;
#[cfg(feature = "html")]
#[path = "presentations.rs"]
mod presentations;
#[path = "profile_signup.rs"]
mod profile_signup;
#[path = "rename.rs"]
mod rename;
#[path = "reservations.rs"]
mod reservations;
#[path = "talk_upgrade.rs"]
mod talk_upgrade;
#[path = "talks.rs"]
mod talks;
#[path = "venues.rs"]
mod venues;
#[path = "workshops.rs"]
mod workshops;

#[derive(Model)]
#[model(
    name = "schedule.Slot",
    table = "slot_example",
    unique(day, local_time)
)]
struct Slot {
    id: Key<Self>,
    day: Date,
    local_time: LocalTime,
    opening: Option<UtcDateTime>,
}

async fn calendar(app: &Application, client: &mut Client, event: &str) -> Result<()> {
    let mut tx = app.transaction().await?;
    let day: Date = "1969-12-31".parse()?;
    let time: LocalTime = "23:59:59.999999".parse()?;
    let utc = UtcDateTime::from_local(day, time, "Asia/Seoul")?;
    let slot = tx
        .insert(vec![
            Slot::DAY.set(day),
            Slot::LOCAL_TIME.set(time),
            Slot::OPENING.set(Some(utc)),
        ])
        .await?;
    let same: UtcDateTime = "1969-12-31T14:59:59.999999Z".parse()?;
    let at = QuerySet::new(Slot::DAY.eq(day).and(Slot::OPENING.eq(Some(same))));
    assert_eq!(tx.one(&at).await?.id, slot.id);
    tx.update(&at, slot.id, None, vec![Slot::OPENING.set(None)])
        .await?;
    let cleared = tx.one(&QuerySet::new(Slot::OPENING.is_null())).await?;
    assert_eq!(cleared.local_time, time);
    tx.commit().await?;

    let url = "/api/performances/";
    let create = json!({"event":event,"day":"2028-02-29","doors_at":"17:50","starts_at":"2028-02-29T18:30:00.123456+09:00"});
    let row = client
        .post_json(url, create.clone())
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(row["day"], "2028-02-29");
    assert_eq!(row["doors_at"], "17:50:00");
    assert_eq!(row["starts_at"], "2028-02-29T09:30:00.123456Z");
    let id = row["id"].as_str().unwrap();
    let detail = format!("{url}{id}/");
    let mut guest = app.client();
    guest.get(&detail).await?.expect_status(404);
    for (name, value) in [
        ("day", "2027-02-29"),
        ("doors_at", "24:00"),
        ("starts_at", "2028-03-01T00:00:00"),
        ("starts_at", "2028-03-01T00:00:00.1234567Z"),
    ] {
        let err = client
            .patch_json(&detail, json!({"version":1,(name):value}))
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(err["errors"][0]["path"], json!([name]));
    }
    assert_eq!(client.get(&detail).await?.json()?, row);
    let changed = client
        .patch_json(&detail, json!({"version":1,"starts_at":null}))
        .await?
        .expect_status(200)
        .json()?;
    assert!(changed["starts_at"].is_null());
    assert_eq!(changed["doors_at"], "17:50:00");
    let spec = client.get("/openapi.json").await?.json()?;
    let fields = &spec["paths"][url]["post"]["requestBody"]["content"]["application/json"]["schema"]
        ["properties"];
    assert_eq!(fields["seating"]["type"], json!(["object", "null"]));
    assert_eq!(fields["seating"]["required"], json!(["value"]));
    let items = &spec["paths"][url]["get"]["responses"]["200"]["content"]["application/json"]["schema"]
        ["properties"]["items"]["items"]["properties"];
    assert!(items.get("version").is_some() && items.get("seating").is_none());
    let cards = client.get(url).await?.expect_status(200).json()?;
    let matching = cards["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap();
    assert_eq!(matching["version"], changed["version"]);
    assert!(matching.get("seating").is_none() && changed.get("seating").is_some());
    assert_eq!(fields["fee_usd"]["format"], "decimal");
    assert_eq!(fields["fee_usd"]["x-precision"], 18);
    assert_eq!(fields["fee_usd"]["x-scale"], 2);
    assert_eq!(fields["day"]["format"], "date");
    assert_eq!(fields["starts_at"]["format"], "date-time");
    #[cfg(feature = "html")]
    {
        let form = format!("/admin/performances/{id}/change/");
        client
            .post_form(
                &form,
                &[
                    ("event", event),
                    ("day", "2027-05-03"),
                    ("doors_at", "08:00:00.000001"),
                    ("starts_at", "2027-05-03T08:30:00+09:00"),
                    ("version", "2"),
                    ("fee_usd", "-1.5"),
                ],
            )
            .await?
            .expect_status(303);
        let current = client.get(&detail).await?.json()?;
        assert_eq!(current["day"], "2027-05-03");
        assert_eq!(current["starts_at"], "2027-05-02T23:30:00Z");
        assert_eq!(current["doors_at"], "08:00:00.000001");
        assert_eq!(current["fee_usd"], "-1.50");
        let path = "/admin/performances/pages/schedule/";
        assert_ne!(guest.get(path).await?.status(), 200);
        let download = client.get(path).await?.expect_status(200);
        assert!(
            download
                .header("content-disposition")
                .unwrap()
                .contains("schedule.json")
        );
        let values = download.json()?;
        let item = json!({
            "day": current["day"], "doors_at": current["doors_at"],
            "starts_at": current["starts_at"], "fee_usd": current["fee_usd"],
        });
        assert!(values["items"].as_array().unwrap().contains(&item));
    }
    Ok(())
}

type Usd = Decimal<18, 2>;

#[derive(Model)]
#[model(name = "schedule.Charge", table = "slot_charge")]
struct Charge {
    id: Key<Self>,
    amount: Usd,
}

async fn fees(app: &Application, client: &mut Client, event: &str) -> Result<()> {
    let url = "/api/performances/";
    let amount = "9007199254740992.01";
    let row = client
        .post_json(
            url,
            json!({"event":event, "day":"2028-03-01","doors_at":"09:00","fee_usd":amount}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let detail = format!("{url}{}/", row["id"].as_str().unwrap());
    assert_eq!(client.get(&detail).await?.json()?["fee_usd"], amount);
    for value in [json!(1.25), json!("0.005"), json!("10000000000000000.00")] {
        let rejected = client
            .patch_json(&detail, json!({"version":1,"fee_usd":value}))
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(rejected["errors"][0]["path"], json!(["fee_usd"]));
    }
    let mut tx = app.transaction().await?;
    // Managed resources stay behind their policy. A service can use its
    // own typed ledger to total multiple signed adjustments in one currency.
    let amounts = ["0.10", "0.20", amount, "-9007199254740992.01"];
    let entries = amounts
        .into_iter()
        .map(|s| Ok(vec![Charge::AMOUNT.set(s.parse()?)]))
        .collect::<Result<Vec<_>>>()?;
    tx.insert_many(entries).await?;
    let rows = tx.all(&Charge::order_by(|c| c.amount.asc())).await?;
    let charges: Vec<_> = rows.into_iter().map(|charge| charge.amount).collect();
    assert_eq!(charges.len(), 4);
    assert_eq!(charges[0].to_string(), "-9007199254740992.01");
    assert_eq!(
        Usd::checked_sum(charges)?.checked_mul_int(3)?.to_string(),
        "0.90"
    );
    let old = tx
        .one(&QuerySet::new(Charge::AMOUNT.eq("0.10".parse::<Usd>()?)))
        .await?;
    assert_eq!(old.amount.scaled(), 10);
    tx.rollback().await?;
    let changed = client
        .patch_json(&detail, json!({"version":1,"fee_usd":null}))
        .await?
        .expect_status(200)
        .json()?;
    assert!(changed["fee_usd"].is_null());
    Ok(())
}

#[derive(Model)]
#[model(name = "schedule.Packet", table = "schedule_packet")]
struct Packet {
    id: Key<Self>,
    payload: JsonDocument,
    note: Option<JsonDocument>,
}

async fn documents(app: &Application, c: &mut Client, detail: &str) -> Result<()> {
    let exact = r#"{"$serde_json::private::Number":"42","a":[123456789012345678901234567890,0.0000000000000000000000123456789,1e+300,null,{}],"escaped":"\u0000","label":"<b>upper</b>"}"#;
    let doc: JsonDocument = exact.parse()?;
    let nil: JsonDocument = "null".parse()?;
    let mut tx = app.transaction().await?;
    let saved = tx
        .insert(vec![
            Packet::PAYLOAD.set(nil.clone()),
            Packet::NOTE.set(Some(doc.clone())),
        ])
        .await?;
    assert_eq!(saved.note.as_ref(), Some(&doc));
    let by_id = QuerySet::new(Packet::ID.eq(saved.id));
    assert_eq!(tx.one(&by_id).await?.payload, nil);
    assert!(
        tx.all(&QuerySet::new(Packet::PAYLOAD.eq(doc.clone())))
            .await
            .is_err()
    );
    assert!(tx.all(&by_id.order_by(|row| row.note.asc())).await.is_err());
    tx.update(
        &QuerySet::new(Filter::all()),
        saved.id,
        None,
        vec![Packet::NOTE.set(None)],
    )
    .await?;
    tx.commit().await?;

    let update = |version: u32, doc: serde_json::Value| json!({"version":version,"seating":doc});
    let exact_value = json!({"value":doc});
    let saved = c
        .patch_json(detail, update(1, exact_value.clone()))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(saved["seating"], exact_value);
    assert_eq!(
        c.get(detail).await?.json()?["seating"]["value"].to_string(),
        exact
    );
    #[cfg(feature = "html")]
    {
        let page = format!("/performances/{}/", saved["id"].as_str().unwrap());
        for path in ["/performances/", &page] {
            let response = c.get(path).await?.expect_status(200);
            let html = response.text()?;
            assert!(html.contains("123456789012345678901234567890"), "{path}");
            assert!(!html.contains("<b>upper</b>"));
        }
    }
    for bad in [json!({}), json!({"value":null,"extra":true}), json!([])] {
        c.patch_json(detail, update(2, bad))
            .await?
            .expect_status(422);
    }
    let retained = c
        .patch_json(detail, json!({"version":2,"doors_at":"15:05"}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(retained["seating"], exact_value);
    for (v, doc) in [
        (3, json!({"value":null})),
        (4, json!({"value":{}})),
        (5, json!(null)),
    ] {
        let row = c
            .patch_json(detail, update(v, doc.clone()))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(row.get("seating"), Some(&doc));
    }
    #[cfg(feature = "html")]
    {
        let form = format!(
            "/admin/performances/{}/change/",
            saved["id"].as_str().unwrap()
        );
        for (v, text, want) in [
            ("6", "null", json!({"value":null})),
            ("7", exact, exact_value),
            ("8", "", json!(null)),
        ] {
            c.post_form(
                &form,
                &[
                    ("event", saved["event"].as_str().unwrap()),
                    ("day", "2027-01-02"),
                    ("doors_at", "15:05"),
                    ("seating", text),
                    ("version", v),
                ],
            )
            .await?
            .expect_status(303);
            let row = c.get(detail).await?.expect_status(200).json()?;
            assert_eq!(row.get("seating"), Some(&want));
            let rendered = c.get(&form).await?.expect_status(200);
            assert!(rendered.text()?.contains("name=\"seating\""));
            if v == "7" {
                assert!(rendered.text()?.contains("123456789012345678901234567890"))
            }
        }
    }
    Ok(())
}

// Storage definition shipped before optional fees. Keep this snapshot
// independent of the current app so an incompatible field order is visible.
#[derive(Model)]
#[model(name="agenda.Performance", table="agenda_performance", audit=Required, index(event,day))]
#[schema(fields(id, event, day, doors_at, starts_at, version))]
struct OriginalPerformance {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    event: Ref<agenda::Event>,
    day: Date,
    doors_at: LocalTime,
    starts_at: Option<UtcDateTime>,
    version: Revision,
}

impl Policy for OriginalPerformance {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(|a| a.can("agenda.manage")) {
            Filter::all()
        } else {
            Filter::none()
        }
    }
    fn can_create(actor: &Actor) -> bool {
        actor.can("agenda.manage")
    }
}

async fn exercise(url: Option<String>) -> Result<()> {
    let root = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let project = |app: App| {
        let app = match url.as_deref() {
            Some(url) => app.database_url(url),
            None => app,
        };
        app.project(root.path())
    };
    let schedule = || {
        App::new("Agenda")
            .accounts(Accounts::username().signup().password_confirmation())
            .mount(
                Resource::<agenda::Event>::new()
                    .name("agenda.events")
                    .api("/api/events/"),
            )
            .mount(
                Resource::<OriginalPerformance>::new()
                    .name("agenda.performances")
                    .api("/api/performances/"),
            )
    };
    let previous = project(schedule().module("agenda.talks", talk_upgrade::original))?;
    let first_step = previous.migrations().make()?.unwrap();
    let original = std::fs::read(&first_step)?;
    previous.migration_command("apply").await?;
    let app = previous.start().await?;
    let password = root.path().file_name().unwrap().to_str().unwrap();
    let user = app.auth()?.create_user("planner", password).await?;
    app.auth()?
        .provision_staff(user.id, "team", "agenda.manage")
        .await?;
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":"planner","password":password}),
    )
    .await?
    .expect_status(200);
    let event = c
        .post_json(
            "/api/events/",
            json!({"title":"Blue","room":"Blue","track":"jazz"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let key = event["id"].as_str().unwrap();
    let first = c
        .post_json(
            "/api/performances/",
            json!({"event":key,"day":"2027-01-02","doors_at":"12:00"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let detail = format!("/api/performances/{}/", first["id"].as_str().unwrap());
    // Reversible CHECK changes and table/column additions occupy separate steps.
    let bounded = project(schedule().module("agenda.talks", agenda::register_talks))?;
    let archived = talk_upgrade::upgrade(app, &mut c, &bounded).await?;
    assert_eq!(std::fs::read(&first_step)?, original);
    let postgres = url
        .as_deref()
        .is_some_and(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"));
    let current = |app: App| {
        let app = if postgres {
            agenda::venues::register(app)
        } else {
            app
        };
        project(
            app.route(agenda::talk_directory(CursorKey::generate()?))
                .model::<Slot>()
                .model::<Charge>()
                .model::<Packet>(),
        )
    };
    let p = current(agenda::app())?;
    assert!(p.migrations().make()?.is_some());
    p.migration_command("apply").await?;
    assert!(p.migrations().make()?.is_none());
    let app = p.start().await?;
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":"planner","password":password}),
    )
    .await?
    .expect_status(200);
    archived.verify(&mut c).await?;
    let mut upgraded = c.get(&detail).await?.expect_status(200).json()?;
    assert_eq!(
        upgraded.as_object_mut().unwrap().remove("fee_usd"),
        Some(serde_json::Value::Null)
    );
    assert_eq!(
        upgraded.as_object_mut().unwrap().remove("seating"),
        Some(serde_json::Value::Null)
    );
    assert_eq!(upgraded, first);
    #[cfg(feature = "html")]
    {
        // Both are 1 on a new database. The reference must still have a
        // visible label when the row's own key supplies the heading.
        let event_page = c.get(&format!("/events/{key}/")).await?.expect_status(200);
        // The title and room have the same text. Neither label nor value
        // should disappear from the room field.
        let main = event_page.text()?.split_once("<main").unwrap().1;
        assert!(main.contains("장소"));
        assert_eq!(main.matches("Blue").count(), 2);
        let own = first["id"].as_str().unwrap();
        let page = format!("/performances/{own}/");
        for url in ["/performances/", &page] {
            let response = c.get(url).await?.expect_status(200);
            let html = response.text()?;
            assert!(html.contains(&format!("#{own}")));
            assert!(html.contains("행사 ID"));
        }
    }
    if postgres {
        venues::exercise(&app, &mut c).await?;
    }
    calendar(&app, &mut c, key).await?;
    calendar_sql::exercise(&app).await?;
    performance_day::exercise(&app, &mut c, key).await?;
    fees(&app, &mut c, key).await?;
    documents(&app, &mut c, &detail).await?;
    let booking =
        reservations::exercise(&app, &mut c, first["id"].as_str().unwrap(), password).await?;
    event_submissions::exercise(&app, &mut c, key).await?;
    let messages = inquiries::exercise(&app, &mut c, password).await?;
    let existing = profile_signup::before(&app, &mut c, password).await?;
    app.close().await;

    // Opt in to the signup profile and, on HTML builds, the reconciliation
    // desk. Both features must reuse the installed tables and audit ledger.
    let updated = agenda::app().accounts(agenda::accounts_with_profile());
    #[cfg(feature = "html")]
    let updated = updated.admin(agenda::admission_desk);
    let updated = current(updated)?;
    assert!(updated.migrations().make()?.is_none());
    updated.migration_command("apply").await?;
    let reopened = updated.start().await?;
    inquiries::reopen(&reopened, password, messages).await?;
    profile_signup::exercise(&reopened, password, existing).await?;
    let mut tx = reopened.transaction().await?;
    assert_eq!(
        tx.one(&QuerySet::new(Slot::OPENING.is_null()))
            .await?
            .day
            .to_string(),
        "1969-12-31"
    );
    let payload = tx
        .one(&QuerySet::new(Packet::NOTE.is_null()))
        .await?
        .payload;
    assert_eq!(payload.to_string(), "null");
    tx.rollback().await?;
    reservations::reopen(&reopened, booking, user.id, password).await?;
    talks::exercise(&reopened, key, password).await?;
    workshops::exercise(&reopened, password).await?;
    #[cfg(feature = "html")]
    presentations::exercise(&reopened, password).await?;
    reopened.close().await;
    Ok(())
}

#[tokio::test]
async fn public_guide_keeps_a_place_while_writes_and_logins_share_capacity() -> Result<()> {
    use std::sync::Arc;
    use tokio::sync::Notify;

    // With two places and one reserved for reads a single ordinary POST
    // can fill the write side. Park the handler without sleeping or taking
    // a database lease. No request may wait in this fixture.
    #[derive(Default)]
    struct Gate {
        entered: Notify,
        resume: Notify,
    }
    impl Gate {
        async fn pause(self: Arc<Self>, ctx: Context) -> Result<Response> {
            self.entered.notify_one();
            self.resume.notified().await;
            ctx.json(true)
        }
    }
    let gate = Arc::new(Gate::default());
    let handler = gate.clone();
    let pause = Route::post(
        "agenda.pause",
        "/api/pause/",
        || json!({"type":"object"}),
        || json!({"type":"boolean"}),
        move |ctx| handler.clone().pause(ctx),
    );
    let site = agenda::app()
        .request_capacity(2, 0)
        .request_read_reserve(1)
        .request_write_reserve(0)
        .route(pause)
        .test()
        .await?;
    let mut host = site.user("host").await?;
    let mut reader = site.client();
    let password = UuidKey::<()>::new_v4()?.to_string();
    let auth = site.auth()?;
    auth.create_user("reader", &password).await?;
    let credentials = json!({"username":"reader","password":password});
    let csrf = reader.csrf().await?;
    let computations = auth.password_snapshot().completed;
    let mut parked = std::pin::pin!(host.post_json("/api/pause/", json!({})));
    tokio::select! {
        _ = gate.entered.notified() => {}
        _ = &mut parked => panic!("POST completed before reaching the gate"),
    }

    let login = "/api/auth/login/";
    reader
        .post_json(login, credentials.clone())
        .await?
        .expect_status(503);
    assert_eq!(auth.password_snapshot().completed, computations);
    let guest = reader
        .get("/api/session/")
        .await?
        .expect_status(200)
        .json()?;
    assert!(guest["user"].is_null());
    assert_eq!(guest["csrf"], csrf);
    let guide = reader
        .get("/api/guide/jazz/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(guide["items"], json!([]));
    #[cfg(feature = "html")]
    {
        let page = reader.get("/guide/jazz/").await?.expect_status(200);
        assert!(page.text()?.contains("jazz"));
    }

    gate.resume.notify_one();
    parked.await?.expect_status(200);
    let signed = reader
        .post_json(login, credentials)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(signed["user"]["username"], "reader");
    assert_ne!(signed["csrf"], csrf);
    site.close().await
}

#[tokio::test]
async fn model_values_on_sqlite() -> Result<()> {
    exercise(None).await
}

#[tokio::test]
#[ignore = "run via ./db verify sqlite pg mysql --types"]
async fn model_values_on_isolated_database() -> Result<()> {
    exercise(Some(isolated::database_url()?)).await
}
