use nuages::{Application, Client, Result};
use serde_json::json;

const PATH: &str = "/api/performances/day/";

pub(super) async fn exercise(app: &Application, planner: &mut Client, event: &str) -> Result<()> {
    let path = format!("{PATH}?day=2024-11-03&time_zone=America%2FNew_York");
    app.client().get(&path).await?.expect_status(401);
    for query in [
        "time_zone=UTC",
        "day=2024-11-03",
        "day=2024-11-03&time_zone=Fake%2FZone",
        "day=2023-02-29&time_zone=UTC",
    ] {
        planner
            .get(&format!("{PATH}?{query}"))
            .await?
            .expect_status(400);
    }
    let spec = planner.get("/openapi.json").await?.json()?;
    let params = spec["paths"][PATH]["get"]["parameters"].as_array().unwrap();
    for name in ["day", "time_zone"] {
        assert!(
            params
                .iter()
                .any(|p| p["name"] == name && p["required"] == true)
        );
    }

    // Enter the two occurrences of 01:30 in reverse order. These and the
    // adjacent dates share the same printed day; only starts_at is relevant.
    for instant in [
        "2024-11-03T03:59:59.999999Z",
        "2024-11-03T01:30:00-05:00",
        "2024-11-03T01:30:00-04:00",
        "2024-11-03T04:00:00Z",
        "2024-11-04T04:59:59.999999Z",
        "2024-11-04T05:00:00Z",
    ] {
        planner
            .post_json(
                "/api/performances/",
                json!({
                    "event":event,"day":"2024-11-03","doors_at":"00:00","starts_at":instant
                }),
            )
            .await?
            .expect_status(201);
    }
    let page = planner.get(&path).await?.expect_status(200).json()?;
    let starts: Vec<_> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["starts_at"].as_str().unwrap())
        .collect();
    assert_eq!(
        starts,
        [
            "2024-11-03T04:00:00Z",
            "2024-11-03T05:30:00Z",
            "2024-11-03T06:30:00Z",
            "2024-11-04T04:59:59.999999Z",
        ]
    );
    let next = planner
        .get(&format!(
            "{PATH}?day=2024-11-04&time_zone=America%2FNew_York"
        ))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(next["items"].as_array().unwrap().len(), 1);
    assert_eq!(next["items"][0]["starts_at"], "2024-11-04T05:00:00Z");
    let mut attendee = app.test_user("calendarreader").await?.login().await?;
    assert_eq!(
        attendee.get(&path).await?.expect_status(200).json()?["items"],
        json!([])
    );
    Ok(())
}
