//! Public names are decided at mount time, independently of URL aliases.
use super::{Policy, Resource};
use crate::{
    Error, Result,
    web::{Endpoint, Format},
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Ids {
    prefix: Option<&'static str>,
    overrides: Vec<(&'static str, &'static str)>,
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Prefix for generated OpenAPI operation IDs. Defaults to the complete
    /// resource name, e.g. `desk.posts_list`. Pin `"posts"` to preserve a
    /// previously published `posts_list`. Does not alter URLs or route names.
    pub fn operation_prefix(mut self, prefix: &'static str) -> Self {
        self.operation_ids.prefix = Some(prefix);
        self
    }

    /// Pin one generated OpenAPI operation ID by suffix (e.g. `"list"`,
    /// `"update"` or a registered action slug). Unknown or repeated suffixes
    /// fail project construction. Explicit services keep their own names.
    pub fn operation_id(mut self, suffix: &'static str, id: &'static str) -> Self {
        self.operation_ids.overrides.push((suffix, id));
        self
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.split('.').any(str::is_empty)
        && name
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))
}

impl Ids {
    pub(super) fn configured(&self) -> bool {
        self.prefix.is_some() || !self.overrides.is_empty()
    }

    pub(super) fn assign(
        self,
        resource: &str,
        short: &str,
        generated: &mut [Endpoint],
    ) -> Result<()> {
        let prefix = self.prefix.unwrap_or(resource);
        if !valid_name(prefix) {
            return Err(Error::Schema(format!(
                "{resource}: invalid operation prefix"
            )));
        }
        let mut overrides = BTreeMap::new();
        for (suffix, id) in self.overrides {
            if !valid_name(id) || overrides.insert(suffix, id).is_some() {
                return Err(Error::Schema(format!(
                    "{resource}: invalid or repeated operationId for {suffix}"
                )));
            }
        }
        let mut found = false;
        for ep in generated.iter_mut().filter(|ep| ep.format == Format::Api) {
            // All generated API routes (including files and covers) share
            // the same short base. The base itself can contain underscores.
            let suffix = ep
                .name
                .strip_prefix(short)
                .and_then(|s| s.strip_prefix('_'))
                .ok_or_else(|| {
                    Error::Schema(format!(
                        "{resource}: unexpected generated route {}",
                        ep.name
                    ))
                })?;
            ep.operation_id = Some(match overrides.remove(suffix) {
                Some(id) => id.to_owned(),
                None => format!("{prefix}_{suffix}"),
            });
            found = true;
        }
        if let Some(suffix) = overrides.keys().next() {
            return Err(Error::Schema(format!(
                "{resource}: no generated API operation {suffix}"
            )));
        }
        if !found && self.prefix.is_some() {
            return Err(Error::Schema(format!(
                "{resource}: operation prefix requires a generated API operation"
            )));
        }
        Ok(())
    }
}
