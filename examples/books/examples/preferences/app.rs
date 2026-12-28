//! Save a browsing preference, never a book list or a visibility decision.
use nuages::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PUBLIC_ONLY: SessionKey<bool> = SessionKey::new("library.public-only.v1");
const PATH: &str = "/api/reading-preferences/";

pub fn app() -> App {
    books_app::app()
        .session_key(PUBLIC_ONLY)
        .route(Route::get("library.preference", PATH, response, show))
        .route(Route::post(
            "library.set_preference",
            PATH,
            input,
            response,
            save,
        ))
        .route(Route::post(
            "library.toggle_preference",
            "/api/reading-preferences/toggle/",
            || json!({"type":"object","additionalProperties":false,"properties":{}}),
            response,
            |ctx| async move {
                let public = ctx
                    .session_update(PUBLIC_ONLY, |old| Ok(!old.unwrap_or(false)))
                    .await?;
                preference(&ctx, public)
            },
        ))
        .route(Route::delete(
            "library.reset_preference",
            PATH,
            |ctx| async move { ctx.session_remove(PUBLIC_ONLY).await },
        ))
}

fn input() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["public_only"],
        "properties":{"public_only":{"type":"boolean"}}})
}

fn response() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["public_only","books"],
        "properties":{"public_only":{"type":"boolean"},"books":{"type":"string"}}})
}

fn preference(ctx: &Context, public_only: bool) -> Result<Response> {
    // The destination rechecks the current book policy on every visit.
    let books = if public_only {
        ctx.url_for_query("library.books_list", &[], &[("is_public", "true")])?
    } else {
        ctx.url_for("library.books_list", &[])?
    };
    ctx.json(json!({"public_only":public_only,"books":books}))
}

async fn show(ctx: Context) -> Result<Response> {
    preference(&ctx, ctx.session_get(PUBLIC_ONLY).await?.unwrap_or(false))
}

async fn save(mut ctx: Context) -> Result<Response> {
    let value = ctx
        .input::<BTreeMap<String, bool>>()?
        .remove("public_only")
        .ok_or(Error::Invalid("public_only"))?;
    let response = preference(&ctx, value)?;
    ctx.session_set(PUBLIC_ONLY, &value).await?;
    Ok(response)
}
