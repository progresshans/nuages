//! A confirmation needs a count and a proof of the ordered identities.
//! A resource policy can still need fields absent from the list.
use super::functions::confirmation;
use nuages::{data::measure_queries, prelude::*};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static DECODED: AtomicUsize = AtomicUsize::new(0);
static CHECKED: AtomicUsize = AtomicUsize::new(0);

#[derive(Model)]
#[model(name = "desk.Card", table = "desk_card")]
#[schema(fields(id, title, version))]
struct Card {
    id: UuidKey<Self>,
    title: String,
    #[column(private)]
    notes: Option<String>,
    #[column(db_column = "edit_number")]
    version: Revision,
}

impl Drop for Card {
    fn drop(&mut self) {
        DECODED.fetch_add(1, Relaxed);
    }
}

impl Policy for Card {
    const STAFF_PERMISSIONS: bool = true;

    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::TITLE.ne("Match outside")
    }

    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, access| {
        if row.title == "Match hidden" {
            access.hide(Self::TITLE);
        }
    });

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        CHECKED.fetch_add(1, Relaxed);
        actor.can_model::<Self>(Permission::Change)
            && action == Action::Edit
            && self.notes.as_deref() != Some("blocked")
    }
}

fn review() -> AdminAction<Card> {
    AdminAction::new("review", |selection: AdminSelection<Card>| async move {
        let titles = selection.values(|c| c.title)?;
        Ok(selection.respond(Response::json_attachment("review.json", titles)?))
    })
    .allow_all()
}

const REVIEW: &str = "/cards/actions/review/?q=Match";
const ALL: &[(&str, &str)] = &[("across", "1")];

#[tokio::test]
async fn confirmation_uses_only_identity_when_safe_and_rechecks_the_protected_selection()
-> Result<()> {
    let app = App::new("Independent")
        .accounts(Accounts::username())
        .admin(|admin| {
            admin
                .register::<Card>()
                .at("/cards/")
                .search(|c| c.title)
                .action_with(review());
        })
        .test()
        .await?;
    let mut editor = app
        .staff::<Card>("editor", &[Permission::View, Permission::Change])
        .await?;
    let mut viewer = app.staff::<Card>("viewer", &[Permission::View]).await?;
    let row = app
        .scope(Card::create([Card::TITLE.set("Match first".to_owned())]))
        .await?;
    viewer.post_form(REVIEW, ALL).await?.expect_status(403);
    editor.csrf().await?; // Exclude the browser's initial session GET from both baselines.
    DECODED.store(0, Relaxed);
    let (one, base) = measure_queries(editor.post_form(REVIEW, ALL)).await;
    one?.expect_status(200);
    assert_eq!(DECODED.load(Relaxed), 0);
    let mut rows = (0..256)
        .map(|i| {
            vec![
                Card::TITLE.set(format!("Match {i}")),
                Card::NOTES.set(Some("private".repeat(128))),
            ]
        })
        .collect::<Vec<_>>();
    rows.push(vec![Card::TITLE.set("Unrelated".into())]);
    app.scope(Card::create_many(rows)).await?;
    DECODED.store(0, Relaxed);
    let (all, stats) = measure_queries(editor.post_form(REVIEW, ALL)).await;
    let page = all?.expect_status(200);
    assert!(page.text()?.contains("· 257"));
    assert!(!page.text()?.contains("name=\"selected\""));
    assert_eq!(DECODED.load(Relaxed), 0);
    // A session expiry refresh can issue a clock-dependent UPDATE.
    assert_eq!(stats.fetches, base.fetches);
    assert_eq!(stats.rows_returned, base.rows_returned + 256);
    let token = confirmation(page.text()?);
    // Same keys, same filter, different physical revision.
    app.scope(Card::update(
        row.id,
        Some(row.version),
        [Card::TITLE.set("Match edited".into())],
    ))
    .await?;
    editor
        .post_form(REVIEW, &[("across", "1"), ("confirmed", token)])
        .await?
        .expect_status(409);
    drop(row);
    app.close().await?;

    const CARDS: ResourceHandle<Card> = ResourceHandle::new("desk.cards");
    let app = App::new("Guarded")
        .accounts(Accounts::username())
        .resource(CARDS.builder().api("/api/cards/"))
        .admin(|admin| {
            admin
                .resource(CARDS)
                .at("/cards/")
                .search(|c| c.title)
                .action_with(review());
        })
        .test()
        .await?;
    let mut editor = app
        .staff::<Card>("editor", &[Permission::View, Permission::Change])
        .await?;
    app.scope(Card::create_many(
        ["Match visible", "Match hidden", "Match outside"]
            .into_iter()
            .map(|title| vec![Card::TITLE.set(title.into())])
            .collect(),
    ))
    .await?;
    CHECKED.store(0, Relaxed);
    DECODED.store(0, Relaxed);
    let preview = editor.post_form(REVIEW, ALL).await?.expect_status(200);
    assert_eq!(DECODED.load(Relaxed), 2); // SQL excluded the out-of-scope card.
    assert_eq!(CHECKED.load(Relaxed), 1); // Only the visible title matched.
    assert!(preview.text()?.contains("· 1"));
    let token = confirmation(preview.text()?);
    let result = editor
        .post_form(REVIEW, &[("across", "1"), ("confirmed", token)])
        .await?
        .expect_status(200);
    assert_eq!(result.json()?, serde_json::json!(["Match visible"]));
    assert_eq!(CHECKED.load(Relaxed), 2);
    app.scope(Card::create([
        Card::TITLE.set("Match denied".into()),
        Card::NOTES.set(Some("blocked".into())),
    ]))
    .await?;
    editor.post_form(REVIEW, ALL).await?.expect_status(403);
    app.close().await
}
