//! A public catalog and a staff desk for a single shop.
mod demand;
mod inventory;
mod purchasing;
mod restock;
mod shelves;
mod stock_check;

use nuages::prelude::*;

fn manager(actor: &Actor) -> bool {
    actor.is_staff() && actor.can("supply.manage")
}

fn managers_only<M>(actor: Option<&Actor>) -> Filter<M> {
    if actor.is_some_and(manager) {
        Filter::all()
    } else {
        Filter::none()
    }
}

/// Share only the authorized stock report across requests. An app using a
/// different store can pass it here without changing the report handler.
#[cfg(feature = "report-cache")]
pub fn cached_app(cache: Cache) -> App {
    with_desk(build(true))
        .cache(cache)
        .invalidate_cache_on::<inventory::Product>(restock::REPORT)
        .invalidate_cache_on::<purchasing::Purchase>(restock::REPORT)
}

/// The installed Supply executable and its upgrade fixtures must agree on
/// every storage module, including optional report-cache generations.
pub fn configured_app() -> Result<App> {
    #[cfg(feature = "report-cache")]
    let app = cached_app(Cache::memory("supply-dev", 128)?);
    #[cfg(not(feature = "report-cache"))]
    let app = app();
    Ok(app)
}

pub fn app() -> App {
    with_desk(without_desk())
}

fn with_desk(app: App) -> App {
    #[cfg(feature = "french")]
    let app = app.locale(desk_kit::french_locale());
    desk_kit::install(app)
}

/// Inventory and purchasing before optional staff modules are installed.
pub fn without_desk() -> App {
    build(false)
}

fn build(share_report: bool) -> App {
    let app = App::new("Supply")
        .admin_site("/admin/")
        .accounts(Accounts::username().signup().password_confirmation())
        .mount(inventory::catalog())
        .mount(inventory::names())
        .mount(inventory::stock())
        .mount(purchasing::orders())
        .route(stock_check::route())
        .template("admin.html", include_str!("admin.html"))
        .template("restock.html", include_str!("restock.html"))
        .template("demand.html", include_str!("demand.html"))
        .route(
            Route::page("supply.restock", "/staff/", move |ctx| {
                restock::desk(ctx, share_report)
            })
            .paged(),
        );
    shelves::register(inventory::movements::register(app))
}
