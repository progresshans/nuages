//! Two staff members operate separate entry desks. Only a committed admission
//! earns revenue and produces a notice, even on retries and oversubscription.
use nuages::{Application, Client, Result};
use serde_json::{Value, json};

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":name,"password":password}),
        )
        .await?
        .expect_status(200);
    client.csrf().await?;
    Ok(client)
}

async fn talk(
    client: &mut Client,
    event: &str,
    title: &str,
    track: &str,
    price: &str,
    capacity: u32,
) -> Result<String> {
    let row = client
        .post_json(
            &format!("/api/events/{event}/talks/"),
            json!({"title":title,"track":track,"price_usd":price,"capacity":capacity}),
        )
        .await?
        .expect_status(201)
        .json()?;
    Ok(row["id"].as_str().unwrap().to_owned())
}

fn gate(talk: &str) -> String {
    format!("/api/talks/{talk}/admissions/")
}

#[cfg(feature = "html")]
async fn reconciliation(
    app: &Application,
    desk: &mut Client,
    receipt: &Value,
    report: &str,
) -> Result<()> {
    async fn screen(client: &mut Client, path: &str) -> Result<String> {
        let response = client.get(path).await?.expect_status(200);
        Ok(response.text()?.replace("&#x2f;", "/"))
    }
    const GROUP: &str = "admission_readers";
    const LIST: &str = "/admin/admissions/";
    let detail = format!("{LIST}{}/", receipt["id"].as_str().unwrap());
    let history = format!("{detail}history/");
    let search = format!("{LIST}?q=pen");
    let filtered = format!("{LIST}?talk=Opening");
    let sorted = format!("{LIST}?sort=talk");
    let user = app.test_user("counter_reader").await?;
    let auth = app.auth()?;
    auth.provision_staff(user.id(), GROUP, "agenda.Admission.view")
        .await?;
    let mut missing_talk = user.login().await?;
    // Neither the scanner role nor admission access alone can infer titles
    // through the directory, a guessed URL, or query controls.
    for client in [desk, &mut missing_talk] {
        assert!(!screen(client, "/admin/").await?.contains(LIST));
        for path in [LIST, &detail, &history, &search, &filtered, &sorted] {
            client.get(path).await?.expect_status(403);
        }
    }

    auth.set_permission(GROUP, "agenda.Talk.view", true).await?;
    let mut reader = user.login().await?;
    assert!(screen(&mut reader, "/admin/").await?.contains(LIST));
    reader.get(report).await?.expect_status(403);
    let html = screen(&mut reader, &sorted).await?;
    assert!(html.find("Duet").unwrap() < html.find("Opening").unwrap());
    assert!(!html.contains("badge") && !html.contains("returning"));
    for path in [&detail, &search, &filtered] {
        let html = screen(&mut reader, path).await?;
        assert!(html.contains("Opening") && html.contains("19.99"));
        assert!(!html.contains("Duet") && !html.contains("Other talk"));
        assert!(!html.contains("badge") && !html.contains("returning"));
    }
    let changes = screen(&mut reader, &history).await?;
    assert!(!changes.contains("badge") && !changes.contains("returning"));
    let by_badge = screen(&mut reader, &format!("{LIST}?q=returning")).await?;
    assert!(!by_badge.contains(&detail) && !by_badge.contains("19.99"));
    for key in ["badge=returning", "sort=badge", "talk:blank=null"] {
        reader
            .get(&format!("{LIST}?{key}"))
            .await?
            .expect_status(400);
    }
    // Read-only registration installs no editor, even for a direct request.
    reader
        .get(&format!("{detail}change/"))
        .await?
        .expect_status(404);
    Ok(())
}

async fn directory(
    app: &Application,
    desk: &mut Client,
    second: &mut Client,
    event: &str,
    other_event: &str,
    staff: i64,
    password: &str,
) -> Result<()> {
    let path = format!("/api/events/{event}/talks/");
    let initial = desk.get(&path).await?.expect_status(200).json()?;
    assert_eq!(initial["items"].as_array().unwrap().len(), 4);
    assert!(initial["next"].is_null());
    desk.get(&format!("{path}?page=2"))
        .await?
        .expect_status(400);
    desk.get(&format!("{path}?admitted=1"))
        .await?
        .expect_status(400);
    let opening = initial["items"][0]["id"].as_str().unwrap();
    // A second badge for Opening must not duplicate its row in the listing.
    desk.post_json(&gate(opening), json!({"badge":"return-guest"}))
        .await?
        .expect_status(201);
    assert!(app.jobs().unwrap().deliver_one().await?);
    for (flag, expected) in [
        (true, vec!["Opening", "Duet", "Finale"]),
        (false, vec!["Practice"]),
    ] {
        let filtered = desk
            .get(&format!("{path}?admitted={flag}"))
            .await?
            .expect_status(200)
            .json()?;
        let titles: Vec<_> = filtered["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles, expected);
        assert!(filtered["next"].is_null());
    }

    // Equal prices span two full pages. A cheaper talk comes last. The
    // existing talks in other tracks and the other event must stay out.
    let mut expected = Vec::new();
    for i in 0..41 {
        let title = format!("Session {i}");
        let price = if i == 40 { "0.07" } else { "4.50" };
        let id = talk(desk, event, &title, "expo", price, 2).await?;
        expected.push(json!({
            "id":id, "title":title, "track":"expo", "price_usd":price, "capacity":2, "remaining":2
        }));
    }
    let metrics = app.metrics();
    let read = async |client: &mut Client, path: &str| -> Result<(Value, u64)> {
        let before = metrics.database_snapshot().attempts;
        let body = client.get(path).await?.expect_status(200).json()?;
        Ok((body, metrics.database_snapshot().attempts - before))
    };
    let (first, budget) = read(desk, &format!("{path}?track=expo&admitted=false")).await?;
    assert!(budget > 0);
    assert_eq!(first["items"], json!(&expected[..20]));
    let next = first["next"].as_str().unwrap();
    assert!(next.contains("admitted=false"));
    desk.get(&next.replace("admitted=false", "admitted=true"))
        .await?
        .expect_status(400);
    app.client().get(next).await?.expect_status(401);
    desk.get(&next.replace("track=expo", "track=main"))
        .await?
        .expect_status(400);
    desk.get(&next.replace(&path, &format!("/api/events/{other_event}/talks/")))
        .await?
        .expect_status(400);

    // A new head would shift an offset page. The link stays at the same
    // boundary and another authorized desk can pick up the next shift.
    talk(desk, event, "New head", "expo", "7.00", 1).await?;
    let (middle, attempts) = read(second, next).await?;
    assert_eq!(attempts, budget);
    assert_eq!(middle["items"], json!(&expected[20..40]));
    let last = middle["next"].as_str().unwrap();
    assert!(last.contains("admitted=false"));
    app.auth()?
        .set_membership(staff, "admission_editors", false)
        .await?;
    second.get(last).await?.expect_status(401);
    login(app, "gate_staff", password)
        .await?
        .get(last)
        .await?
        .expect_status(403);
    let (tail, attempts) = read(desk, last).await?;
    assert_eq!(attempts, budget);
    assert_eq!(tail["items"], json!(&expected[40..]));
    assert_eq!(tail.get("next"), Some(&Value::Null));
    Ok(())
}

async fn last_seat(
    app: &Application,
    first: &mut Client,
    second: &mut Client,
    talk: &str,
) -> Result<Value> {
    let url = gate(talk);
    let (a, b) = tokio::join!(
        first.post_json(&url, json!({"badge":"gate-a"})),
        second.post_json(&url, json!({"badge":"gate-b"})),
    );
    let (a, b) = (a?, b?);
    let (winner, loser, badge, other) = if a.status() == 201 {
        (a, b, "gate-a", second)
    } else {
        (b, a, "gate-b", first)
    };
    assert_eq!(loser.expect_status(409).json()?["code"], "sold_out");
    let receipt = winner.json()?;
    assert_eq!(winner.status(), 201);
    assert_eq!(receipt["paid_usd"], "0.02");
    // A second desk can recover the same receipt after the room fills.
    let retry = other
        .post_json(&url, json!({"badge":badge}))
        .await?
        .expect_status(200);
    assert_eq!(retry.json()?, receipt);
    let audit = app.audit("agenda.Talk", talk.parse().unwrap()).await?;
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[1].fields, ["remaining"]);
    assert_eq!(audit[1].request_id, winner.header("x-request-id").unwrap());
    let sales = app
        .audit(
            "agenda.Admission",
            receipt["id"].as_str().unwrap().parse().unwrap(),
        )
        .await?;
    assert_eq!(sales.len(), 1);
    assert_eq!(sales[0].request_id, audit[1].request_id);
    Ok(receipt)
}

pub(super) async fn exercise(app: &Application, event: &str, password: &str) -> Result<()> {
    let report = format!("/api/events/{event}/report/");
    let add = format!("/api/events/{event}/talks/");
    let mut visitor = app.client();
    visitor.get(&report).await?.expect_status(401);
    let paths = visitor.get("/openapi.json").await?.json()?;
    let directory_get = &paths["paths"]["/api/events/{event}/talks/"]["get"];
    assert_eq!(directory_get["security"], json!([{"session":[]}]));
    let parameters = directory_get["parameters"].as_array().unwrap();
    for name in ["track", "admitted", "after"] {
        assert!(
            parameters
                .iter()
                .any(|p| p["in"] == "query" && p["name"] == name)
        );
    }
    assert!(!parameters.iter().any(|p| p["name"] == "page"));
    let posted = &paths["paths"]["/api/events/{event}/talks/"]["post"];
    let schema = &posted["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(schema["additionalProperties"], false);
    let fields = &schema["properties"];
    assert_eq!(fields.as_object().unwrap().len(), 4);
    assert_eq!(fields["title"]["maxLength"], 120);
    assert_eq!(fields["track"]["maxLength"], 48);
    assert_eq!(fields["capacity"]["type"], "integer");
    assert_eq!(fields["capacity"]["x-integer-token"], true);
    assert_eq!(fields["capacity"]["minimum"], 1);
    assert_eq!(fields["capacity"]["maximum"], u32::MAX);
    assert_eq!(fields["price_usd"]["type"], "string");
    assert_eq!(fields["price_usd"]["x-scale"], 2);
    assert_eq!(fields["price_usd"]["x-precision"], 18);
    let summary =
        &posted["responses"]["201"]["content"]["application/json"]["schema"]["properties"];
    assert_eq!(summary["price_usd"]["format"], "decimal");
    assert_eq!(summary["id"]["type"], "string");
    let sales = &paths["paths"]["/api/talks/{talk}/admissions/"]["post"];
    let check_in = &sales["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(check_in["required"], json!(["badge"]));
    assert_eq!(check_in["properties"]["badge"]["maxLength"], 48);
    assert_eq!(check_in["properties"]["badge"]["writeOnly"], true);
    for code in ["200", "201"] {
        assert!(sales["responses"][code]["content"]["application/json"]["schema"]["properties"]["paid_usd"].is_object());
    }
    assert_eq!(
        paths["paths"]["/api/events/{event}/report/"]["get"]["security"],
        json!([{"session":[]}])
    );

    let mut desk = login(app, "planner", password).await?;
    desk.get(&report).await?.expect_status(404);
    let valid = json!({"title":"Demo","track":"main","price_usd":"1.00","capacity":2});
    for (name, value) in [
        ("title", json!("한".repeat(121))),
        ("title", json!("한\0글")),
        ("title", json!(" \t ")),
        ("track", json!("bad track")),
        ("track", json!("A".repeat(49))),
        ("price_usd", json!("-1.00")),
        ("price_usd", json!("1.001")),
        ("price_usd", json!(5)),
        ("capacity", json!(0)),
        ("capacity", json!(4_294_967_296_u64)),
        ("capacity", json!("12")),
        ("capacity", json!(1.0)),
        ("remaining", json!(1)),
    ] {
        let mut body = valid.clone();
        body[name] = value;
        let response = desk
            .post_json(&add, body)
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(response["errors"][0]["path"], json!([name]));
    }
    desk.get(&report).await?.expect_status(404);
    let intro = talk(&mut desk, event, "Opening", "main", "19.99", 2).await?;
    let duet = talk(&mut desk, event, "Duet", "main", "19.99", 2).await?;
    let late = talk(&mut desk, event, "Finale", "main", "0.02", 1).await?;
    talk(&mut desk, event, "Practice", "studio", "8", 1).await?;
    let empty = desk.get(&report).await?.expect_status(200).json()?;
    assert_eq!(empty["attendees"], 0);
    assert_eq!(empty["total_usd"], "0.00");

    let staff = app.auth()?.create_user("gate_staff", password).await?;
    app.auth()?.set_staff(staff.id, true).await?;
    let mut other = login(app, "gate_staff", password).await?;
    other.get(&report).await?.expect_status(403);
    other
        .get(&format!("{add}?admitted=true"))
        .await?
        .expect_status(403);
    other
        .post_json(
            &add,
            json!({"title":"Private","track":"main","price_usd":"10.00","capacity":1}),
        )
        .await?
        .expect_status(403);
    other
        .post_json(&gate(&late), json!({"badge":"visitor"}))
        .await?
        .expect_status(403);
    app.auth()?
        .provision_staff(staff.id, "admission_editors", "agenda.manage")
        .await?;
    let mut second = login(app, "gate_staff", password).await?;

    let badge = json!({"badge":"returning"});
    for invalid in ["contains spaces".to_owned(), "a".repeat(49)] {
        let response = desk
            .post_json(&gate(&intro), json!({"badge":invalid}))
            .await?
            .expect_status(422);
        assert_eq!(response.json()?["errors"][0]["path"], json!(["badge"]));
        assert!(!response.text()?.contains(&invalid));
    }
    let forged = json!({"badge":"returning","paid_usd":"0.00"});
    desk.post_json(&gate(&intro), forged)
        .await?
        .expect_status(422);
    // Two desks can scan the same badge at once. There is still room
    // after one succeeds, so the second tentative decrement must roll back.
    let door = gate(&intro);
    let (a, b) = tokio::join!(
        desk.post_json(&door, badge.clone()),
        second.post_json(&door, badge.clone()),
    );
    let (a, b) = (a?, b?);
    let mut statuses = [a.status(), b.status()];
    statuses.sort();
    assert_eq!(statuses, [200, 201]);
    let first = a.json()?;
    assert_eq!(b.json()?, first);
    let audit = app.audit("agenda.Talk", intro.parse().unwrap()).await?;
    assert_eq!(audit.len(), 2);
    let encore = desk
        .post_json(&gate(&duet), badge.clone())
        .await?
        .expect_status(201)
        .json()?;
    let winner = last_seat(app, &mut desk, &mut second, &late).await?;

    let separate = desk
        .post_json(
            "/api/events/",
            json!({"title":"Other","room":"B","track":"workshop"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let other_event = separate["id"].as_str().unwrap();
    let foreign = talk(&mut desk, other_event, "Other talk", "main", "99.99", 3).await?;
    let independent = desk
        .post_json(&gate(&foreign), badge)
        .await?
        .expect_status(201)
        .json()?;

    let stats = desk.get(&report).await?.expect_status(200).json()?;
    assert_eq!(stats["attendees"], 2);
    assert_eq!(stats["admissions"], 3);
    assert_eq!(stats["total_usd"], "40.00");
    assert_eq!(
        stats["highest"],
        json!({"id":intro,"title":"Opening","price_usd":"19.99"})
    );
    let rows = stats["items"].as_array().unwrap();
    let ranks: Vec<_> = rows
        .iter()
        .map(|t| (&t["title"], &t["price_rank"], &t["remaining"]))
        .collect();
    assert_eq!(
        json!(ranks),
        json!([
            ["Opening", 1, 1],
            ["Duet", 1, 1],
            ["Finale", 2, 0],
            ["Practice", 1, 1]
        ])
    );
    let next = desk
        .get(&format!("{report}?page=2"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(next["items"], json!([]));
    assert_eq!(next["total_usd"], stats["total_usd"]);
    let jobs = app.jobs().unwrap();
    for _ in 0..4 {
        assert!(jobs.deliver_one().await?);
    }
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    let sales: Vec<_> = notices
        .iter()
        .filter(|n| n.resource == "agenda.Admission")
        .collect();
    assert_eq!(sales.len(), 4);
    #[cfg(feature = "html")]
    reconciliation(app, &mut desk, &first, &report).await?;
    for receipt in [first, encore, winner, independent] {
        let id = receipt["id"].as_str().unwrap();
        assert_eq!(
            sales
                .iter()
                .filter(|n| n.object_id == id && n.action == "admit" && n.version == 1)
                .count(),
            1
        );
    }
    directory(
        app,
        &mut desk,
        &mut second,
        event,
        other_event,
        staff.id,
        password,
    )
    .await
}
