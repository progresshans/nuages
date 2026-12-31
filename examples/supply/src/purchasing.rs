use super::{inventory, manager, managers_only};
use nuages::prelude::*;

pub(super) const ORDERS: &str = "purchasing.items";
const APPROVE: Action = Action::named("supply.approve");
const REJECT: Action = Action::named("supply.reject");

#[derive(ModelField, PartialEq)]
pub(super) enum Status {
    #[model_field(value = "pending", label = "대기")]
    Pending,
    #[model_field(value = "approved", label = "승인")]
    Approved,
    #[model_field(value = "rejected", label = "반려")]
    Rejected,
}

#[derive(Model)]
#[model(name = "supply.Purchase", table = "supply_purchase", audit = Required)]
#[schema(fields(
    id,
    product(create_only),
    supplier,
    quantity,
    requester(fields(id, username)),
    status(read_only),
    version
))]
pub(super) struct Purchase {
    id: Key<Self>,
    #[column(label = "상품 ID", on_delete = Restrict)]
    product: Ref<inventory::Product>,
    #[column(label = "공급처", max_len = 120)]
    supplier: String,
    #[column(label = "발주 수량", min = 1)]
    quantity: i64,
    #[column(label = "신청자", from_actor, on_delete = Restrict)]
    requester: Ref<User>,
    #[column(label = "처리 상태", max_len = 16, default = "pending")]
    status: Status,
    version: Revision,
}

impl Policy for Purchase {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        managers_only(actor)
    }

    fn can_create(actor: &Actor) -> bool {
        manager(actor)
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        manager(actor)
            && self.status == Status::Pending
            && matches!(action, Action::Edit | APPROVE | REJECT)
    }

    fn can_admin(actor: &Actor) -> bool {
        manager(actor)
    }

    fn can_view_history(&self, actor: &Actor) -> bool {
        manager(actor)
    }
}

// The stock desk only needs the number. The purchasing download groups the
// same filtered rows on its already authorized staff snapshot.
pub(super) async fn pending_queue<S: ReadScope<Purchase>>(orders: S) -> Result<(i64, S)> {
    let mut queue = orders.filter(|p| p.status.eq(Status::Pending));
    Ok((queue.count().await?, queue))
}

async fn suppliers(view: ListView<Purchase>) -> Result<Response> {
    let (pending, orders) = pending_queue(view.objects()).await?;
    let groups = orders
        .group_by(|p| p.supplier)
        .annotate(|p| (p.quantity.count(), p.quantity.sum()))
        .page(view.page()?)
        .await?;
    let suppliers = groups.map(|(supplier, (orders, units))| {
        serde_json::json!({
            "supplier": supplier,
            "orders": orders.to_string(),
            "units": units.map(|n| n.to_string()),
        })
    });
    Response::json_attachment(
        "pending.json",
        serde_json::json!({"pending":pending.to_string(),"suppliers":suppliers}),
    )
}

pub(super) fn orders() -> Resource<Purchase> {
    // The audit records who decided. An approval does not imply receipt.
    Resource::new()
        .name(ORDERS)
        .api("/api/purchases/")
        .nested(Purchase::PRODUCT, inventory::card())
        .search(Purchase::SUPPLIER)
        .action(APPROVE, "approve", |_| {
            Ok(vec![Purchase::STATUS.set(Status::Approved)])
        })
        .action(REJECT, "reject", |_| {
            Ok(vec![Purchase::STATUS.set(Status::Rejected)])
        })
        .admin(
            Admin::at("/admin/purchases/")
                .group("Supply")
                .label("발주 관리")
                .column(Purchase::PRODUCT)
                .column(Purchase::SUPPLIER)
                .column(Purchase::QUANTITY)
                .column(Purchase::REQUESTER)
                .column(Purchase::STATUS)
                .filter_by(Purchase::STATUS)
                .add_fields(|f| {
                    f.fieldset("품목과 수량", (Purchase::PRODUCT, Purchase::QUANTITY))
                        .fieldset("거래처", Purchase::SUPPLIER)
                })
                .change_fields(|f| {
                    f.fieldset("발주 내용 수정", (Purchase::SUPPLIER, Purchase::QUANTITY))
                })
                .action(APPROVE)
                .bulk_action(APPROVE)
                .action(REJECT)
                .action_label_for(APPROVE, "승인")
                .action_label_for(REJECT, "반려")
                .history_with_names(),
        )
        .admin_page("suppliers", "공급처별 승인 대기 발주", suppliers)
}
