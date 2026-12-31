use nuages::prelude::*;
use serde_json::json;

type Tickets = u32;
#[derive(Model)]
#[model(name="sales.Lot",table="ticket_lot",check(held <= seats))]
#[schema(fields(id, code, seats, held, delta, tier, limit))]
struct Lot {
    id: Key<Self>,
    #[column(index, db_column = "lot_code")]
    code: String,
    #[column(db_column = "capacity", min = 1)]
    seats: Tickets,
    #[column(default = 0)]
    held: u32,
    #[column(min=-4,max=4)]
    delta: i16,
    tier: Option<u16>,
    limit: i32,
}

impl Policy for Lot {
    const STAFF_PERMISSIONS: bool = true;
}

#[tokio::test]
async fn bounded_numbers_follow_aliases_across_forms_model_queries_and_database_checks()
-> Result<()> {
    let form =
        Form::for_model::<Lot>().fields(|l| (l.code, l.seats, l.held, l.delta, l.tier, l.limit));
    let schema = form.schema()?;
    let fields = &schema["properties"];
    assert_eq!(fields["seats"]["minimum"], 1);
    assert_eq!(fields["seats"]["maximum"], u32::MAX);
    assert_eq!(fields["tier"]["maximum"], u16::MAX);
    assert_eq!(fields["delta"]["minimum"], -4);
    assert_eq!(fields["limit"]["minimum"], i32::MIN);
    let body = json!({"code":"A","seats":u32::MAX,"delta":-4,"tier":null,"limit":i32::MIN});
    let args = form
        .json(&serde_json::to_vec(&body)?)?
        .create_assignments::<Lot>()?;
    let html = form.encoded(b"code=B&seats=42&delta=-2&tier=65535&limit=2147483647")?;
    assert_eq!(html.get("tier"), Some(&json!(65535)));
    for (key, value) in [
        ("limit", json!(2147483648_i64)),
        ("tier", json!(-1)),
        ("delta", json!(5)),
        ("delta", json!("-4")),
        ("seats", json!(4294967296_i64)),
        ("seats", json!(0)),
        ("seats", json!(1.5)),
    ] {
        let mut bad = body.clone();
        bad[key] = value;
        assert!(form.json(&serde_json::to_vec(&bad)?).is_err(), "{bad}");
    }
    let app = App::new("Sales").model::<Lot>().test().await?;
    app.scope(async {
        let lot = Lot::create(args).await?;
        assert_eq!((lot.seats, lot.held, lot.tier), (u32::MAX, 0, None));
        let two = Lot::create(html.create_assignments::<Lot>()?).await?;
        assert_eq!(
            Lot::filter(|l| l.delta.lt(0))
                .aggregate(|l| l.seats.sum())
                .await?,
            Some(i64::from(u32::MAX) + 42)
        );
        assert_eq!(
            Lot::values(|l| (l.code, l.seats, l.limit))
                .get(two.id)
                .await?,
            ("B".into(), 42, i32::MAX)
        );
        let change = Lot::filter(|l| l.id.eq(lot.id));
        assert!(
            atomic(async { change.clone().update_where(|l| l.delta.set(5)).await })
                .await
                .is_err()
        );
        assert!(
            atomic(async {
                change
                    .update_where(|l| l.seats.set_expr(l.seats.expr() + 1))
                    .await
            })
            .await
            .is_err()
        );
        assert_eq!(Lot::get(lot.id).await?.seats, u32::MAX);
        Ok(())
    })
    .await?;
    app.close().await?;
    Ok(())
}
