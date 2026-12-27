//! Run instead of the default Shop binary to enable approval tracking.
fn main() -> nuages::Result<()> {
    shop_app::delivery::from_env(shop_app::with_order_requests())?.run()
}
