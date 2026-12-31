//! Two schema generations in the regular isolated query scenario. The other
//! engines reject this model before opening a connection or emitting DDL.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name = "workshop.Slot", table = "workshop_slot")]
struct Original {
    id: Key<Self>,
    tags: PgArray<String>,
    hours: PgRange<i64>,
}

#[derive(Model)]
#[model(name = "workshop.Slot", table = "workshop_slot")]
#[schema(fields(id, tags, hours, seats, badges, days, availability, capacity))]
struct Slot {
    id: Key<Self>,
    tags: PgArray<String>,
    hours: PgRange<i64>,
    seats: Option<PgArray<i32>>,
    badges: Option<PgArray<i64>>,
    days: Option<PgArray<Date>>,
    availability: Option<PgRange<Date>>,
    capacity: Option<PgRange<i32>>,
}

impl Policy for Slot {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
}

#[derive(Model)]
#[model(name = "workshop.Booking", table = "workshop_booking")]
struct Booking {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    slot: Option<Ref<Slot>>,
}

fn pg(engine: &str) -> bool {
    matches!(engine, "postgres" | "postgresql")
}

pub(super) fn register(app: App, engine: &str, current: bool) -> App {
    if !pg(engine) {
        return app;
    }
    if !current {
        return app.model::<Original>();
    }
    app.model::<Booking>()
        .resource(Resource::<Slot>::new().read_only().api("/api/pg-slots/"))
}

fn tags() -> PgArray<String> {
    PgArray::new(["Rust", "NULL", "", "한글,\n\"{}\\", "Rust"].map(str::to_owned))
}

pub(super) async fn seed(app: &Application, engine: &str) -> Result<()> {
    if pg(engine) {
        let row = app
            .scope(Original::create([
                Original::TAGS.set(tags()),
                Original::HOURS.set(PgRange::new(-1, 4)?),
            ]))
            .await?;
        assert_eq!(row.tags, tags());
        assert_eq!(row.hours, PgRange::new(-1, 4)?);
    }
    Ok(())
}

pub(super) async fn exercise(app: &Application, engine: &str, url: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    if !pg(engine) {
        let storage = App::new("Unavailable").model::<Slot>();
        let result = if let Some(url) = url {
            storage.database_url(url)
        } else {
            storage
        };
        assert!(
            matches!(result.project(root.path()),Err(Error::Schema(message)) if message.contains("require PostgreSQL"))
        );
        return Ok(());
    }
    let (id, other) = app
        .scope(async {
            let before = Slot::one().await?;
            assert_eq!(before.tags, tags());
            assert!(before.capacity.is_none() && before.badges.is_none());
            assert_eq!(Slot::filter(|s| s.hours.contains(-1)).count().await?, 1);
            assert_eq!(Slot::filter(|s| s.hours.contains(4)).count().await?, 0);
            let first = PgRange::new(-4, 0)?;
            assert_eq!(Slot::filter(|s| s.hours.overlaps(first)).count().await?, 1);
            let point = PgRange::new(3, 4)?;
            assert_eq!(
                Slot::filter(|s| s.hours.contains_range(point))
                    .count()
                    .await?,
                1
            );
            assert_eq!(
                Slot::filter(|s| s.hours.contained_by(PgRange::unbounded()))
                    .count()
                    .await?,
                1
            );
            assert_eq!(
                Slot::filter(|s| s.tags.contains("한글,\n\"{}\\"))
                    .count()
                    .await?,
                1
            );
            assert_eq!(
                Slot::filter(|s| s.tags.contains_all(["Rust".into(), "NULL".into()]))
                    .count()
                    .await?,
                1
            );
            assert_eq!(
                Slot::filter(|s| s.tags.overlaps(["other".into()]))
                    .count()
                    .await?,
                0
            );
            assert_eq!(
                Slot::filter(|s| s.tags.contained_by(tags()))
                    .count()
                    .await?,
                1
            );
            let second = Slot::create([
                Slot::TAGS.set(PgArray::new(Vec::new())),
                Slot::HOURS.set(PgRange::empty()),
                Slot::SEATS.set(Some(PgArray::from([i32::MIN, 0, i32::MAX]))),
                Slot::BADGES.set(Some(PgArray::from([i64::MIN, i64::MAX]))),
                Slot::CAPACITY.set(Some(PgRange::unbounded())),
                Slot::DAYS.set(Some(PgArray::from([
                    "2028-02-28".parse()?,
                    "2028-02-29".parse()?,
                ]))),
                Slot::AVAILABILITY.set(Some(PgRange::bounds(Some("2028-02-29".parse()?), None)?)),
            ])
            .await?;
            assert!(second.tags.as_slice().is_empty() && second.hours.is_empty());
            assert_eq!(
                second.badges.as_ref().unwrap().as_slice(),
                &[i64::MIN, i64::MAX]
            );
            let fallback = PgArray::from([1_i64, i64::MAX]);
            let span = PgRange::bounds(None, Some(i64::MAX))?;
            let projected = Slot::values(|s| {
                (
                    s.badges.expr().coalesce(fallback.clone()),
                    ValueExpr::when(s.badges.is_null(), ValueExpr::literal(span), s.hours.expr()),
                )
            })
            .get([before.id, second.id])
            .await?;
            assert_eq!(projected[0], Some((fallback, span)));
            assert_eq!(
                projected[1],
                Some((PgArray::from([i64::MIN, i64::MAX]), PgRange::empty()))
            );
            assert_eq!(Slot::filter(|s| s.tags.eq(tags())).count().await?, 1);
            assert_eq!(
                Slot::filter(|s| s.capacity.contains(i32::MAX) & s.seats.contains(i32::MIN))
                    .count()
                    .await?,
                1
            );
            assert_eq!(
                Slot::filter(|s| s.badges.contains(i64::MAX))
                    .count()
                    .await?,
                1
            );
            let leap_day: Date = "2028-02-29".parse()?;
            assert_eq!(
                Slot::filter(|s| s.availability.contains(leap_day) & s.days.contains(leap_day))
                    .count()
                    .await?,
                1
            );
            let b = Booking::create([Booking::SLOT.set(Some(Ref::new(second.id)))]).await?;
            assert_eq!(
                Booking::filter(|b| b.slot.capacity.contains(1))
                    .count()
                    .await?,
                1
            );
            assert_eq!(
                Booking::values(|b| b.slot.tags).get(b.id).await?,
                Some(second.tags.clone())
            );
            let selected = Slot::values(|s| (s.tags, s.hours, s.seats))
                .get([second.id, before.id])
                .await?;
            assert_eq!(selected[1], Some((tags(), PgRange::new(-1, 4)?, None)));
            assert_eq!(selected[0].as_ref().unwrap().2, second.seats);
            let refreshed = Slot::update(
                second.id,
                None,
                [
                    Slot::DAYS.set(None),
                    Slot::SEATS.set(Some(PgArray::new(Vec::new()))),
                ],
            )
            .await?;
            assert!(refreshed.days.is_none() && refreshed.seats.unwrap().as_slice().is_empty());
            assert_eq!(Slot::filter(|s| s.seats.is_null()).count().await?, 1);
            assert!(
                Slot::update(
                    second.id,
                    None,
                    [Slot::TAGS.set(PgArray::new(["bad\0text".into()]))]
                )
                .await
                .is_err()
            );
            Ok((before.id, second.id))
        })
        .await?;
    let mut client = app.client();
    let response = client
        .get(&format!("/api/pg-slots/{other}/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(response["hours"], json!([]));
    assert_eq!(response["capacity"], json!([null, null]));
    assert_eq!(response["availability"], json!(["2028-02-29", null]));
    assert_eq!(
        response["badges"],
        json!([i64::MIN.to_string(), i64::MAX.to_string()])
    );
    let external = App::new("Existing")
        .database_url(url.unwrap())
        .project(root.path())?;
    let draft = external.inspect_db(&["workshop_slot"]).await?;
    assert!(draft.source.contains("PgArray<String>") && draft.source.contains("PgRange<Date>"));
    let observer = external.existing().model::<Slot>();
    let original = observer
        .read(async |tx| tx.get(&Slot::filter(|s| s.tags.contains("Rust")), id).await)
        .await?;
    assert_eq!(original.tags, tags());
    Ok(())
}
