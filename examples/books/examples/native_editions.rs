//! A librarian reviews an external catalog. The read-only mapping is
//! local to this command. It never becomes a managed Books resource.
use nuages::{Project, data::NativeRead, prelude::*};
use serde_json::json;

type Price = Decimal<18, 4>;

#[derive(Model)]
#[model(name = "legacy.Edition", table = "legacy_native_editions", index(code))]
struct Edition {
    id: Key<Self>,
    #[column(max_len = 24)]
    code: String,
    active: bool,
    issued_on: Date,
    reading_time: LocalTime,
    received_at: UtcDateTime,
    returned_at: Option<UtcDateTime>,
    amount: Price,
    payload: Option<JsonDocument>,
}

fn editions(project: &Project) -> NativeRead<'_, Edition> {
    let e = Edition::cols();
    project
        .existing()
        .native_partial::<Edition>()
        .column(e.active)
        .column(e.issued_on)
        .column(e.reading_time)
        .column(e.received_at)
        // The catalog owner records UTC in the zone-free return column.
        .assume_utc(e.returned_at)
        .column(e.amount)
        .column(e.payload)
}

#[tokio::main]
async fn main() -> Result<()> {
    let url = std::env::var("DATABASE_URL").map_err(|_| Error::Invalid("DATABASE_URL required"))?;
    let project = books_app::app().database_url(&url).project(".")?;
    let mut args = std::env::args().skip(1);
    let minimum = args.next().as_deref().unwrap_or("0").parse::<Price>()?;
    let page = args
        .next()
        .as_deref()
        .unwrap_or("1")
        .parse::<u32>()
        .ok()
        .filter(|&n| n != 0)
        .ok_or(Error::Invalid("page"))?;
    let explain = match (args.next().as_deref(), args.next()) {
        (Some("--explain"), None) => true,
        (None, None) => false,
        _ => {
            return Err(Error::Invalid(
                "native_editions [minimum] [page] [--explain]",
            ));
        }
    };
    let mapping = editions(&project);
    let query = Edition::filter(|e| e.active & e.amount.gte(minimum)).order_by(|e| e.code.asc());
    if explain {
        let plan = mapping.explain_page(&query, page, 20).await?;
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    let rows = mapping.page(&query, page, 20).await?;
    let output = rows.map(|row| {
        // Preserve the distinction without printing the entire external document.
        let metadata = match row.payload {
            None => "sql_null",
            Some(doc) if doc.as_value().is_null() => "json_null",
            Some(_) => "present",
        };
        json!({
            "id": row.id,
            "code": row.code,
            "issued_on": row.issued_on,
            "reading_time": row.reading_time,
            "received_at": row.received_at,
            "returned_at": row.returned_at,
            "amount": row.amount.to_string(),
            "metadata": metadata
        })
    });
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
