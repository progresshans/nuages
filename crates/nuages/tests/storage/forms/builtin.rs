use nuages::prelude::*;
use serde_json::json;
#[derive(Model)]
#[model(name = "visits.Entry", table = "visit_entry")]
#[schema(fields(id, external, ip, delay, contact, page, slug, topic))]
struct Entry {
    id: Key<Self>,
    #[column(unique, max_len = 36)]
    external: Uuid,
    ip: Option<IpAddr>,
    delay: TimeDelta,
    contact: Email,
    page: Url,
    slug: Slug,
    topic: UnicodeSlug,
}

#[tokio::test]
async fn ordinary_model_values_are_typed_and_have_one_canonical_spelling() -> Result<()> {
    let id = Uuid::new_v4()?;
    assert_eq!(Uuid::from_bytes(*id.as_bytes()), id);
    let delay = TimeDelta::parse_duration("-PT0.000001S")?;
    assert_eq!(delay, TimeDelta::from_micros(-1));
    assert!(TimeDelta::parse_duration("PT0.000000001S").is_err());
    assert!(TimeDelta::from_secs(i64::MAX).is_err());
    assert!(
        TimeDelta::from_micros(i64::MIN)
            .checked_add(delay)
            .is_none()
    );
    let form = Form::for_model::<Entry>().fields(|e| {
        (
            e.external, e.ip, e.delay, e.contact, e.page, e.slug, e.topic,
        )
    });
    let body = json!({"external":id,"ip":"2001:db8::1","delay":delay,"contact":"editor@example.com","page":"https://example.net/","slug":"news-1","topic":"소식_1"});
    let schema = form.schema()?;
    let labels = &schema["properties"];
    assert_eq!(labels["external"]["format"], "uuid");
    assert_eq!(labels["ip"]["x-canonical-ip"], true);
    for (key, value) in [
        ("external", "abcd"),
        ("ip", "2001:0db8::0001"),
        ("delay", "-0"),
        ("contact", "invalid"),
        ("page", "javascript:noop"),
        ("slug", "소식"),
        ("topic", "x / y"),
    ] {
        let mut bad = body.clone();
        bad[key] = json!(value);
        assert!(form.json(&serde_json::to_vec(&bad)?).is_err(), "{bad}");
    }
    let values = form.json(&serde_json::to_vec(&body)?)?;
    let app = App::new("Visits").model::<Entry>().test().await?;
    app.scope(async {
        let entry = Entry::create(values.create_assignments::<Entry>()?).await?;
        let found = Entry::filter(|e| e.external.eq(id) & e.delay.lt(TimeDelta::ZERO))
            .get(entry.id)
            .await?;
        assert_eq!(found.ip.unwrap().to_string(), "2001:db8::1");
        assert_eq!(found.delay.as_micros(), -1);
        assert_eq!(found.contact.as_str(), "editor@example.com");
        assert_eq!(found.topic.as_str(), "소식_1");
        Ok(())
    })
    .await?;
    app.close().await?;
    Ok(())
}
