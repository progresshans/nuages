//! Parts kept at the repair desk. Only trusted local operators can receive
//! stock and reserve it for a job. No ticket or owner data enters the ledger.
use nuages::prelude::*;
use serde_json::{Value, json};

#[derive(Model)]
#[model(name = "supplies.Part", table = "supplies_part")]
struct Part {
    id: Key<Self>,
    #[column(unique, max_len = 40)]
    code: String,
    #[column(min = 0)]
    stock: i64,
    version: Revision,
}

#[derive(Model)]
#[model(
    name = "supplies.Reservation",
    table = "supplies_reservation",
    index(part)
)]
struct Reservation {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    part: Ref<Part>,
    #[column(unique, max_len = 64)]
    reference: String,
    #[column(min = 1)]
    quantity: i64,
}

fn identifier(field: &Field, raw: &str) -> Result<String> {
    field.validate_text(raw)?;
    if !raw
        .split('-')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err(Error::Invalid(
            "expected a hyphen-separated part or job code",
        ));
    }
    Ok(raw.to_ascii_uppercase())
}

fn quantity(raw: &str) -> Result<i64> {
    Reservation::QUANTITY
        .parse_integer(raw)
        .map_err(|_| Error::Invalid("positive quantity"))
}

fn part(raw: &str) -> Result<String> {
    identifier(Part::CODE.field(), raw)
}

async fn summary(part: Part, replayed: bool) -> Result<Value> {
    let (count, reserved) = Reservation::filter(|r| r.part.belongs_to(part.id))
        .aggregate((Reservation::ID.count(), Reservation::QUANTITY.sum()))
        .await?;
    Ok(json!({
        "code": part.code,
        "stock": part.stock.to_string(),
        "reserved": reserved.unwrap_or(0).to_string(),
        "reservations": count.to_string(),
        "replayed": replayed,
    }))
}

#[atomic]
async fn add(code: String, amount: i64) -> Result<Value> {
    let part = match Part::filter(|p| p.code.eq(code.clone())).first().await? {
        Some(part) => {
            let next = part
                .stock
                .checked_add(amount)
                .ok_or(Error::Conflict("stock_overflow"))?;
            Part::update(part.id, Some(part.version), [Part::STOCK.set(next)]).await?
        }
        None => Part::create([Part::CODE.set(code), Part::STOCK.set(amount)]).await?,
    };
    summary(part, false).await
}

#[atomic]
async fn reserve(code: String, amount: i64, reference: String) -> Result<Value> {
    let part = Part::filter(|p| p.code.eq(code)).one().await?;
    // A unique-key error aborts a PostgreSQL statement. Contain it inside
    // a savepoint before comparing a replay on the same connection.
    let receipt = atomic(Reservation::create([
        Reservation::PART.set(Ref::new(part.id)),
        Reservation::QUANTITY.set(amount),
        Reservation::REFERENCE.set(reference.clone()),
    ]))
    .await;
    match receipt {
        Err(Error::Duplicate) => {
            let previous = Reservation::filter(|r| r.reference.eq(reference))
                .one()
                .await?;
            if previous.part.id() != part.id || previous.quantity != amount {
                return Err(Error::Conflict("reservation_mismatch"));
            }
            return summary(Part::get(part.id).await?, true).await;
        }
        other => {
            other?;
        }
    }
    // Both a shortage and a conflicting revision roll the receipt back,
    // even though the inner savepoint has already succeeded.
    if part.stock < amount {
        return Err(Error::Conflict("insufficient_stock"));
    }
    let updated = Part::update(
        part.id,
        Some(part.version),
        [Part::STOCK.set(part.stock - amount)],
    )
    .await?;
    summary(updated, false).await
}

pub(super) fn install(app: App) -> App {
    app.model::<Part>()
        .model::<Reservation>()
        .management(
            "supplies.add",
            &["code", "quantity"],
            "Receive parts at the repair desk",
            async |_, args| {
                let report = add(part(args[0])?, quantity(args[1])?).await?;
                println!("{report}");
                Ok(())
            },
        )
        .management(
            "supplies.reserve",
            &["code", "quantity", "reference"],
            "Reserve parts once for a job reference",
            async |_, args| {
                let job = identifier(Reservation::REFERENCE.field(), args[2])?;
                let report = reserve(part(args[0])?, quantity(args[1])?, job).await?;
                println!("{report}");
                Ok(())
            },
        )
        .management(
            "supplies.status",
            &["code"],
            "Show available and reserved units for one part",
            async |app, args| {
                let code = part(args[0])?;
                let report = app
                    .snapshot()
                    .await?
                    .run(async {
                        let item = Part::filter(|p| p.code.eq(code)).one().await?;
                        summary(item, false).await
                    })
                    .await?;
                println!("{report}");
                Ok(())
            },
        )
}
