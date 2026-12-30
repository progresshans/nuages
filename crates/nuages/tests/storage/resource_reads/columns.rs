use cloud::data::{Column, Entity, Key, Model, Page, Ref};
use nuages as cloud;

mod catalog {
    use super::*;

    #[derive(Model)]
    #[model(name = "catalog.Folder", table = "catalog_folder", crate = "cloud")]
    #[schema(fields(id, title))]
    pub struct Folder {
        id: Key<Self>,
        title: String,
        #[column(on_delete = Restrict)]
        parent: Option<Ref<Self>>,
        #[column(private)]
        internal: bool,
    }
}

#[test]
fn named_columns_share_typed_handles_without_changing_exposure() {
    use catalog::Folder;
    let f = Folder::cols();
    assert!(std::ptr::eq(f, Folder::cols()));
    let _: Column<Folder, Key<Folder>> = f.id;
    let _: Column<Folder, Option<Ref<Folder>>> = f.parent;
    assert_eq!(f.parent.field(), Folder::PARENT.field());
    assert_eq!(f.parent.field().column, "parent_id");
    assert_eq!(f.internal.field(), Folder::INTERNAL.field());
    assert!(!f.internal.field().readable);
    assert_eq!(Folder::COLUMNS, &["id", "title"]);
    let _ = Folder::query()
        .filter_expr(f.parent.is_null() & Folder::TITLE.contains("design"))
        .order_by_expr(f.title.asc());
}

#[derive(Model)]
#[model(name = "catalog.Grid", table = "catalog_grid", crate = "cloud")]
struct Grid {
    id: Key<Self>,
    cols: i64,
}

impl Grid {
    fn cols() -> usize {
        12
    }
}

#[test]
fn existing_application_methods_and_fields_can_share_the_name() {
    assert_eq!(Grid::cols(), 12);
    let g = <Grid as Model>::cols();
    assert_eq!(g.cols.field(), Grid::COLS.field());
}

#[test]
fn metadata_construction_defaults_to_storage_only_while_derived_fields_keep_their_rules() {
    use cloud::data::{Field, Kind, OnDelete};
    const MANUAL: Field = Field::new("title", "book_title", Kind::Text);
    assert_eq!(
        (MANUAL.name, MANUAL.column, MANUAL.label),
        ("title", "book_title", "title")
    );
    assert!(!MANUAL.readable && !MANUAL.create && !MANUAL.update);
    let title = catalog::Folder::TITLE.field();
    assert!(title.readable && title.create && title.update);
    let parent = catalog::Folder::PARENT.field();
    assert!(parent.nullable && !parent.readable);
    assert_eq!(parent.on_delete, Some(OnDelete::Restrict));
    assert_eq!(parent.target, Some("catalog_folder"));
}

#[test]
fn shorthand_uses_the_declared_model_even_after_an_import_alias() {
    use catalog::Folder as __NuagesValue;
    macro_rules! card {
        ($source:ident) => {
            cloud::data::projection! {
                #[derive(serde::Serialize)]
                Card for $source {
                    id, title as label,
                    #[cfg_attr(true, cfg(false))]
                    disabled_column,
                }
            }
        };
    }
    card!(__NuagesValue);
    let card = Card {
        id: Key::<__NuagesValue>::new(7).unwrap(),
        label: "Plans".into(),
    };
    assert_eq!(
        serde_json::to_value(&card).unwrap(),
        serde_json::json!({"id":"7","label":"Plans"})
    );
    let labels = vec![card]
        .into_iter()
        .map(|item| item.label)
        .collect::<Vec<_>>();
    assert_eq!(labels, ["Plans"]);
}

// A public model can use a domain type private to the model crate.
#[derive(cloud::data::ModelField, Debug, PartialEq)]
pub(crate) struct Units(i64);

#[derive(Model)]
#[model(name = "catalog.Stock", table = "catalog_stock", crate = "cloud")]
pub struct Stock {
    id: cloud::UuidKey<Self>,
    amount: Option<Units>,
}

cloud::data::projection!(StockCard for Stock { id, amount as available });

#[test]
fn inferred_slots_preserve_uuid_nullable_and_domain_types() {
    let id = cloud::UuidKey::<Stock>::new_v4().unwrap();
    let card = StockCard {
        id,
        available: Some(Units(3)),
    };
    assert_eq!(card.id, id);
    let page = Page {
        items: vec![card],
        page: 1,
        has_next: false,
    };
    let units = page
        .try_map(|card| card.available.ok_or("missing units"))
        .unwrap();
    assert_eq!(units.items, [Units(3)]);
}

#[cfg(feature = "dto")]
#[test]
fn response_projection_uses_model_codecs_and_requires_nullable_members() -> cloud::Result<()> {
    use cloud::{Decimal, JsonDocument, data::ReadSchema, dto};
    use serde_json::json;

    #[derive(Model)]
    #[model(name = "catalog.Line", table = "catalog_line", crate = "cloud")]
    #[schema(fields(id, units, price, note, extra, internal))]
    struct Line {
        id: Key<Self>,
        units: Option<Units>,
        price: Decimal<18, 2>,
        note: Option<String>,
        extra: Option<JsonDocument>,
        internal: bool,
    }

    cloud::data::projection! {
        #[projection(read, dto)]
        Card for Line { id, units, price, note, extra }
    }
    // A DTO-only declaration can be used for a custom route without
    // opting it into a resource's read schema.
    cloud::data::projection! {
        #[projection(dto)]
        Price for Line { price }
    }

    let price = Decimal::<18, 2>::from_scaled(1230)?;
    let id = Key::<Line>::new(9_007_199_254_740_993)?;
    let mut row = Card {
        id,
        units: Some(Units(i64::MIN)),
        price,
        note: None,
        extra: Some(JsonDocument::from_value(json!(null))?),
    };
    assert_eq!(
        serde_json::to_value(&row).unwrap(),
        json!({
            "id":"9007199254740993", "units":"-9223372036854775808",
            "price":"12.30", "note":null, "extra":{"value":null}
        })
    );
    row.units = None;
    row.extra = None;
    let wire = serde_json::to_value(&row).unwrap();
    assert_eq!(wire.get("units"), Some(&json!(null)));
    assert_eq!(wire.get("extra"), Some(&json!(null)));
    assert_eq!(
        serde_json::to_value(Price { price }).unwrap(),
        json!({"price":"12.30"})
    );

    let schema = dto::response::<Card>();
    assert_eq!(Card::FIELDS, ["id", "units", "price", "note", "extra"]);
    assert_eq!(schema["required"], json!(Card::FIELDS));
    assert_eq!(schema["additionalProperties"], false);
    let fields = &schema["properties"];
    assert_eq!(fields["units"]["type"], json!(["string", "null"]));
    assert_eq!(fields["units"]["format"], "int64-decimal");
    assert_eq!(fields["price"]["x-scale"], 2);
    assert_eq!(fields["note"]["type"], json!(["string", "null"]));
    assert_eq!(fields["extra"]["type"], json!(["object", "null"]));
    assert!(fields.get("internal").is_none());
    Ok(())
}

#[cfg(all(feature = "dto", feature = "sqlite"))]
#[tokio::test]
async fn dto_names_and_display_types_match_the_serialized_projection() -> cloud::Result<()> {
    use cloud::{App, data::QueryView, dto};
    use serde_json::json;

    #[derive(Model)]
    #[model(name = "catalog.Offer", table = "catalog_offer", crate = "cloud")]
    #[schema(fields(id, price, available, note))]
    struct Offer {
        id: Key<Self>,
        price: i64,
        available: bool,
        note: Option<String>,
    }

    cloud::data::projection! {
        #[projection(dto)]
        Card for Offer {
            price as amount,
            #[from_query(display)] available as status,
            #[from_query(column = note)] description,
        }
    }

    let app = App::new("Offers").model::<Offer>().test().await?;
    let row = app
        .scope(async {
            let offer = Offer::create([
                Offer::PRICE.set(i64::MAX),
                Offer::AVAILABLE.set(false),
                Offer::NOTE.set(None),
            ])
            .await?;
            Card::get(offer.id).await
        })
        .await?;
    assert_eq!(
        serde_json::to_value(&row).unwrap(),
        json!({"amount": i64::MAX.to_string(), "status": "false", "description": null})
    );
    let schema = dto::response::<Card>();
    assert_eq!(
        schema["required"],
        json!(["amount", "status", "description"])
    );
    let fields = &schema["properties"];
    assert_eq!(fields.as_object().unwrap().len(), 3);
    assert_eq!(fields["amount"]["format"], "int64-decimal");
    assert_eq!(fields["status"], json!({"type": "string"}));
    assert_eq!(fields["description"]["type"], json!(["string", "null"]));
    Ok(())
}
