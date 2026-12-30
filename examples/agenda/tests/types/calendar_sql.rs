//! The same civil dates and instants must survive every backend and time zone.
use super::Slot;
use nuages::prelude::*;

#[test]
fn local_ranges_follow_the_calendar_and_the_bundled_zone_rules() -> Result<()> {
    let day = |date: &str, zone: &str| date.parse::<Date>()?.day_range(zone);
    let ny = "America/New_York";
    let spring = day("2024-03-10", ny)?;
    assert_eq!(spring.start.to_string(), "2024-03-10T05:00:00Z");
    assert_eq!(spring.end.to_string(), "2024-03-11T04:00:00Z");
    let fall = day("2024-11-03", ny)?;
    assert_eq!(fall.start.to_string(), "2024-11-03T04:00:00Z");
    assert_eq!(fall.end.to_string(), "2024-11-04T05:00:00Z");
    for offset in ["-04:00", "-05:00"] {
        assert!(fall.contains(&format!("2024-11-03T01:30:00{offset}").parse::<UtcDateTime>()?));
    }
    let february = "2024-02-29".parse::<Date>()?.month_range("Asia/Seoul")?;
    assert_eq!(february.start.to_string(), "2024-01-31T15:00:00Z");
    assert_eq!(february.end.to_string(), "2024-02-29T15:00:00Z");
    let march = "2024-03-10".parse::<Date>()?.month_range(ny)?;
    assert_eq!(march.start.to_string(), "2024-03-01T05:00:00Z");
    assert_eq!(march.end.to_string(), "2024-04-01T04:00:00Z");
    assert!(day("2011-12-30", "Pacific/Apia")?.is_empty());
    let skipped_midnight = day("2024-03-10", "America/Havana")?;
    assert_eq!(skipped_midnight.start.to_string(), "2024-03-10T05:00:00Z");
    let repeated_midnight = day("2024-11-03", "America/Havana")?;
    assert_eq!(repeated_midnight.start.to_string(), "2024-11-03T04:00:00Z");
    assert!(matches!(
        day("2009-11-01", "America/St_Johns"),
        Err(Error::Invalid("disjoint_local_range"))
    ));
    let last: Date = "9999-12-31".parse()?;
    let seoul = last.day_range("Asia/Seoul")?;
    assert_eq!(seoul.start.to_string(), "9999-12-30T15:00:00Z");
    assert_eq!(seoul.end.to_string(), "9999-12-31T15:00:00Z");
    let december = last.month_range("Asia/Seoul")?;
    assert_eq!(december.start.to_string(), "9999-11-30T15:00:00Z");
    assert_eq!(december.end, seoul.end);
    assert_eq!(
        last.day_range("Asia/Kathmandu")?.end.to_string(),
        "9999-12-31T18:15:00Z"
    );
    for zone in ["UTC", ny] {
        assert!(last.day_range(zone).is_err());
        assert!(last.month_range(zone).is_err());
    }
    assert!(day("0001-01-01", "Asia/Seoul").is_err());
    assert!(day("2024-02-29", "Etc/Unknown").is_err());
    let now = UtcDateTime::now()?;
    assert_eq!(now.to_string().parse::<UtcDateTime>()?, now);
    Ok(())
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let s = Slot::cols();
    // The previous exercise left a row with a NULL opening in 1969.
    for (day, time, opening) in [
        ("0001-01-01", "00:00", "0001-01-01T00:00:00Z"),
        ("2024-02-01", "12:00", "2024-02-29T23:59:59.123456Z"),
        (
            "2024-02-29",
            "23:59:59.999999",
            "1969-12-31T23:59:59.999999Z",
        ),
        ("9999-12-31", "23:59", "9999-12-31T23:59:59.999999Z"),
    ] {
        tx.insert(vec![
            s.day.set(day.parse()?),
            s.local_time.set(time.parse()?),
            s.opening.set(Some(opening.parse()?)),
        ])
        .await?;
    }
    let slots = Slot::query().order_by(|s| s.day.asc());
    let calendar = slots
        .project((
            s.day.year(),
            s.day.month(),
            s.day.day(),
            s.day.trunc_year(),
            s.opening.trunc_month(),
            s.opening.microsecond(),
        ))
        .page(&mut tx, 1, 10)
        .await?;
    assert_eq!(
        calendar.items,
        [
            (
                1,
                1,
                1,
                "0001-01-01".parse::<Date>()?,
                Some("0001-01-01".parse::<Date>()?),
                Some(0)
            ),
            (1969, 12, 31, "1969-01-01".parse::<Date>()?, None, None),
            (
                2024,
                2,
                1,
                "2024-01-01".parse::<Date>()?,
                Some("2024-02-01".parse::<Date>()?),
                Some(123456)
            ),
            (
                2024,
                2,
                29,
                "2024-01-01".parse::<Date>()?,
                Some("1969-12-01".parse::<Date>()?),
                Some(999999)
            ),
            (
                9999,
                12,
                31,
                "9999-01-01".parse::<Date>()?,
                Some("9999-12-01".parse::<Date>()?),
                Some(999999)
            ),
        ]
    );
    let epoch: UtcDateTime = "1970-01-01T00:00:00Z".parse::<UtcDateTime>()?;
    let source = s.opening.expr().coalesce(epoch);
    let mut repeated = source.clone().trunc_month();
    for _ in 0..8 {
        repeated = repeated.trunc_month();
    }
    let january: Date = "2024-01-01".parse()?;
    let nested = repeated.trunc_year().trunc_month().trunc_year();
    // Each copy of the fallback consumes a bind, even in a predicate.
    let expanded = tx.preview_all(&slots.refine(nested.eq(january)))?;
    let single = tx.preview_all(&slots.refine(source.trunc_year().eq(january)))?;
    assert_eq!(expanded.bind_count, single.bind_count);

    let truncated = slots
        .project((
            s.day.trunc_month().trunc_year(),
            s.opening.trunc_month().trunc_month(),
            s.opening.trunc_year().trunc_month().trunc_year(),
        ))
        .page(&mut tx, 1, 10)
        .await?;
    assert_eq!(truncated.items.len(), calendar.items.len());
    for ((year, month, _), original) in truncated.items.iter().zip(&calendar.items) {
        assert_eq!((*year, *month), (original.3, original.4));
    }
    assert_eq!(truncated.items[1].2, None);
    assert_eq!(truncated.items[2].2, Some(january));
    assert_eq!(truncated.items[3].2, Some("1969-01-01".parse::<Date>()?));

    let before = slots.refine(s.opening.micros_since(epoch).eq(Some(-1)));
    let value = before
        .project((
            s.opening.date(),
            s.opening.time(),
            s.opening.trunc_hour(),
            s.opening.trunc_minute(),
            s.opening.trunc_second(),
            s.local_time.trunc_minute(),
            s.local_time.micros_since("23:59:59".parse::<LocalTime>()?),
            s.day.days_since("2024-03-01".parse::<Date>()?),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(
        value.items,
        [(
            Some("1969-12-31".parse::<Date>()?),
            Some("23:59:59.999999".parse::<LocalTime>()?),
            Some("1969-12-31T23:00:00Z".parse::<UtcDateTime>()?),
            Some("1969-12-31T23:59:00Z".parse::<UtcDateTime>()?),
            Some("1969-12-31T23:59:59Z".parse::<UtcDateTime>()?),
            "23:59".parse::<LocalTime>()?,
            999999,
            -1,
        )]
    );
    let same = s.opening.expr().coalesce(epoch);
    let clock = before
        .project((same.clone().hour(), same.clone().minute(), same.second()))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(clock.items, [(23, 59, 59)]);
    let february: Date = "2024-02-29".parse::<Date>()?;
    let month = slots.refine(s.day.trunc_month().eq("2024-02-01".parse::<Date>()?));
    let groups = tx
        .grouped(month.group_by(|s| s.day.trunc_month()), s.id.count())
        .await?;
    assert_eq!(groups, [("2024-02-01".parse::<Date>()?, 2)]);
    assert_eq!(
        tx.count(&slots.refine(s.opening.in_local_month(february, "Asia/Seoul")?))
            .await?,
        0
    );
    assert_eq!(
        tx.count(&slots.refine(s.opening.expr().in_local_month(february, "UTC")?))
            .await?,
        1
    );
    assert_eq!(
        tx.update_where(&before, vec![s.opening.set_expr(s.opening.trunc_second())])
            .await?,
        1
    );
    assert_eq!(tx.count(&before).await?, 0);
    tx.rollback().await
}
