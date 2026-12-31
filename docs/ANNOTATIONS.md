# 부모별 집계를 조건과 정렬에 다시 쓰기

[관계 조회](RELATION_PATHS.md) · [QuerySet](QUERYSET.md)

`annotate`는 원본 모델 한 행과 그 행에 연결된 집계 결과를 함께 반환한다. `filter_metric`과 `order_by_metric`에는 처음 선언한 값 또는 튜플과 같은 순서로 계산 결과를 가리키는 핸들이 들어온다. 조건과 정렬에 별칭 문자열을 직접 전달할 필요가 없다.

```rust
let ranked = Show::annotate(|s| (
    s.tickets.count(),
    s.speakers.count(),
    s.tickets.seat.sum().named("total"),
))
.filter_metric(|(tickets, _, _)| tickets.gte(1))
.order_by_metric(|(tickets, _, _)| (tickets, Show::NAME.asc()));

let page = ranked.page((1, 20)).await?;
let count = ranked.count().await?;
```

한 공연에 표 3장과 발표자 3명이 있으면 각각 3을 돌려준다. 각 관계는 독립적으로 집계하고 정렬과 조건을 적용한 다음 부모의 페이지를 확정한다. 자식이 없는 경우 건수는 0, 합계는 `None`이다. 측정값을 직접 정렬하면 내림차순이고 NULL은 마지막이다. `asc()`, `desc()`, `nulls_first()`, `nulls_last()`를 지원한다. 숫자 합계의 정렬과 비교는 문자열 변환 전에 수행한다.

```rust
let show = Show::filter_columns();
let parents = Show::query()
    .alias_expr((show.tickets.count(), show.tickets.seat.sum()))
    .filter_metric(|(tickets, total)| tickets.eq(0) | total.gt(4))
    .order_by_metric(|(_, total)| total.desc().nulls_first())
    .all()
    .await?;
```

`alias_expr`는 부모 모델만 반환한다. 사용하지 않은 집계와 순서도 권한과 별칭 검사를 통과해야 한다. `count()`와 `exists()`가 실제 DB에 보내는 SQL에는 필터에 필요한 계산만 남는다. 선택·필터·정렬에 같은 집계가 있으면 SQL에서 한 번 선언하고 이 값을 참조한다. DB가 내부 실행 계획에서 계산식을 몇 번 평가하는지는 엔진과 계획에 따라 달라진다. [실행 결과와 바인드 검사](../crates/nuages/tests/storage/relations/annotations.rs)

## 이름 있는 결과로 정렬하기

[Shop 상품 태그 보고서](../examples/shop/src/catalog.rs)는 구매자의 조직을 확인한 다음 상품마다 그 조직에서 읽을 수 있는 태그 수를 계산한다.

```rust
#[derive(Annotations)]
pub struct TaggedProduct {
    #[source]
    pub product: Product,
    #[count(tags)]
    pub tag_count: i64,
}

let rows = Product::annotate_as::<TaggedProduct>()
    .filter(|p| p.tag_count.gte(2))
    .order_by(|p| (p.tag_count, p.code.asc()))
    .limit(20)
    .await?;

for row in rows {
    println!("{} {}", row.name, row.tag_count);
}
```

`#[source]`에 지정한 모델의 필드는 `row.name` 또는 `row.product.name`으로 읽는다. 반환값은 실제로 선언한 구조체다. 같은 선언을 `Product::alias::<TaggedProduct>()`에 적용하면 같은 필터와 정렬로 `Product`만 돌려준다. 이미 조립한 `QuerySet`에서도 `annotate_as`와 `alias`를 사용할 수 있다.

| 선언 | 반환 형식 |
| --- | --- |
| `#[count(tickets)]` | 일치한 티켓 개수 `i64` |
| `#[sum(tickets.seat)]` | 합계 `Option<i64>` |
| `#[avg(tickets.seat)]` | 정밀도를 보존하는 `Option<Average>` |
| `#[measure(tickets.seat.sum().filter(\|t\| t.valid))]` | 유효한 표의 좌석 번호만 더한 `Option<i64>` |

부모 필터와 계산 결과 필터는 각각의 `filter` 호출로 구분한다. 지표별 조건은 같은 호출 안에서 `&`, `|`, `!`로 조합할 수 있다. 집계 결과를 정렬할 때 부모의 로컬 열과 함께 지정할 수 있다. `Average`는 정확한 분자와 분모를 보존하며, 정렬 및 비교에는 순서가 정의된 열과 측정값만 사용할 수 있다.

`#[source]`는 전체 부모를 제공하므로 모든 저장 열이 읽을 수 있어야 한다. 비공개 열이 있는 모델과 권한이 연결된 리소스는 필요한 열만 선택하고 해당 요청의 읽기 범위를 유지해야 한다. 집계용 별칭은 모델의 필드·열 이름을 가릴 수 없다. 모델의 저장 열이나 마이그레이션에는 새 선언이 추가되지 않는다.

## 집계 조건으로 여러 키 찾기

[Shop 장바구니](../examples/shop/src/catalog.rs)의 상품 순서를 유지하면서 태그가 두 개 이상인 상품을 찾는다. 같은 조회에서 키 하나를 넘기면 단건을 읽는다.

```rust
let products = Product::annotate_as::<TaggedProduct>()
    .filter(|p| p.tag_count.gte(2));
let slots: Vec<Option<TaggedProduct>> = products.get(&ids).await?;
let product: TaggedProduct = products.get(id).await?;
```

- `annotate`, `annotate_expr`, `annotate_as`는 계산값을 포함하고 `alias`, `alias_expr`는 부모만 반환한다. 조회의 정렬과 관계없이 입력한 키의 순서와 중복을 유지한다. 누락된 행과 조직·집계 조건에 맞지 않는 행의 자리는 `None`이다. 부모가 존재하면서 합계가 NULL이면 해당 자리에 부모 결과가 있고 합계 필드만 `None`이다.
- 같은 키는 한 번만 조회한다. 많은 키를 조회할 때는 부모와 자식 조건에 쓰인 매개변수까지 고려해 한 스냅샷에서 나눠 읽는다. 정렬에만 필요한 별칭의 계산은 생략하지만, 빈 목록에서도 접근 권한과 선언은 확인한다. [집계와 위치 검사](../crates/nuages/tests/storage/relations/annotations.rs) · [조직별 장바구니 검사](../examples/shop/tests/commerce/isolation.rs)

## 관리자 목록에 허용된 자식 수 표시하기

[Supply 상품별 대기 발주 화면](../examples/supply/src/demand.rs)은 발주 관리자가 현재 볼 수 있는 대기 행만 센다. 상품 재고를 읽는 직원에게 발주 목록 권한이 없으면 이 화면도 허용하지 않는다.

```rust
let pending = ResourceHandle::<Purchase>::new(ORDERS)
    .count_by(Purchase::PRODUCT)
    .filter(|order| order.status.eq(Status::Pending));
let products = view.objects()
    .rank_by_count(pending, |p| (p.id, p.name), view.page()?)
    .await?;
```

[등록한 관리자 페이지](../examples/supply/src/inventory.rs)의 `ListView`에서 호출한다. 한 SQL 문 안에서 먼저 부모의 범위와 자식의 필터를 적용한 뒤 부모마다 건수를 계산한다. 자식이 없는 상품은 0건으로 남는다. 기본 정렬은 건수 내림차순이고 `pending.asc()`로 오름차순을 선택할 수 있다. 동점은 부모 키 오름차순이다. 이 순서로 페이지를 잘라서 `Page<(선택한 값, i64)>`를 돌려준다.

- 같은 요청 스냅샷에서 두 관리자 권한, 부모의 공개 키와 표시 열, 자식의 등록된 중첩 외래키와 집계 조건을 확인한다. 중첩 참조 쪽에서 더 좁게 허용한 부모 범위도 반영한다.
- 화면에서 빠진 열, 집계가 금지된 입력 또는 행마다 접근이 바뀔 수 있는 키를 이용한 순위는 거절한다. 공개 목록과 일반 보고서에서는 이 관리자 전용 연산을 사용할 수 없다.
- 이 연산은 두 모델이 모두 조직 범위를 사용하지 않는 관리자 화면에서 지원한다. 별도 조직 가입 확인이나 동적인 행별 입력 판정이 필요한 경우에는 각 리소스의 권한을 적용하는 기존 조회를 유지한다.

[권한과 페이지 검사](../crates/nuages/tests/storage/admin/ranking.rs) · [발주 전후 담당자별 화면 검사](../examples/supply/tests/restock/desk.rs)
