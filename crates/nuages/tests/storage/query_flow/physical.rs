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
pub(super) fn register(app: App) -> App {
    app.model::<Sample>()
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
        Ok(())
    })
    .await
}
