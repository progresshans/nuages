use nuages::prelude::*;

mod ordering;
mod projected;

#[derive(Model)]
#[model(name = "seek.Team", table = "seek_team")]
struct Team {
    id: UuidKey<Self>,
    label: String,
}
#[derive(Model)]
#[model(name="seek.Entry",table="seek_entry",scope=team, ordering = [weight, label.asc()])]
struct Entry {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    team: UuidRef<Team>,
    group: i64,
    weight: Option<i64>,
    label: String,
    #[column(private)]
    note: String,
}

pub(super) fn register(app: App) -> App {
    app.model::<Team>().model::<Entry>()
}

pub(super) async fn exercise(app: &Application, _: &std::path::Path) -> Result<()> {
    let key = CursorKey::generate()?;
    let mut tx = app.transaction().await?;
    let a = tx.insert(vec![Team::LABEL.set("A".into())]).await?.id;
    let b = tx.insert(vec![Team::LABEL.set("B".into())]).await?.id;
    tx.scope(a)?;
    let row = |weight, label: &str| {
        vec![
            Entry::GROUP.set(1),
            Entry::WEIGHT.set(weight),
            Entry::LABEL.set(label.into()),
            Entry::NOTE.set("private".into()),
        ]
    };
    tx.insert_many(vec![
        row(Some(1), "가"),
        row(None, "가"),
        row(None, "나"),
        row(Some(1), "가"),
        row(Some(1), "나"),
        row(Some(3), "먼저"),
    ])
    .await?;
    let feed = |k| QuerySet::new(Entry::GROUP.eq(k));
    let query = feed(1);
    let expected = tx.keys(&query).await?;
    let explicit = feed(1).order_by_expr((Entry::WEIGHT.desc(), Entry::LABEL.asc()));
    assert_eq!(expected, tx.keys(&explicit).await?);
    let reset = feed(1).order_by(|e| e.id).clear_ordering();
    assert_eq!(expected, tx.keys(&reset).await?);
    let by_id = feed(1).order_by(|e| e.id);
    let reset_selection = by_id.project(Entry::ID).clear_ordering();
    assert_eq!(expected, reset_selection.all(&mut tx).await?);
    // Default row ordering cannot change the DISTINCT grain.
    let distinct = query.project(Entry::GROUP).distinct();
    assert_eq!(distinct.all(&mut tx).await?, [1]);
    // Lock acquisition always follows the key, never the display order.
    let locked = tx.lock_many(&query, &expected).await?;
    let mut key_order = expected.clone();
    key_order.sort_unstable();
    assert_eq!(
        locked.iter().map(|row| row.id).collect::<Vec<_>>(),
        key_order
    );
    let partial = projected::check(&mut tx, &query, &key, &expected).await?;
    let mut ids = Vec::new();
    let mut cursor = None;
    for _ in 0..expected.len() {
        let page = tx.cursor_page(&query, &key, cursor.as_deref(), 1).await?;
        assert_eq!(page.items.len(), 1);
        ids.push(page.items[0].id);
        cursor = page.next;
    }
    assert!(cursor.is_none());
    assert_eq!(ids, expected);
    let first = tx.cursor_page(&query, &key, None, 2).await?;
    let last = first.items[1].id;
    let token = first.next.unwrap();
    ordering::exercise(&mut tx, &key, &token).await?;
    // Removing the boundary row and inserting a new row before it does not
    // move a different row across the continuation boundary.
    tx.delete(&query, last, None).await?;
    tx.insert(row(Some(9), "앞")).await?;
    let after = tx.cursor_page(&query, &key, Some(&token), 8).await?;
    assert_eq!(
        after.items.iter().map(|x| x.id).collect::<Vec<_>>(),
        expected[2..]
    );
    assert!(after.next.is_none());
    let keys = query
        .project(Entry::ID)
        .cursor_page(&mut tx, &key, Some(&partial), 8)
        .await?;
    assert_eq!(keys.items, expected[2..]);
    assert!(keys.next.is_none());
    assert!(tx.cursor_page(&query, &key, None, 0).await.is_err());
    assert!(
        tx.cursor_page(&feed(2), &key, Some(&token), 1)
            .await
            .is_err()
    );
    assert!(
        tx.cursor_page(
            &query.clone().order_by_expr(Entry::ID.desc()),
            &key,
            Some(&token),
            1
        )
        .await
        .is_err()
    );
    assert!(
        tx.cursor_page(&query, &CursorKey::generate()?, Some(&token), 1)
            .await
            .is_err()
    );
    assert!(
        tx.cursor_page(&query, &key, Some(&format!("{token}00")), 1)
            .await
            .is_err()
    );
    assert!(
        tx.cursor_page(&query.order_by_expr(Entry::NOTE.asc()), &key, None, 1)
            .await
            .is_err()
    );
    tx.commit().await?;
    let mut tx = app.transaction().await?;
    assert!(matches!(
        tx.cursor_page(&feed(1), &key, Some(&token), 1).await,
        Err(Error::Forbidden)
    ));
    tx.scope(b)?;
    assert!(matches!(
        feed(1)
            .project(Entry::ID)
            .cursor_page(&mut tx, &key, Some(&partial), 1)
            .await,
        Err(Error::Invalid("cursor"))
    ));
    assert!(matches!(
        tx.cursor_page(&feed(1), &key, Some(&token), 1).await,
        Err(Error::Invalid("cursor"))
    ));
    tx.rollback().await
}
