use nuages::{Client, data::assert_queries, prelude::*};
use shop_app::{
    catalog::{NamedRef, ProductView, cart},
    models::*,
};

use super::{Fixture, product};

pub(super) async fn check(
    app: &Application,
    fixture: &Fixture,
    buyer: &mut Client,
    peer: &mut Client,
) -> Result<(Key<Organization>, Key<Product>)> {
    let mut tx = app.transaction().await?;
    // No implicit global access, even through a related subquery.
    let all = QuerySet::<Product>::new(Filter::all());
    assert!(matches!(
        assert_queries(0, all.page_as::<ProductView>(&mut tx, 1, 20)).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(tx.all(&all).await, Err(Error::Forbidden)));
    let with_products = Organization::filter(|o| o.products.exists());
    assert!(matches!(
        tx.count(&with_products).await,
        Err(Error::Forbidden)
    ));
    let foreign_org = tx
        .insert::<Organization>(vec![
            Organization::SLUG.set("annex".parse()?),
            Organization::NAME.set("Annex".into()),
        ])
        .await?
        .id;
    tx.scope(foreign_org)?;
    tx.insert::<Membership>(vec![
        Membership::USER.set(Ref::new(fixture.peer)),
        Membership::CAN_ORDER.set(true),
    ])
    .await?;
    let category = tx
        .insert::<Category>(vec![Category::NAME.set("Notebooks".into())])
        .await?;
    let tag = tx
        .insert::<Tag>(vec![Tag::NAME.set("Stationery".into())])
        .await?;
    let outside = tx
        .insert::<Product>(product("NOTE-A5", 2, 9_007_199_254_740_993, "KRW"))
        .await?;
    tx.commit().await?;

    let mut tx = fixture.tx(app).await?;
    assert!(matches!(tx.scope(foreign_org), Err(Error::Forbidden)));
    // The path uses the same typed links as catalog editing and projection.
    // Each step is scoped, including the link and tag with a repeated name.
    let demo = "demo".parse::<Slug>()?;
    let stationery = Product::filter(|p| {
        p.category.organization.slug.eq(demo) & p.tags.name.eq("Stationery") & p.tags.count().gte(2)
    });
    assert_eq!(
        assert_queries(1, tx.keys(&stationery)).await?,
        [fixture.notebook]
    );
    let sellers =
        Organization::filter(|o| o.products.any(|p| p.category.is_null() & p.tags.exists()));
    assert_eq!(assert_queries(1, tx.keys(&sellers)).await?, [fixture.org]);
    let both =
        Product::filter(|p| p.tags.name.eq("Stationery")).filter(|p| p.tags.name.eq("Paper"));
    assert_eq!(assert_queries(1, tx.keys(&both)).await?, [fixture.notebook]);
    let broad = QuerySet::new(Product::ID.eq(outside.id).or(Filter::all()));
    assert_eq!(tx.count(&broad).await?, 2);
    assert!(matches!(
        tx.get(&broad, outside.id).await,
        Err(Error::NotFound)
    ));
    let mut wrong_scope = product("OTHER", 1, 1, "KRW");
    wrong_scope.push(Product::ORGANIZATION.set(Ref::new(foreign_org)));
    assert!(matches!(
        tx.insert::<Product>(wrong_scope).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.insert::<Product>(product("NOTE-A5", 2, 1, "KRW")).await,
        Err(Error::Duplicate)
    ));
    tx.rollback().await?;

    // A single membership, the two visible products joined to their
    // categories, and their three tag links. Repeated IDs add no SQL rows.
    let lines = [fixture.pen, outside.id, fixture.notebook, fixture.notebook];
    let factor = "1.000000000001".parse()?;
    let preview = shop_app::catalog::preview_prices(
        app.snapshot_for(fixture.buyer).await?,
        fixture.org,
        &lines,
        factor,
    )
    .await?;
    assert_eq!(
        preview[0].as_ref().unwrap().adjusted_minor.to_string(),
        "1200.000000001200"
    );
    assert!(preview[1].is_none());
    for quote in &preview[2..] {
        let quote = quote.as_ref().unwrap();
        assert_eq!(quote.currency, "KRW");
        assert_eq!(quote.adjusted_minor.to_string(), "4800.000000004800");
    }
    let cmd = app.snapshot_for(fixture.buyer).await?;
    let (cards, stats) = nuages::data::measure_queries(cart(cmd, fixture.org, &lines)).await;
    let cards = cards?;
    assert_eq!((stats.fetches, stats.rows_returned), (3, 6));
    assert!(cards[0].as_ref().unwrap().category.is_none());
    assert!(cards[1].is_none());
    for item in &cards[2..] {
        let card = item.as_ref().unwrap();
        assert_eq!(card.id, fixture.notebook);
        assert_eq!(card.category.as_ref().unwrap().name, "Notebooks");
        assert_eq!(card.tags.len(), 2);
    }

    // The first tag selects the notebook, but loading returns all its tags.
    // The lookahead product is excluded from the collection batch.
    let mut catalog = app.snapshot().await?;
    catalog.scope(fixture.org)?;
    catalog
        .run(async {
            // A client that expands a row on demand can load a single
            // related scalar without widening its organization's view.
            let peers = Product::filter(|p| p.id.is_in([fixture.notebook, fixture.pen]))
                .fetch_mode(FetchMode::Peers)
                .order_by(|p| p.id.asc())
                .limit(2)
                .await?;
            assert_eq!(peers.len(), 2);
            let first = peers.iter().find(|p| p.id == fixture.notebook).unwrap();
            let second = peers.iter().find(|p| p.id == fixture.pen).unwrap();
            let slug = assert_queries(1, first.load(|p| p.category.organization.slug)).await?;
            assert_eq!(slug.as_deref(), Some("demo"));
            assert_eq!(
                assert_queries(0, second.load(|p| p.category.organization.slug)).await?,
                None
            );

            let products = Product::filter(|p| p.tags.name.eq("Stationery"))
                .with(|p| p.category.organization)
                .prefetch(|p| (p.organization, p.tags));
            let page = assert_queries(3, products.page((1, 1))).await?;
            assert!(page.has_next);
            let notebook = &page.items[0];
            assert_eq!(notebook.id, fixture.notebook);
            assert_eq!(notebook.organization.id, fixture.org);
            assert_eq!(
                notebook
                    .category
                    .as_ref()
                    .unwrap()
                    .organization
                    .slug
                    .as_str(),
                "demo"
            );
            assert_eq!(
                notebook
                    .tags
                    .iter()
                    .map(|tag| tag.name.as_str())
                    .collect::<Vec<_>>(),
                ["Stationery", "Paper"]
            );
            let pen = products.get(fixture.pen).await?;
            assert!(pen.category.is_none());
            assert_eq!(pen.tags.len(), 1);

            // Both declarations reuse the public card from the app crate.
            let tags = Tag::select::<NamedRef>()
                .order_by(|tag| tag.name.asc())
                .limit(1);
            let labels = Product::with(|p| p.category.query(Category::select::<NamedRef>()))
                .prefetch(|p| p.tags.query(tags));
            let item = assert_queries(2, labels.get(fixture.notebook)).await?;
            assert_eq!(item.category.as_ref().unwrap().name, "Notebooks");
            assert_eq!(item.tags.len(), 1);
            assert_eq!(item.tags[0].name, "Paper");
            assert_eq!(item.tags[0].id, notebook.tags[1].id.to_string());
            Ok(())
        })
        .await?;

    // The related key exists but belongs to a different organization.
    // Each failure gets a fresh transaction, including on PostgreSQL.
    let mut tx = fixture.tx(app).await?;
    let update = tx
        .update(
            &all,
            fixture.pen,
            None,
            vec![Product::CATEGORY.set(Some(Ref::new(category.id)))],
        )
        .await;
    assert!(matches!(update, Err(Error::Constraint)));
    tx.rollback().await?;
    let mut tx = fixture.tx(app).await?;
    let link = tx
        .insert::<ProductTag>(vec![
            ProductTag::PRODUCT.set(Ref::new(fixture.notebook)),
            ProductTag::TAG.set(Ref::new(tag.id)),
        ])
        .await;
    assert!(matches!(link, Err(Error::Constraint)));
    tx.rollback().await?;

    // Existing targets in another organization behave exactly like missing
    // ones. No visible tag is removed even if the caller catches the error.
    let mut tx = fixture.tx(app).await?;
    let tags = Tag::query();
    let links = tx
        .through(
            &all,
            fixture.notebook,
            ProductTag::PRODUCT,
            ProductTag::TAG,
            &tags,
        )?
        .replace(&[tag.id])
        .await;
    assert!(matches!(links, Err(Error::NotFound)));
    assert!(matches!(tx.commit().await, Err(Error::Storage)));
    let mut tx = fixture.tx(app).await?;
    let links = tx
        .through(
            &all,
            outside.id,
            ProductTag::PRODUCT,
            ProductTag::TAG,
            &tags,
        )?
        .replace(&[])
        .await;
    assert!(matches!(links, Err(Error::NotFound)));
    tx.rollback().await?;

    let ranked = shop_app::catalog::tagged_products(
        app.snapshot_for(fixture.buyer).await?,
        fixture.org,
        1,
        1,
    )
    .await?;
    assert_eq!(
        ranked
            .items
            .iter()
            .map(|row| (row.id, row.tag_count))
            .collect::<Vec<_>>(),
        [(fixture.notebook, 2), (fixture.pen, 1)]
    );
    let filtered = shop_app::catalog::tagged_products(
        app.snapshot_for(fixture.buyer).await?,
        fixture.org,
        2,
        1,
    )
    .await?;
    assert_eq!(filtered.items.len(), 1);
    assert_eq!(filtered.items[0].code, "NOTE-A5");
    let lines = [fixture.pen, outside.id, fixture.notebook, fixture.pen];
    for minimum in [0, 2] {
        let selected = shop_app::catalog::tagged_cart(
            app.snapshot_for(fixture.buyer).await?,
            fixture.org,
            minimum,
            &lines,
        )
        .await?;
        let pen = (minimum <= 1).then_some((fixture.pen, 1));
        assert_eq!(
            selected
                .into_iter()
                .map(|item| item.map(|p| (p.id, p.tag_count)))
                .collect::<Vec<_>>(),
            [pen, None, Some((fixture.notebook, 2)), pen]
        );
    }

    let other_path = format!("/api/organizations/{foreign_org}/products/");
    buyer.get(&other_path).await?.expect_status(404);
    let other = peer.get(&other_path).await?.expect_status(200).json()?;
    assert_eq!(other["items"].as_array().unwrap().len(), 1);
    assert_eq!(other["items"][0]["price_minor"], "9007199254740993");
    let products = format!("/api/organizations/{}/products/", fixture.org);
    buyer
        .get(&format!("{products}{}/", outside.id))
        .await?
        .expect_status(404);
    app.client().get(&products).await?.expect_status(401);

    // Two different labels cannot jointly match one phrase. Even when
    // the category is absent the result stays inside the buyer's scope.
    use shop_app::catalog::search_tag;
    let split = search_tag(
        app.snapshot_for(fixture.buyer).await?,
        fixture.org,
        "station paper",
        false,
        1,
    )
    .await?;
    assert!(split.items.is_empty());
    let uncategorized = search_tag(
        app.snapshot_for(fixture.buyer).await?,
        fixture.org,
        "sta ery",
        true,
        1,
    )
    .await?;
    assert_eq!(uncategorized.items.len(), 1);
    assert_eq!(uncategorized.items[0].id, fixture.pen);

    let mut tx = fixture.tx(app).await?;
    // One more than a page, with two tag links on the first product.
    for index in 0..19 {
        tx.insert::<Product>(product(&format!("PAGE-{index}"), 1, 10, "KRW"))
            .await?;
    }
    // One ordered product/category read and one batch of tags, independent
    // of the number of products on this page. The other org stays hidden.
    let named = assert_queries(2, all.page_as::<ProductView>(&mut tx, 1, 20)).await?;
    assert!(named.has_next);
    assert!(named.items[2].category.is_none() && named.items[2].tags.is_empty());
    tx.commit().await?;
    // A custom response must not expose the model to generated CRUD or
    // narrow the storage paths used above for organization-scoped lookups.
    assert!(
        Product::FIELDS
            .iter()
            .all(|f| !f.readable && !f.create && !f.update)
    );
    let schema = nuages::dto::response::<ProductView>();
    let spec = buyer
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let contract = &spec["paths"]["/api/organizations/{org}/products/"]["get"]["responses"]["200"]
        ["content"]["application/json"]["schema"]["properties"]["items"]["items"];
    assert_eq!(contract["properties"], schema["properties"]);
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(
        schema["properties"]["stock"]["pattern"],
        "^(0|[1-9][0-9]*)$"
    );
    assert_eq!(schema["properties"]["tags"]["type"], "array");
    assert_eq!(
        schema["properties"]["tags"]["items"]["properties"]["name"]["type"],
        "string"
    );
    assert!(schema["properties"].get("organization").is_none());
    let page = buyer.get(&products).await?.expect_status(200).json()?;
    let items = page["items"].as_array().unwrap();
    assert_eq!(page["items"], serde_json::to_value(named.items)?);
    assert_eq!(items.len(), 20);
    assert_eq!(page["has_next"], true);
    assert_eq!(items[0]["id"], fixture.notebook.to_string());
    assert_eq!(items[0]["category"]["name"], "Notebooks");
    assert_eq!(items[0]["tags"].as_array().unwrap().len(), 2);
    assert_eq!(items[0]["tags"][0]["name"], "Stationery");
    assert_eq!(items[0]["tags"][1]["name"], "Paper");
    assert_ne!(items[0]["tags"][0]["id"], tag.id.to_string());
    assert_eq!(items[1]["id"], fixture.pen.to_string());
    assert!(items[1]["category"].is_null());
    assert_eq!(items[1]["tags"].as_array().unwrap().len(), 1);
    assert_eq!(items[1]["tags"][0], items[0]["tags"][0]);
    let last = buyer
        .get(&format!("{products}?page=2"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(last["has_next"], false);
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert!(
        !items
            .iter()
            .any(|item| item["id"] == last["items"][0]["id"])
    );
    Ok((foreign_org, outside.id))
}
