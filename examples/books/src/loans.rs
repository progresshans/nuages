//! Each book represents one physical copy. A returned loan remains a receipt.
//! NULL leaves the active slot free for another loan on all supported DBs.
use super::book::{Book, librarian};
use nuages::dto;
use nuages::prelude::*;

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
        .route(Route::get_typed(
            "library.availability",
            LOANS,
            availability,
        ))
        .route(Route::create_typed("library.borrow", LOANS, borrow))
        .route(Route::post_typed(
            "library.return",
            "/api/books/{id}/loans/{loan}/return/",
            give_back,
        ))
}

#[derive(serde::Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct LoanReceipt {
    id: Key<Loan>,
    book_id: Key<Book>,
    borrowed_at: UtcDateTime,
    returned_at: Option<UtcDateTime>,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Availability {
    available: bool,
    loan: Option<LoanReceipt>,
}

impl Loan {
    async fn record(&self, action: &str, fields: &[&str]) -> Result<()> {
        Command::with(async |cmd| {
            cmd.record(self.id, action, fields, self.version.get(), false)
                .await
        })
        .await
    }

    fn receipt(&self) -> LoanReceipt {
        LoanReceipt {
            id: self.id,
            book_id: self.book.id(),
            borrowed_at: self.borrowed_at,
            returned_at: self.returned_at,
        }
    }
}

async fn availability(ctx: Context) -> Result<Availability> {
    let book = ctx.path_key::<Book>("id")?;
    ctx.read(async move {
        let actor = Actor::current()?;
        let published = Command::with(async |db| {
            db.resource::<Book>("library.books")?
                .values(|b| b.is_public)
                .get(book)
                .await
        })
        .await?;
        let current = Loan::filter(|l| l.book.belongs_to(book) & l.active.eq(Some(true)))
            .first()
            .await?;
        let available = published && current.is_none();
        let loan = current
            .filter(|row| librarian(&actor) || Some(row.reader.id()) == actor.key_for::<User>())
            .map(|row| row.receipt());
        Ok(Availability { available, loan })
    })
    .await
}

async fn borrow(ctx: Context, _: super::Empty) -> Result<dto::Creation<LoanReceipt>> {
    let book = ctx.path_key::<Book>("id")?;
    ctx.require_user()?;
    let (receipt, created) = retry_atomic(TransactionRetry::max_retries(2), async move || {
        let reader = Actor::current()?
            .key_for::<User>()
            .ok_or(Error::Forbidden)?;
        Command::with(async |cmd| Book::require_visible(cmd, book, Book::IS_PUBLIC.eq(true)).await)
            .await?;
        let (loan, created) = Loan::get_or_create(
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
            loan.record("borrow", &["book", "reader", "borrowed_at", "active"])
                .await?;
        }
        Ok((loan.receipt(), created))
    })
    .await?;
    Ok(if created {
        dto::Creation::Created(receipt)
    } else {
        dto::Creation::Replayed(receipt)
    })
}

async fn give_back(ctx: Context, _: super::Empty) -> Result<LoanReceipt> {
    let book = ctx.path_key::<Book>("id")?;
    let id = ctx.path_key::<Loan>("loan")?;
    ctx.require_user()?;
    return_loan(book, id).await
}

#[atomic]
async fn return_loan(book: Key<Book>, id: Key<Loan>) -> Result<LoanReceipt> {
    let actor = Actor::current()?;
    // A borrower can always return their receipt after the owner hides a
    // book. Neither its title nor another reader's records are exposed.
    let mut loans = Loan::filter(|l| l.book.belongs_to(book));
    if !librarian(&actor) {
        let reader = actor.key_for::<User>().ok_or(Error::Forbidden)?;
        loans = loans.filter(|l| l.reader.belongs_to(reader));
    }
    let mut row = loans.clone().for_update().get(id).await?;
    if row.returned_at.is_none() {
        row = loans
            .update(
                id,
                Some(row.version),
                vec![
                    Loan::ACTIVE.set(None),
                    Loan::RETURNED_AT.set(Some(UtcDateTime::now()?)),
                ],
            )
            .await?;
        row.record("return", &["returned_at", "active"]).await?;
    }
    Ok(row.receipt())
}
