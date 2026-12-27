//! At most one outstanding pickup reservation per public copy. The
//! reservation queue and the lending record have independent lifetimes.
use super::book::Book;
use nuages::prelude::*;
use serde_json::{Value, json};

#[derive(Model)]
#[model(name="library.Hold", table="library_hold", index(book),
        unique_if(book, released_at.is_null()))]
struct Hold {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    book: Ref<Book>,
    #[column(on_delete=Restrict)]
    reader: Ref<User>,
    placed_at: UtcDateTime,
    released_at: Option<UtcDateTime>,
    version: Revision,
}

pub(super) fn register(app: App) -> App {
    app.model::<Hold>()
        .route(
            Route::post(
                "library.hold",
                "/api/books/{id}/holds/",
                empty,
                receipt,
                place,
            )
            .created(),
        )
        .route(Route::post(
            "library.cancel_hold",
            "/api/books/{id}/holds/{hold}/cancel/",
            empty,
            receipt,
            cancel,
        ))
}

fn empty() -> Value {
    json!({"type":"object","properties":{},"additionalProperties":false})
}

fn receipt() -> Value {
    let key = json!({"type":"string","pattern":"^[1-9][0-9]*$"});
    json!({"type":"object","additionalProperties":false,
        "required":["id","book_id","active"],
        "properties":{"id":key,"book_id":key,"active":{"type":"boolean"}}})
}

impl Hold {
    fn receipt(&self) -> Value {
        json!({"id":self.id,"book_id":self.book.id(),"active":self.released_at.is_none()})
    }
}

async fn place(ctx: Context) -> Result<Response> {
    let book = ctx.path_key::<Book>("id")?;
    let mut cmd = ctx.command().await?;
    let reader = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
    Book::require_visible(&mut cmd, book, Book::IS_PUBLIC.eq(true)).await?;
    // Let the unique index decide simultaneous claims. A duplicate is a
    // conflict and cannot produce a second receipt or audit event.
    let hold = cmd
        .insert(vec![
            Hold::BOOK.set(Ref::new(book)),
            Hold::READER.set(Ref::new(reader)),
            Hold::PLACED_AT.set(UtcDateTime::now()?),
        ])
        .await?;
    cmd.record(
        hold.id,
        "hold",
        &["book", "reader", "placed_at"],
        hold.version.get(),
        false,
    )
    .await?;
    cmd.commit().await?;
    Response::json(201, hold.receipt())
}

async fn cancel(ctx: Context) -> Result<Response> {
    let book = ctx.path_key::<Book>("id")?;
    let id = ctx.path_key::<Hold>("hold")?;
    let mut cmd = ctx.command().await?;
    let reader = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
    let own = Hold::filter(|h| h.book.belongs_to(book) & h.reader.belongs_to(reader));
    // A stale receipt never addresses another reader's newer reservation.
    let mut hold = cmd.lock(&own, id).await?;
    if hold.released_at.is_none() {
        hold = cmd
            .update(
                &own,
                id,
                Some(hold.version),
                vec![Hold::RELEASED_AT.set(Some(UtcDateTime::now()?))],
            )
            .await?;
        cmd.record(
            id,
            "cancel_hold",
            &["released_at"],
            hold.version.get(),
            false,
        )
        .await?;
    }
    cmd.commit().await?;
    ctx.json(hold.receipt())
}
