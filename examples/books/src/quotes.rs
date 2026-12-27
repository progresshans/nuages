//! Keep the supplier quote API stable while changing the database column.
//! All stages are append-only. The bridge writes both values in one insert.
use super::{
    book::{Book, librarian},
    with_acquisitions,
};
use nuages::prelude::*;
use serde_json::{Value, json};

type Price = Decimal<18, 4>;

macro_rules! quotes {
    ($ty:ident $(, $price:ty)?) => {
        #[derive(Model)]
        #[model(name="library.Quote",table="library_quote",index(book))]
        struct $ty {
            id: Key<Self>,
            #[column(on_delete=Restrict)]
            book: Ref<Book>,
            price: Price,
            $(#[column(native)] native_price: $price,)?
        }
    };
}
quotes!(Portable);
quotes!(Both, Option<Price>);
quotes!(Native, Price);

#[derive(Clone, Copy)]
pub enum Stage {
    Portable,
    Both,
    Native,
}

impl Stage {
    pub fn app(self) -> App {
        let app = with_acquisitions();
        let app = match self {
            Self::Portable => app.model::<Portable>(),
            Self::Both => app.model::<Both>(),
            Self::Native => app.model::<Native>(),
        };
        app.route(
            Route::post(
                "library.quote",
                "/api/staff/books/{id}/quotes/",
                Form::new().field(Input::decimal::<18, 4>("price").required()),
                receipt,
                move |ctx| self.record(ctx),
            )
            .created(),
        )
        .route(Route::get(
            "library.quoted_price",
            "/api/staff/quotes/{id}/",
            receipt,
            move |ctx| self.read(ctx),
        ))
    }

    async fn record(self, mut ctx: Context) -> Result<Response> {
        let data = ctx.input_document()?;
        let price: Price = data.as_value()["price"]
            .as_str()
            .ok_or(Error::Invalid("price"))?
            .parse()?;
        let book = ctx.path_key::<Book>("id")?;
        let mut cmd = ctx.command().await?;
        if !librarian(cmd.actor()) {
            return Err(Error::Forbidden);
        }
        Book::require_visible(&mut cmd, book, Filter::all()).await?;
        let book = Ref::new(book);
        let id = match self {
            Self::Portable => {
                save(
                    &mut cmd,
                    vec![Portable::BOOK.set(book), Portable::PRICE.set(price)],
                )
                .await?
            }
            Self::Both => {
                save(
                    &mut cmd,
                    vec![
                        Both::BOOK.set(book),
                        Both::PRICE.set(price),
                        Both::NATIVE_PRICE.set(Some(price)),
                    ],
                )
                .await?
            }
            Self::Native => {
                save(
                    &mut cmd,
                    vec![
                        Native::BOOK.set(book),
                        Native::PRICE.set(price),
                        Native::NATIVE_PRICE.set(price),
                    ],
                )
                .await?
            }
        };
        cmd.commit().await?;
        Response::json(201, json!({"id":id,"price":price}))
    }

    async fn read(self, ctx: Context) -> Result<Response> {
        let mut tx = ctx.snapshot().await?;
        if !librarian(tx.actor()) {
            return Err(Error::Forbidden);
        }
        let (id, price) = match self {
            Self::Portable => {
                let q = tx
                    .get(&Portable::query(), ctx.path_key::<Portable>("id")?)
                    .await?;
                (q.id.to_string(), q.price)
            }
            Self::Both => {
                let q = tx.get(&Both::query(), ctx.path_key::<Both>("id")?).await?;
                (q.id.to_string(), q.price)
            }
            Self::Native => {
                let q = tx
                    .get(&Native::query(), ctx.path_key::<Native>("id")?)
                    .await?;
                (q.id.to_string(), q.native_price)
            }
        };
        tx.commit().await?;
        ctx.json(json!({"id":id,"price":price}))
    }
}

async fn save<M: Model<Id = Key<M>>>(
    cmd: &mut Command,
    values: Vec<Assignment<M>>,
) -> Result<String> {
    let id = cmd.insert(values).await?.id();
    cmd.record(id, "quote", &["book", "price"], 1, false)
        .await?;
    Ok(id.to_string())
}

fn receipt() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["id","price"],
        "properties":{"id":{"type":"string","pattern":"^[1-9][0-9]*$"},
                      "price":{"type":"string","pattern":"^-?[0-9]+[.][0-9]{4}$"}}})
}

pub fn copy_prices() -> Backfill {
    Backfill::copy::<Both>("price", "native_price")
}

pub fn require_prices() -> Upgrade {
    Upgrade::nullability::<Native>("native_price")
}
