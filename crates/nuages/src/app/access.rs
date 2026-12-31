//! Resolve direct access once at assembly. Offline diagnostics use exactly
//! that decision, not a second interpretation of model attributes.
use super::{Check, Error, Model, Project, Registry, Result, TypeId};
use crate::data::OnDelete;
use std::collections::BTreeMap;

/// Model registration, not a grant to any actor. A named read still has
/// to pass the resource's policy, membership and field checks at runtime.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct AccessPlan {
    pub direct: bool,
    pub mounted: bool,
    pub audit_required: bool,
    pub staff_permissions: bool,
    /// Named transaction entry points. Embedded and handler-only views
    /// do not create independent report routes.
    pub reports: Vec<&'static str>,
}

impl Registry {
    pub(crate) fn report_for<M: Model>(&mut self, name: &'static str) -> Result<()> {
        self.models
            .get_mut(M::NAME)
            .ok_or(Error::Internal)?
            .reports
            .insert(name);
        Ok(())
    }

    pub(super) fn resolve_storage(&mut self, issues: &mut Vec<Check>) -> Result<()> {
        let mut first = None;
        for (name, m) in &self.models {
            let direct = !m.protected && !m.audit;
            for field in m.fields {
                let rule = match field.on_delete {
                    Some(OnDelete::Cascade) => "Cascade",
                    Some(OnDelete::SetNull) => "SetNull",
                    _ => continue,
                };
                #[cfg(feature = "images")]
                let image_cascade =
                    self.access.command_image == Some(m.rust_type) && rule == "Cascade";
                #[cfg(not(feature = "images"))]
                let image_cascade = false;
                let (code, reason, hint) = if !direct {
                    (
                        "nuages.model.restrict_delete",
                        "A protected or audited child requires Restrict.",
                        "Use Restrict and change dependents through their policy and audit before deleting the parent.",
                    )
                } else if image_cascade {
                    (
                        "nuages.model.image_delete",
                        "Deleting a parent cannot bypass image retirement.",
                        "Use Restrict or a nullable SetNull reference on the image owner.",
                    )
                } else {
                    continue;
                };
                let subject = format!("{name}.{}", field.name);
                issues.push(
                    Check::error(code, reason, hint)
                        .subject(&subject)
                        .at(m.origin),
                );
                first.get_or_insert_with(|| {
                    Error::Schema(format!(
                        "{}.{} cannot use {rule}. {reason} {hint}",
                        m.rust_name, field.name
                    ))
                });
            }
            // A generated link must never open a direct lookup into a
            // protected endpoint, regardless of registration order.
            let mut readable = direct;
            if let Some(endpoints) = m.link_endpoints {
                for (target, id) in endpoints {
                    let endpoint = self
                        .models
                        .get(target)
                        .filter(|e| e.rust_type == id)
                        .ok_or_else(|| {
                            Error::Schema(format!("{name} requires registration of {target}"))
                        })?;
                    readable &= !endpoint.protected && !endpoint.audit;
                }
            }
            if readable {
                self.access.direct.insert(m.rust_type);
            }
        }
        first.map_or(Ok(()), Err)
    }
}

impl Project {
    /// Whether this project accepts raw transaction operations for M.
    /// A protected or audit-required model needs its authorized entry point.
    pub fn has_direct_access<M: Model>(&self) -> bool {
        self.definition.storage.direct.contains(&TypeId::of::<M>())
    }

    /// Inspect model access after registering all resources. This is offline
    /// and does not grant permissions or read an account or database.
    pub fn access_plan(&self) -> BTreeMap<&'static str, AccessPlan> {
        self.models
            .iter()
            .map(|(&name, m)| {
                (
                    name,
                    AccessPlan {
                        direct: self.definition.storage.direct.contains(&m.rust_type),
                        mounted: m.policy_site.is_some() || m.standalone_admin.is_some(),
                        audit_required: m.audit,
                        staff_permissions: m.staff_permissions,
                        reports: m.reports.iter().copied().collect(),
                    },
                )
            })
            .collect()
    }

    pub(super) fn access_notes(&self, issues: &mut Vec<Check>) {
        for (&name, m) in &self.models {
            for field in m.fields {
                use crate::db::Dialect;
                let dialect = self.database.dialect();
                let comment = field.db_comment.is_some() && dialect == Dialect::Sqlite;
                let space = field.db_tablespace.is_some() && dialect != Dialect::Postgres;
                if comment || space {
                    let message = match (comment, space) {
                        (true, true) => {
                            "Column comments and index tablespaces are metadata only on SQLite."
                        }
                        (true, false) => "Column comments are metadata only on SQLite.",
                        _ => {
                            "Only PostgreSQL places the declared index in its requested tablespace."
                        }
                    };
                    issues.push(Check::warning("nuages.model.storage_metadata",message,
                        "Review the selected database before relying on physical annotations or index placement.")
                        .subject(&format!("{name}.{}",field.name)).at(m.origin));
                }
            }
            let Some(declared) = m.explicit_model else {
                continue;
            };
            if self.definition.storage.direct.contains(&m.rust_type) {
                continue;
            }
            let hint = if m.reports.is_empty() {
                "Use an authorized command or mount a named resource."
            } else if m
                .policy_site
                .is_some_and(|(site, _)| site != TypeId::of::<()>())
            {
                "Read with transaction.resource_for::<Model, Site>(name) using the mounted policy type. Use an authorized command for writes."
            } else {
                "Select a report with transaction.resource for reads and an authorized command for writes."
            };
            let mut note = Check::warning(
                "nuages.model.restricted",
                "Direct model access is disabled by a resource or required audit.",
                hint,
            )
            .subject(name)
            .at(declared)
            .named_reports(m.reports.iter().copied());
            if let Some((_, mounted)) = m.policy_site {
                note = note.related(mounted);
            }
            issues.push(note);
        }
    }
}
