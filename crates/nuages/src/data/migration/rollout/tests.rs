//! One recorded history, compiled offline for each enabled target. Connecting
//! to a disabled, absent or invalid database must never be needed for review.
use super::{MigrationRisk::*, RolloutStage};
use crate::{
    App, Project, Result,
    data::{DataMigration, Key, Model, Ref, Upgrade},
};
use std::path::Path;

#[derive(Model)]
#[model(name = "events.Venue", table = "event_hall")]
struct Venue {
    id: Key<Self>,
    seats: i64,
}

#[derive(Model)]
#[model(name = "events.Event", table = "event_schedule")]
struct Old {
    id: Key<Self>,
    slot: i64,
    venue_id: Option<i64>,
}

#[derive(Model)]
#[model(name = "events.Event", table = "event_schedule")]
struct Renamed {
    id: Key<Self>,
    start: i64,
    venue_id: Option<i64>,
    label: String,
}

#[derive(Model)]
#[model(name = "events.Event", table = "event_schedule")]
struct Linked {
    id: Key<Self>,
    start: i64,
    #[column(on_delete = Restrict)]
    venue: Option<Ref<Venue>>,
    label: String,
}

#[derive(Model)]
#[model(name = "events.Event", table = "event_schedule", index(start))]
struct Indexed {
    id: Key<Self>,
    start: i64,
    #[column(on_delete = Restrict)]
    venue: Option<Ref<Venue>>,
    label: String,
}

fn project<M: Model>(root: &Path, url: &str) -> Result<Project> {
    App::new("Events")
        .api_only()
        .database_url(url)
        .model::<Venue>()
        .model::<M>()
        .data_migration(
            DataMigration::new("events.verify", 1, &["events.Event"], |_| {
                panic!("offline planning ran a forward handler")
            })
            .reverse(|_| panic!("offline planning ran a reverse handler")),
        )
        .project(root)
}

#[test]
fn checked_offline_impacts_use_physical_targets_and_engine_steps() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path();
    let urls: &[(&str, String)] = &[
        #[cfg(feature = "sqlite")]
        (
            "sqlite",
            format!("sqlite://{}", path.join("missing.db").display()),
        ),
        #[cfg(feature = "postgres")]
        (
            "postgres",
            "postgres://planner:private-url@unused.invalid/events?sslmode=verify-full".into(),
        ),
        #[cfg(feature = "mysql")]
        (
            "mysql",
            "mysql://planner:private-url@unused.invalid/events?ssl-mode=VERIFY_IDENTITY".into(),
        ),
    ];
    let first: &str = &urls[0].1;
    let before = project::<Old>(path, first)?;
    before.migrations().make()?.unwrap();
    let next = project::<Renamed>(path, first)?;
    assert!(next.rollout_impact(1).is_err());
    next.migrations()
        .make_with(&[
            Upgrade::rename::<Renamed>("slot", "start"),
            Upgrade::fill::<Renamed>("label", "private-fill"),
        ])?
        .unwrap();
    project::<Linked>(path, first)?
        .migrations()
        .make_with(&[Upgrade::foreign_key::<Linked>("venue_id")])?
        .unwrap();
    let final_app = project::<Indexed>(path, first)?;
    final_app.migrations().make()?.unwrap();
    let data = final_app
        .migrations()
        .make_data("events.verify", 1)?
        .unwrap();
    let plain = final_app.migrations().rollout_from(1)?;
    let baseline = serde_json::to_value(&plain)?;
    assert!(baseline.get("engine").is_none());
    assert!(baseline["steps"][0].get("impact").is_none());

    for &(engine, ref url) in urls {
        let app = project::<Indexed>(path, url)?;
        let report = app.rollout_impact(1)?;
        assert_eq!(report.engine, Some(engine));
        assert!(!report.allows_old_http);
        let [rename, foreign, index, data] = report.steps.as_slice() else {
            panic!("missing rollout steps");
        };
        assert_eq!(rename.stage, RolloutStage::Contract);
        assert!(!rename.migration.reversible);
        let rename = rename.impact.as_ref().unwrap();
        let foreign = foreign.impact.as_ref().unwrap();
        assert!(foreign.related_tables.contains("event_hall"));
        assert!(foreign.risks.contains(&ConstraintValidation));
        assert!(index.migration.reversible);
        let index = index.impact.as_ref().unwrap();
        assert!(index.risks.contains(&IndexChange));
        assert!(index.rebuilt_tables.is_empty());
        assert_eq!(data.stage, RolloutStage::Data);
        assert!(data.migration.reversible);
        let data = data.impact.as_ref().unwrap();
        assert!(data.risks.contains(&DataProgram));
        assert_eq!(data.engine_steps, 1);
        for change in [rename, foreign, index, data] {
            assert!(change.tables.contains("event_schedule"));
            assert!(!change.coordination.is_empty());
        }
        match engine {
            "sqlite" => {
                assert!(index.risks.contains(&SqliteWriter));
                assert!(rename.rebuilt_tables.contains("event_schedule"));
                assert!(foreign.rebuilt_tables.contains("event_schedule"));
            }
            "postgres" => {
                assert!(rename.risks.contains(&PostgresTableLock));
                assert!(rename.risks.contains(&ExistingRowUpdate));
                assert!(index.risks.contains(&PostgresIndexBlocksWrites));
                assert!(!data.risks.contains(&PostgresTableLock));
            }
            "mysql" => {
                assert!(rename.risks.contains(&MySqlMetadataLock));
                assert!(rename.risks.contains(&ExistingRowUpdate));
                assert!(foreign.risks.contains(&MySqlPossibleTableCopy));
                assert!(index.risks.contains(&MySqlDdlCommit));
                assert!(!data.risks.contains(&MySqlDdlCommit));
            }
            _ => unreachable!(),
        }
        let mut payload = serde_json::to_value(report)?;
        assert!(!payload.to_string().contains("private-"));
        payload.as_object_mut().unwrap().remove("engine");
        for step in payload["steps"].as_array_mut().unwrap() {
            step.as_object_mut().unwrap().remove("impact");
        }
        assert_eq!(payload, baseline);
        assert!(app.rollout_impact(5)?.steps.is_empty());
        assert!(app.rollout_impact(6).is_err());
    }
    assert!(!path.join("missing.db").exists());
    std::fs::write(data, "{}")?;
    assert!(final_app.rollout_impact(4).is_err());
    Ok(())
}
