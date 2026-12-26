//! Exercise both sides of the integer performance → UUID booking → UUID
//! ticket relationship through the public application, including after restart.
use agenda::{Reservation, Ticket};
use nuages::{Client, prelude::*};
use serde_json::{Value, json};

const RESERVATIONS: &str = "/api/reservations/";
const TICKETS: &str = "/api/tickets/";

pub(super) struct Saved {
    reservation: UuidKey<Reservation>,
    ticket: UuidKey<Ticket>,
    confirmation: String,
}

fn booking(performance: &str) -> Value {
    json!({
        "performance":performance,"seat":"B-17","pickup_day":"2027-01-02",
        "pickup_at":"14:45","booked_at":"2027-01-01T21:05:15.000001+09:00",
        "price_usd":"42.5","preferences":{"value":{"aisle":true}}
    })
}

fn contract(spec: &Value) {
    let paths = &spec["paths"];
    for (path, method) in [
        ("/api/reservations/{id}/", "get"),
        ("/api/reservations/{id}/confirm/", "post"),
        ("/api/tickets/{id}/", "patch"),
    ] {
        let id = paths[path][method]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["in"] == "path" && p["name"] == "id")
            .unwrap();
        assert_eq!(id["schema"]["format"], "uuid");
    }
    let create = &paths[RESERVATIONS]["post"];
    let fields = &create["requestBody"]["content"]["application/json"]["schema"]["properties"];
    assert!(fields.get("id").is_none() && fields.get("confirmed").is_none());
    assert!(fields["performance"]["pattern"].is_string());
    assert_ne!(fields["performance"]["format"], "uuid");
    assert_eq!(fields["pickup_day"]["format"], "date");
    assert_eq!(fields["pickup_desk"]["type"], json!(["string", "null"]));
    assert_eq!(fields["pickup_desk"]["maxLength"], 100);
    assert_eq!(fields["booked_at"]["format"], "date-time");
    assert_eq!(fields["price_usd"]["x-scale"], 2);
    assert_eq!(fields["preferences"]["type"], json!(["object", "null"]));
    let output = &create["responses"]["201"]["content"]["application/json"]["schema"]["properties"];
    assert_eq!(output["id"]["format"], "uuid");
    assert_eq!(output["pickup_desk"]["type"], json!(["string", "null"]));
    let ticket = &paths[TICKETS]["post"]["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(ticket["properties"]["reservation"]["format"], "uuid");
}

async fn rejected_ids(c: &mut Client, id: UuidKey<Reservation>) -> Result<()> {
    let wrong = booking(&id.to_string());
    let error = c
        .post_json(RESERVATIONS, wrong)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(error["errors"][0]["path"], json!(["performance"]));
    c.get(&format!("/api/performances/{id}/"))
        .await?
        .expect_status(404);

    for invalid in ["1", "not-a-uuid", "0194C0A2-741D-7FB0-A96E-27BB33E0507C"] {
        c.get(&format!("{RESERVATIONS}{invalid}/"))
            .await?
            .expect_status(404);
        let error = c
            .post_json(TICKETS, json!({"reservation":invalid,"holder":"Lee"}))
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(error["errors"][0]["path"], json!(["reservation"]));
    }
    c.post_json(TICKETS, json!({"reservation":1,"holder":"Lee"}))
        .await?
        .expect_status(422);
    // A canonical, absent ID reaches the FK, unlike malformed input.
    let error = c
        .post_json(
            TICKETS,
            json!({"reservation":"0194c0a2-741d-7fb0-a96e-27bb33e0507c","holder":"Lee"}),
        )
        .await?
        .expect_status(409)
        .json()?;
    assert_eq!(error["code"], "constraint");
    Ok(())
}

async fn issue(c: &mut Client, id: UuidKey<Reservation>) -> Result<UuidKey<Ticket>> {
    #[cfg(feature = "html")]
    {
        let url = "/tickets/new/";
        let invalid = c
            .post_form(url, &[("reservation", "1"), ("holder", "Lee")])
            .await?
            .expect_status(422);
        assert!(invalid.text()?.contains(r#"data-path="reservation""#));
        let redirect = c
            .post_form(url, &[("reservation", &id.to_string()), ("holder", "Lee")])
            .await?
            .expect_status(303);
        let location = redirect.header("location").unwrap();
        let id = location
            .strip_prefix("/tickets/")
            .unwrap()
            .strip_suffix('/')
            .unwrap()
            .parse()?;
        let page = c.get(location).await?.expect_status(200);
        assert!(page.text()?.contains("Lee"));
        Ok(id)
    }
    #[cfg(not(feature = "html"))]
    {
        let ticket = c
            .post_json(TICKETS, json!({"reservation":id,"holder":"Lee"}))
            .await?
            .expect_status(201)
            .json()?;
        ticket["id"].as_str().unwrap().parse()
    }
}

async fn reassign_seat(c: &mut Client, id: UuidKey<Reservation>) -> Result<()> {
    #[cfg(feature = "html")]
    {
        let form = c
            .get(&format!("/reservations/{id}/edit/"))
            .await?
            .expect_status(200);
        assert!(form.text()?.contains("B-17"));
        assert!(form.text()?.contains(r#"name="pickup_desk""#));
        let path = format!("/admin/reservations/{id}/change/");
        c.get(&path).await?.expect_status(200);
        c.post_form(
            &path,
            &[
                ("seat", "B-18"),
                ("pickup_day", "2027-01-02"),
                ("pickup_at", "14:45"),
                ("pickup_desk", "동문 B"),
                ("price_usd", "42.50"),
                ("preferences", r#"{"aisle":true}"#),
                ("version", "1"),
            ],
        )
        .await?
        .expect_status(303);
    }
    #[cfg(not(feature = "html"))]
    c.patch_json(
        &format!("{RESERVATIONS}{id}/"),
        json!({"seat":"B-18","pickup_desk":"동문 B","version":1}),
    )
    .await?
    .expect_status(200);
    Ok(())
}

async fn confirm(c: &mut Client, id: UuidKey<Reservation>) -> Result<String> {
    let action = format!("{RESERVATIONS}{id}/confirm/");
    let stale = c
        .post_json(&action, json!({"version":1}))
        .await?
        .expect_status(409)
        .json()?;
    assert_eq!(stale["code"], "stale_version");
    #[cfg(feature = "html")]
    let confirmed = {
        let list = c
            .get("/admin/reservations/?confirmed=false")
            .await?
            .expect_status(200);
        let selected = format!("{id}:2");
        assert!(list.text()?.contains(&selected));
        assert!(list.text()?.contains("동문 B"));
        let bulk = "/admin/reservations/confirm-selected/";
        // A duplicate or an integer key invalidates the entire selection,
        // including the valid reservation submitted first.
        for other in [selected.as_str(), "1:2"] {
            c.post_form(bulk, &[("selected", &selected), ("selected", other)])
                .await?
                .expect_status(400);
        }
        let intact = c
            .get(&format!("{RESERVATIONS}{id}/"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(intact["version"], 2);
        assert_eq!(intact["confirmed"], false);
        let redirect = c
            .post_form(bulk, &[("selected", &selected)])
            .await?
            .expect_status(303);
        let receipt = c
            .get(redirect.header("location").unwrap())
            .await?
            .expect_status(200);
        assert!(receipt.text()?.contains(r#"data-code="completed""#));
        redirect
    };
    #[cfg(not(feature = "html"))]
    let confirmed = c
        .post_json(&action, json!({"version":2}))
        .await?
        .expect_status(200);
    c.post_json(&action, json!({"version":3}))
        .await?
        .expect_status(403);
    Ok(confirmed.header("x-request-id").unwrap().to_owned())
}

pub(super) async fn exercise(
    app: &Application,
    c: &mut Client,
    performance: &str,
    password: &str,
) -> Result<Saved> {
    contract(&c.get("/openapi.json").await?.expect_status(200).json()?);
    let row = c
        .post_json(RESERVATIONS, booking(performance))
        .await?
        .expect_status(201)
        .json()?;
    let reservation: UuidKey<Reservation> = row["id"].as_str().unwrap().parse()?;
    let path = format!("{RESERVATIONS}{reservation}/");
    assert_eq!(row["performance"], performance);
    assert_eq!(row.get("pickup_desk"), Some(&Value::Null));
    assert_eq!(row["confirmed"], false);
    assert_eq!(row["version"], 1);
    c.post_json(RESERVATIONS, booking(performance))
        .await?
        .expect_status(409);
    rejected_ids(c, reservation).await?;
    let ticket = issue(c, reservation).await?;
    let ticket_url = format!("{TICKETS}{ticket}/");
    let linked = c.get(&ticket_url).await?.expect_status(200).json()?;
    assert_eq!(linked["reservation"], json!(reservation));
    c.post_json(TICKETS, json!({"reservation":reservation,"holder":"Other"}))
        .await?
        .expect_status(409);
    c.delete(&format!("{path}?version=1"))
        .await?
        .expect_status(409);

    let mut visitor = app.client();
    visitor.get(&path).await?.expect_status(404);
    visitor.get(&ticket_url).await?.expect_status(404);
    assert_eq!(
        visitor
            .get("/api/tickets/?q=Lee")
            .await?
            .expect_status(200)
            .json()?["items"],
        json!([])
    );
    let staff = app.auth()?.create_user("attendant", password).await?;
    app.auth()?.set_staff(staff.id, true).await?;
    visitor
        .post_json(
            "/api/auth/login/",
            json!({"username":"attendant","password":password}),
        )
        .await?
        .expect_status(200);
    visitor
        .post_json(RESERVATIONS, booking(performance))
        .await?
        .expect_status(403);
    visitor.get(&ticket_url).await?.expect_status(404);
    visitor.get(&path).await?.expect_status(404);
    #[cfg(feature = "html")]
    visitor
        .get("/admin/reservations/")
        .await?
        .expect_status(403);
    c.patch_json(&path, json!({"version":1,"confirmed":true}))
        .await?
        .expect_status(403);
    c.patch_json(&ticket_url, json!({"version":1,"reservation":reservation}))
        .await?
        .expect_status(403);
    c.patch_json(&ticket_url, json!({"version":1,"holder":"Lee J."}))
        .await?
        .expect_status(200);
    reassign_seat(c, reservation).await?;
    let confirmation = confirm(c, reservation).await?;
    c.patch_json(&path, json!({"version":3,"pickup_desk":"West"}))
        .await?
        .expect_status(403);
    c.patch_json(&path, json!({"version":3,"seat":"B-19"}))
        .await?
        .expect_status(403);
    assert!(
        app.jobs()
            .ok_or(Error::Internal)?
            .notifications()
            .await?
            .is_empty()
    );
    Ok(Saved {
        reservation,
        ticket,
        confirmation,
    })
}

pub(super) async fn reopen(
    app: &Application,
    saved: Saved,
    actor: i64,
    password: &str,
) -> Result<()> {
    let Saved {
        reservation,
        ticket,
        confirmation,
    } = saved;
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":"planner","password":password}),
    )
    .await?
    .expect_status(200);
    let row = c
        .get(&format!("{RESERVATIONS}{reservation}/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(row["id"], json!(reservation));
    assert_eq!(row["seat"], "B-18");
    assert_eq!(row["pickup_day"], "2027-01-02");
    assert_eq!(row["pickup_desk"], "동문 B");
    assert_eq!(row["pickup_at"], "14:45:00");
    assert_eq!(row["booked_at"], "2027-01-01T12:05:15.000001Z");
    assert_eq!(row["price_usd"], "42.50");
    assert_eq!(row["preferences"], json!({"value":{"aisle":true}}));
    assert_eq!(row["confirmed"], true);
    assert_eq!(row["version"], 3);
    let named = c
        .get(&format!("{TICKETS}{ticket}/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(named["reservation"], json!(reservation));
    assert_eq!(named["holder"], "Lee J.");
    let audit = app.audit_key("agenda.reservations", reservation).await?;
    assert_eq!(audit.len(), 3);
    assert_eq!(audit[1].fields, ["seat", "pickup_desk"]);
    assert_eq!(audit[2].fields, ["confirmed"]);
    assert_eq!(audit[2].version, Some(3));
    assert_eq!(audit[2].actor_id, actor.to_string());
    assert_eq!(audit[2].request_id, confirmation);
    assert_eq!(audit[2].action, "agenda.confirm");
    assert_eq!(app.audit_key("agenda.tickets", ticket).await?.len(), 2);

    let jobs = app.jobs().ok_or(Error::Internal)?;
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].object_id, reservation.to_string());
    assert_eq!(notices[0].resource, "agenda.reservations");
    assert_eq!(notices[0].action, "agenda.confirm");
    assert_eq!(notices[0].version, 3);
    Ok(())
}
