mod annotations;
mod baseline;
use super::{
    Batch, Catalog, Dialect, Error, Fact, Migrations, Plan, READ_HISTORY, Result, State, Target,
    ddl_error, mismatch,
};
use sqlx::{AssertSqlSafe, Connection, PgConnection};

// PostgreSQL deparses expressions and constraints itself. Do not guess from
// SQL spelling or include changing row counts, physical OIDs or sequence values.
// DROP COLUMN leaves holes in pg_attribute that pg_dump/restore compacts.
// Fingerprint column order and sequence ownership by live ordinal instead.
const CATALOG: &str = r#"
SELECT t.relname::text, t.relkind::text, n.oid = pg_my_temp_schema(),
    json_build_array(t.relpersistence, t.relrowsecurity, t.relforcerowsecurity,
        (SELECT json_agg(json_build_array(a.attname,CASE WHEN $2 THEN a.ordinal ELSE a.attnum END,
            format_type(a.atttypid,a.atttypmod),
            a.attnotnull,a.attidentity,a.attgenerated,cl.collname,pg_get_expr(d.adbin,d.adrelid))
            ORDER BY a.attnum)
         FROM (SELECT *, row_number() OVER (ORDER BY attnum) AS ordinal
               FROM pg_attribute WHERE attrelid=t.oid AND attnum>0 AND NOT attisdropped) a
         LEFT JOIN pg_collation cl ON cl.oid=a.attcollation
         LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum),
        (SELECT json_agg(json_build_array(c.conname,c.convalidated,pg_get_constraintdef(c.oid))
            ORDER BY c.conname) FROM pg_constraint c WHERE c.conrelid=t.oid),
        (SELECT json_agg(json_build_array(i.indisvalid,i.indisready,pg_get_indexdef(i.indexrelid))
            ORDER BY pg_get_indexdef(i.indexrelid)) FROM pg_index i WHERE i.indrelid=t.oid),
        (SELECT json_agg(json_build_array(g.tgenabled,pg_get_triggerdef(g.oid)) ORDER BY g.tgname)
         FROM pg_trigger g WHERE g.tgrelid=t.oid AND NOT g.tgisinternal),
        (SELECT json_agg(json_build_array(
            CASE WHEN $2 THEN
                (SELECT COUNT(*) FROM pg_attribute a WHERE a.attrelid=t.oid AND a.attnum>0
                 AND a.attnum<=d.refobjsubid AND NOT a.attisdropped)
                ELSE d.refobjsubid END,
            s.seqstart,s.seqincrement,s.seqmin,s.seqmax,
            s.seqcycle,s.seqcache) ORDER BY d.refobjsubid)
         FROM pg_depend d JOIN pg_sequence s ON s.seqrelid=d.objid
         WHERE d.refobjid=t.oid AND d.classid='pg_class'::regclass
           AND d.refclassid='pg_class'::regclass AND d.deptype IN ('a','i'))
    )::text
FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace
WHERE (n.nspname=current_schema() OR n.oid=pg_my_temp_schema()) AND t.relname::text=ANY($1)
"#;

// pg_dump replays the server's deparsed constraint, which can distribute a
// varchar[] -> text[] cast to each member. Preserve the original fingerprint
// only for that exact equivalence in the framework's finite status and media enums.
// Match whole JSON strings. Do not drop casts, reorder items or ignore any
// constraint, name, validation flag or user expression.
fn stable_checks(table: &str, mut detail: String) -> String {
    let checks: &[(&str, &[&str])] = match table {
        "nuages_media" | "nuages_attachment" => &[(
            "status",
            &["writing", "staged", "linked", "retired", "deleting"],
        )],
        "nuages_task" => &[(
            "status",
            &["queued", "running", "done", "stopped", "unknown"],
        )],
        "nuages_variant" => &[
            ("role", &["display", "thumb"]),
            ("mime", &["image/jpeg", "image/png"]),
        ],
        _ => return detail,
    };
    for &(column, values) in checks {
        let literals = values
            .iter()
            .map(|value| format!("'{value}'::character varying"))
            .collect::<Vec<_>>();
        let individual = literals
            .iter()
            .map(|v| format!("({v})::text"))
            .collect::<Vec<_>>()
            .join(", ");
        let restored = format!(r#""CHECK ((({column})::text = ANY (ARRAY[{individual}])))""#);
        if detail.contains(&restored) {
            let original = format!(
                r#""CHECK ((({column})::text = ANY ((ARRAY[{}])::text[])))""#,
                literals.join(", ")
            );
            detail = detail.replace(&restored, &original);
        }
    }
    detail
}

async fn catalog(conn: &mut PgConnection, plan: &Plan, applied: usize) -> Result<Catalog> {
    annotations::verify(conn, plan, applied).await?;
    let names = plan.tables.iter().cloned().collect::<Vec<_>>();
    // The v3 account conversion could leave a gap before later additions.
    // Keep historical fingerprints byte-for-byte until a v8 DROP COLUMN is
    // actually applied. Its irreversible boundary starts the new encoding.
    let compact = plan
        .batches
        .iter()
        .take(applied)
        .flat_map(|b| &b.steps)
        .any(|s| matches!(s.target, Target::DropColumn(_)));
    let facts: Vec<(String, String, bool, String)> = sqlx::query_as(CATALOG)
        .bind(&names)
        .bind(compact)
        .fetch_all(conn)
        .await?;
    let mut catalog = Catalog::default();
    for (table, kind, temp, detail) in facts {
        if kind != "r" || temp {
            return Err(Error::Schema(format!(
                "unexpected PostgreSQL object at {table}"
            )));
        }
        let detail = stable_checks(&table, detail);
        catalog.0.insert(Fact {
            table,
            kind: "table",
            name: String::new(),
            stamp: String::new(),
            detail,
        });
    }
    Ok(catalog)
}

async fn inspect(conn: &mut PgConnection, plan: &Plan) -> Result<State> {
    let (version, encoding, installed): (i32, String, bool) = sqlx::query_as(
        "SELECT current_setting('server_version_num')::int, current_setting('server_encoding'),
         EXISTS (SELECT 1 FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace
                 WHERE n.nspname=current_schema() AND t.relname='nuages_migrations'
                   AND t.relkind='r' AND pg_table_is_visible(t.oid))",
    )
    .fetch_one(&mut *conn)
    .await?;
    if version < 120000 || encoding != "UTF8" {
        return Err(Error::Schema(
            "PostgreSQL needs UTF8 and generated-column catalog support".into(),
        ));
    }
    let records = if installed {
        sqlx::query_as(READ_HISTORY)
            .fetch_all(&mut *conn)
            .await
            .map_err(|_| mismatch(0, "cannot read history"))?
    } else {
        Vec::new()
    };
    let current = catalog(conn, plan, records.len()).await?;
    plan.state(&records, &current, None)
}

async fn lock(conn: &mut PgConnection, write: bool) -> Result<()> {
    let sql = if write {
        "SELECT pg_advisory_xact_lock(hashtext('nuages_migrations'),hashtext(current_schema()::text))"
    } else {
        "SELECT pg_advisory_xact_lock_shared(hashtext('nuages_migrations'),hashtext(current_schema()::text))"
    };
    sqlx::query(sql).execute(conn).await?;
    Ok(())
}

impl super::super::History {
    pub(in crate::data::migration) async fn check_backfill_pg(
        self,
        conn: &mut PgConnection,
    ) -> Result<()> {
        // Hold the shared migration lock through the range update and check.
        lock(conn, false).await?;
        let plan = Plan::compile(self.for_postgres(conn).await?, Dialect::Postgres)?;
        plan.check(&inspect(conn, &plan).await?)
    }
}

async fn preflight(conn: &mut PgConnection, batch: &Batch, reverse: bool) -> Result<()> {
    for step in batch.steps(reverse) {
        if let Some(probe) = step.account_probe() {
            let mismatch = sqlx::query(AssertSqlSafe(probe))
                .fetch_optional(&mut *conn)
                .await?;
            step.verify_copy(batch.id, mismatch.map(crate::db::Row::Postgres))?;
        }
    }
    for link in batch
        .steps(reverse)
        .iter()
        .filter_map(|step| step.added_reference())
    {
        let orphan = sqlx::query(AssertSqlSafe(link.probe()))
            .fetch_optional(&mut *conn)
            .await?;
        link.verify(orphan.map(crate::db::Row::Postgres))?;
    }
    for check in batch.checks(reverse) {
        let conflict = sqlx::query(AssertSqlSafe(check.sql.as_str()))
            .fetch_optional(&mut *conn)
            .await?;
        check.verify(conflict.map(crate::db::Row::Postgres))?;
    }
    Ok(())
}

impl Migrations {
    async fn inspect_pg(
        &self,
        conn: &mut PgConnection,
        preview: Option<bool>,
    ) -> Result<(Plan, State)> {
        let history = self.ready()?;
        let mut tx = conn.begin().await?;
        lock(&mut tx, false).await?;
        let plan = Plan::compile(history.for_postgres(&mut tx).await?, Dialect::Postgres)?;
        let state = inspect(&mut tx, &plan).await?;
        if let Some(reverse) = preview
            && let Some(batch) = plan.pending(&state, reverse)?.first()
        {
            preflight(&mut tx, batch, reverse).await?;
            if !reverse && let Some((program, schema)) = &batch.data {
                let db = super::super::Historical::postgres(&mut tx, schema, &program.models);
                program.check_rows(db).await?;
            }
        }
        tx.rollback().await?;
        Ok((plan, state))
    }

    pub(crate) async fn check_pg(&self, conn: &mut PgConnection) -> Result<()> {
        let (plan, state) = self.inspect_pg(conn, None).await?;
        plan.check(&state)
    }
    pub(crate) async fn status_pg(
        &self,
        conn: &mut PgConnection,
    ) -> Result<super::super::MigrationStatus> {
        let (plan, state) = self.inspect_pg(conn, None).await?;
        Ok(plan.status(&state))
    }
    pub(crate) async fn plan_pg(&self, conn: &mut PgConnection) -> Result<(String, bool)> {
        let (plan, state) = self.inspect_pg(conn, Some(false)).await?;
        Ok((plan.plan(&state, false)?, plan.reaches_tip()))
    }
    pub(crate) async fn plan_reverse_pg(&self, conn: &mut PgConnection) -> Result<String> {
        let (plan, state) = self.inspect_pg(conn, Some(true)).await?;
        plan.plan(&state, true)
    }
    pub(crate) async fn apply_pg(&self, conn: &mut PgConnection) -> Result<(usize, bool)> {
        self.run_pg(conn, false).await
    }
    pub(crate) async fn revert_pg(&self, conn: &mut PgConnection) -> Result<usize> {
        Ok(self.run_pg(conn, true).await?.0)
    }
    async fn run_pg(&self, conn: &mut PgConnection, reverse: bool) -> Result<(usize, bool)> {
        let history = self.ready()?;
        let mut tx = conn.begin().await?;
        lock(&mut tx, true).await?;
        let plan = Plan::compile(history.for_postgres(&mut tx).await?, Dialect::Postgres)?;
        let result = apply(&mut tx, &plan, reverse).await;
        match result {
            Ok(count) => {
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
                Ok((count, !reverse && plan.reaches_tip()))
            }
            Err(err) => {
                tx.rollback().await?;
                Err(err)
            }
        }
    }
}

async fn record_applied(conn: &mut PgConnection, batch: &Batch, current: &Catalog) -> Result<()> {
    sqlx::query("INSERT INTO nuages_migrations
        (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum,applied_at)
        VALUES ($1,$2,$3,'applied',$4,$5,CAST(FLOOR(EXTRACT(EPOCH FROM clock_timestamp())) AS BIGINT))")
        .bind(batch.id).bind(&batch.checksum).bind(&batch.ddl_checksum)
        .bind(batch.step_count() as i64).bind(current.hash()?).execute(conn).await?;
    Ok(())
}

async fn apply(conn: &mut PgConnection, plan: &Plan, reverse: bool) -> Result<usize> {
    let state = inspect(conn, plan).await?;
    let pending = plan.pending(&state, reverse)?;
    let Some(last) = pending.last() else {
        return Ok(0);
    };
    let target = plan.installed_count(last) - usize::from(reverse);
    if !state.installed {
        sqlx::query(AssertSqlSafe(plan.history_ddl()))
            .execute(&mut *conn)
            .await?;
    }
    for &batch in &pending {
        let steps = batch.steps(reverse);
        if let Some((program, schema)) = &batch.data {
            let tables = program
                .models
                .iter()
                .map(|label| super::super::schema::ident(&schema.models[label].name))
                .collect::<Vec<_>>()
                .join(", ");
            sqlx::query(AssertSqlSafe(format!(
                "LOCK TABLE {tables} IN SHARE ROW EXCLUSIVE MODE"
            )))
            .execute(&mut *conn)
            .await?;
            let db = super::super::Historical::postgres(&mut *conn, schema, &program.models);
            program.run(db, reverse).await?;
        }
        for owner in &batch.owners {
            if sqlx::query(AssertSqlSafe(owner.probe.as_str()))
                .bind(&owner.to)
                .fetch_optional(&mut *conn)
                .await?
                .is_some()
            {
                return Err(Error::Schema(format!(
                    "file owners already exist at {}",
                    owner.to
                )));
            }
        }
        if !batch.inverse.is_empty()
            || !batch.checks(reverse).is_empty()
            || steps
                .iter()
                .any(|step| step.added_reference().is_some() || step.account_probe().is_some())
        {
            // Protect each probe from concurrent writes through the ALTER.
            // A forward-only batch may also create tables which do not yet
            // exist. Only its in-place edits need locks at this point.
            let tables = steps
                .iter()
                // The first inline-key removal also creates the name journal.
                .filter(|s| reverse || !matches!(s.target, Target::Table(_)))
                .filter(|s| {
                    !batch.inverse.is_empty()
                        || matches!(
                            s.target,
                            Target::Transform { .. } | Target::Foreign { .. } | Target::Account(_)
                        )
                })
                .map(|s| super::super::schema::ident(&s.table))
                .chain(
                    steps
                        .iter()
                        .filter_map(|s| s.added_reference())
                        .map(|link| super::super::schema::ident(&link.parent)),
                )
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            sqlx::query(AssertSqlSafe(format!(
                "LOCK TABLE {} IN SHARE ROW EXCLUSIVE MODE",
                tables.join(", ")
            )))
            .execute(&mut *conn)
            .await?;
            preflight(conn, batch, reverse).await?;
        }
        for check in &batch.minimum_checks {
            if sqlx::query(AssertSqlSafe(check.sql.as_str()))
                .fetch_optional(&mut *conn)
                .await?
                .is_some()
            {
                return Err(Error::Schema(format!(
                    "migration {}: {}",
                    batch.id, check.violation
                )));
            }
        }
        for (i, step) in steps.iter().enumerate() {
            if let Some((update, check)) = step.row_copy(plan.dialect) {
                // ADD COLUMN acquired the table lock in this transaction.
                sqlx::query(AssertSqlSafe(update))
                    .execute(&mut *conn)
                    .await?;
                let mismatch = sqlx::query(AssertSqlSafe(check))
                    .fetch_optional(&mut *conn)
                    .await?;
                step.verify_copy(batch.id, mismatch.map(crate::db::Row::Postgres))?;
            }
            if let Some((update, check, value)) = step.backfill(plan.dialect) {
                sqlx::query(AssertSqlSafe(update))
                    .bind(value.as_ref())
                    .execute(&mut *conn)
                    .await?;
                if sqlx::query(AssertSqlSafe(check))
                    .bind(value.as_ref())
                    .fetch_optional(&mut *conn)
                    .await?
                    .is_some()
                {
                    return Err(mismatch(
                        batch.id,
                        "PostgreSQL backfill verification failed",
                    ));
                }
            }
            sqlx::query(AssertSqlSafe(step.sql.as_str()))
                .execute(&mut *conn)
                .await
                .map_err(|err| ddl_error(batch.id, i, err))?;
        }
        if reverse {
            let removed = sqlx::query("DELETE FROM nuages_migrations WHERE id=$1 AND checksum=$2")
                .bind(batch.id)
                .bind(&batch.checksum)
                .execute(&mut *conn)
                .await?;
            if removed.rows_affected() != 1 {
                return Err(mismatch(batch.id, "journal changed during revert"));
            }
            continue;
        }
        let current = catalog(conn, plan, plan.installed_count(batch)).await?;
        if !current.has_history()
            || batch.steps.iter().any(|step| {
                matches!(step.target, Target::Table(_))
                    && !current.0.iter().any(|f| f.table == step.table)
            })
        {
            return Err(mismatch(
                batch.id,
                "PostgreSQL did not create the expected tables",
            ));
        }
        for owner in &batch.owners {
            let Some(update) = &owner.update else {
                continue;
            };
            sqlx::query(AssertSqlSafe(update.as_str()))
                .bind(&owner.to)
                .bind(&owner.from)
                .execute(&mut *conn)
                .await?;
        }
        record_applied(conn, batch, &current).await?;
    }
    let installed = inspect(conn, plan).await?;
    // inspect also checks the resulting catalog against its journal.
    if installed.applied != target || installed.running {
        return Err(mismatch(last.id, "migration target was not reached"));
    }
    Ok(pending.len())
}
