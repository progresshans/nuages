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
