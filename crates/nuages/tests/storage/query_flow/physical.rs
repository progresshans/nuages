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
type Amount = WideDecimal<38, 12>;
#[derive(Model)]
#[model(name = "sensor.Reading", table = "sensor_exact", index(price))]
#[schema(fields(id, price, comparison))]
struct Reading {
    id: Key<Self>,
    price: Amount,
    #[column(native)]
    comparison: Option<Amount>,
}

async fn high_precision() -> Result<()> {
    let form = Form::for_model::<Reading>().fields(|r| (r.price, r.comparison));
    let numbers = [
        "-99999999999999999999999999.999999999999",
        "-0.000000000001",
        "0.000000000000",
        "12345678901234567890123456.000000000001",
        "12345678901234567890123456.000000000002",
        "99999999999999999999999999.999999999999",
    ];
    let amounts = numbers.map(|s| s.parse::<Amount>().unwrap());
    for value in numbers.into_iter().rev() {
        let data = serde_json::to_vec(&json!({"price":value,"comparison":value}))?;
        let saved = Reading::create(form.json(&data)?.create_assignments::<Reading>()?).await?;
        assert_eq!(saved.price.to_string(), value);
        assert_eq!(saved.comparison, Some(saved.price));
    }
    assert_eq!(
        Reading::query()
            .order_by(|r| r.price.asc())
            .values(|r| r.price)
            .all()
            .await?,
        amounts
    );
    assert_eq!(
        Reading::filter(|r| r.comparison.gt(amounts[3]))
            .order_by(|r| r.comparison.asc())
            .values(|r| r.price)
            .all()
            .await?,
        amounts[4..]
    );
    assert_eq!(
        Reading::query().aggregate(|r| r.price.min()).await?,
        Some(amounts[0])
    );
    assert_eq!(
        Reading::filter(|r| r.price.eq(amounts[4]))
            .one()
            .await?
            .comparison,
        Some(amounts[4])
    );
    let missing = Reading::create([
        Reading::PRICE.set(amounts[3]),
        Reading::COMPARISON.set(None),
    ])
    .await?;
    assert!(missing.comparison.is_none());
    assert!(form.json(br#"{"price":1.25}"#).is_err());
    assert!(form.json(br#"{"price":"-0.0000000000001"}"#).is_err());
    Ok(())
}

pub(super) fn register(app: App) -> App {
    app.model::<Sample>().model::<Reading>()
}
pub(super) async fn exercise(app: &Application) -> Result<()> {
    app.scope(async {
        high_precision().await?;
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
