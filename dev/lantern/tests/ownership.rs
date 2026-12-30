#![cfg(feature = "sqlite")]
use notes_app::{QUESTIONS, Question, QuestionQueries, Topic, app, suggestions};
use nuages::{
    Client,
    data::{QueryStats, measure_queries},
    prelude::*,
};
use serde_json::{Value, json};

const LIST: &str = "/api/questions/";

fn counts(label: &str, stats: QueryStats) {
    println!(
        "lantern_sql {label} {} {} {}",
        stats.statements, stats.fetches, stats.rows_returned
    );
}

async fn topic(site: &nuages::TestApp) -> Result<String> {
    let mut curator = site
        .staff::<Topic>("curator", &[Permission::View, Permission::Add])
        .await?;
    let topic = curator
        .post_json("/api/topics/", json!({"name":"Lighting"}))
        .await?
        .expect_status(201)
        .json()?;
    Ok(topic["id"].as_str().unwrap().to_owned())
}

fn ask(topic: &str, n: usize) -> Value {
    json!({"topic_id":topic,"subject":format!("Light {n}"), "body":"Which socket fits?"})
}

async fn sign_up(site: &nuages::TestApp) -> Result<Client> {
    let mut user = site.client();
    let password = "Only a local fixture 642!";
    user.post_json(
        "/api/auth/signup/",
        json!({"username":"member","password":password,"password_confirm":password}),
    )
    .await?
    .expect_status(201);
    user.post_json(
        "/api/auth/login/",
        json!({"username":"member","password":password}),
    )
    .await?
    .expect_status(200);
    Ok(user)
}

#[tokio::test]
async fn members_submit_and_staff_review_without_overwriting_newer_changes() -> Result<()> {
    let site = app().test().await?;
    let topic = topic(&site).await?;
    let mut owner = sign_up(&site).await?;
    let mut peer = site.user("peer").await?;
    let mut desk = site
        .staff::<Question>("moderator", &[Permission::View, Permission::Change])
        .await?;
    let mut reader = site
        .staff::<Question>("viewer", &[Permission::View])
        .await?;
    let owner_id = owner.get("/api/session/").await?.json()?["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let desk_id = desk.get("/api/session/").await?.json()?["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(owner_id, desk_id);
    for actor in [&mut reader, &mut desk] {
        let index = actor.get("/admin/questions/").await?.expect_status(200);
        assert!(!index.text()?.contains(r#"href="add/""#));
        actor.get("/admin/questions/add/").await?.expect_status(403);
        actor
            .post_form(
                "/admin/questions/add/",
                &[
                    ("topic_id", &topic),
                    ("subject", "Denied"),
                    ("body", "Denied"),
                ],
            )
            .await?
            .expect_status(403);
        actor
            .post_json(LIST, ask(&topic, 0))
            .await?
            .expect_status(403);
    }
    assert!(
        owner
            .get("/questions/new/")
            .await?
            .expect_status(200)
            .text()?
            .contains("Lighting")
    );
    let invalid = owner
        .post_form(
            "/questions/new/",
            &[
                ("topic_id", &topic),
                ("subject", ""),
                ("body", "Keep my draft"),
            ],
        )
        .await?
        .expect_status(422);
    assert!(invalid.text()?.contains("Keep my draft"));
    owner
        .raw(
            "POST",
            LIST,
            &[
                ("origin", "http://127.0.0.1:8000"),
                ("content-type", "application/json"),
            ],
            ask(&topic, 0).to_string().as_bytes(),
        )
        .await?
        .expect_status(403);
    let mut bad = ask(&topic, 0);
    bad["subject"] = "".into();
    let error = owner
        .post_json(LIST, bad)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(error["errors"][0]["path"], json!(["subject"]));
    let created = owner
        .post_form(
            "/questions/new/",
            &[
                ("topic_id", &topic),
                ("subject", "Light 1"),
                ("body", "Which socket fits?"),
            ],
        )
        .await?
        .expect_status(303);
    assert_eq!(created.header("location"), Some("/questions/1/"));
    let url = "/api/questions/1/";
    let page = owner.get(url).await?.expect_status(200).json()?;
    assert_eq!(page["topic"], json!({"id":topic,"name":"Lighting"}));
    assert_eq!(page["version"], 1);
    assert!(page.get("owner").is_none());
    peer.get(url).await?.expect_status(404);
    assert_eq!(
        peer.get(LIST).await?.expect_status(200).json()?["items"],
        json!([])
    );
    assert_eq!(desk.get(url).await?.expect_status(200).json()?, page);
    reader
        .patch_json(url, json!({"version":1,"subject":"Forbidden"}))
        .await?
        .expect_status(403);
    let edit = "/admin/questions/1/change/";
    reader
        .post_form(
            edit,
            &[
                ("version", "1"),
                ("subject", "Denied"),
                ("body", "Not allowed"),
            ],
        )
        .await?
        .expect_status(403);
    desk.get(edit).await?.expect_status(200);
    desk.post_form(
        edit,
        &[
            ("subject", "Revised"),
            ("body", "Which socket fits?"),
            ("version", "1"),
        ],
    )
    .await?
    .expect_status(303);
    owner
        .patch_json(url, json!({"version":1,"subject":"Stale"}))
        .await?
        .expect_status(409);
    for path in ["/questions/1/edit/", edit] {
        let c = if path == edit { &mut desk } else { &mut owner };
        c.post_form(
            path,
            &[("version", "1"), ("subject", "Stale"), ("body", "Obsolete")],
        )
        .await?
        .expect_status(409);
    }
    let saved = owner.get(url).await?.expect_status(200).json()?;
    assert_eq!(saved["subject"], "Revised");
    assert_eq!(saved["version"], 2);
    let history = desk
        .get("/admin/questions/1/history/")
        .await?
        .expect_status(200);
    let events = site.audit("desk.questions", 1).await?;
    assert_eq!(events.len(), 2);
    for (action, version, actor) in [("create", 1, owner_id), ("edit", 2, desk_id)] {
        let event = events.iter().find(|e| e.action == action).unwrap();
        assert_eq!(event.actor_id, actor);
        assert_eq!(event.version, Some(version));
        let entry = history
            .text()?
            .split_once(&format!(r#"<li data-action="{action}">"#))
            .unwrap()
            .1
            .split_once("</li>")
            .unwrap()
            .0;
        assert!(entry.contains(&format!("<bdi>#{actor}</bdi>")));
        assert!(entry.contains(&event.request_id));
        assert!(entry.contains(r#"data-field="subject""#));
    }
    let jobs = site.jobs().unwrap();
    assert!(jobs.notifications().await?.is_empty());
    drop((owner, peer, desk, reader, jobs));
    let site = site.restart().await?;
    let jobs = site.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let delivered = jobs.notifications().await?;
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].resource, "desk.questions");
    assert_eq!(delivered[0].object_id, "1");
    drop(jobs);
    site.close().await
}

#[tokio::test]
async fn an_extra_row_does_not_issue_an_extra_topic_query() -> Result<()> {
    let site = app().test().await?;
    let topic = topic(&site).await?;
    let author = site.test_user("author").await?;
    let mut owner = author.login().await?;
    let mut staff = site
        .staff::<Question>("desk", &[Permission::View, Permission::Change])
        .await?;
    // Warm the session for both clients before measuring request-level work.
    owner.get("/api/session/").await?.expect_status(200);
    staff.get("/api/session/").await?.expect_status(200);
    owner.csrf().await?;
    let (created, stats) = measure_queries(owner.post_json(LIST, ask(&topic, 1))).await;
    let created = created?.expect_status(201).json()?;
    counts("create", stats);

    let mut baseline = None;
    for n in [1, 20] {
        if n > 1 {
            for i in 2..=n {
                owner
                    .post_json(LIST, ask(&topic, i))
                    .await?
                    .expect_status(201);
            }
        }
        let mut series = Vec::new();
        for (who, c) in [("owner", &mut owner), ("staff", &mut staff)] {
            let (detail, stats) = measure_queries(c.get("/api/questions/1/")).await;
            assert_eq!(created, detail?.expect_status(200).json()?);
            series.push(stats.fetches);
            counts(&format!("{who}-detail-{n}"), stats);
            let (page, stats) = measure_queries(c.get(LIST)).await;
            let page = page?.expect_status(200).json()?;
            let rows = page["items"].as_array().unwrap();
            assert_eq!(rows.len(), n);
            assert!(rows.iter().all(|r| r["topic"]["name"] == "Lighting"));
            assert_eq!(page["has_next"], false);
            series.push(stats.fetches);
            counts(&format!("{who}-{n}"), stats);
        }
        for (label, path) in [
            ("html-list", "/questions/"),
            ("html-detail", "/questions/1/"),
        ] {
            let (html, stats) = measure_queries(owner.get(path)).await;
            assert!(html?.expect_status(200).text()?.contains("Lighting"));
            series.push(stats.fetches);
            counts(&format!("{label}-{n}"), stats);
        }
        let mut db = author.snapshot().await?;
        let mut questions = QUESTIONS.read(&mut db)?;
        let (result, stats) = measure_queries(questions.page(1)).await;
        assert_eq!(result?.items.len(), n);
        series.push(stats.fetches);
        assert_eq!((stats.fetches, stats.rows_returned), (1, n as u64));
        counts(&format!("resource-{n}"), stats);
        let (labels, stats) = measure_queries(suggestions(questions, "Light ")).await;
        let labels = labels?;
        assert_eq!(stats.fetches, 1);
        assert_eq!(labels.len(), n.min(5));
        assert_eq!(labels[0].1, format!("Light {n}"));
        let latest = labels[0].0;
        let mut subjects = QUESTIONS
            .read(&mut db)?
            .matching_subject("Light ")
            .values(|q| q.subject);
        assert_eq!(subjects.get(latest).await?, labels[0].1);
        db.commit().await?;

        // A matching term or a valid ID cannot reveal a different owner's row.
        let peer = site.test_user(&format!("other{n}")).await?;
        let mut other = peer.snapshot().await?;
        assert!(
            suggestions(QUESTIONS.read(&mut other)?, "Light ")
                .await?
                .is_empty()
        );
        assert!(matches!(
            QUESTIONS
                .read(&mut other)?
                .values(|q| q.subject)
                .get(latest)
                .await,
            Err(Error::NotFound)
        ));
        other.commit().await?;
        if let Some(before) = baseline {
            assert_eq!(series, before);
        }
        baseline = Some(series);
    }
    let (edit, stats) = measure_queries(owner.patch_json(
        "/api/questions/1/",
        json!({"subject":"Updated","version":1}),
    ))
    .await;
    assert_eq!(edit?.expect_status(200).json()?["version"], 2);
    counts("owner-edit", stats);
    owner
        .post_json(LIST, ask(&topic, 21))
        .await?
        .expect_status(201);
    let page = owner.get(LIST).await?.expect_status(200).json()?;
    assert_eq!(page["has_next"], true);
    assert_eq!(page["items"][0]["id"], "21");
    let last = owner
        .get("/api/questions/?page=2")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert_eq!(last["items"][0]["id"], "1");
    let (index, counts_admin) = measure_queries(staff.get("/admin/questions/")).await;
    assert!(index?.expect_status(200).text()?.contains("Lighting"));
    counts("admin-21", counts_admin);
    drop((owner, staff, author));
    let site = site.restart().await?;
    let jobs = site.jobs().unwrap();
    for _ in 0..21 {
        assert!(jobs.deliver_one().await?);
    }
    assert!(!jobs.deliver_one().await?);
    assert_eq!(jobs.notifications().await?.len(), 21);
    drop(jobs);
    site.close().await
}
