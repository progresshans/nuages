//! Real writes, repairs and interrupted DDL on the storage runner's database.
mod chain;

use super::super::{Migrations, Upgrade};
use super::{CheckExpr, CheckOp, CheckValue};
use crate::{
    Error, Result,
    data::{Date, Decimal, Key, Model, Ref, UuidKey},
    db::{self, Pool},
};

macro_rules! stock {
    ($name:ident, $length:literal $(, $rule:meta)*) => {
        #[derive(Model)]
        #[model(name = "rules.Stock", table = "ck_stock" $(, $rule)*)]
        struct $name {
            id: Key<Self>,
            capacity: i64,
            remaining: Option<i64>,
            closed: bool,
            #[column(max_len = $length)]
            title: String,
        }
    };
}

stock!(Original, 20);
stock!(
    Bounded,
    20,
    check(remaining >= 0 && remaining <= capacity),
    check(!closed || remaining.is_null() || remaining == 0)
);
stock!(
    Reordered,
    20,
    check(!closed || remaining.is_null() || remaining == 0),
    check(0 <= remaining && (remaining <= capacity))
);
stock!(
    Expanded,
    40,
    check(remaining >= 0 && remaining <= capacity),
    check(!closed || remaining.is_null() || remaining == 0)
);
stock!(
    Indexed,
    40,
    check(remaining >= 0 && remaining <= capacity),
    check(!closed || remaining.is_null() || remaining == 0),
    unique(capacity, title)
);
stock!(Revised, 40, unique(capacity, title), check(capacity >= 0));
stock!(Mixed, 20, index(remaining), check(capacity >= 0));
stock!(Duplicate, 20, check(capacity >= 0), check(0 <= capacity));

type Price = Decimal<8, 2>;
macro_rules! booking {
    ($name:ident $(, $rule:meta)*) => {
        #[derive(Model)]
        #[model(name = "rules.Ticket", table = "ck_ticket" $(, $rule)*)]
        struct $name {
            id: UuidKey<Self>,
            #[column(on_delete = Restrict)]
            stock: Ref<Original>,
            price: Price,
            discount: Price,
            adjustment: i64,
            held: bool,
            note: Option<String>,
        }
    };
}
booking!(RawTicket);
booking!(
    Ticket,
    check(!(price < discount || adjustment < -3)),
    check(held == false || note.is_not_null())
);

// Declared at creation time, independent of later v5 changes.
#[derive(Model)]
#[model(name = "rules.Schedule", table = "ck_schedule", check(starts <= ends))]
struct Schedule {
    id: UuidKey<Self>,
    starts: Date,
    ends: Date,
}

const TICKET: &str = "392621b2-993a-4747-bfc4-e4401e43a799";

fn history<S: Model, T: Model>(base: &Migrations) -> Migrations {
    Migrations {
        path: base.path.clone(),
        modules: base.modules.clone(),
        models: base.models.clone(),
    }
    .model::<S>()
    .model::<T>()
    .model::<Schedule>()
}

#[test]
fn checks_have_canonical_history_and_reject_mixed_or_invalid_rules() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Migrations::new(dir.path());
    let old = history::<Original, RawTicket>(&base);
    let first = old.make()?.unwrap();
    let bytes = std::fs::read(&first)?;
    // A check cannot be combined with a length upgrade or a key change.
    assert!(history::<Mixed, RawTicket>(&base).make().is_err());
    assert!(history::<Duplicate, RawTicket>(&base).validate().is_err());
    assert!(
        history::<Expanded, Ticket>(&base)
            .make_with(&[Upgrade::widen::<Expanded>("title")])
            .is_err()
    );
    let bounded = history::<Bounded, Ticket>(&base);
    let path = bounded.make()?.unwrap();
    assert!(history::<Reordered, Ticket>(&base).make()?.is_none());
    assert_eq!(std::fs::read(first)?, bytes);

    let snapshot = bounded.schema()?;
    for rule in [
        CheckExpr::All { terms: vec![] },
        CheckExpr::Compare {
            column: "remaining".into(),
            relation: CheckOp::Eq,
            right: CheckValue::Bool(true),
        },
        CheckExpr::Compare {
            column: "id".into(),
            relation: CheckOp::Lt,
            right: CheckValue::Integer(5),
        },
        CheckExpr::Null {
            column: "capacity".into(),
            negated: false,
        },
        CheckExpr::Null {
            column: "remaining) OR true".into(),
            negated: false,
        },
    ] {
        let mut altered = snapshot.clone();
        altered.models.get_mut(Bounded::NAME).unwrap().checks = vec![rule];
        assert!(altered.catalog().is_err());
    }
    let mut altered = snapshot.clone();
    let table = altered.models.get_mut(Bounded::NAME).unwrap();
    table
        .columns
        .iter_mut()
        .find(|c| c.name == "remaining")
        .unwrap()
        .min = Some(1);
    assert!(
        super::super::upgrade::requested(
            &snapshot,
            &mut altered,
            &[Upgrade::minimum::<Bounded>("remaining")]
        )
        .is_err()
    );

    let mut file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    file["version"] = 4.into();
    std::fs::write(&path, serde_json::to_vec(&file)?)?;
    assert!(bounded.make().is_err());
    file["version"] = 5.into();
    file["operations"][0]["add"] = serde_json::json!([]);
    std::fs::write(&path, serde_json::to_vec(&file)?)?;
    assert!(bounded.make().is_err());
    Ok(())
}

async fn rejected(pool: &Pool, sql: &'static str) {
    assert!(
        matches!(
            db::query(sql).execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ),
        "{sql}"
    );
}

async fn violation(pool: &Pool, m: &Migrations, id: &str, reverse: bool) -> Result<()> {
    let status = pool.migrate(m, "status").await?;
    let commands = if reverse {
        ["plan-reverse", "revert"]
    } else {
        ["plan", "apply"]
    };
    for command in commands {
        let Err(Error::Schema(message)) = pool.migrate(m, command).await else {
            panic!("expected {command} to find a CHECK violation");
        };
        assert!(
            message.contains("CHECK") && message.contains(&format!("row id {id}")),
            "{message}"
        );
        assert!(!message.contains("private note"));
    }
    assert_eq!(pool.migrate(m, "status").await?, status);
    Ok(())
}

async fn verify(pool: &Pool, parent: i64) -> Result<()> {
    let kept: (String, i64, Option<i64>, String) = db::query_as(
        "SELECT t.id,s.id,s.remaining,t.note FROM ck_stock s
         JOIN ck_ticket t ON t.stock_id=s.id WHERE t.id=?",
    )
    .bind(TICKET)
    .fetch_one(pool)
    .await?;
    assert_eq!(
        kept,
        (TICKET.into(), parent, Some(2), "private note".into())
    );
    for sql in [
        "UPDATE ck_stock SET remaining=4 WHERE title='main'",
        "UPDATE ck_stock SET remaining=-1 WHERE title='main'",
        "UPDATE ck_stock SET closed=1 WHERE title='main'",
        "UPDATE ck_ticket SET discount=1201",
        "UPDATE ck_ticket SET adjustment=-4",
        "UPDATE ck_ticket SET held=1,note=NULL",
        "DELETE FROM ck_stock WHERE title='main'",
    ] {
        rejected(pool, sql).await;
    }
    // CHECK accepts UNKNOWN. Explicit NULL tests still control the other rule.
    db::query("UPDATE ck_stock SET remaining=NULL,closed=1 WHERE title='optional'")
        .execute(pool)
        .await?;
    db::query("UPDATE ck_ticket SET adjustment=-3,discount=1200,held=1")
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(feature = "mysql")]
async fn reject_weaker_rule(pool: &Pool, m: &Migrations) -> Result<()> {
    if pool.dialect() != db::Dialect::MySql {
        return Ok(());
    }
    let schema = m.schema()?;
    let table = &schema.models[Bounded::NAME];
    let check = table.checks.iter().find(|c| c.uses("capacity")).unwrap();
    let name = check.name(table);
    // This uses the original name, on the right table, during the gap between
    // a committed DDL and its journal write. The rule itself still matters.
    let drop = || db::query(format!("ALTER TABLE ck_stock DROP CHECK {name}"));
    drop().execute(pool).await?;
    db::query(format!(
        "ALTER TABLE ck_stock ADD CONSTRAINT {name} CHECK (remaining >= 0)"
    ))
    .execute(pool)
    .await?;
    for cmd in ["status", "apply"] {
        assert!(matches!(pool.migrate(m, cmd).await, Err(Error::Schema(_))));
    }
    drop().execute(pool).await?;
    db::query(format!(
        "ALTER TABLE ck_stock ADD {}",
        check.declaration(table)
    ))
    .execute(pool)
    .await?;
    pool.migrate(m, "status").await?;
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &Migrations,
) -> Result<Migrations> {
    let previous = chain::exercise(pool, base).await?;
    let base = &previous;
    let old = history::<Original, RawTicket>(base);
    old.make()?;
    pool.migrate(&old, "apply").await?;
    db::query("INSERT INTO ck_schedule(id,\"starts\",\"ends\") VALUES (?,1,2)")
        .bind(TICKET)
        .execute(pool)
        .await?;
    rejected(pool, "UPDATE ck_schedule SET \"starts\"=3").await;
    db::query(
        "INSERT INTO ck_stock(capacity,remaining,closed,title)
        VALUES (3,4,0,'main'),(3,NULL,1,'optional'),(3,0,0,'retired')",
    )
    .execute(pool)
    .await?;
    let parent: i64 = db::query_scalar("SELECT id FROM ck_stock WHERE title='main'")
        .fetch_one(pool)
        .await?;
    let high: i64 = db::query_scalar("SELECT id FROM ck_stock WHERE title='retired'")
        .fetch_one(pool)
        .await?;
    db::query("DELETE FROM ck_stock WHERE title='retired'")
        .execute(pool)
        .await?;
    db::query(
        "INSERT INTO ck_ticket(id,stock_id,price,discount,adjustment,held,note)
        VALUES (?,?,1200,1500,0,0,'private note')",
    )
    .bind(TICKET)
    .bind(parent)
    .execute(pool)
    .await?;

    let bounded = history::<Bounded, Ticket>(base);
    let path = bounded.make()?.unwrap();
    let original = std::fs::read(&path)?;
    violation(pool, &bounded, &parent.to_string(), false).await?;
    db::query("UPDATE ck_stock SET remaining=2 WHERE id=?")
        .bind(parent)
        .execute(pool)
        .await?;
    violation(pool, &bounded, TICKET, false).await?;
    db::query("UPDATE ck_ticket SET discount=0")
        .execute(pool)
        .await?;
    pool.migrate(&bounded, "plan").await?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::super::server::tests::interrupt_keys(pool, &bounded, false).await?;
    #[cfg(feature = "mysql")]
    reject_weaker_rule(pool, &bounded).await?;
    pool.migrate(&bounded, "apply").await?;
    verify(pool, parent).await?;

    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::super::server::tests::interrupt_keys(pool, &bounded, true).await?;
    pool.migrate(&bounded, "revert").await?;
    assert_eq!(std::fs::read(path)?, original);
    db::query("UPDATE ck_stock SET remaining=9 WHERE id=?")
        .bind(parent)
        .execute(pool)
        .await?;
    violation(pool, &bounded, &parent.to_string(), false).await?;
    db::query("UPDATE ck_stock SET remaining=2 WHERE id=?")
        .bind(parent)
        .execute(pool)
        .await?;
    pool.migrate(&bounded, "apply").await?;

    // Rewriting another column and adding a key must preserve the rules.
    let expanded = history::<Expanded, Ticket>(base);
    expanded.make_with(&[Upgrade::widen::<Expanded>("title")])?;
    pool.migrate(&expanded, "apply").await?;
    let indexed = history::<Indexed, Ticket>(base);
    indexed.make()?;
    pool.migrate(&indexed, "apply").await?;
    verify(pool, parent).await?;
    db::query("INSERT INTO ck_stock(capacity,remaining,closed,title) VALUES (5,1,0,'next')")
        .execute(pool)
        .await?;
    let next: i64 = db::query_scalar("SELECT id FROM ck_stock WHERE title='next'")
        .fetch_one(pool)
        .await?;
    assert!(next > high);

    // Replace the integer table's checks and remove both UUID table checks.
    let removed = history::<Revised, RawTicket>(base);
    removed.make()?;
    pool.migrate(&removed, "apply").await?;
    rejected(pool, "UPDATE ck_stock SET capacity=-1 WHERE title='main'").await;
    db::query("UPDATE ck_stock SET remaining=4 WHERE title='main'")
        .execute(pool)
        .await?;
    db::query("UPDATE ck_stock SET remaining=2 WHERE title='main'")
        .execute(pool)
        .await?;
    db::query("UPDATE ck_ticket SET discount=1500")
        .execute(pool)
        .await?;
    violation(pool, &removed, TICKET, true).await?;
    db::query("UPDATE ck_ticket SET discount=0")
        .execute(pool)
        .await?;
    pool.migrate(&removed, "revert").await?;
    verify(pool, parent).await?;
    pool.migrate(&removed, "apply").await?;
    pool.migrate(&removed, "check").await?;
    Ok(removed)
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn model_checks_allow_repair_reversal_and_empty_replay() -> Result<()> {
    use sqlx::Connection;
    let root = tempfile::tempdir()?;
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(root.path().join("test.sqlite"))
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = Pool::from(sqlx::SqlitePool::connect_with(options).await?);
    let current = exercise(&pool, &Migrations::new(root.path().join("migrations"))).await?;
    pool.close().await;
    let mut empty = sqlx::SqliteConnection::connect("sqlite::memory:").await?;
    current.apply(&mut empty).await?;
    current.check(&mut empty).await?;
    current.revert(&mut empty).await?;
    assert!(
        sqlx::query(
            "INSERT INTO ck_stock(capacity,remaining,closed,title) VALUES (1,2,0,'invalid')"
        )
        .execute(&mut empty)
        .await
        .is_err()
    );
    current.apply(&mut empty).await?;
    current.check(&mut empty).await
}
