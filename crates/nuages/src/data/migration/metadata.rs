//! Revalidate annotations from snapshots before compiling any SQL. A form
//! label can change independently and never enters this comparison.
use super::{
    Change, Table,
    schema::{Column, ident},
};
use crate::{Error, Result, db::Dialect};
use std::borrow::Cow;

impl Table {
    pub(super) fn validate_metadata(&self, column: &Column) -> Result<()> {
        if column
            .db_comment
            .as_ref()
            .is_some_and(|text| text.trim().is_empty() || text.contains('\0'))
        {
            return Err(Error::Schema(format!(
                "{}.{} requires a nonempty db_comment without NUL",
                self.name, column.name
            )));
        }
        if let Some(space) = &column.db_tablespace {
            let one = [column.name.clone()];
            if space.is_empty()
                || space.len() > 63
                || space.as_bytes()[0].is_ascii_digit()
                || !space
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || !self
                    .indexes
                    .iter()
                    .any(|key| key.as_slice() == one.as_slice())
            {
                return Err(Error::Schema(format!(
                    "{}.{} requires a single-column index and a PostgreSQL identifier for db_tablespace",
                    self.name, column.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn index_placement(&self, columns: &[String], dialect: Dialect) -> String {
        if dialect == Dialect::Postgres
            && let [name] = columns
            && let Some(space) = self
                .columns
                .iter()
                .find(|field| field.name == *name)
                .and_then(|field| field.db_tablespace.as_deref())
        {
            return format!(" TABLESPACE {}", ident(space));
        }
        String::new()
    }

    // Compare key changes against the original storage fields after
    // accounting for annotations separately. Placement follows an index
    // creation or removal in that key edit, including its inverse.
    pub(super) fn metadata_changes<'a>(
        &self,
        model: &str,
        before: &'a Self,
        changes: &mut Vec<Change>,
    ) -> Cow<'a, Self> {
        let mut previous = Cow::Borrowed(before);
        for (i, (old, new)) in before.columns.iter().zip(&self.columns).enumerate() {
            if old.name != new.name
                || old.db_comment == new.db_comment && old.db_tablespace == new.db_tablespace
            {
                continue;
            }
            let key = [new.name.clone()];
            if old.db_comment != new.db_comment
                || before.indexes.iter().any(|v| v.as_slice() == key)
                    && self.indexes.iter().any(|v| v.as_slice() == key)
            {
                changes.push(Change::ColumnMetadata {
                    model: model.into(),
                    column: new.name.clone(),
                });
            }
            let adjusted = &mut previous.to_mut().columns[i];
            adjusted.db_comment.clone_from(&new.db_comment);
            adjusted.db_tablespace.clone_from(&new.db_tablespace);
        }
        previous
    }
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    #[derive(Model)]
    #[model(name = "metadata.Entry", table = "metadata_entry")]
    struct Before {
        id: Key<Self>,
        #[column(index, max_len = 80)]
        title: String,
    }

    #[derive(Model)]
    #[model(name = "metadata.Entry", table = "metadata_entry")]
    struct Marked {
        id: Key<Self>,
        #[column(
            db_comment = "Reader's title",
            index,
            db_tablespace = "pg_default",
            max_len = 80
        )]
        title: String,
    }

    #[test]
    fn annotations_are_storage_metadata_and_absence_keeps_legacy_history() -> Result<()> {
        let root = tempfile::tempdir()?;
        let before = Migrations::new(root.path()).model::<Before>();
        let original = before.make()?.unwrap();
        let legacy = std::fs::read_to_string(&original)?;
        assert!(!legacy.contains("db_comment") && !legacy.contains("db_tablespace"));
        let changed = Migrations::new(root.path()).model::<Marked>();
        assert!(matches!(changed.preview()?.unwrap().changes.as_slice(),
            [MigrationChange::ColumnMetadata{model,column}] if model=="metadata.Entry" && column=="title"));
        changed.make()?.unwrap();
        assert!(changed.make()?.is_none());
        assert_eq!(std::fs::read_to_string(original)?, legacy);
        before.make()?.unwrap();
        assert!(before.make()?.is_none());
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn annotation_changes_keep_sqlite_rows_and_report_the_omission() -> Result<()> {
        let root = tempfile::tempdir()?;
        let previous = App::new("Archive").model::<Before>().project(root.path())?;
        previous.migrations().make()?;
        previous.migration_command("apply").await?;
        let app = previous.start().await?;
        app.scope(Before::create([Before::TITLE.set("Original".into())]))
            .await?;
        app.close().await;
        let changed = App::new("Archive").model::<Marked>().project(root.path())?;
        assert!(
            changed
                .diagnostics()
                .iter()
                .any(|entry| entry.code() == "nuages.model.storage_metadata")
        );
        changed.migrations().make()?;
        changed.migration_command("apply").await?;
        let app = changed.start().await?;
        assert_eq!(app.scope(Marked::one()).await?.title, "Original");
        app.close().await;
        Ok(())
    }

    #[test]
    fn modified_annotations_are_validated_on_replay() -> Result<()> {
        let mut table = super::Table::from_model::<Marked>()?;
        table.columns[1].db_tablespace = Some("unsafe;name".into());
        assert!(table.validate_metadata(&table.columns[1]).is_err());
        table.columns[1].db_tablespace = None;
        table.columns[1].db_comment = Some("invalid\0text".into());
        assert!(table.validate_metadata(&table.columns[1]).is_err());
        Ok(())
    }
}
