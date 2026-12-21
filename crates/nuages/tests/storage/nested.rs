//! Exercise the same nested command and transaction against each driver.
use nuages::prelude::*;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Model)]
#[model(name = "nested.Team", table = "nested_team")]
struct Team {
    id: Key<Self>,
    name: String,
}

#[derive(Model)]
#[model(name = "nested.Seat", table = "nested_seat", scope = team, unique(team, code))]
struct Seat {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    team: Ref<Team>,
    #[column(max_len = 32)]
    code: String,
}

pub(super) fn register(app: App) -> App {
    let app = app.model::<Team>().model::<Seat>().commands();
    #[cfg(feature = "images")]
    let app = app.command_images::<Seat>(ImageOptions::default());
    app
}

type Log = Arc<Mutex<Vec<&'static str>>>;

fn note(tx: &mut Transaction, log: &Log, label: &'static str) -> Result<()> {
    let log = log.clone();
    tx.after_commit(move || log.lock().unwrap().push(label))
}

// Both savepoint futures must be usable in the app's Send HTTP handlers.
fn send<T: Send>(value: T) -> T {
    value
}

pub(super) async fn exercise(app: &Application, root: &Path) -> Result<()> {
    let mut tx = app.transaction().await?;
    let team = tx.insert(vec![Team::NAME.set("local".into())]).await?.id;
    let other = tx.insert(vec![Team::NAME.set("other".into())]).await?.id;
    let log = Log::default();
    note(&mut tx, &log, "before")?;
    let seat = send(tx.savepoint(async |inner| {
        inner.scope(team)?;
        let seat = inner.insert(vec![Seat::CODE.set("A".into())]).await?;
        let failed = inner
            .savepoint(async |child| {
                assert!(matches!(child.scope(other), Err(Error::Forbidden)));
                note(child, &log, "discard")?;
                child.insert(vec![Seat::CODE.set("B".into())]).await?;
                child.insert(vec![Seat::CODE.set("A".into())]).await
            })
            .await;
        assert!(matches!(failed, Err(Error::Duplicate)));
        // PostgreSQL must also leave its aborted statement state here.
        assert_eq!(inner.count(&Query::<Seat>::new(Filter::all())).await?, 1);
        note(inner, &log, "inside")?;
        Ok(seat.id)
    }))
    .await?;
    assert!(matches!(tx.scope(other), Err(Error::Forbidden)));
    note(&mut tx, &log, "after")?;
    assert!(log.lock().unwrap().is_empty());
    tx.commit().await?;
    assert_eq!(*log.lock().unwrap(), ["before", "inside", "after"]);

    let mut tx = app.transaction().await?;
    tx.scope(team)?;
    tx.savepoint(async |inner| {
        inner
            .insert(vec![Seat::CODE.set("rollback".into())])
            .await?;
        note(inner, &log, "never")
    })
    .await?;
    tx.rollback().await?;
    assert_eq!(log.lock().unwrap().len(), 3);

    canceled(app, team).await?;
    command(app, root, team, seat).await
}

async fn canceled(app: &Application, team: Key<Team>) -> Result<()> {
    async fn abandon(tx: &mut Transaction) {
        let (inserted, ready) = tokio::sync::oneshot::channel();
        let pending = tx.savepoint(async |inner| {
            inner
                .insert(vec![Seat::CODE.set("canceled".into())])
                .await?;
            inserted.send(()).unwrap();
            std::future::pending::<Result<()>>().await
        });
        tokio::select! {
            result = pending => panic!("unexpected completion: {result:?}"),
            result = ready => result.unwrap(),
        }
    }

    let log = Log::default();
    for commit in [true, false] {
        let mut tx = app.transaction().await?;
        tx.scope(team)?;
        note(&mut tx, &log, "canceled")?;
        if commit {
            abandon(&mut tx).await;
        } else {
            let outer = tx
                .savepoint(async |inner| {
                    abandon(inner).await;
                    Ok(())
                })
                .await;
            assert!(matches!(outer, Err(Error::Storage)));
        }
        assert!(matches!(
            tx.savepoint(async |_| Ok(())).await,
            Err(Error::Storage)
        ));
        if commit {
            assert!(matches!(tx.commit().await, Err(Error::Storage)));
        } else {
            tx.rollback().await?;
        }
    }
    assert!(log.lock().unwrap().is_empty());
    Ok(())
}

async fn command(app: &Application, _root: &Path, team: Key<Team>, seat: Key<Seat>) -> Result<()> {
    let actor = app
        .auth()?
        .create_user("nested_owner", &UuidKey::<()>::new_v4()?.to_string())
        .await?;
    let owner = actor.key_for::<User>().unwrap();
    let log = Log::default();
    #[cfg(feature = "images")]
    let (outer, replacement, saved) = {
        let first = app.stage_image(&png(7)).await?;
        let saved = objects(_root)?;
        let second = app.stage_image(&png(28)).await?;
        (first, second, saved)
    };
    let mut cmd = app.command(owner).await?;
    cmd.scope(team)?;
    let request = cmd.request_id().to_owned();
    let seats = Query::<Seat>::new(Filter::all());
    assert_eq!(cmd.keys(&seats).await?, [seat]);
    #[cfg(feature = "images")]
    cmd.attach(seat, outer).await?;
    let failed = send(cmd.savepoint(async |inner| {
        assert_eq!(inner.actor().id, owner.get());
        assert_eq!(inner.request_id(), request);
        inner
            .savepoint(async |child| {
                #[cfg(feature = "images")]
                child.attach(seat, replacement).await?;
                note(child, &log, "discard")?;
                child.record(seat, "withdrawn", &["code"], 1, true).await
            })
            .await?;
        // Catch a unique outbox violation deliberately. The failed record
        // still requires this savepoint to roll back, including its child.
        let result = inner.record(seat, "withdrawn", &["code"], 1, true).await;
        assert!(matches!(result, Err(Error::Duplicate)));
        assert!(matches!(
            inner.savepoint(async |_| Ok(())).await,
            Err(Error::Storage)
        ));
        Ok(())
    }))
    .await;
    assert!(matches!(failed, Err(Error::Storage)));
    cmd.savepoint(async |inner| {
        note(inner, &log, "confirmed")?;
        inner.record(seat, "confirmed", &["code"], 1, true).await
    })
    .await?;
    assert!(log.lock().unwrap().is_empty());
    cmd.commit().await?;
    assert_eq!(*log.lock().unwrap(), ["confirmed"]);
    let audit = app.audit(Seat::NAME, seat.get()).await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].request_id, request);
    assert_eq!(audit[0].action, "confirmed");
    let jobs = app.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    let actions: Vec<_> = notices
        .iter()
        .filter(|n| n.resource == Seat::NAME)
        .map(|n| n.action.as_str())
        .collect();
    assert_eq!(actions, ["confirmed"]);

    #[cfg(feature = "images")]
    {
        let mut reader = app.command(owner).await?;
        reader.scope(team)?;
        let (image, _) = reader.image(seat, false).await?;
        assert_eq!(
            image::load_from_memory(&image)
                .unwrap()
                .to_rgba8()
                .get_pixel(0, 0)[0],
            7
        );
        // Unclaimed stages are cleaned asynchronously after the writer exits.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while objects(_root)? != saved {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Ok::<_, Error>(())
        })
        .await
        .expect("rolled-back upload was not reclaimed")?;
    }
    Ok(())
}

#[cfg(feature = "images")]
fn objects(root: &Path) -> Result<std::collections::BTreeSet<std::ffi::OsString>> {
    std::fs::read_dir(root.join(".local/media/objects"))?
        .map(|item| Ok(item?.file_name()))
        .collect()
}

#[cfg(feature = "images")]
fn png(red: u8) -> Vec<u8> {
    use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(&[red, 10, 11, 255], 1, 1, ColorType::Rgba8.into())
        .unwrap();
    bytes
}
