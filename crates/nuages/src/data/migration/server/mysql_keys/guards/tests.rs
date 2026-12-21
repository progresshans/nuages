use super::super::super::Fact;
use super::super::{Alter, Clause, Index};
use super::{Catalog, Result, Source};

const TABLE: &str = "ticket";
const INDEX: &str = "nuages_ix_0123456789abcdef0123456789abcdef";

fn marker(c: &str) -> String {
    format!("nuages:{}", c.repeat(64))
}

fn catalog(table_marker: &str, index_marker: Option<&str>) -> Catalog {
    let mut catalog = Catalog::default();
    let mut insert = |kind: &'static str, name: &str, stamp: &str, detail: &str| {
        catalog.0.insert(Fact {
            table: TABLE.into(),
            kind,
            name: name.into(),
            stamp: stamp.into(),
            detail: detail.into(),
        });
    };
    insert("table", TABLE, table_marker, "[]");
    if let Some(stamp) = index_marker {
        insert(
            "index",
            INDEX,
            stamp,
            r#"[1,1,"n","A",null,"BTREE","YES",null]"#,
        );
    }
    catalog
}

fn operation(drop: bool) -> Alter {
    let mut source = Source::new(42, &marker("a"));
    source.track(INDEX, &marker("b"));
    let index = Index {
        name: INDEX.into(),
        columns: vec!["n".into()],
        unique: false,
        comment: Some(marker("b")),
    };
    let mut alter = Alter {
        guards: Some(source),
        ..Alter::default()
    };
    if drop {
        alter.old.push(index);
        alter
            .parts
            .push(Clause::Fixed(format!("DROP INDEX {INDEX}")));
    } else {
        alter.new.push(index);
        alter.parts.push(Clause::AddIndex(0));
    }
    alter
}

#[test]
fn static_markers_keep_their_sql_and_checkpoint() -> Result<()> {
    let indexed = catalog(&marker("a"), Some(&marker("b")));
    let dropped = catalog(&marker("a"), None);
    for drop in [true, false] {
        let mut alter = operation(drop);
        let state = if drop { &indexed } else { &dropped };
        let statement = alter.statement(TABLE, Some(state))?;
        let proof = alter.checkpoint(TABLE, state)?;
        alter.guards = None;
        assert_eq!(statement, alter.statement(TABLE, Some(state))?);
        assert_eq!(proof, alter.checkpoint(TABLE, state)?);
    }
    Ok(())
}

#[test]
fn both_directions_bind_the_original_table_and_every_guard_byte() -> Result<()> {
    let table = format!("{}:ix:9:{INDEX}:{}", marker("a"), "c".repeat(64));
    let guard = "d".repeat(64);
    let stamp = format!("{}:{guard}", marker("b"));
    let archived = format!("{table}:ix:42:{INDEX}:{guard}");
    let indexed = catalog(&table, Some(&stamp));
    let dropped = catalog(&archived, None);
    let tampered = catalog(&archived.replace(&guard, &"f".repeat(64)), None);
    let lost = catalog(&table, None);
    for drop in [true, false] {
        let alter = operation(drop);
        let (proof, changed) = alter.checkpoint(TABLE, &indexed)?;
        assert_eq!(changed, !drop);
        assert_eq!(alter.checkpoint(TABLE, &dropped)?, (proof.clone(), drop));
        assert_ne!(alter.checkpoint(TABLE, &tampered)?.0, proof);
        assert_ne!(alter.checkpoint(TABLE, &lost)?.0, proof);
    }
    Ok(())
}

#[test]
fn reject_untrusted_or_unrecoverable_comments_before_emitting_ddl() {
    let base = marker("a");
    let guard = "d".repeat(64);
    let entry = format!(":ix:42:{INDEX}:{guard}");
    let archive = format!("{base}{entry}");
    let drop = operation(true);
    let restore = operation(false);
    for damaged in [
        format!("{archive}'"),
        format!("{archive}{entry}"),
        archive.replace(":42:", ":042:"),
        archive.replace(":42:", ":43:"),
        archive.replace(INDEX, "nuages_ix_\""),
        archive.replace(&guard, &"g".repeat(64)),
        format!("{base}:ix:40:{INDEX}:{guard}:ix:30:{INDEX}:{guard}"),
    ] {
        let invalid = catalog(&damaged, None);
        assert!(restore.statement(TABLE, Some(&invalid)).is_err());
        assert!(restore.checkpoint(TABLE, &invalid).is_err());
    }
    let crowded = (1..=17).fold(base.clone(), |prior, id| {
        format!("{prior}:ix:{id}:{INDEX}:{guard}")
    });
    assert!(crowded.len() <= super::MAX_COMMENT);
    let stamp = format!("{}:{guard}", marker("b"));
    for invalid in [
        catalog(&base, Some(&format!("{stamp}'"))),
        catalog(&archive, Some(&stamp)),
        catalog(&crowded, Some(&stamp)),
    ] {
        assert!(drop.statement(TABLE, Some(&invalid)).is_err());
        assert!(drop.checkpoint(TABLE, &invalid).is_err());
    }
}
