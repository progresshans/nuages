//! An FK can keep the symbol of a column that has since been renamed.
//! Reusing the old field must leave the first relationship intact.
use super::{Hall, Migrations, Upgrade, Venue};
use crate::{
    Error, Result,
    data::{Key, Model, Ref},
    db::{self, Dialect, Pool},
};

#[derive(Model)]
#[model(name = "live.Route", table = "fk_route")]
struct Route {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    venue: Option<Ref<Venue>>,
}

macro_rules! renamed {
    ($model:ident, $($other:tt)*) => {
        #[derive(Model)]
        #[model(name = "live.Route", table = "fk_route")]
        struct $model {
            id: Key<Self>,
            #[column(on_delete=Restrict)]
            original: Option<Ref<Venue>>,
            $($other)*
        }
    };
}
renamed!(Moved,);
renamed!(WithHall, #[column(on_delete=Restrict)] venue: Option<Ref<Hall>>);
renamed!(Detached, venue_id: Option<i64>);
renamed!(WithVenue, #[column(on_delete=Restrict)] venue: Option<Ref<Venue>>);

async fn restricted(pool: &Pool, sql: &'static str) {
    assert!(
        matches!(
            db::query(sql).execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ),
        "{sql}"
    );
}

pub(super) async fn exercise(pool: &Pool, base: &Migrations) -> Result<Migrations> {
    let history = || Migrations {
        path: base.path.clone(),
        modules: base.modules.clone(),
        models: base.models.clone(),
    };
    let initial = history().model::<Route>();
    initial.make()?;
    pool.migrate(&initial, "apply").await?;
    db::query("INSERT INTO fk_venue(seats) VALUES (60),(70)")
        .execute(pool)
        .await?;
    let copy = if pool.dialect() == Dialect::Postgres {
        "INSERT INTO fk_hall(id,seats) OVERRIDING SYSTEM VALUE SELECT id,70 FROM fk_venue WHERE seats=70"
    } else {
        "INSERT INTO fk_hall(id,seats) SELECT id,70 FROM fk_venue WHERE seats=70"
    };
    db::query(copy).execute(pool).await?;
    db::query("INSERT INTO fk_route(venue_id) SELECT id FROM fk_venue WHERE seats=60")
        .execute(pool)
        .await?;

    let moved = history().model::<Moved>();
    moved.make_with(&[Upgrade::rename::<Moved>("venue", "original")])?;
    let hall = history().model::<WithHall>();
    hall.make()?;
    pool.migrate(&hall, "apply").await?;
    db::query("UPDATE fk_route SET venue_id=(SELECT id FROM fk_hall)")
        .execute(pool)
        .await?;
    let original = "DELETE FROM fk_venue WHERE seats=60";
    restricted(pool, original).await;
    restricted(pool, "DELETE FROM fk_hall").await;

    // Drop only the newly allocated symbol, reuse the column as an
    // ordinary integer and reattach it to the second existing venue.
    let raw = history().model::<Detached>();
    raw.make_with(&[Upgrade::foreign_key::<Detached>("venue_id")])?;
    pool.migrate(&raw, "apply").await?;
    db::query("DELETE FROM fk_hall").execute(pool).await?;
    restricted(pool, original).await;
    let venue = history().model::<WithVenue>();
    venue.make_with(&[Upgrade::foreign_key::<WithVenue>("venue_id")])?;
    pool.migrate(&venue, "apply").await?;
    restricted(pool, "DELETE FROM fk_venue WHERE seats=70").await;

    // A subsequent retarget must drop the alternate symbol again.
    db::query(copy).execute(pool).await?;
    hall.make_with(&[Upgrade::foreign_key::<WithHall>("venue_id")])?;
    pool.migrate(&hall, "apply").await?;
    pool.migrate(&hall, "check").await?;
    db::query("DELETE FROM fk_venue WHERE seats=70")
        .execute(pool)
        .await?;
    restricted(pool, original).await;
    restricted(pool, "DELETE FROM fk_hall").await;
    let seats: (i64, i64) = db::query_as(
        "SELECT v.seats,h.seats FROM fk_route r JOIN fk_venue v ON v.id=r.original_id
         JOIN fk_hall h ON h.id=r.venue_id",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(seats, (60, 70));
    Ok(hall)
}
