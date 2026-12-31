//! A binary measurement is not an uploaded file. Exercise actual numeric
//! ordering and blobs with NULs, not a string approximation.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name = "sensor.Sample", table = "sensor_sample")]
#[schema(fields(id, reading, packet))]
struct Sample {
    id: Key<Self>,
    reading: f64,
    packet: Option<Binary>,
}
impl Policy for Sample {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
}

pub(super) fn register(app: App) -> App {
    app.model::<Sample>().resource(
        Resource::<Sample>::new()
            .name("sensor.samples")
            .api("/api/samples/")
            .read_only()
            .filter_by(Sample::READING)
            .filter_by(Sample::PACKET),
    )
}
pub(super) async fn exercise(app: &Application) -> Result<()> {
    app.scope(async {
        let form = Form::for_model::<Sample>().fields(|s| (s.reading, s.packet));
        let schema = form.schema()?;
        assert_eq!(schema["properties"]["reading"]["type"], "number");
        assert_eq!(schema["properties"]["packet"]["x-binary-encoding"], "hex");
        let first = Sample::create(
            form.encoded(b"reading=-1.25&packet=0000ff")?
                .create_assignments::<Sample>()?,
        )
        .await?;
        assert_eq!(first.reading, -1.25);
        assert_eq!(first.packet.unwrap().into_bytes(), [0, 0, 255]);
        let second = Sample::create(
            form.json(br#"{"reading":0,"packet":""}"#)?
                .create_assignments::<Sample>()?,
        )
        .await?;
        assert_eq!(second.packet, Some(Binary::default()));
        let third = Sample::create(
            form.json(br#"{"reading":9.5,"packet":null}"#)?
                .create_assignments::<Sample>()?,
        )
        .await?;
        assert!(third.packet.is_none());
        for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            assert!(Sample::create([Sample::READING.set(bad)]).await.is_err());
            assert!(Sample::filter(|s| s.reading.eq(bad)).count().await.is_err());
        }
        assert!(form.encoded(b"reading=NaN").is_err());
        assert!(form.json(br#"{"reading":1,"packet":"gg"}"#).is_err());
        assert_eq!(
            Sample::filter(|s| s.reading.gt(-1.0))
                .order_by(|s| s.reading.asc())
                .values(|s| s.reading)
                .all()
                .await?,
            [0.0, 9.5]
        );
        assert_eq!(
            Sample::filter(|s| s.packet.eq(Binary::new([0, 0, 255])))
                .count()
                .await?,
            1
        );
        assert_eq!(
            Sample::filter(|s| s.reading.eq(-0.0)).one().await?.id,
            second.id
        );
        let saved = Sample::update(
            third.id,
            None,
            [Sample::PACKET.set(Some(Binary::new([1, 255])))],
        )
        .await?;
        assert_eq!(json!(saved.packet), "01ff");
        let mut tx = app.transaction().await?;
        tx.update_many(
            &Sample::query(),
            vec![
                (
                    first.id,
                    None,
                    vec![
                        Sample::READING.set(1.25),
                        Sample::PACKET.set(Some(Binary::new([0, 255, 1]))),
                    ],
                ),
                (
                    second.id,
                    None,
                    vec![Sample::READING.set(-3.75), Sample::PACKET.set(None)],
                ),
            ],
        )
        .await?;
        tx.commit().await?;
        assert_eq!(
            Sample::values(|s| (s.reading, s.packet))
                .get(first.id)
                .await?,
            (1.25, Some(Binary::new([0, 255, 1])))
        );
        assert_eq!(
            Sample::values(|s| (s.reading, s.packet))
                .get(second.id)
                .await?,
            (-3.75, None)
        );
        let mut client = app.client();
        let filtered = client
            .get("/api/samples/?reading=1.25")
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(
            filtered["items"],
            json!([{"id":first.id,"reading":1.25,"packet":"00ff01"}])
        );
        client
            .get("/api/samples/?reading=NaN")
            .await?
            .expect_status(400);
        Ok(())
    })
    .await
}
