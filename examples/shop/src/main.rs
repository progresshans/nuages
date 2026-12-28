use nuages::prelude::*;

fn main() -> Result<()> {
    shop_app::delivery::from_env(shop_app::app())?.run()
}
