//! Exercise the same public directory and private registration from a
//! browser and JSON client. Invite issuance is a trusted local operation.
use nuages::{Application, Client, Result};
use serde_json::{Value, json};

const PRIVATE: &str = "internal-speaker-notes";
const BOOKINGS: &str = "/api/bookings/";

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":name,"password":password}),
    )
    .await?
    .expect_status(200);
    c.csrf().await?;
    Ok(c)
}

fn contract(spec: &Value) {
    let paths = &spec["paths"];
    let input = |path: &str, method: &str| {
        &paths[path][method]["requestBody"]["content"]["application/json"]["schema"]
    };
    let output = |path: &str| {
        &paths[path]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"]
    };
    let create = input(BOOKINGS, "post");
    let patch = input("/api/bookings/{id}/", "patch");
    for (op, keys) in [
        (create, &["name", "seat", "workshop", "invite"][..]),
        (patch, &["seat", "reason", "version"][..]),
    ] {
        assert_eq!(op["additionalProperties"], false);
        assert_eq!(op["properties"].as_object().unwrap().len(), keys.len());
        for key in keys {
            assert!(op["properties"][*key].is_object());
            assert!(op["required"].as_array().unwrap().contains(&json!(key)));
        }
    }
    assert_eq!(create["properties"]["invite"]["writeOnly"], true);
    assert_eq!(create["properties"]["seat"]["x-minimum"], "1");
    let booking = output("/api/bookings/{id}/");
    for key in ["attendee", "invite", "reason", "badge_name"] {
        assert!(booking.get(key).is_none());
    }
    let listing = output("/api/workshops/{id}/");
    assert_eq!(listing["speaker"]["type"], json!(["object", "null"]));
    assert_eq!(
        listing["speaker"]["properties"].as_object().unwrap().len(),
        1
    );
    assert!(listing["speaker"]["properties"]["name"].is_object());
    assert_eq!(listing["summary"]["readOnly"], true);
    assert!(paths["/api/workshops/"].get("post").is_none());
}

async fn directory(staff: &mut Client, guest: &mut Client) -> Result<(String, String)> {
    let speaker = staff
        .post_json(
            "/api/staff/speakers/",
            json!({"name":"Jo <Kim>", "profile":PRIVATE,"listed":true}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(speaker["profile"], PRIVATE);
    let speaker_id = speaker["id"].as_str().unwrap();
    let speaker_url = format!("/api/staff/speakers/{speaker_id}/");
    guest.get(&speaker_url).await?.expect_status(404);
    let workshop = staff
        .post_json(
            "/api/staff/workshops/",
            json!({"title":"Studio practice","day":"2028-05-09","speaker":speaker_id}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let key = workshop["id"].as_str().unwrap();
    let url = format!("/api/workshops/{key}/");
    let public = json!({
        "id":key, "title":"Studio practice", "day":"2028-05-09",
        "speaker":{"name":"Jo <Kim>"}, "summary":"Studio practice · Jo <Kim>",
    });
    for reader in [&mut *guest, &mut *staff] {
        assert_eq!(reader.get(&url).await?.expect_status(200).json()?, public);
        assert_eq!(
            reader.get("/api/workshops/").await?.json()?["items"],
            json!([public])
        );
        #[cfg(feature = "html")]
        for path in ["/workshops/", &format!("/workshops/{key}/")] {
            let html = reader.get(path).await?.expect_status(200);
            assert!(html.text()?.contains("Jo &lt;Kim&gt;"));
            assert!(!html.text()?.contains(PRIVATE));
        }
    }
    // Reuse both authenticated attendees in a new workshop, where neither
    // has a booking and each can present an independently issued invitation.
    let other = staff
        .post_json(
            "/api/staff/workshops/",
            json!({"title":"Open rehearsal","day":"2028-05-10","speaker":speaker_id}),
        )
        .await?
        .expect_status(201)
        .json()?;
    staff
        .patch_json(&speaker_url, json!({"version":1,"listed":false}))
        .await?
        .expect_status(200);
    // Directory consent narrows even the editor's view. A hidden speaker
    // leaves neither their name, a raw key, nor a computed summary behind.
    for reader in [guest, staff] {
        let after = reader.get(&url).await?.expect_status(200).json()?;
        assert_eq!(
            after,
            json!({"id":key,"title":"Studio practice","day":"2028-05-09","speaker":null})
        );
        #[cfg(feature = "html")]
        {
            let page = reader
                .get(&format!("/workshops/{key}/"))
                .await?
                .expect_status(200);
            assert!(!page.text()?.contains("Kim") && !page.text()?.contains(PRIVATE));
        }
    }
    Ok((key.to_owned(), other["id"].as_str().unwrap().to_owned()))
}

async fn reserve_first(app: &Application, planner: &mut Client, workshop: &str) -> Result<()> {
    let code = agenda::issue_invite(app, workshop, "planner").await?;
    #[cfg(feature = "html")]
    {
        let path = "/bookings/new/";
        let page = planner.get(path).await?.expect_status(200);
        assert!(page.text()?.contains("name=\"invite\""));
        assert!(!page.text()?.contains("name=\"reason\""));
        let mut data = [
            ("name", "Planner"),
            ("workshop", workshop),
            ("invite", code.as_str()),
            ("seat", "0"),
        ];
        let error = planner.post_form(path, &data).await?.expect_status(422);
        assert!(!error.text()?.contains(&code));
        data[3].1 = "1";
        planner.post_form(path, &data).await?.expect_status(303);
    }
    #[cfg(not(feature = "html"))]
    {
        planner.get("/bookings/new/").await?.expect_status(404);
        planner.get("/workshops/").await?.expect_status(404);
        planner
            .post_json(
                BOOKINGS,
                json!({"name":"Planner","workshop":workshop,"seat":"1","invite":code}),
            )
            .await?
            .expect_status(201);
    }
    let jobs = app.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    Ok(())
}

async fn register(
    app: &Application,
    planner: &mut Client,
    owner: &mut Client,
    workshop: &str,
    password: &str,
) -> Result<Value> {
    let code = agenda::issue_invite(app, workshop, "participant").await?;
    let request = json!({"name":"  Ari  ","workshop":workshop,"seat":"2","invite":code});
    let mut mixed = request.clone();
    mixed["attendee"] = json!("1");
    owner.post_json(BOOKINGS, mixed).await?.expect_status(403);
    let mut missing = request.clone();
    missing.as_object_mut().unwrap().remove("invite");
    owner.post_json(BOOKINGS, missing).await?.expect_status(422);
    // Neither a different account nor a different workshop can use it.
    planner
        .post_json(BOOKINGS, request.clone())
        .await?
        .expect_status(422);
    let mut wrong = request.clone();
    wrong["workshop"] = json!((workshop.parse::<i64>().unwrap() + 1).to_string());
    owner.post_json(BOOKINGS, wrong).await?.expect_status(422);

    let mut taken = request.clone();
    taken["seat"] = json!("1");
    owner.post_json(BOOKINGS, taken).await?.expect_status(409);
    assert!(!app.jobs().unwrap().deliver_one().await?);
    assert_eq!(owner.get(BOOKINGS).await?.json()?["items"], json!([]));
    // Seat 1 was already taken. That failed INSERT must have rolled back
    // the conditional invitation UPDATE. Two browsers retry the same code.
    let mut second = login(app, "participant", password).await?;
    let (a, b) = tokio::join!(
        owner.post_json(BOOKINGS, request.clone()),
        second.post_json(BOOKINGS, request)
    );
    let (a, b) = (a?, b?);
    let (winner, spent) = if a.status() == 201 { (a, b) } else { (b, a) };
    let spent = spent.expect_status(422);
    assert_eq!(spent.json()?["errors"][0]["path"], json!(["invite"]));
    assert!(!spent.text()?.contains(&code));
    assert!(!winner.text()?.contains(&code));
    let booked = winner.expect_status(201).json()?;
    assert_eq!(
        booked,
        json!({"id":booked["id"],"workshop":workshop,"name":"Ari","seat":"2","version":1})
    );
    Ok(booked)
}

pub(super) async fn exercise(app: &Application, password: &str) -> Result<()> {
    let mut planner = login(app, "planner", password).await?;
    let mut guest = app.client();
    contract(
        &guest
            .get("/openapi.json")
            .await?
            .expect_status(200)
            .json()?,
    );
    let (workshop, other) = directory(&mut planner, &mut guest).await?;
    reserve_first(app, &mut planner, &workshop).await?;
    let user = app.auth()?.create_user("participant", password).await?;
    let mut owner = login(app, "participant", password).await?;
    let booked = register(app, &mut planner, &mut owner, &workshop, password).await?;
    let id = booked["id"].as_str().unwrap();
    let detail = format!("{BOOKINGS}{id}/");
    planner.get(&detail).await?.expect_status(404);
    guest.get(&detail).await?.expect_status(404);
    let mut change = json!({"seat":"3","version":1,"reason":"Near the aisle"});
    planner
        .patch_json(&detail, change.clone())
        .await?
        .expect_status(404);
    for name in ["name", "workshop", "invite", "attendee"] {
        let mut mixed = change.clone();
        mixed[name] = json!("forged");
        owner.patch_json(&detail, mixed).await?.expect_status(403);
    }
    owner
        .patch_json(&detail, json!({"version":1,"seat":"3"}))
        .await?
        .expect_status(422);
    change["seat"] = json!("1");
    owner
        .patch_json(&detail, change.clone())
        .await?
        .expect_status(409);
    assert_eq!(owner.get(&detail).await?.json()?, booked);
    // The unique (booking, prior_version) note inserted before save must
    // also roll back. Reusing version 1 with a free seat succeeds.
    change["seat"] = json!("3");
    let moved = owner
        .patch_json(&detail, change.clone())
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(moved["version"], 2);
    assert_eq!(moved["seat"], "3");
    assert!(moved.get("reason").is_none());
    owner.patch_json(&detail, change).await?.expect_status(409);
    #[cfg(feature = "html")]
    {
        let url = format!("/bookings/{id}/edit/");
        let form = owner.get(&url).await?.expect_status(200);
        assert!(form.text()?.contains("name=\"reason\""));
        assert!(!form.text()?.contains("name=\"invite\""));
        owner
            .post_form(
                &url,
                &[
                    ("seat", "4"),
                    ("reason", "Change row"),
                    ("version", "2"),
                    ("name", "Other"),
                ],
            )
            .await?
            .expect_status(403);
        owner
            .post_form(
                &url,
                &[("seat", "4"), ("reason", "Change row"), ("version", "2")],
            )
            .await?
            .expect_status(303);
        let latest = owner.get(&detail).await?.json()?;
        assert_eq!(latest["seat"], "4");
        assert_eq!(latest["version"], 3);
    }
    let history = app.audit("agenda.bookings", id.parse().unwrap()).await?;
    assert_eq!(history.len(), 2 + usize::from(cfg!(feature = "html")));
    assert_eq!(history[0].actor_id, user.id.to_string());
    assert!(history[0].fields.contains(&"badge_name".to_owned()));
    assert!(!history[0].fields.iter().any(|name| name == "invite"));
    for edit in &history[1..] {
        assert_eq!(edit.fields, ["seat"]);
    }
    let jobs = app.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    assert!(notices.iter().any(|n| n.resource == "agenda.bookings"
        && n.object_id == id
        && n.version == 1
        && n.action == "create"));
    contend(app, &mut planner, &mut owner, &other).await
}

// Distinct invitations eliminate the single-code contention tested above.
// These clients instead compete on the workshop's unique seat constraint.
async fn contend(
    app: &Application,
    planner: &mut Client,
    attendee: &mut Client,
    workshop: &str,
) -> Result<()> {
    let invitation = async |name: &str| -> Result<Value> {
        let code = agenda::issue_invite(app, workshop, name).await?;
        Ok(json!({"workshop":workshop,"name":name,"invite":code,"seat":"11"}))
    };
    let left = invitation("planner").await?;
    let right = invitation("participant").await?;
    let (a, b) = tokio::join!(
        planner.post_json(BOOKINGS, left.clone()),
        attendee.post_json(BOOKINGS, right.clone()),
    );
    let (a, b) = (a?, b?);
    let (winner, lost, first, second, mut retry, names) = if a.status() == 201 {
        (a, b, planner, attendee, right, ["planner", "participant"])
    } else {
        (b, a, attendee, planner, left, ["participant", "planner"])
    };
    let winner = winner.expect_status(201);
    assert_eq!(lost.expect_status(409).json()?["code"], "duplicate");
    let jobs = app.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let own = second.get(BOOKINGS).await?.expect_status(200).json()?;
    assert!(
        own["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["workshop"] != workshop)
    );

    // The losing transaction must not have spent its invitation.
    retry["seat"] = json!("12");
    let recovered = second.post_json(BOOKINGS, retry).await?.expect_status(201);
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    let booking_a = winner.json()?;
    let booking_b = recovered.json()?;
    assert_eq!(booking_a["name"], names[0]);
    assert_eq!(booking_b["name"], names[1]);
    assert_eq!(booking_a["seat"], "11");
    assert_eq!(booking_b["seat"], "12");
    let detail = |booking: &Value| format!("{BOOKINGS}{}/", booking["id"].as_str().unwrap());
    let path_a = detail(&booking_a);
    let path_b = detail(&booking_b);
    first.get(&path_b).await?.expect_status(404);
    second.get(&path_a).await?.expect_status(404);
    let move_to = |seat: &str| json!({"seat":seat,"reason":"Near the piano","version":1});
    let (a, b) = tokio::join!(
        first.patch_json(&path_a, move_to("13")),
        second.patch_json(&path_b, move_to("13")),
    );
    let (a, b) = (a?, b?);
    assert!(matches!((a.status(), b.status()), (200, 409) | (409, 200)));
    for (client, path, booked, creation, attempt) in [
        (first, path_a, booking_a, winner, a),
        (second, path_b, booking_b, recovered, b),
    ] {
        let changed = if attempt.status() == 200 {
            let stale = client.patch_json(&path, move_to("15")).await?;
            assert_eq!(stale.expect_status(409).json()?["code"], "stale_version");
            assert_eq!(attempt.json()?["seat"], "13");
            attempt
        } else {
            assert_eq!(attempt.json()?["code"], "duplicate");
            assert_eq!(client.get(&path).await?.expect_status(200).json()?, booked);
            // Reusing the original revision also exercises rollback of the
            // unique (booking, prior_version) reason staged before the update.
            let retry = client
                .patch_json(&path, move_to("14"))
                .await?
                .expect_status(200);
            assert_eq!(retry.json()?["seat"], "14");
            retry
        };
        let current = client.get(&path).await?.expect_status(200).json()?;
        assert_eq!(current, changed.json()?);
        assert_eq!(current["version"], 2);
        let id = booked["id"].as_str().unwrap();
        let actor = app
            .auth()?
            .find_user(booked["name"].as_str().unwrap())
            .await?;
        let history = app.audit("agenda.bookings", id.parse().unwrap()).await?;
        assert_eq!(history.len(), 2);
        for (entry, response, version) in [(&history[0], creation, 1), (&history[1], changed, 2)] {
            assert_eq!(entry.actor_id, actor.id.to_string());
            assert_eq!(entry.version, Some(version));
            assert_eq!(
                response.header("x-request-id"),
                Some(entry.request_id.as_str())
            );
        }
        assert_eq!(history[1].fields, ["seat"]);
        let mut sent = notices
            .iter()
            .filter(|n| n.resource == "agenda.bookings" && n.object_id == id);
        let event = sent.next().unwrap();
        assert_eq!((event.action.as_str(), event.version), ("create", 1));
        assert!(sent.next().is_none());
    }
    // Seat moves are audited, only registration sends a notice.
    assert!(!jobs.deliver_one().await?);
    Ok(())
}
