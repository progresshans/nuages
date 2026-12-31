//! Exercise natural identities through a real migration and restart on each
//! database selected by the storage runner.
use nuages::{data::measure_queries, prelude::*};

#[derive(Model)]
#[model(name = "rack.Warehouse", table = "rack_warehouse")]
struct Warehouse {
    #[column(native)]
    id: UuidKey<Self>,
    name: String,
}

#[derive(Model)]
#[model(name = "rack.Bin", table = "rack_bin", primary_key(warehouse, number), check(number > 0))]
struct Bin {
    #[column(native, on_delete = Restrict)]
    warehouse: UuidRef<Warehouse>,
    number: i64,
    #[column(default = "empty")]
    label: String,
    #[column(default_fn = default_marker)]
    marker: Option<i64>,
    #[column(db_default = now())]
    created: UtcDateTime,
}

fn default_marker() -> Option<i64> {
    Some(17)
}

#[derive(Model)]
#[model(name = "rack.Slot", table = "rack_slot", primary_key(zone, number))]
struct Before {
    #[column(min = 1, db_column = "slot_no")]
    number: i64,
    #[column(max_len = 40)]
    zone: String,
    #[column(min = 0)]
    units: i32,
}

#[allow(dead_code)] // Intermediate schema, before the optional note.
#[derive(Model)]
#[model(
    name = "rack.Slot",
    table = "rack_slot",
    primary_key(zone, number),
    index(units)
)]
struct Indexed {
    #[column(min = 1, db_column = "slot_no")]
    number: i64,
    #[column(max_len = 40)]
    zone: String,
    #[column(min = 0)]
    units: i32,
}

#[derive(Model)]
#[model(
    name = "rack.Slot",
    table = "rack_slot",
    primary_key(zone, number),
    index(units)
)]
struct Slot {
    #[column(min = 1, db_column = "slot_no")]
    number: i64,
    #[column(max_len = 40)]
    zone: String,
    #[column(min = 0)]
    units: i32,
    #[column(validate = note_for_new_slot)]
    note: Option<String>,
}

fn note_for_new_slot(note: &Option<String>) -> std::result::Result<(), &'static str> {
    note.as_ref().map(|_| ()).ok_or("missing_note")
}

#[allow(dead_code)] // Only the proposed schema is inspected.
#[derive(Model)]
#[model(name = "rack.Slot", table = "rack_slot", primary_key(number, zone))]
struct Reordered {
    #[column(min = 1, db_column = "slot_no")]
    number: i64,
    #[column(max_len = 40)]
    zone: String,
    #[column(min = 0)]
    units: i32,
}

#[test]
fn do_not_implicitly_replace_an_existing_primary_key() -> Result<()> {
    let root = tempfile::tempdir()?;
    let migrations = Migrations::new(root.path());
    let path = migrations.clone().composite::<Before>().make()?.unwrap();
    let original = std::fs::read(&path)?;
    assert!(matches!(
        migrations.composite::<Reordered>().make(),
        Err(Error::Schema(_))
    ));
    assert_eq!(std::fs::read(path)?, original);
    Ok(())
}

pub(super) enum Stage {
    Original,
    Indexed,
    Current,
}

pub(super) fn register(app: App, stage: Stage) -> App {
    let app = app.model::<Warehouse>().composite::<Bin>();
    match stage {
        Stage::Original => app.composite::<Before>(),
        Stage::Indexed => app.composite::<Indexed>(),
        Stage::Current => app.composite::<Slot>(),
    }
}

pub(super) async fn seed(app: &Application) -> Result<()> {
    let existing = app
        .scope(Before::create([
            Before::UNITS.set(4),
            Before::ZONE.set("A".into()),
            Before::NUMBER.set(1),
        ]))
        .await?;
    assert_eq!(existing.pk(), ("A".into(), 1));
    assert_eq!(existing.units, 4);
    Ok(())
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    app.scope(async {
        let owner = Warehouse::create([Warehouse::NAME.set("North".into())]).await?;
        assert_eq!(owner.name, "North");
        let warehouse = UuidRef::new(owner.id);
        let bin = Bin::create([Bin::WAREHOUSE.set(warehouse), Bin::NUMBER.set(8)]).await?;
        assert_eq!(bin.label, "empty");
        assert_eq!(bin.marker, Some(17));
        assert!(bin.created > "2020-01-01T00:00:00Z".parse()?);
        assert_eq!(Bin::get((warehouse, 8)).await?.pk(), bin.pk());
        let stamp = "2000-01-01T00:00:00Z".parse()?;
        let manual = Bin::create([
            Bin::WAREHOUSE.set(warehouse),
            Bin::NUMBER.set(9),
            Bin::MARKER.set(None),
            Bin::CREATED.set(stamp),
        ])
        .await?;
        assert_eq!((manual.marker, manual.created), (None, stamp));
        let changed = Bin::update(manual.pk(), [Bin::LABEL.set("Full".into())]).await?;
        assert_eq!((changed.marker, changed.created), (None, stamp));
        assert!(matches!(
            Bin::create([Bin::WAREHOUSE.set(warehouse), Bin::NUMBER.set(0)]).await,
            Err(Error::Constraint)
        ));
        assert!(matches!(
            Bin::create([
                Bin::WAREHOUSE.set(UuidRef::new(UuidKey::new_v4()?)),
                Bin::NUMBER.set(9),
            ])
            .await,
            Err(Error::Constraint)
        ));
        Ok(())
    })
    .await?;
    app.scope(async {
        let a = ("A".to_owned(), 1i64);
        let b = ("B".to_owned(), 1i64);
        let missing = ("A".to_owned(), 2i64);
        assert!(matches!(
            Before::get(a.clone()).await,
            Err(Error::Forbidden)
        ));
        let prior = Slot::get(a.clone()).await?;
        assert_eq!((prior.units, prior.note), (4, None));
        let no_note = Slot::create([
            Slot::ZONE.set("B".into()),
            Slot::NUMBER.set(1),
            Slot::UNITS.set(7),
        ])
        .await;
        assert!(
            matches!(no_note, Err(Error::Validation(errors)) if errors[0].code == "missing_note")
        );
        let add = || {
            Slot::create([
                Slot::ZONE.set("B".into()),
                Slot::NUMBER.set(1),
                Slot::UNITS.set(7),
                Slot::NOTE.set(Some("New stock".into())),
            ])
        };
        assert_eq!(add().await?.pk(), b);
        assert!(matches!(add().await, Err(Error::Duplicate)));
        let keys = [b.clone(), missing.clone(), a.clone(), b.clone()];
        let (rows, stats) = measure_queries(Slot::get(&keys)).await;
        let rows = rows?
            .into_iter()
            .map(|r| r.map(|s| s.units))
            .collect::<Vec<_>>();
        assert_eq!(rows, [Some(7), None, Some(4), Some(7)]);
        assert_eq!((stats.statements, stats.rows_returned), (1, 2));
        let mut many = (1..=901).map(|n| ("A".to_owned(), n)).collect::<Vec<_>>();
        many.push(a.clone());
        let (rows, stats) = measure_queries(Slot::get(many)).await;
        let rows = rows?;
        assert_eq!(rows[901].as_ref().unwrap().units, 4);
        assert!(rows[1..901].iter().all(Option::is_none));
        assert!(stats.statements > 1 && stats.rows_returned == 1);
        let (empty, stats) = measure_queries(Slot::get([])).await;
        assert!(empty?.is_empty() && stats.statements == 0);
        let allowed = Slot::filter(|s| s.units.gt(5));
        assert_eq!(allowed.count().await?, 1);
        assert!(matches!(allowed.get(a.clone()).await, Err(Error::NotFound)));
        assert_eq!(Slot::all().await?[0].pk(), a);
        assert_eq!(
            Slot::update(a.clone(), [Slot::UNITS.set(9)]).await?.units,
            9
        );
        assert!(
            Slot::update(a.clone(), [Slot::ZONE.set("X".into())])
                .await
                .is_err()
        );
        assert!(
            Slot::update(a.clone(), [Slot::UNITS.set(-1)])
                .await
                .is_err()
        );
        assert!(matches!(
            Slot::update(missing.clone(), [Slot::UNITS.set(0)]).await,
            Err(Error::NotFound)
        ));
        let cancelled: Result<()> = atomic(async {
            Slot::delete(a.clone()).await?;
            Err(Error::Conflict("cancel"))
        })
        .await;
        assert!(cancelled.is_err());
        assert_eq!(Slot::get(a).await?.units, 9);
        Slot::delete(b).await?;
        assert_eq!(Slot::count().await?, 1);
        assert!(matches!(Slot::delete(missing).await, Err(Error::NotFound)));
        Ok(())
    })
    .await
}
