//! Identical consumer flows on a private SQLite file or an isolated server.
//! The ignored test is selected explicitly by ./db verify --types.
use nuages::Client;
use nuages::prelude::*;
use serde_json::json;

#[path = "../../../testing/isolated.rs"]
mod isolated;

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
    let at = Query::new(Slot::DAY.eq(day).and(Slot::OPENING.eq(Some(same))));
    assert_eq!(tx.one(&at).await?.id, slot.id);
    tx.update(&at, slot.id, None, vec![Slot::OPENING.set(None)])
        .await?;
    let cleared = tx.one(&Query::new(Slot::OPENING.is_null())).await?;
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
                ],
            )
            .await?
            .expect_status(303);
        let current = client.get(&detail).await?.json()?;
        assert_eq!(current["day"], "2027-05-03");
        assert_eq!(current["starts_at"], "2027-05-02T23:30:00Z");
        assert_eq!(current["doors_at"], "08:00:00.000001");
    }
    Ok(())
}

async fn exercise(url: Option<String>) -> Result<()> {
    let root = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let mut definition = agenda::app().model::<Slot>();
    if let Some(url) = url {
        definition = definition.database_url(&url);
    }
    let p = definition.project(root.path())?;
    p.migrations().make()?;
    p.migration_command("apply").await?;
    assert!(p.migrations().make()?.is_none());
    let app = p.start().await?;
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
            json!({"title":"Night","room":"Blue","track":"jazz"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let key = event["id"].as_str().unwrap();
    calendar(&app, &mut c, key).await?;
    app.close().await;
    p.migration_command("apply").await?;
    let reopened = p.start().await?;
    let mut tx = reopened.transaction().await?;
    assert_eq!(
        tx.one(&Query::new(Slot::OPENING.is_null()))
            .await?
            .day
            .to_string(),
        "1969-12-31"
    );
    tx.rollback().await?;
    reopened.close().await;
    Ok(())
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
