//! A staff-only predicate can depend on more than one visible column.
//! Search, sorting, paging and list editing must agree on the eligible rows.
use nuages::{Client, prelude::*};
use serde_json::json;

#[derive(Model)]
#[model(name="shelf.Item",table="criteria_item",audit=Required)]
#[schema(fields(id, name, sku, on_hand, target, version))]
struct Item {
    id: Key<Self>,
    name: String,
    sku: String,
    on_hand: Option<i64>,
    target: Option<i64>,
    #[column(private)]
    internal: Option<String>,
    version: Revision,
}

#[derive(Model)]
#[model(name = "shelf.Arrival", table = "criteria_arrival")]
#[schema(fields(id, item))]
struct Arrival {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    item: Ref<Item>,
}

fn manager(actor: &Actor) -> bool {
    actor.can("shelf.manage")
}

impl Policy for Item {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn can_create(actor: &Actor) -> bool {
        manager(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        manager(actor) && action == Action::Edit
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(manager) {
            fields.hide(Self::TARGET);
        }
        fields
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|item, _, mask| {
        if item.name == "Masked" {
            mask.hide(Self::TARGET);
            mask.hide(Self::SKU);
        }
        if item.name.starts_with("Opaque") {
            mask.hide(Self::NAME);
        }
    });
}

fn low() -> Filter<Item> {
    Item::ON_HAND.compare_column(Compare::Lte, Item::TARGET)
}

fn admin() -> Admin<Item> {
    Admin::at("/desk/")
        .column(Item::NAME)
        .column(Item::SKU)
        .column(Item::ON_HAND)
        .column(Item::TARGET)
        .condition("low", "Needs stock", low())
        .condition_if("large", "Bulk stock", Item::ON_HAND.gte(2), manager)
        .search(Item::NAME)
        .search_exact_if(Item::SKU, manager)
        .sortable(Item::TARGET)
        .list_edit(Item::ON_HAND)
}

fn shelf(admin: Admin<Item>) -> Resource<Item> {
    Resource::new()
        .name("shelf.items")
        .api("/items/")
        .order_by_expr(Item::ID.asc())
        .page_size(2)
        .search(Item::SKU)
        .filter_by_as(Item::TARGET, "minimum")
        .admin(admin)
}

#[test]
fn filter_keys_and_predicate_dependencies_are_validated_before_use() -> Result<()> {
    let root = tempfile::tempdir()?;
    for invalid in [
        admin().condition("low", "Duplicate", low()),
        admin().condition("minimum", "Existing", low()),
        admin().condition("sort", "Reserved", low()),
        admin().condition("empty", "Empty", Filter::all()),
        admin().condition("private", "Private", low().or(Item::INTERNAL.is_null())),
        admin().condition(
            "future",
            "Related",
            low().and(Filter::related(Arrival::ITEM, Filter::all())),
        ),
        Admin::at("/desk/")
            .column(Item::ON_HAND)
            .condition("low", "Unselected", low()),
        admin().search_exact_if(Item::NAME, manager),
    ] {
        assert!(matches!(
            App::new("Warehouse")
                .accounts(Accounts::username())
                .mount(shelf(invalid))
                .project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

async fn staff(app: &Application, username: &str, can_manage: bool) -> Result<Client> {
    let pw = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user(username, &pw).await?;
    if can_manage {
        app.auth()?
            .provision_staff(actor.id, "inventory", "shelf.manage")
            .await?;
    } else {
        app.auth()?.set_staff(actor.id, true).await?;
    }
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":username,"password":pw}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn results(client: &mut Client, query: &str, expected: &[i32]) -> Result<String> {
    let page = client
        .get(&format!("/desk/?{query}"))
        .await?
        .expect_status(200);
    let html = page.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
    let ids: Vec<i32> = (1..=6)
        .filter(|id| html.contains(&format!("href=\"/desk/{id}/\"")))
        .collect();
    assert_eq!(ids, expected, "{query}");
    Ok(html)
}

#[tokio::test]
async fn criteria_apply_before_paging_and_selection_without_changing_public_search() -> Result<()> {
    let root = tempfile::tempdir()?;
    let links = Route::get(
        "stock_links",
        "/links/",
        || json!({"type":"string"}),
        |ctx: Context| async move {
            let desk = "shelf.admin_items_list";
            assert!(
                ctx.url_for_query(desk, &[], &[("large", "invalid")])
                    .is_err()
            );
            assert!(
                ctx.url_for_query("shelf.items_list", &[], &[("large", "true")])
                    .is_err()
            );
            ctx.json(ctx.url_for_query(desk, &[], &[("large", "true")])?)
        },
    );
    let project = App::new("Warehouse")
        .accounts(Accounts::username())
        .route(links)
        .mount(shelf(admin()))
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut supervisor = staff(&app, "lead", true).await?;
    let mut reader = staff(&app, "clerk", false).await?;
    for (name, sku, units, threshold) in [
        ("Masked", "K-SECRET", "2", Some("4")),
        ("Tape", "K-ABC", "1", Some("2")),
        ("Filled", "K-B", "7", Some("2")),
        ("Unknown", "K-X", "4", None),
        ("Opaque needle", "open-needle", "8", Some("2")),
        ("Pencil", "K-DEF", "0", Some("1")),
    ] {
        supervisor
            .post_json(
                "/items/",
                json!({"name":name,"sku":sku,"on_hand":units,"target":threshold}),
            )
            .await?
            .expect_status(201);
    }

    let link = supervisor.get("/links/").await?.expect_status(200).json()?;
    assert_eq!(link, "/desk/?large=true");
    reader.get(link.as_str().unwrap()).await?.expect_status(403);
    reader
        .get("/desk/edit-list/?large=true")
        .await?
        .expect_status(403);
    let first = results(&mut supervisor, "large=true", &[1, 3]).await?;
    assert!(first.contains("large=true&page=2"));
    results(&mut supervisor, "large=true&page=2", &[4, 5]).await?;
    // Row one satisfies the SQL condition, but its second operand is hidden.
    // Row four has a NULL operand so neither SQL truth value matches it.
    let low = results(&mut supervisor, "low=true", &[2, 6]).await?;
    assert!(low.contains("Needs stock") && low.contains("Bulk stock"));
    assert!(low.contains("/desk/edit-list/?low=true") && !low.contains("page=2"));
    results(&mut supervisor, "low=false", &[3, 5]).await?;
    results(&mut supervisor, "low=true&sort=target", &[2, 6]).await?;
    results(&mut supervisor, "minimum=2&low=false", &[3, 5]).await?;
    results(&mut supervisor, "q=K-ABC", &[2]).await?;
    results(&mut supervisor, "q=K-A", &[]).await?;
    results(&mut supervisor, "q=k-abc", &[]).await?;
    results(&mut supervisor, "q=K-SECRET", &[]).await?;
    results(&mut supervisor, "q=Mask", &[1]).await?;
    // The hidden name matches the substring, the visible SKU only accepts a full match.
    results(&mut supervisor, "q=needle", &[]).await?;
    results(&mut supervisor, "q=open-needle", &[5]).await?;
    let ordinary = results(&mut reader, "q=ape", &[2]).await?;
    assert!(!ordinary.contains("Needs stock") && !ordinary.contains("Bulk stock"));
    results(&mut reader, "q=K-ABC", &[]).await?;
    for query in ["low=true", "low=", "large=false", "sort=target"] {
        reader
            .get(&format!("/desk/?{query}"))
            .await?
            .expect_status(403);
    }
    for query in ["low=1", "low:blank=null", "low=true&low=false"] {
        supervisor
            .get(&format!("/desk/?{query}"))
            .await?
            .expect_status(400);
    }
    let public = reader
        .get("/items/?q=K-A")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(public["items"][0]["id"], "2");
    reader.get("/items/?low=true").await?.expect_status(400);
    let edit = "/desk/edit-list/?low=true";
    let page = supervisor.get(edit).await?.expect_status(200);
    assert!(page.text()?.contains("row:2:on_hand") && !page.text()?.contains("row:1:on_hand"));
    supervisor
        .post_form(edit, &[("selected", "1:1"), ("row:1:on_hand", "0")])
        .await?
        .expect_status(403);
    supervisor
        .post_form(edit, &[("selected", "2:1"), ("row:2:on_hand", "6")])
        .await?
        .expect_status(303);
    results(&mut supervisor, "low=true", &[6]).await?;
    assert_eq!(app.audit("shelf.items", 1).await?.len(), 1);
    assert_eq!(app.audit("shelf.items", 2).await?.len(), 2);
    app.close().await;
    Ok(())
}
