//! Force a real membership revocation between preflight and the write lock.
use nuages::{Client, prelude::*};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, mpsc},
    time::Duration,
};
use tokio::sync::oneshot;

#[derive(Model)]
#[model(name = "desk.Office", table = "desk_office")]
struct Office {
    id: Key<Self>,
    title: String,
}

#[derive(Model)]
#[model(name="desk.Member",table="desk_member",scope=office,unique(office,user))]
struct Member {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    office: Ref<Office>,
    #[column(on_delete=Restrict)]
    user: Ref<User>,
    active: bool,
}

#[derive(Model)]
#[model(name="desk.Note",table="desk_note",scope=office,audit=Required)]
#[schema(fields(id, title, version))]
struct Note {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    office: Ref<Office>,
    title: String,
    version: Revision,
}

impl Policy for Note {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        actor.organization_role::<Office>() == Some("staff")
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        actor.organization::<Office>() == Some(self.office.id())
            && matches!(action, Action::Edit | Action::Delete)
    }
}

struct Gate(oneshot::Sender<()>, mpsc::Receiver<()>);
static GATES: LazyLock<Mutex<HashMap<String, Gate>>> = LazyLock::new(Default::default);

fn gate(name: &str) -> (oneshot::Receiver<()>, mpsc::Sender<()>) {
    let (started, waiting) = oneshot::channel();
    let (resume, paused) = mpsc::channel();
    GATES
        .lock()
        .unwrap()
        .insert(name.to_owned(), Gate(started, paused));
    (waiting, resume)
}

fn pause(name: &str) -> Result<()> {
    let gate = GATES.lock().unwrap().remove(name);
    if let Some(Gate(started, resume)) = gate {
        started.send(()).map_err(|_| Error::Cancelled)?;
        resume
            .recv_timeout(Duration::from_secs(20))
            .map_err(|_| Error::Timeout)?;
    }
    Ok(())
}

pub(super) fn register(app: App) -> App {
    let notes = Resource::<Note>::new()
        .name("desk.notes")
        .api("/api/office/{org}/notes/")
        .membership(Note::OFFICE, Member::USER, Member::ACTIVE, |_| {
            Some("staff")
        })
        .attachment(
            Attachment::new("notes", 1, 64, |row: &Note, actor| {
                actor.is_some_and(|a| a.organization_role::<Office>() == Some("staff"))
                    && pause(&row.title).is_ok()
            })
            .validate(|name, _| pause(name)),
        )
        .attachment(Attachment::new("locked", 1, 64, |_, _| true).allow_write(|_, _| false));
    #[cfg(feature = "html")]
    let notes = notes.pages("/office/{org}/notes/");
    app.model::<Office>().model::<Member>().mount(notes)
}

pub(super) async fn exercise(app: &Application, owner: &Actor, user: &mut Client) -> Result<()> {
    let mut tx = app.transaction().await?;
    let office = tx.insert(vec![Office::TITLE.set("North".into())]).await?.id;
    let other = tx.insert(vec![Office::TITLE.set("East".into())]).await?.id;
    tx.scope(office)?;
    let who = owner.key_for::<User>().unwrap();
    let membership = tx
        .insert(vec![
            Member::USER.set(Ref::new(who)),
            Member::ACTIVE.set(true),
        ])
        .await?;
    tx.commit().await?;
    let base = format!("/api/office/{office}/notes/");
    let title = UuidKey::<()>::new_v4()?.to_string();
    let note = user
        .post_json(&base, json!({"title":title}))
        .await?
        .expect_status(201)
        .json()?;
    let id = note["id"].as_str().unwrap();
    let path = format!("{base}{id}/files/");
    let original = [("notes", "first.txt", b"original".as_slice())];
    user.upload_files(&path, 1, &[original[0], ("locked", "forged", b"no")])
        .await?
        .expect_status(403);
    #[cfg(not(feature = "html"))]
    user.upload_files(&path, 1, &original)
        .await?
        .expect_status(200);
    #[cfg(feature = "html")]
    {
        let csrf = user.csrf().await?;
        let page = format!("/office/{office}/notes/{id}/");
        let detail = user.get(&page).await?.expect_status(200);
        let html = detail.text()?.replace("&#x2f;", "/");
        assert!(
            html.contains(&format!("action=\"{page}files/\"")) && !html.contains("name=\"locked\"")
        );
        let body = format!(
            "--desk\r\nContent-Disposition: form-data; name=\"version\"\r\n\r\n1\r\n\
            --desk\r\nContent-Disposition: form-data; name=\"csrf\"\r\n\r\n{csrf}\r\n\
            --desk\r\nContent-Disposition: form-data; name=\"notes\"; filename=\"first.txt\"\r\n\r\noriginal\r\n--desk--\r\n"
        );
        let uploaded = user
            .raw(
                "POST",
                &format!("{page}files/"),
                &[
                    ("origin", "http://127.0.0.1:8000"),
                    ("content-type", "multipart/form-data; boundary=desk"),
                ],
                body.as_bytes(),
            )
            .await?
            .expect_status(303);
        assert_eq!(uploaded.header("location"), Some(page.as_str()));
    }
    let saved = user.get(&path).await?.expect_status(200).json()?;
    let file = &saved["files"][0];
    let download = file["url"].as_str().unwrap();
    assert_eq!(
        user.get(download).await?.expect_status(200).bytes(),
        b"original"
    );
    user.get(&download.replace(&format!("/office/{office}/"), &format!("/office/{other}/")))
        .await?
        .expect_status(404);
    let office_id = office.to_string();
    let reference = AttachmentRef {
        resource: "desk.notes",
        owner: id,
        version: 2,
        slot: "notes",
        organization: Some(&office_id),
    };
    let files = app.attachments_for(owner.id, reference).await?;
    assert_eq!(files[0].bytes, b"original");
    assert!(matches!(
        app.attachments_for(
            owner.id,
            AttachmentRef {
                organization: None,
                ..reference
            }
        )
        .await,
        Err(Error::NotFound)
    ));
    let name = UuidKey::<()>::new_v4()?.to_string();
    let (waiting, resume) = gate(&name);
    let update = |active| async move {
        let mut tx = app.transaction().await?;
        tx.scope(office)?;
        tx.update(
            &QuerySet::new(Member::USER.belongs_to(who)),
            membership.id,
            None,
            vec![Member::ACTIVE.set(active)],
        )
        .await?;
        tx.commit().await
    };
    let replacement = [("notes", name.as_str(), b"replacement".as_slice())];
    let (response, revoked) = tokio::join!(user.upload_files(&path, 2, &replacement), async {
        tokio::time::timeout(Duration::from_secs(20), waiting)
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Cancelled)?;
        update(false).await?;
        resume.send(()).map_err(|_| Error::Cancelled)
    });
    revoked?;
    response?.expect_status(404);
    user.get(download).await?.expect_status(404);
    user.delete(&format!("{download}?version=2"))
        .await?
        .expect_status(404);
    assert!(matches!(
        app.attachments_for(owner.id, reference).await,
        Err(Error::NotFound)
    ));
    update(true).await?;
    assert_eq!(user.get(&path).await?.json()?, saved);
    assert_eq!(
        user.get(download).await?.expect_status(200).bytes(),
        b"original"
    );
    // Pause the initial grant decision in a separate reader thread. The
    // caller already has the old membership snapshot. No bytes may leave
    // after revocation, even when the same file is still linked.
    let (waiting, resume) = gate(&title);
    let mut reader = std::mem::replace(user, app.client());
    let path = download.to_owned();
    let read = tokio::task::spawn_blocking(move || {
        let response = tokio::runtime::Handle::current().block_on(reader.get(&path));
        (reader, response)
    });
    tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Cancelled)?;
    update(false).await?;
    resume.send(()).map_err(|_| Error::Cancelled)?;
    let (client, response) = read.await.map_err(|_| Error::Internal)?;
    *user = client;
    response?.expect_status(404);
    update(true).await?;
    let history = app.audit("desk.notes", id.parse().unwrap()).await?;
    assert_eq!(history.len(), 2);
    assert_eq!(
        history[1].scope,
        AuditScope::Organization {
            table: Office::TABLE.into(),
            key: office.into()
        }
    );
    user.delete(&format!("{base}{id}/?version=2"))
        .await?
        .expect_status(204);
    Ok(())
}
