//! Author codes identify people. A credit identifies one connection to a book.
//! The mounted Book keeps its policy and is never opened as a storage model.
use super::book::{Book, librarian};
use nuages::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

// Keep the existing case-sensitive identity. The form and ORM now share
// the same whitespace rule, even for future non-HTTP imports.
#[derive(ModelField, Clone)]
#[model_field(trim)]
pub(super) struct AuthorCode(String);

#[derive(Model)]
#[model(name = "library.Author", table = "library_author")]
#[schema(fields(id, code(create_only), name))]
pub(super) struct Author {
    id: Key<Self>,
    #[column(unique, max_len = 64)]
    code: AuthorCode,
    #[column(max_len = 160)]
    name: String,
}

#[derive(Model)]
#[model(
    name = "library.Credit",
    table = "library_credit",
    unique(book, author),
    index(author, book)
)]
struct Credit {
    id: Key<Self>,
    #[column(on_delete = Cascade)]
    book: Ref<Book>,
    #[column(on_delete = Restrict)]
    author: Ref<Author>,
}

// The mounted Book is authorized separately. Keep each credit's identity and
// its explicit audit trail even though the association has just two keys.
const CREDITS: nuages::data::ManyToMany<Book, Credit, Author> =
    nuages::data::ManyToMany::new(Credit::BOOK, Credit::AUTHOR);

projection!(Byline for Author { id, name });
projection! {
    CreditLine for Credit {
        id,
        #[from_query(one = Author)]
        author: Option<Byline>,
    }
}

const AUTHORS: &str = "/api/books/{id}/authors/";

pub(super) fn register(app: App) -> App {
    app.commands()
        .model::<Author>()
        .model::<Credit>()
        .route(Route::get("library.authors", AUTHORS, page, list).paged())
        .route(
            Route::post(
                "library.credit",
                AUTHORS,
                Form::new()
                    .field(Input::for_create(Author::CODE))
                    .field(Input::for_create(Author::NAME).trim()),
                card,
                attach,
            )
            .created(),
        )
        .route(Route::delete(
            "library.uncredit",
            "/api/books/{id}/authors/{credit}/",
            detach,
        ))
}

fn card() -> Value {
    let key = json!({"type":"string","pattern":"^[1-9][0-9]*$"});
    json!({"type":"object","additionalProperties":false,"required":["id","author_id","name"],
        "properties":{"id":key,"author_id":key,"name":{"type":"string"}}})
}

fn page() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["items","page","has_next"],
        "properties":{"items":{"type":"array","items":card()},"page":{"type":"integer","minimum":1},
            "has_next":{"type":"boolean"}}})
}

fn credit(id: Key<Credit>, author: Key<Author>, name: &str) -> Value {
    json!({"id":id,"author_id":author,"name":name})
}

async fn list(ctx: Context) -> Result<Response> {
    let id = ctx.path_key::<Book>("id")?;
    let mut read = ctx.snapshot().await?;
    Book::require_visible(&mut read, id, Filter::all()).await?;
    let authors = CREDITS
        .links_for(id)?
        .order_by(|c| c.id.asc())
        .select::<CreditLine>();
    let rows = read.run(authors.page((ctx.page()?, 20))).await?;
    let items = rows.try_map(|row| {
        let author = row.author.ok_or(Error::Storage)?;
        Ok::<_, Error>(credit(row.id, author.id, &author.name))
    })?;
    ctx.json(items)
}

async fn manage(cmd: &mut Command, book: Key<Book>) -> Result<()> {
    if !librarian(cmd.actor()) {
        return Err(Error::Forbidden);
    }
    Book::require_visible(cmd, book, Filter::all()).await
}

async fn attach(mut ctx: Context) -> Result<Response> {
    let book = ctx.path_key::<Book>("id")?;
    let mut input = ctx.input::<BTreeMap<String, String>>()?;
    let code = AuthorCode(input.remove("code").ok_or(Error::Invalid("code"))?);
    let name = input.remove("name").ok_or(Error::Invalid("name"))?;
    let (entry, created) = ctx
        .retry_command(TransactionRetry::max_retries(2), async move |cmd| {
            manage(cmd, book).await?;
            let (author, new_author) = cmd
                .get_or_create(
                    [Author::CODE.set(code.clone())],
                    [Author::NAME.set(name.clone())],
                )
                .await?;
            if author.name != name {
                return Err(Error::Conflict("author_name_mismatch"));
            }
            if new_author {
                cmd.record(author.id, "create", &["code", "name"], 1, false)
                    .await?;
            }
            let (row, added) = cmd
                .get_or_create(
                    [
                        Credit::BOOK.set(Ref::new(book)),
                        Credit::AUTHOR.set(Ref::new(author.id)),
                    ],
                    [],
                )
                .await?;
            if added {
                cmd.record(row.id, "attach", &["book", "author"], 1, false)
                    .await?;
            }
            Ok((credit(row.id, author.id, &author.name), added))
        })
        .await?;
    Response::json(if created { 201 } else { 200 }, entry)
}

async fn detach(ctx: Context) -> Result<()> {
    let mut cmd = ctx.command().await?;
    let book = ctx.path_key::<Book>("id")?;
    manage(&mut cmd, book).await?;
    let key = ctx.path_key::<Credit>("credit")?;
    let credits = CREDITS.links_for(book)?;
    cmd.lock(&credits, key).await?;
    // Record while the credit still exists. The delete shares its commit.
    cmd.record(key, "detach", &["book", "author"], 2, false)
        .await?;
    cmd.delete(&credits, key, None).await?;
    cmd.commit().await
}
