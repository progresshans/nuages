//! Identifiers have already been validated during history replay. Keep
//! placement and comments out of the SQL of older, unannotated models.
use super::{Column, Dialect, Error, Result, Step, Table, Target, ident};

pub(super) fn creation(
    definition: &mut String,
    dialect: Dialect,
    table: &Table,
    column: &Column,
) -> Result<()> {
    let Some(text) = column
        .db_comment
        .as_deref()
        .filter(|_| dialect == Dialect::MySql)
    else {
        return Ok(());
    };
    // Column COMMENT requires a string literal. Backslash has different
    // meanings with and without NO_BACKSLASH_ESCAPES. Never truncate a
    // comment or let it impersonate a resumable DDL marker.
    if text.chars().count() > 1024 || text.contains('\\') || text.starts_with("nuages:") {
        return Err(Error::Schema(format!(
            "{}.{}: MySQL db_comment needs at most 1024 characters, no backslash and no nuages: prefix",
            table.name, column.name
        )));
    }
    definition.push_str(" COMMENT '");
    definition.push_str(&text.replace('\'', "''"));
    definition.push('\'');
    Ok(())
}

pub(in crate::data::migration::server) fn preserve_marker(
    table: &Table,
    column: &Column,
) -> Result<()> {
    if column.db_comment.is_some() {
        return Err(Error::Schema(format!(
            "{}.{}: this MySQL alteration needs the column comment for DDL recovery. Use a separate column without db_comment",
            table.name, column.name
        )));
    }
    Ok(())
}

/// Called by every path that creates a column. Existing columns may
/// additionally need to *remove* a comment, handled by change() below.
pub(super) fn created(steps: &mut Vec<Step>, dialect: Dialect, table: &Table, column: &Column) {
    if column.db_comment.is_some() {
        comment(steps, dialect, table, column);
    }
}

fn comment(steps: &mut Vec<Step>, dialect: Dialect, table: &Table, column: &Column) {
    if dialect == Dialect::Postgres {
        let literal = column.db_comment.as_ref().map_or_else(
            || "NULL".to_owned(),
            |text| format!("E'{}'", text.replace('\\', "\\\\").replace('\'', "''")),
        );
        let sql = format!(
            "COMMENT ON COLUMN {}.{} IS {literal}",
            ident(&table.name),
            ident(&column.name)
        );
        steps.push(Step::new(
            dialect,
            &table.name,
            Target::Column(column.name.clone()),
            &sql,
            "",
        ));
    }
}

pub(super) fn change(
    steps: &mut Vec<Step>,
    dialect: Dialect,
    before: &Table,
    after: &Table,
    name: &str,
) -> Result<()> {
    let previous = before.column(name)?;
    let field = after.column(name)?;
    if previous.db_comment != field.db_comment {
        if dialect == Dialect::MySql {
            // Both removal and replacement may target a column whose only
            // physical comment already holds an ADD or MODIFY marker.
            return Err(Error::Schema(format!(
                "{}.{name}: MySQL supports db_comment on CREATE TABLE only, to preserve DDL recovery markers",
                after.name
            )));
        }
        comment(steps, dialect, after, field);
    }
    if dialect == Dialect::Postgres && previous.db_tablespace != field.db_tablespace {
        let key = [name.to_owned()];
        let has_index = |table: &Table| table.indexes.iter().any(|index| index.as_slice() == key);
        if has_index(before) && has_index(after) {
            let index = after.index_name(&key);
            let space = field.db_tablespace.as_deref().unwrap_or("pg_default");
            let sql = format!(
                "ALTER INDEX {} SET TABLESPACE {}",
                ident(&index),
                ident(space)
            );
            steps.push(Step::new(
                dialect,
                &after.name,
                Target::Index(index),
                &sql,
                "",
            ));
        }
    }
    Ok(())
}

/// Only explicitly declared annotations participate in the check. Keep
/// catalog fingerprints and unrelated DBA-owned annotations unchanged.
#[cfg(feature = "postgres")]
pub(in crate::data::migration::server) struct Annotation {
    pub table: String,
    pub column: String,
    pub comment: Option<String>,
    pub index: Option<(String, String)>,
}

#[cfg(feature = "postgres")]
pub(super) fn annotations(
    schema: &crate::data::migration::Schema,
    dialect: Dialect,
) -> Vec<Annotation> {
    if dialect != Dialect::Postgres {
        return vec![];
    }
    let mut out = Vec::new();
    for table in schema.models.values() {
        for field in &table.columns {
            if field.db_comment.is_some() || field.db_tablespace.is_some() {
                out.push(Annotation {
                    table: table.name.clone(),
                    column: field.name.clone(),
                    comment: field.db_comment.clone(),
                    index: field.db_tablespace.as_ref().map(|space| {
                        (
                            table.index_name(std::slice::from_ref(&field.name)),
                            space.clone(),
                        )
                    }),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::Plan;
    use crate::{db::Dialect, prelude::*};

    #[derive(Model)]
    #[model(name = "meta.Article", table = "meta_article")]
    struct First {
        id: Key<Self>,
        #[column(
            max_len = 120,
            db_comment = "한글Editor's title",
            index,
            db_tablespace = "pg_default"
        )]
        title: String,
    }
    #[derive(Model)]
    #[model(name = "meta.Article", table = "meta_article")]
    struct Updated {
        id: Key<Self>,
        #[column(
            max_len = 120,
            db_comment = "Editor's final title",
            index,
            db_tablespace = "fast_store"
        )]
        title: String,
    }
    #[derive(Model)]
    #[model(name = "meta.Article", table = "meta_article")]
    struct Added {
        id: Key<Self>,
        #[column(
            max_len = 120,
            db_comment = "한글Editor's title",
            index,
            db_tablespace = "pg_default"
        )]
        title: String,
        #[column(db_comment = "Title's older label")]
        previous: Option<String>,
    }

    #[test]
    fn required_destinations_receive_comments_after_fill_and_copy() -> Result<()> {
        #[derive(Model)]
        #[model(name = "meta.Price", table = "meta_price")]
        struct Price {
            id: Key<Self>,
            amount: i64,
        }
        #[derive(Model)]
        #[model(name = "meta.Price", table = "meta_price")]
        struct Filled {
            id: Key<Self>,
            amount: i64,
            #[column(db_comment = "Display currency")]
            currency: String,
            #[column(db_comment = "Quantity sold")]
            quantity: i64,
            #[column(db_comment = "Audited price")]
            verified: bool,
            #[column(db_comment = "Previous amount")]
            previous: i64,
        }

        let root = tempfile::tempdir()?;
        Migrations::new(root.path()).model::<Price>().make()?;
        let filled = Migrations::new(root.path()).model::<Filled>();
        filled.make_with(&[
            Upgrade::fill::<Filled>("currency", "EUR"),
            Upgrade::fill_integer::<Filled>("quantity", 1),
            Upgrade::fill_bool::<Filled>("verified", false),
            Upgrade::copy::<Filled>("amount", "previous"),
        ])?;
        let pg = Plan::compile(filled.ready()?, Dialect::Postgres)?;
        let sql = &pg.batches[1].steps;
        for (column, comment) in [
            ("currency", "Display currency"),
            ("quantity", "Quantity sold"),
            ("verified", "Audited price"),
            ("previous", "Previous amount"),
        ] {
            let add = sql
                .iter()
                .position(|s| s.sql.contains(&format!("ADD COLUMN \"{column}\"")))
                .unwrap();
            let annotate = sql
                .iter()
                .position(|s| {
                    s.sql.contains(&format!(
                        "COMMENT ON COLUMN \"meta_price\".\"{column}\" IS E'{comment}'"
                    ))
                })
                .unwrap();
            assert!(annotate > add);
        }
        assert!(
            matches!(Plan::compile(filled.ready()?,Dialect::MySql),Err(Error::Schema(message)) if message.contains("DDL recovery"))
        );
        Ok(())
    }

    #[test]
    fn column_metadata_matches_the_backend_and_preserves_recovery_markers() -> Result<()> {
        let root = tempfile::tempdir()?;
        let first = Migrations::new(root.path()).model::<First>();
        first.make()?.unwrap();
        let pg = Plan::compile(first.ready()?, Dialect::Postgres)?;
        let steps = &pg.batches[0].steps;
        assert!(
            steps
                .iter()
                .any(|s| s.sql.contains("COMMENT ON COLUMN") && s.sql.contains("Editor''s title"))
        );
        assert!(
            steps
                .iter()
                .any(|s| s.sql.contains("TABLESPACE \"pg_default\""))
        );
        let mysql = Plan::compile(first.ready()?, Dialect::MySql)?;
        let create = &mysql.batches[0].steps[0].sql;
        assert!(
            create.contains("COMMENT '한글Editor''s title'") && create.contains("COMMENT 'nuages:")
        );
        assert!(!create.contains("TABLESPACE"));
        let updated = Migrations::new(root.path()).model::<Updated>();
        updated.make()?.unwrap();
        let edited = Plan::compile(updated.ready()?, Dialect::Postgres)?;
        assert!(
            edited.batches[1]
                .steps
                .iter()
                .any(|s| s.sql.contains("SET TABLESPACE \"fast_store\""))
        );
        assert!(matches!(
            Plan::compile(updated.ready()?, Dialect::MySql),
            Err(Error::Schema(_))
        ));
        let second = tempfile::tempdir()?;
        Migrations::new(second.path()).model::<First>().make()?;
        let added = Migrations::new(second.path()).model::<Added>();
        added.make()?.unwrap();
        assert!(matches!(
            Plan::compile(added.ready()?, Dialect::MySql),
            Err(Error::Schema(_))
        ));
        let pg = Plan::compile(added.ready()?, Dialect::Postgres)?;
        assert!(
            pg.batches[1]
                .steps
                .iter()
                .any(|s| s.sql.contains("COMMENT ON COLUMN") && s.sql.contains("older label"))
        );
        Ok(())
    }
}
