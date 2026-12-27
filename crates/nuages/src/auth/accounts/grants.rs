//! The CLI transfers existing rows only. It does not create staff, join
//! accounts to groups or grant an implied View alongside another operation.
use super::super::{Accounts, UserTable};
use super::{Conn, Dialect, Error, Result, db, digest, direct};
use crate::{GrantRename, Permission};
use std::collections::BTreeMap;

async fn assignments(
    conn: &mut Conn,
    names: &[(String, String)],
    apply: bool,
) -> Result<Vec<(String, String)>> {
    let slots = vec!["?"; names.len() * 2].join(",");
    let keys = names.iter().flat_map(|(old, new)| [old, new]);
    if conn.dialect() == Dialect::Sqlite {
        let query = db::query_as::<(String, String)>(format!(
            "SELECT group_name, permission FROM nuages_permission WHERE permission IN ({slots})"
        ));
        return Ok(keys
            .fold(query, |sql, key| sql.bind(key))
            .fetch_all(conn)
            .await?);
    }
    // Never use LIKE, a prefix replacement or the server's text collation.
    // Compare full stored names as well as the indexed keys, as for a grant.
    let lock = if apply {
        conn.dialect().for_update()
    } else {
        ""
    };
    let mut query = db::query_as::<(String, String, Vec<u8>, Vec<u8>)>(format!(
        "SELECT g.group_name,p.permission,p.group_key,p.permission_key
         FROM nuages_permission p JOIN nuages_auth_group g ON g.group_key=p.group_key
         WHERE p.permission_key IN ({slots}) ORDER BY p.group_key,p.permission_key{lock}"
    ));
    for name in keys {
        query = query.bind(digest("permission", name).as_slice());
    }
    let mut grants = Vec::new();
    for (group, name, group_key, permission_key) in query.fetch_all(conn).await? {
        if group_key != digest("group", &group) || permission_key != digest("permission", &name) {
            return Err(Error::Constraint);
        }
        grants.push((group, name));
    }
    Ok(grants)
}

impl Accounts {
    pub(crate) async fn transfer_grants(
        &self,
        mut tx: db::Tx,
        migration: usize,
        from: &str,
        to: &str,
        apply: bool,
    ) -> Result<GrantRename> {
        let names = Permission::ALL.map(|operation| (operation.key(from), operation.key(to)));
        let mut report = GrantRename {
            migration,
            from: from.to_owned(),
            to: to.to_owned(),
            direct_grants: 0,
            group_grants: 0,
            destination_grants: 0,
            conflict: false,
            applied: false,
        };
        let mut changes = BTreeMap::<String, Vec<_>>::new();
        for (group, name) in assignments(&mut tx, &names, apply).await? {
            if let Some(pair) = names.iter().find(|(old, _)| old == &name) {
                changes.entry(group).or_default().push(pair);
            } else if names.iter().any(|(_, new)| new == &name) {
                report.destination_grants += 1;
            } else {
                return Err(Error::Constraint);
            }
        }
        for (group, keys) in &changes {
            if direct::is_direct(&mut tx, group).await? {
                report.direct_grants += keys.len();
            } else {
                report.group_grants += keys.len();
            }
        }
        report.conflict = !changes.is_empty() && report.destination_grants != 0;
        if !apply || changes.is_empty() {
            tx.rollback().await?;
            return Ok(report);
        }
        // Even disjoint grants can combine into new effective authority, e.g.
        // if View and Change come from two different groups of the same user.
        if report.conflict {
            return Err(Error::Schema(
                "both model names have staff grants. Resolve the destination permissions before transferring".into(),
            ));
        }
        let users = UserTable::new(self)?;
        let mut events = Vec::new();
        for (group, keys) in changes {
            for (old, new) in keys {
                for (name, grant) in [(old, false), (new, true)] {
                    let change = users
                        .permission_on(&mut tx, &group, name, grant, None)
                        .await?
                        .ok_or(Error::StaleVersion)?;
                    events.push(change);
                }
            }
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        for event in events {
            event.committed();
        }
        report.applied = true;
        Ok(report)
    }
}
