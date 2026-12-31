//! Resource cursors expose the same values as numbered pages. Their sort
//! tuple is visible to the caller, including an automatically added key.
use super::{Policy, ResourceQuery, Selection, Value};
use crate::{
    Error, Result,
    data::{CursorKey, CursorPage},
    db::Conn,
    resource::{mask, read::Visible},
};
use std::sync::Arc;

impl<M: Policy<Site>, Site: 'static> ResourceQuery<'_, M, Site> {
    /// Continue from a signed position, using this mount's page size.
    /// All sort columns and the key must be public on every returned row.
    /// Pass `None` first, then the previous page's `next.as_deref()`.
    pub async fn cursor_page(
        &mut self,
        key: &CursorKey,
        after: Option<&str>,
    ) -> Result<CursorPage<Value>> {
        let (db, selected) = self.prepare().await?;
        selected.cursor_page(db, key, after).await
    }
}

impl<M: Policy<Site>, Site: 'static> Selection<'_, M, Site> {
    pub(in crate::resource) async fn cursor_page(
        &self,
        db: &mut Conn,
        key: &CursorKey,
        after: Option<&str>,
    ) -> Result<CursorPage<Value>> {
        let resource = self.resource;
        let columns = self.columns.as_deref();
        let base = Arc::new(M::fields(self.actor));
        let cursor = self.query.resource_cursor(
            key,
            after,
            self.page_size(),
            (resource.name, self.actor.map(|actor| actor.id)),
            |field| {
                Self::require_scalar(resource, &base, columns, field)?;
                if mask::affects::<M, Site>(field) {
                    return Err(Error::Invalid(
                        "resource cursor needs a stable visible order and key",
                    ));
                }
                Ok(())
            },
        )?;
        if let Some(selection) = resource.read_columns(self.actor, columns) {
            return Ok(cursor
                .projected(db, &selection)
                .await?
                .map(|row| resource.selected_value(row, columns)));
        }
        let rule = mask::rule::<M, Site>();
        let mut page = cursor
            .joined(db, &resource.username_joins(columns), |row| {
                let access = match rule {
                    Some(rule) => Arc::new(base.with_row(row, self.actor, rule)),
                    None => base.clone(),
                };
                self.inputs.permits(row, &access).then_some(access)
            })
            .await?
            .map(|(pair, access)| Visible::new(pair, access));
        resource
            .expand(db, self.actor, &mut page.items, columns)
            .await?;
        Ok(page.map(|row| row.select(resource, columns)))
    }
}
