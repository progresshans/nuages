//! The nested edge is the authority for both previews and grouped counts.
use super::{Directory, Note, Talk, Title};
use nuages::{data::measure_queries, prelude::*};

schema!(NotePreview for Note, fields(body, author), read_only);
schema!(TextOnly for Note, fields(body), read_only);

pub(super) async fn preview(view: ListView<Note>) -> Result<Response> {
    let id = view.path_key::<Talk>("id")?;
    let mut notes = view.objects().for_parent(Note::TALK, id)?;
    let mut pages =
        ReadScope::prefetch(&mut notes, Note::TALK, &[id], TextOnly::preview(1)).await?;
    let totals = ReadScope::aggregate_for(&mut notes, Note::TALK, &[id], Note::ID.count()).await?;
    let page = pages.remove(&id).unwrap();
    assert_eq!(page.has_next, totals[&id].unwrap_or(0) > 1);
    view.json(page)
}

pub(super) async fn exercise(app: &Application, data: &Directory) -> Result<()> {
    let missing = Key::<Talk>::new(9999)?;
    let ids = [data.second, data.first, missing, data.first];
    let mut tx = app.snapshot().await?;
    // Parent keys and the child's registered parent both participate. Sharing
    // one snapshot does not eliminate either visibility check.
    let parents = tx
        .resource::<Talk>("directory.Titles")?
        .order_by(|t| t.id.asc())
        .load_page(1)
        .await?;
    assert_eq!(&parents.keys()[..2], &[data.first, data.second]);
    let source = tx.resource::<Note>(Note::NAME)?.order_by(|n| n.id);
    let (batch, stats) = measure_queries(parents.prefetch_with(
        source,
        Note::TALK,
        NotePreview::preview(1),
        Note::ID.count(),
    ))
    .await;
    let mut seen = Vec::new();
    let mapped = batch?.try_map(|id, row| {
        seen.push(id);
        Ok(row)
    })?;
    assert_eq!(mapped.keys(), seen);
    let batch = mapped.into_page();
    // One child window and one nested parent fetch, followed by the
    // aggregate's parent visibility and reduction. No per-talk statements.
    assert_eq!(stats.statements, 4);
    let (id, (talk, (replies, count))) = &batch.items[0];
    assert_eq!(*id, data.first);
    assert_eq!(talk["title"], "Opening");
    assert_eq!(*count, Some(2));
    assert!(replies.has_next);
    assert_eq!(
        replies.items[0],
        serde_json::json!({
            "body": "three", "author": {"username": "curator"}
        })
    );
    let (_, (_, (replies, count))) = &batch.items[1];
    assert_eq!(*count, Some(1));
    // The row mask still hides this otherwise selected account.
    assert_eq!(replies.items[0], serde_json::json!({"body": "two"}));
    let (_, (_, (replies, count))) = &batch.items[2];
    assert!(replies.items.is_empty() && count.is_none());

    // A smaller page keeps its own lookahead, separate from the child's
    // preview. The callback cannot see or accidentally emit the next parent.
    let single = tx
        .resource::<Talk>("directory.Titles")?
        .order_by(|t| t.id.asc())
        .load_page((1, 1))
        .await?;
    let replies = tx.resource::<Note>(Note::NAME)?.order_by(|n| n.id);
    let result = single
        .attach_summary(
            replies,
            Note::TALK,
            TextOnly::preview(1),
            Note::ID.count(),
            |id, _, preview, total| {
                assert_eq!(id, data.first);
                assert!(preview.has_next);
                assert_eq!(preview.items[0], serde_json::json!({"body":"three"}));
                Ok(total)
            },
        )
        .await?
        .into_rows();
    assert!(result.has_next);
    assert_eq!((result.page, result.items), (1, vec![Some(2)]));

    let parents = tx
        .resource::<Talk>("directory.Titles")?
        .order_by(|t| t.id.asc())
        .load_page(1)
        .await?;
    let mut visited = vec![];
    let failed = parents.try_map(|id, row| {
        visited.push(id);
        if id == data.second {
            return Err(Error::Invalid("link"));
        }
        Ok(row)
    });
    assert!(matches!(failed, Err(Error::Invalid("link"))));
    assert_eq!(visited, [data.first, data.second]);
    let none = tx
        .resource::<Talk>("directory.Titles")?
        .filter_expr(Filter::none())
        .load_page(1)
        .await?;
    let (empty, stats) =
        measure_queries(none.prefetch(tx.resource::<Note>(Note::NAME)?, Note::TALK, 1)).await;
    assert!(empty?.into_page().items.is_empty());
    assert_eq!(stats.statements, 0);

    // Omitting the relation from the response does not make an unexposed
    // parent usable as a grouping key, even for an empty input.
    let mut titles = tx.resource::<Talk>("directory.Titles")?;
    assert!(matches!(
        nuages::data::assert_queries(0, titles.prefetch(Talk::SPEAKER, &[], Title::preview(1)))
            .await,
        Err(Error::Forbidden)
    ));
    let mut notes = tx.resource::<Note>(Note::NAME)?;
    assert!(matches!(
        nuages::data::assert_queries(0, notes.prefetch(Note::TALK, &ids, NotePreview::preview(0)))
            .await,
        Err(Error::Invalid("page"))
    ));
    let measures = (
        Note::ID.count(),
        Note::ID.count().filter(Note::ID.eq(Key::new(1)?)),
    );
    let (counts, stats) = measure_queries(notes.aggregate_for(Note::TALK, &ids, measures)).await;
    let counts = counts?;
    assert_eq!((stats.statements, stats.rows_returned), (2, 4));
    assert_eq!(counts.len(), 3);
    // The fourth note is readable but its relation is hidden. Do not
    // contribute it to either the first talk or the conditional measure.
    assert_eq!(counts[&data.first], Some((2, 1)));
    assert_eq!(counts[&data.second], Some((1, 0)));
    assert_eq!(counts[&missing], None);

    let mut selected = notes.refine(Note::BODY.eq("three"));
    let counts = selected
        .aggregate_for(Note::TALK, &ids, Note::ID.count())
        .await?;
    assert_eq!(counts[&data.first], Some(1));
    assert_eq!(counts[&data.second], None);
    let restricted = Note::ID.count().filter(Note::BODY.eq("three"));
    let (denied, stats) = measure_queries(notes.aggregate_for(Note::TALK, &ids, restricted)).await;
    assert!(matches!(denied, Err(Error::Forbidden)));
    assert_eq!(stats.statements, 0);

    // Cross one key batch boundary. Only the two existing, permitted
    // parent keys are needed in the child GROUP BY query.
    let mut many = (10000..10901)
        .map(Key::<Talk>::new)
        .collect::<Result<Vec<_>>>()?;
    many.extend(ids);
    let (counts, stats) =
        measure_queries(notes.aggregate_for(Note::TALK, &many, Note::ID.count())).await;
    assert_eq!(counts?[&data.first], Some(2));
    assert_eq!((stats.statements, stats.rows_returned), (3, 4));
    let mut labels = tx.resource::<Note>("directory.LabelNotes")?;
    let (empty, stats) =
        measure_queries(labels.aggregate_for(Note::TALK, &ids, Note::ID.count())).await;
    assert!(empty?.values().all(Option::is_none));
    assert_eq!(stats.statements, 0);
    // The child policy might hide arbitrary metric inputs. Never group
    // raw identifiers in place of those projected identities.
    assert!(matches!(
        tx.resource::<Talk>("directory.Program")?
            .aggregate_for(Talk::SPEAKER, &[data.speaker], Talk::ID.count())
            .await,
        Err(Error::Invalid(_))
    ));
    tx.commit().await?;

    let mut reviewer = app.snapshot_for(data.reviewer).await?;
    let mut closing = reviewer
        .resource::<Talk>("directory.Titles")?
        .filter_expr(Talk::TITLE.eq("Closing"));
    assert!(closing.page(1).await?.items[0].get("id").is_none());
    assert!(matches!(closing.load_page(1).await, Err(Error::Forbidden)));
    let mut notes = reviewer.resource::<Note>(Note::NAME)?;
    let counts = notes
        .aggregate_for(Note::TALK, &ids, Note::BODY.count())
        .await?;
    let pages = notes
        .prefetch(Note::TALK, &ids, TextOnly::preview(1))
        .await?;
    assert_eq!(counts[&data.first], Some(2));
    assert!(pages[&data.first].has_next);
    for id in [data.second, missing] {
        assert!(pages[&id].items.is_empty());
        assert_eq!(counts[&id], None);
    }
    reviewer.commit().await?;

    let mut staff = app.snapshot_for(data.requester).await?;
    let mut notes = staff.resource::<Note>(Note::NAME)?;
    assert!(matches!(
        notes
            .aggregate_for(Note::TALK, &ids, Note::ID.count())
            .await,
        Err(Error::Forbidden)
    ));
    assert!(notes.prefetch(Note::TALK, &ids, 1).await?[&data.first].has_next);
    staff.commit().await?;

    let preview = app
        .client()
        .get(&format!("/note-preview/{}/", data.first))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(preview["items"][0], serde_json::json!({"body": "three"}));
    assert_eq!(preview["has_next"], true);
    Ok(())
}
