//! Each book represents one physical copy. A returned loan remains a receipt.
//! NULL leaves the active slot free for another loan on all supported DBs.
use super::book::{Book, librarian};
use nuages::prelude::*;
use serde_json::{Value, json};

#[derive(Model)]
#[model(name = "library.Loan", table = "library_loan", unique(book, active),
    check((active.is_not_null() && active && returned_at.is_null()) ||
          (active.is_null() && returned_at.is_not_null())))]
struct Loan {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    book: Ref<Book>,
    #[column(on_delete = Restrict)]
    reader: Ref<User>,
    borrowed_at: UtcDateTime,
    returned_at: Option<UtcDateTime>,
    active: Option<bool>,
    version: Revision,
}

const LOANS: &str = "/api/books/{id}/loans/";

pub(super) fn register(app: App) -> App {
    app.commands()
        .model::<Loan>()
        .route(Route::get(
            "library.availability",
            LOANS,
            status,
            availability,
        ))
        .route(Route::post("library.borrow", LOANS, empty, receipt, borrow).created())
        .route(Route::post(
            "library.return",
            "/api/books/{id}/loans/{loan}/return/",
            empty,
            receipt,
            give_back,
        ))
}

fn empty() -> Value {
    json!({"type":"object","properties":{},"additionalProperties":false})
}

fn receipt() -> Value {
    let key = json!({"type":"string","pattern":"^[1-9][0-9]*$"});
    let date = json!({"type":"string","format":"date-time"});
    json!({"type":"object","additionalProperties":false,
        "required":["id","book_id","borrowed_at","returned_at"],
        "properties":{"id":key,"book_id":key,"borrowed_at":date,
            "returned_at":{"anyOf":[date,{"type":"null"}]}}})
}

fn status() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["available","loan"],
        "properties":{"available":{"type":"boolean"},"loan":{"anyOf":[receipt(),{"type":"null"}]}}})
}

impl Loan {
    fn receipt(&self) -> Value {
        json!({"id":self.id,"book_id":self.book.id(),"borrowed_at":self.borrowed_at,"returned_at":self.returned_at})
    }
}

async fn availability(ctx: Context) -> Result<Response> {
    let book = ctx.path_key::<Book>("id")?;
    let (available, loan) = ctx
        .read(async move |db| {
            let item = db.resource::<Book>("library.books")?.get(book).await?;
            let active = Loan::filter(|l| l.book.belongs_to(book).and(l.active.eq(Some(true))));
            let current = db.first(&active).await?;
            let available = item["is_public"] == true && current.is_none();
            let loan = current
                .filter(|row| {
                    librarian(db.actor()) || Some(row.reader.id()) == db.actor().key_for::<User>()
                })
                .map(|row| row.receipt());
            Ok((available, loan))
        })
        .await?;
    ctx.json(json!({"available":available,"loan":loan}))
}

async fn borrow(ctx: Context) -> Result<Response> {
    let book = ctx.path_key::<Book>("id")?;
    let (receipt, created) = ctx
        .retry_command(TransactionRetry::max_retries(2), async move |cmd| {
            let reader = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
            Book::require_visible(cmd, book, Book::IS_PUBLIC.eq(true)).await?;
            let (loan, created) = cmd
                .get_or_create(
                    [Loan::BOOK.set(Ref::new(book)), Loan::ACTIVE.set(Some(true))],
                    [
                        Loan::READER.set(Ref::new(reader)),
                        Loan::BORROWED_AT.set(UtcDateTime::now()?),
                    ],
                )
                .await?;
            if loan.reader.id() != reader {
                return Err(Error::Conflict("already_on_loan"));
            }
            if created {
                cmd.record(
                    loan.id,
                    "borrow",
                    &["book", "reader", "borrowed_at", "active"],
                    loan.version.get(),
                    false,
                )
                .await?;
            }
            Ok((loan.receipt(), created))
        })
        .await?;
    Response::json(if created { 201 } else { 200 }, receipt)
}

async fn give_back(ctx: Context) -> Result<Response> {
    let book = ctx.path_key::<Book>("id")?;
    let id = ctx.path_key::<Loan>("loan")?;
    let mut cmd = ctx.command().await?;
    // A borrower can always return their receipt after the owner hides a
    // book. Neither its title nor another reader's records are exposed.
    let mut loans = Loan::filter(|l| l.book.belongs_to(book));
    if !librarian(cmd.actor()) {
        let reader = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
        loans = loans.filter(Loan::READER.belongs_to(reader));
    }
    let mut row = cmd.lock(&loans, id).await?;
    if row.returned_at.is_none() {
        row = cmd
            .update(
                &loans,
                id,
                Some(row.version),
                vec![
                    Loan::ACTIVE.set(None),
                    Loan::RETURNED_AT.set(Some(UtcDateTime::now()?)),
                ],
            )
            .await?;
        cmd.record(
            row.id,
            "return",
            &["returned_at", "active"],
            row.version.get(),
            false,
        )
        .await?;
    }
    cmd.commit().await?;
    ctx.json(row.receipt())
}
