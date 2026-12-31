//! A previous operator could import i64 counts outside the HTTP form's
//! unsigned range. Do not coerce those values or recalculate settled prices.
use nuages::{Client, Project, prelude::*};
use serde_json::json;
use std::fs;

type Usd = Decimal<18, 2>;

#[derive(Model, Debug, PartialEq)]
#[model(name = "agenda.Talk", table = "agenda_talk", index(event, price_usd), check(remaining <= capacity))]
struct Talk {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    event: Ref<agenda::Event>,
    #[column(max_len = 120)]
    title: String,
    #[column(max_len = 48)]
    track: String,
    price_usd: Usd,
    #[column(min = 1)]
    capacity: i64,
    #[column(min = 0)]
    remaining: i64,
}

#[derive(Model, Debug, PartialEq)]
#[model(
    name = "agenda.Admission",
    table = "agenda_admission",
    unique(talk, badge),
    index(event, badge)
)]
struct Admission {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    talk: Ref<Talk>,
    #[column(max_len = 48)]
    badge: String,
    #[column(on_delete = Restrict)]
    event: Ref<agenda::Event>,
    paid_usd: Usd,
}

pub(super) fn original(app: App) -> App {
    app.commands().model::<Talk>().model::<Admission>()
}

pub(super) struct Archive {
    event: Key<agenda::Event>,
    talks: [Talk; 2],
    tickets: Vec<Admission>,
}

async fn seed(app: &Application, client: &mut Client) -> Result<Archive> {
    let event = client
        .post_json(
            "/api/events/",
            json!({"title":"Past season","room":"A","track":"archive"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let event = event["id"]
        .as_str()
        .unwrap()
        .parse::<Key<agenda::Event>>()?;
    let mut tx = app.transaction().await?;
    let row = |title: &str, cents, capacity, remaining| -> Result<Vec<_>> {
        Ok(vec![
            Talk::EVENT.set(Ref::new(event)),
            Talk::TITLE.set(title.into()),
            Talk::TRACK.set("archive".into()),
            Talk::PRICE_USD.set(Usd::from_scaled(cents)?),
            Talk::CAPACITY.set(capacity),
            Talk::REMAINING.set(remaining),
        ])
    };
    let paid = tx.insert(row("Concert", 1999, 7, 5)?).await?;
    let mut tickets = Vec::new();
    // The first badge was sold before the price changed.
    for (badge, cents) in [("early", 1234), ("regular", 1999)] {
        tickets.push(
            tx.insert(vec![
                Admission::TALK.set(Ref::new(paid.id)),
                Admission::BADGE.set(badge.into()),
                Admission::EVENT.set(Ref::new(event)),
                Admission::PAID_USD.set(Usd::from_scaled(cents)?),
            ])
            .await?,
        );
    }
    let invalid = i64::from(u32::MAX) + 1;
    let imported = tx.insert(row("Imported", 1, invalid, invalid)?).await?;
    tx.commit().await?;
    Ok(Archive {
        event,
        talks: [paid, imported],
        tickets,
    })
}

pub(super) async fn upgrade(
    app: Application,
    client: &mut Client,
    bounded: &Project,
) -> Result<Archive> {
    let mut archive = seed(&app, client).await?;
    let preview = bounded.migrations().preview()?.unwrap();
    assert_eq!(preview.changes.len(), 2);
    assert!(preview.changes.iter().all(|change| matches!(change,
        MigrationChange::AlterCheck { model, add: true, .. } if model == "agenda.Talk"
    )));
    let step = bounded.migrations().make()?.unwrap();
    let saved = fs::read(&step)?;
    let status = bounded.migration_command("status").await?;
    let imported = archive.talks[1].id;
    for command in ["plan", "apply"] {
        let Err(Error::Schema(reason)) = bounded.migration_command(command).await else {
            panic!("expected an out-of-range legacy talk to block {command}");
        };
        assert!(
            reason.contains("CHECK") && reason.contains(&format!("row id {imported}")),
            "{reason}"
        );
    }
    assert_eq!(bounded.migration_command("status").await?, status);
    // The old app has no live traffic. Reuse its trusted connection to
    // compare every persisted field and repair just the known bad import.
    let mut tx = app.transaction().await?;
    assert_eq!(
        tx.all(&Talk::order_by(|t| t.id.asc())).await?,
        archive.talks
    );
    assert_eq!(
        tx.all(&Admission::order_by(|a| a.id.asc())).await?,
        archive.tickets
    );
    let confirmed = i64::from(u32::MAX);
    archive.talks[1] = tx
        .update(
            &Talk::query(),
            imported,
            None,
            vec![
                Talk::CAPACITY.set(confirmed),
                Talk::REMAINING.set(confirmed),
            ],
        )
        .await?;
    tx.commit().await?;
    app.close().await;
    bounded.migration_command("plan").await?;
    bounded.migration_command("apply").await?;
    assert_eq!(saved, fs::read(step)?);
    assert!(bounded.migrations().make()?.is_none());
    Ok(archive)
}

impl Archive {
    pub(super) async fn verify(&self, client: &mut Client) -> Result<()> {
        let path = format!("/api/events/{}/talks/", self.event);
        let before = client.get(&path).await?.expect_status(200).json()?;
        assert_eq!(
            before["items"],
            self.talks
                .iter()
                .map(|row| json!({
                    "id": row.id, "title": row.title, "track": row.track,
                    "price_usd": row.price_usd, "capacity": row.capacity, "remaining": row.remaining
                }))
                .collect::<serde_json::Value>()
        );
        for ticket in &self.tickets {
            let receipt = client
                .post_json(
                    &format!("/api/talks/{}/admissions/", ticket.talk.id()),
                    json!({"badge": ticket.badge}),
                )
                .await?
                .expect_status(200)
                .json()?;
            assert_eq!(
                receipt,
                json!({
                    "id": ticket.id, "talk": ticket.talk.id(), "paid_usd": ticket.paid_usd
                })
            );
        }
        let report = client
            .get(&format!("/api/events/{}/report/", self.event))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(report["attendees"], 2);
        assert_eq!(report["admissions"], 2);
        assert_eq!(report["total_usd"], "32.33");
        assert_eq!(client.get(&path).await?.expect_status(200).json()?, before);
        Ok(())
    }
}
