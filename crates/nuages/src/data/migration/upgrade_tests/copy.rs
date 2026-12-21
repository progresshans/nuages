use super::{App, Error, Key, Migrations, Model, Pool, Project, Ref, Result, Upgrade, db};

#[derive(Model)]
#[model(name = "orders.Total", table = "upgrade_total", index(amount))]
struct Initial {
    id: Key<Self>,
    amount: i64,
}

#[derive(Model)]
#[model(name = "orders.Total", table = "upgrade_total", index(amount))]
struct Copied {
    id: Key<Self>,
    amount: i64,
    amount_copy: i64,
    #[column(max_len = 20)]
    amount_text: String,
}

#[derive(Model)]
#[model(name = "orders.Ledger", table = "upgrade_ledger")]
struct Ledger {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    total: Ref<Initial>,
}

pub(crate) fn initial(app: App) -> App {
    app.model::<Initial>().model::<Ledger>()
}

pub(crate) fn copied(app: App) -> App {
    app.model::<Copied>().model::<Ledger>()
}

fn edits() -> [Upgrade; 2] {
    [
        Upgrade::copy::<Copied>("amount", "amount_text"),
        Upgrade::copy::<Copied>("amount", "amount_copy"),
    ]
}

#[test]
fn replay_refuses_lossy_or_ambiguous_copy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let before = Migrations::new(dir.path()).model::<Initial>().schema()?;
    let mut after = Migrations::new(dir.path()).model::<Copied>().schema()?;
    let operations = super::super::upgrade::requested(&before, &mut after, &edits())?;
    assert!(super::super::upgrade::replay(&before, &after, &operations)?);
    let reject = |field: &str, change: fn(&mut super::super::schema::Column)| {
        let mut altered = after.clone();
        let table = altered.models.get_mut(Copied::NAME).unwrap();
        change(table.columns.iter_mut().find(|c| c.name == field).unwrap());
        assert!(!matches!(
            super::super::upgrade::replay(&before, &altered, &operations),
            Ok(true)
        ));
    };
    reject("amount_text", |c| c.max_len = Some(19));
    reject("amount_copy", |c| c.min = Some(0));
    reject("amount_copy", |c| c.nullable = true);
    reject("amount_copy", |c| c.unique = true);
    reject("amount", |c| c.nullable = true);
    Ok(())
}

pub(crate) async fn seed(pool: &Pool, project: &Project) -> Result<i64> {
    project.migrations().make()?;
    project.migration_command("apply").await?;
    for amount in [i64::MIN, 0, i64::MAX, 9] {
        db::query("INSERT INTO upgrade_total(amount) VALUES (?)")
            .bind(amount)
            .execute(pool)
            .await?;
    }
    let high: i64 = db::query_scalar("SELECT MAX(id) FROM upgrade_total")
        .fetch_one(pool)
        .await?;
    db::query("DELETE FROM upgrade_total WHERE id=?")
        .bind(high)
        .execute(pool)
        .await?;
    db::query("INSERT INTO upgrade_ledger(total_id) SELECT id FROM upgrade_total")
        .execute(pool)
        .await?;
    Ok(high)
}

pub(crate) fn author(m: &Migrations) -> Result<()> {
    assert!(m.make().is_err());
    assert!(
        m.make_with(&[
            Upgrade::copy::<Copied>("id", "amount_copy"),
            Upgrade::copy::<Copied>("amount", "amount_text"),
        ])
        .is_err()
    );
    m.make_with(&edits())?;
    assert!(m.make()?.is_none());
    Ok(())
}

pub(crate) async fn verify(pool: &Pool, project: &Project, high: i64) -> Result<()> {
    project.migration_command("apply").await?;
    let rows: Vec<(i64, i64, String)> = db::query_as(
        "SELECT t.amount,t.amount_copy,t.amount_text FROM upgrade_total t
         JOIN upgrade_ledger l ON l.total_id=t.id ORDER BY t.id",
    )
    .fetch_all(pool)
    .await?;
    assert_eq!(
        rows,
        [i64::MIN, 0, i64::MAX].map(|amount| (amount, amount, amount.to_string()))
    );
    assert!(matches!(
        db::query("DELETE FROM upgrade_total WHERE amount=0")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    assert!(
        db::query("INSERT INTO upgrade_total(amount) VALUES (2)")
            .execute(pool)
            .await
            .is_err()
    );
    // The copy is a one-time decision. New values can diverge afterwards.
    db::query("INSERT INTO upgrade_total(amount,amount_copy,amount_text) VALUES (2,3,'4')")
        .execute(pool)
        .await?;
    let next: i64 = db::query_scalar(
        "SELECT id FROM upgrade_total WHERE amount=2 AND amount_copy=3 AND amount_text='4'",
    )
    .fetch_one(pool)
    .await?;
    assert!(next > high);
    project.migration_command("apply").await?;
    project.start().await?.close().await;
    Ok(())
}
