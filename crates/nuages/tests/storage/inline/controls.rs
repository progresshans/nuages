//! Browser controls whose absence or blank value is meaningful.
use super::{ADD, BATCHES, Batch, MANAGE, create, read, setup};
use nuages::prelude::*;
use serde_json::json;

const FLAGS: &str = "/api/flags/";
const SEALS: &str = "/api/seals/";

#[derive(Model)]
#[model(name = "packing.Flag", table = "packing_flag")]
#[schema(fields(id, batch(create_only), enabled, version))]
struct Flag {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    batch: UuidRef<Batch>,
    #[column(default = false)]
    enabled: bool,
    version: Revision,
}

impl Policy for Flag {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.can(MANAGE)
    }
    fn can_create(actor: &Actor) -> bool {
        actor.can(MANAGE)
    }
}

#[derive(Model)]
#[model(name = "packing.Seal", table = "packing_seal", audit = Required)]
#[schema(fields(id, batch(create_only), secret(write_only), version))]
struct Seal {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    batch: UuidRef<Batch>,
    secret: String,
    version: Revision,
}

impl Policy for Seal {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.can(MANAGE)
    }
    fn can_create(actor: &Actor) -> bool {
        actor.can(MANAGE)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        actor.can(MANAGE) && action == Action::Edit
    }
}

pub(super) fn attach(desk: Admin<Batch>) -> Admin<Batch> {
    let flags = Resource::<Flag>::new()
        .api(FLAGS)
        .with_schema(
            Schema::new().create_inputs(Form::new().field(Input::text("notes").repeated())),
        )
        .admin(Admin::at("/admin/flags/"));
    let seals = Resource::<Seal>::new()
        .api(SEALS)
        .admin(Admin::at("/admin/seals/"));
    desk.inline("flags", Flag::BATCH, flags, 2)
        .inline("seals", Seal::BATCH, seals, 1)
}

#[tokio::test]
async fn an_unchecked_first_row_does_not_hide_the_checked_second_row() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (app, mut c, _) = setup(root.path(), true).await?;
    let page = c.get(ADD).await?.expect_status(200);
    for index in [0, 1] {
        let name = format!(r#"name="inline.flags.{index}.enabled""#);
        let control = page
            .text()?
            .split("<input ")
            .filter_map(|s| s.split_once('>'))
            .map(|(attrs, _)| attrs)
            .find(|attrs| attrs.contains(&name))
            .unwrap();
        assert!(control.contains(r#"type="checkbox""#) && !control.contains(" checked"));
    }
    c.post_form(
        ADD,
        &[("title", "Dispatch"), ("inline.flags.1000000.enabled", "1")],
    )
    .await?
    .expect_status(400);
    // Re-rendering after a parent error keeps the original positions,
    // including a single checked box with an absent predecessor.
    let invalid = c
        .post_form(ADD, &[("title", ""), ("inline.flags.1.enabled", "1")])
        .await?
        .expect_status(422);
    for index in [0, 1] {
        let name = format!(r#"name="inline.flags.{index}.enabled""#);
        let controls = invalid
            .text()?
            .split("<input ")
            .filter_map(|s| s.split_once('>'))
            .map(|(attrs, _)| attrs)
            .filter(|attrs| attrs.contains(&name))
            .collect::<Vec<_>>();
        assert_eq!(controls.len(), 1);
        assert_eq!(controls[0].contains(" checked"), index == 1);
    }
    // The browser sends no key at all for an unchecked checkbox.
    c.post_form(
        ADD,
        &[
            ("title", "Dispatch"),
            ("inline.flags.0.notes", "\r\n\r\n"),
            ("inline.flags.1.enabled", "1"),
        ],
    )
    .await?
    .expect_status(303);
    let batches = read(&mut c, BATCHES).await?;
    let flags = read(&mut c, FLAGS).await?;
    assert_eq!(batches["items"].as_array().unwrap().len(), 1);
    assert_eq!(flags["items"].as_array().unwrap().len(), 1);
    assert_eq!(flags["items"][0]["batch"], batches["items"][0]["id"]);
    assert_eq!(flags["items"][0]["enabled"], true);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn keeping_the_only_write_only_field_does_not_block_a_parent_edit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (app, mut c, _) = setup(root.path(), true).await?;
    let batch = create(&mut c, BATCHES, json!({"title":"Original"})).await?;
    let secret = UuidKey::<()>::new_v4()?.to_string();
    let made = c
        .post_json(SEALS, json!({"batch":batch,"secret":secret}))
        .await?
        .expect_status(201);
    assert!(!made.text()?.contains(&secret));
    let seal = made.json()?;
    let id = seal["id"].as_str().unwrap();
    let change = format!("/admin/batches/{batch}/change/");
    let form = c.get(&change).await?.expect_status(200);
    assert!(
        form.text()?
            .contains(&format!(r#"name="inline.seals.0.id" value="{id}""#))
    );
    assert!(
        form.text()?
            .contains(r#"name="inline.seals.0.version" value="1""#)
    );
    assert!(form.text()?.contains(r#"name="inline.seals.0.secret""#));
    assert!(!form.text()?.contains(&secret));

    // The same blank control is still an empty change on a direct edit.
    let direct = c
        .post_form(
            &format!("/admin/seals/{id}/change/"),
            &[("version", "1"), ("secret", "")],
        )
        .await?
        .expect_status(422);
    assert!(!direct.text()?.contains(&secret));
    assert!(direct.text()?.contains(r#"data-code="empty_change""#));
    c.post_form(
        &change,
        &[
            ("title", "Revised"),
            ("version", "1"),
            ("inline.seals.0.id", id),
            ("inline.seals.0.version", "1"),
            ("inline.seals.0.secret", ""),
        ],
    )
    .await?
    .expect_status(303);
    let parent = read(&mut c, &format!("{BATCHES}{batch}/")).await?;
    assert_eq!(parent["title"], "Revised");
    assert_eq!(parent["version"], 2);
    let current = read(&mut c, &format!("{SEALS}{id}/")).await?;
    assert!(current.get("secret").is_none());
    assert_eq!(current["version"], 1);
    let audit = app.audit(Seal::NAME, id.parse().unwrap()).await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].action, "create");
    app.close().await;
    Ok(())
}
