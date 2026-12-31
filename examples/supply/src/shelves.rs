//! Trusted warehouse operators address a shelf using its physical label.
//! A bin number may repeat in a different warehouse.
use nuages::prelude::*;

#[derive(Model, serde::Serialize)]
#[model(
    name = "supply.Shelf",
    table = "supply_shelf",
    primary_key(warehouse, bin)
)]
struct Shelf {
    #[column(max_len = 32)]
    warehouse: String,
    #[column(min = 1)]
    bin: i32,
    #[column(max_len = 80, validate = readable_label)]
    label: String,
}

fn readable_label(label: &str) -> std::result::Result<(), &'static str> {
    if label.trim().is_empty() {
        Err("empty_label")
    } else {
        Ok(())
    }
}

fn key(args: &[&str]) -> Result<(String, i32)> {
    let warehouse = args[0].trim();
    if warehouse.is_empty() {
        return Err(Error::Invalid("warehouse"));
    }
    Ok((
        warehouse.to_owned(),
        args[1].parse().map_err(|_| Error::Invalid("bin"))?,
    ))
}

pub(super) fn register(app: App) -> App {
    app.composite::<Shelf>()
        .management_json(
            "shelf.add",
            &["warehouse", "bin", "label"],
            "Label a new shelf",
            async |_, args| {
                let (warehouse, bin) = key(args)?;
                Shelf::create([
                    Shelf::WAREHOUSE.set(warehouse),
                    Shelf::BIN.set(bin),
                    Shelf::LABEL.set(args[2].to_owned()),
                ])
                .await
            },
        )
        .management_json(
            "shelf.get",
            &["warehouse", "bin"],
            "Find a shelf",
            async |_, args| Shelf::get(key(args)?).await,
        )
        .management_json(
            "shelf.rename",
            &["warehouse", "bin", "label"],
            "Relabel an existing shelf",
            async |_, args| Shelf::update(key(args)?, [Shelf::LABEL.set(args[2].to_owned())]).await,
        )
        .management_json(
            "shelf.remove",
            &["warehouse", "bin"],
            "Retire an empty shelf label",
            async |_, args| Shelf::delete(key(args)?).await,
        )
}
