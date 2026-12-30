//! A receipt belongs to one reader and one published revision. Reading a
//! notice never writes to the notice itself or grants another permission.
use super::{NOTICES, Notice};
use nuages::prelude::*;
use serde_json::json;
use std::collections::BTreeMap;

pub const ACKNOWLEDGMENTS: &str = Acknowledgment::NAME;

// This value refers to the notice, not a version of the receipt itself.
#[derive(ModelField)]
struct ReadRevision(i64);

#[derive(Model)]
#[model(
    name = "desk.Acknowledgment",
    table = "desk_acknowledgment",
    unique(notice, reader, revision)
)]
struct Acknowledgment {
    id: Key<Self>,
    #[column(on_delete = Cascade)]
    notice: Ref<Notice>,
    #[column(on_delete = Cascade)]
    reader: Ref<User>,
    #[column(min = 1)]
    revision: ReadRevision,
    acknowledged_at: UtcDateTime,
}

pub(super) fn install(app: App) -> App {
    app.model::<Acknowledgment>().route(
        Route::post(
            "desk.acknowledge",
            "/api/notices/{id}/acknowledge/",
            || json!({"type":"object","additionalProperties":false,"required":["version"],
                "properties":{"version":{"type":"integer","minimum":1,"maximum":9_007_199_254_740_991_i64}}}),
            || json!({"type":"object","additionalProperties":false,
                "required":["notice_id","version","acknowledged_at"],
                "properties":{"notice_id":{"type":"string","pattern":"^[1-9][0-9]*$"},
                    "version":{"type":"integer","minimum":1},
                    "acknowledged_at":{"type":"string","format":"date-time"}}}),
            acknowledge,
        ).created()
    )
}

async fn acknowledge(mut ctx: Context) -> Result<Response> {
    let notice = ctx.path_key::<Notice>("id")?;
    let version = ctx
        .input::<BTreeMap<String, Revision>>()?
        .remove("version")
        .ok_or(Error::Invalid("version"))?;
    let (row, created) = ctx
        .retry_command(Retry::new(2), async move |cmd| {
            if !cmd.actor().can_model::<Notice>(Permission::View) {
                return Err(Error::Forbidden);
            }
            let reader = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
            // Use the host's projection and staff policy even for a replay.
            let item = cmd
                .resource::<Notice>(NOTICES)?
                .filter_expr(Notice::PUBLISHED.eq(true))
                .get(notice)
                .await?;
            if item["version"].as_i64().ok_or(Error::Forbidden)? != version.get() {
                return Err(Error::StaleVersion);
            }
            let a = Acknowledgment::cols();
            let (row, created) = cmd
                .get_or_create(
                    [
                        a.notice.set(Ref::new(notice)),
                        a.reader.set(Ref::new(reader)),
                        a.revision.set(ReadRevision(version.get())),
                    ],
                    [a.acknowledged_at.set(UtcDateTime::now()?)],
                )
                .await?;
            if created {
                cmd.record(
                    row.id,
                    "acknowledge",
                    &["notice", "reader", "revision", "acknowledged_at"],
                    version.get(),
                    false,
                )
                .await?;
            }
            Ok((row, created))
        })
        .await?;
    Response::json(
        if created { 201 } else { 200 },
        json!({
            "notice_id":row.notice.id(),"version":row.revision.0,"acknowledged_at":row.acknowledged_at,
        }),
    )
}
