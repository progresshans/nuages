use super::{FillKind, MigrationChange, MigrationDecision as Decision, Migrations, Result};
use crate::data::{Entity, Key, Model, Upgrade};
use std::fs;

#[derive(Model)]
#[model(name = "notes.Note", table = "review_note")]
struct Original {
    id: Key<Self>,
    #[column(max_len = 80)]
    title: String,
}

#[cfg(feature = "sqlite")]
#[derive(Model)]
#[model(name = "notes.Note", table = "review_note")]
struct Renamed {
    id: Key<Self>,
    #[column(max_len = 80)]
    subject: String,
}

#[cfg(feature = "sqlite")]
#[derive(Model)]
#[model(name = "notes.Note", table = "review_note")]
struct Published {
    id: Key<Self>,
    #[column(max_len = 160)]
    subject: String,
    #[column(max_len = 12, default = "future-value")]
    state: String,
}

#[test]
fn mixed_draft_keeps_automatic_columns_and_every_possible_source_and_destination() -> Result<()> {
    #[derive(Model)]
    #[model(name = "notes.Note", table = "review_note")]
    struct Previous {
        id: Key<Self>,
        title: String,
        caption: String,
    }
    #[derive(Model)]
    #[model(name = "notes.Note", table = "review_note")]
    struct New {
        id: Key<Self>,
        subject: String,
        label: String,
        note: Option<String>,
        #[column(default = true)]
        reviewed: bool,
    }
    let root = tempfile::tempdir()?;
    let base = || Migrations::new(root.path().join("history"));
    let old = base().model::<Previous>();
    assert_eq!(
        old.review_draft()?.automatic,
        old.preview()?.unwrap().changes
    );
    assert!(!root.path().join("history").exists());
    let first = old.make()?.unwrap();
    let bytes = fs::read(&first)?;
    let new = base().model::<New>();
    let review = new.review_draft()?;
    assert_eq!(review, new.review_draft()?);
    assert!(review.blocker.is_some());
    assert_eq!(
        review.automatic,
        [MigrationChange::AddColumn {
            model: New::NAME.into(),
            column: "note".into()
        }]
    );
    let candidates = review
        .decisions
        .iter()
        .filter_map(|d| match d {
            Decision::RenameColumn { from, to, .. } => Some((from.as_str(), to.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        candidates,
        [
            ("title", "subject"),
            ("title", "label"),
            ("caption", "subject"),
            ("caption", "label")
        ]
    );
    assert!(
        matches!(review.decisions.last(), Some(Decision::Fill { field, kind: FillKind::Boolean, has_default: true, .. }) if field == "reviewed")
    );
    assert_eq!(review.decisions.len(), 5);
    assert!(new.make().is_err());
    assert_eq!(fs::read_dir(first.parent().unwrap())?.count(), 1);
    assert_eq!(bytes, fs::read(first)?);
    Ok(())
}

#[test]
fn similar_models_are_options_and_never_automatic_creations_or_drops() -> Result<()> {
    #[derive(Model)]
    #[model(name = "notes.Memo", table = "review_memo")]
    struct Memo {
        id: Key<Self>,
        #[column(max_len = 80)]
        title: String,
    }
    #[derive(Model)]
    #[model(name = "notes.Post", table = "review_post")]
    struct Post {
        id: Key<Self>,
        #[column(max_len = 80)]
        title: String,
    }
    let root = tempfile::tempdir()?;
    let base = || Migrations::new(root.path());
    base().model::<Original>().make()?;
    let new = base().model::<Post>().model::<Memo>();
    let draft = new.review_draft()?;
    assert!(draft.automatic.is_empty() && draft.blocker.is_some());
    assert_eq!(
        draft.decisions,
        [(Memo::NAME, Memo::TABLE), (Post::NAME, Post::TABLE)].map(|(name, table)| {
            Decision::RenameModel {
                from: Original::NAME.into(),
                to: name.into(),
                from_table: Original::TABLE.into(),
                to_table: table.into(),
            }
        })
    );
    assert!(new.make().is_err());
    assert!(matches!(
        base().review_draft()?.decisions.as_slice(),
        [Decision::Manual { field: None, .. }]
    ));
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    Ok(())
}

#[test]
fn narrowing_or_indexed_text_cannot_be_approved_as_widening() -> Result<()> {
    #[derive(Model)]
    #[model(name = "notes.Note", table = "review_note")]
    struct Shorter {
        id: Key<Self>,
        #[column(max_len = 40)]
        title: String,
    }
    #[derive(Model)]
    #[model(name = "notes.Note", table = "review_note", index(title))]
    struct Indexed {
        id: Key<Self>,
        #[column(max_len = 160)]
        title: String,
    }
    let root = tempfile::tempdir()?;
    let base = || Migrations::new(root.path());
    base().model::<Original>().make()?;
    for current in [base().model::<Shorter>(), base().model::<Indexed>()] {
        assert!(
            matches!(current.review_draft()?.decisions.as_slice(), [Decision::Manual { field: Some(field), .. }] if field == "title")
        );
        assert!(
            current
                .make_with(&[Upgrade::widen::<Original>("title")])
                .is_err()
        );
    }
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn reviewed_changes_preserve_history_rows_keys_and_future_defaults() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    let root = tempfile::tempdir()?;
    let base = || Migrations::new(root.path());
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    let initial = base().model::<Original>();
    let file = initial.make()?.unwrap();
    let first = fs::read(&file)?;
    initial.apply(&mut db).await?;
    sqlx::query("INSERT INTO review_note(id,title) VALUES (2,'첫째'),(7,'둘째')")
        .execute(&mut db)
        .await?;

    let renamed = base().model::<Renamed>();
    assert_eq!(
        renamed.review_draft()?.decisions,
        [Decision::RenameColumn {
            model: Renamed::NAME.into(),
            from: "title".into(),
            to: "subject".into()
        }]
    );
    assert!(renamed.make().is_err());
    let rename = [Upgrade::rename::<Renamed>("title", "subject")];
    renamed.preview_with(&rename)?.unwrap();
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    let rows: Vec<(i64, String)> = sqlx::query_as("SELECT id,title FROM review_note ORDER BY id")
        .fetch_all(&mut db)
        .await?;
    assert_eq!(rows, [(2, "첫째".into()), (7, "둘째".into())]);
    renamed.make_with(&rename)?.unwrap();
    renamed.apply(&mut db).await?;

    let current = base().model::<Published>();
    let draft = current.review_draft()?;
    assert_eq!(
        draft.decisions,
        [
            Decision::Widen {
                model: Published::NAME.into(),
                field: "subject".into(),
                from: 80,
                to: Some(160)
            },
            Decision::Fill {
                model: Published::NAME.into(),
                field: "state".into(),
                kind: FillKind::Text,
                max_len: Some(12),
                minimum: None,
                has_default: true
            },
        ]
    );
    assert!(!serde_json::to_string(&draft)?.contains("future-value"));
    let edits = |value: &str| {
        [
            Upgrade::widen::<Published>("subject"),
            Upgrade::fill::<Published>("state", value),
        ]
    };
    assert!(current.make_with(&edits("value-too-long")).is_err());
    assert!(current.preview_with(&edits("draft"))?.is_some());
    assert_eq!(fs::read_dir(root.path())?.count(), 2);
    let unchanged: Vec<(i64, String)> =
        sqlx::query_as("SELECT id,subject FROM review_note ORDER BY id")
            .fetch_all(&mut db)
            .await?;
    assert_eq!(unchanged, rows);
    assert!(
        sqlx::query("SELECT state FROM review_note")
            .execute(&mut db)
            .await
            .is_err()
    );
    current.make_with(&edits("draft"))?.unwrap();
    current.apply(&mut db).await?;
    let long = "한".repeat(160);
    sqlx::query("INSERT INTO review_note(subject) VALUES (?)")
        .bind(&long)
        .execute(&mut db)
        .await?;
    let actual: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT id,subject,state FROM review_note ORDER BY id")
            .fetch_all(&mut db)
            .await?;
    assert_eq!(
        actual,
        [
            (2, "첫째".into(), "draft".into()),
            (7, "둘째".into(), "draft".into()),
            (8, long, "future-value".into())
        ]
    );
    assert_eq!(fs::read(&file)?, first);
    assert!(current.make()?.is_none());
    let no_changes = current.review_draft()?;
    assert!(
        no_changes.automatic.is_empty()
            && no_changes.decisions.is_empty()
            && no_changes.blocker.is_none()
    );

    // A modified predecessor is a history error, never an advisory blocker.
    let mut tampered = first;
    tampered.push(b'\n');
    fs::write(&file, &tampered)?;
    assert!(current.review_draft().is_err());
    assert_eq!(fs::read(file)?, tampered);
    Ok(())
}

#[test]
fn blocked_review_separates_new_and_changed_keys_from_a_renamed_index() -> Result<()> {
    #[derive(Model)]
    #[model(name = "notes.Note", table = "note", index(caption))]
    struct Before {
        id: Key<Self>,
        #[column(max_len = 80)]
        title: String,
        #[column(max_len = 40)]
        caption: String,
        #[column(unique)]
        rank: i64,
    }
    #[derive(Model)]
    #[model(
        name = "notes.Note",
        table = "note",
        index(subject),
        index(note),
        index(title)
    )]
    struct After {
        id: Key<Self>,
        #[column(max_len = 160)]
        title: String,
        #[column(max_len = 40)]
        subject: String,
        #[column(min = 0)]
        rank: i64,
        note: Option<i64>,
    }
    let root = tempfile::tempdir()?;
    Migrations::new(root.path()).model::<Before>().make()?;
    let next = Migrations::new(root.path()).model::<After>();
    let draft = next.review_draft()?;
    assert!(draft.blocker.is_some());
    assert!(draft.decisions.contains(&Decision::RenameColumn {
        model: After::NAME.into(),
        from: "caption".into(),
        to: "subject".into()
    }));
    assert!(draft.decisions.iter().any(|decision| matches!(
        decision, Decision::Manual { field: Some(name), .. } if name == "title"
    )));
    assert!(
        !draft
            .decisions
            .iter()
            .any(|d| matches!(d, Decision::Widen { .. }))
    );
    // Neither side of the preserved caption index should appear here.
    assert_eq!(draft.automatic.len(), 4);
    assert!(draft.automatic.contains(&MigrationChange::AddColumn {
        model: After::NAME.into(),
        column: "note".into(),
    }));
    for (column, unique, add) in [
        ("rank", true, false),
        ("note", false, true),
        ("title", false, true),
    ] {
        assert!(draft.automatic.contains(&MigrationChange::AlterKey {
            model: After::NAME.into(),
            columns: vec![column.into()],
            unique,
            add,
        }));
    }
    assert!(next.make().is_err());
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    Ok(())
}
