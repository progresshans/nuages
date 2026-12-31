# QuerySet 공개 API 재설계

## 통합한 공개 계약

[A 단계](ROADMAP.md#지금)의 요약이다. [이전 안내](UPGRADING.md#모델과-직원-화면을-분리할-때)에서 기존 조건과의 차이를 확인한다.

- 명명한 조회는 기존 Self 조건에 더해 결과 선택과 실행을 지원한다. 예를 들어 `Product::available().total_stock().await?`는 받은 범위만 집계한다. 보호된 조회에서 전체 모델이 필요한 메서드를 암묵적으로 활성화하지 않는다. 모델 상수·cols·클로저·저장한 식을 모두 유지한다.
- 단건 `get(id)`는 누락 시 오류, `get([a, b, a])`는 중복과 위치를 유지하는 목록이다. 누락과 개별 가림은 None이다. 승인되지 않은 연산은 거절한다. 한 키의 배열도 목록이며 빈 목록에도 권한을 적용한다. 모델별 정수·UUID 키, 배열·벡터·슬라이스, parse의 추론 및 선택 결과의 허용 범위를 검사한다.
- 동일한 다중 경로를 한 filter에서 AND로 결합하면 같은 자식을 요구한다. filter를 두 번 호출하면 서로 다른 자식도 가능하다. 명시적 any 두 개는 독립이다. 부모는 한 번만 반환한다. OR, NOT, exclude, 중첩 경로, 여러 외래키와 through의 범위를 섞지 않는다. 참조가 없거나 마지막 값이 NULL이면 단일 관계 경로의 is_null에 맞는다. 대상 접근 거절을 확인할 수 있는 조건으로 바꾸지 않는다.
- 계산식을 한 번 정의해 조건·정렬·출력에서 재사용한다. alias는 필요한 경우에만 반환하고 annotate는 결과로 읽는다. 별칭 문자열을 임의의 SQL로 사용하지 않는다. 부모별 독립 집계, 같은 가격의 서로 다른 행, 빈 관계와 그룹 집계를 구분한다. 페이지 제한 이전의 전체 건수를 유지한다.
- 요청의 명시 순서, 화면 설정, 모델 기본값, 결정적 키 순서를 차례로 고려한다. order_by 교체와 방향 생략 시 내림차순, 튜플과 clear_ordering을 유지한다. 고유 키 뒤의 불필요한 열, 정렬에 쓰는 비공개 값과 기존 커서 호환성을 함께 확인한다.
- 단일 경로를 미리 읽을 때는 `with`, 별도 일괄 조회에는 `prefetch`를 사용한다. 이미 읽은 페이지에는 `attach_preview`나 `attach_summary`로 결과를 붙인다. 지연 조회는 `load`를 유지한다. [실측](ORM_PERFORMANCE.md#실험-결과와-선택)에 SQL 수, 결과 해시, 추가 벡터, RSS, 시간과 공통 빌드 비용을 구분했다. 직렬화가 DB를 호출하거나 저장 모델이 사용하지 않는 경로를 모두 소유하지 않게 한다. 반복, 동시 접근, 순환 참조, 캐시와 트랜잭션 종료도 고려한다.

[로드맵](ROADMAP.md#지금) · [현재 호출법](MODELS.md) · [설계 경계](ARCHITECTURE.md) · [이전 안내](UPGRADING.md) · [소비 앱별 검수](ORM_CHECKLIST.md)

2026-12-30에 채택한 공개 API와 적용 범위를 정리한다. 구현 단계와 통합 후보의 검증 상태는 로드맵에서 구분한다. 아래 예시는 가격이 정수인 가상의 카탈로그를 사용한다. 실제 Shop은 통화와 최소 화폐 단위를 저장하고 조직 회원을 먼저 확인한다.

## 한 목록을 작성하는 순서

```rust
#[queryset(Product)]
impl ProductQueries {
    pub fn available(self) -> Self {
        self.filter(|p| p.is_active & p.stock.gt(0))
    }

    pub fn affordable(self, ceiling: i64) -> Self {
        self.filter(|p| p.price.lte(ceiling))
    }
}

let products = Product::available()
    .affordable(30000)
    .filter(|p| p.category.shelf.name.eq("Books") & p.tags.name.eq("Rust"))
    .with(|p| p.category.shelf)
    .prefetch(|p| (p.brand, p.tags))
    .order_by(|p| (p.price, p.name.asc()))
    .limit(20)
    .await?;
```

`available`은 앱이 정의한 선택적인 조건이다. `Product::query()`와 모델의 시작 메서드, 등록된 리소스의 `view.objects()`, 사용자와 조직을 확인한 `PRODUCTS.read(db)?`는 공통 조회 계획을 조립한다. 명명한 조건은 받은 계획에만 연산을 추가한다. 단순 조회에 `objects`나 트랜잭션 인자를 반복하지 않는다.

### 조립과 실행

| 목적 | 대표 호출 | 의미 |
| --- | --- | --- |
| 재사용할 조회 | `Product::available()` | 조건을 만들 때 SQL을 실행하지 않는다. 분기는 독립적이고 실행 결과를 계획에 보관하지 않는다. |
| 조건과 제외 | `.filter(\|p\| p.stock.gt(0))`, `.exclude(\|p\| p.archived)` | 시작과 체인의 클로저에 같은 타입을 추론한다. `filter_expr`와 `exclude_expr`는 저장한 식을 받는다. |
| 한 행 | `.get(id)`, `.first()`, `.one()` | 기존 조건 안에서 키를 찾는다. 첫 행은 없을 수 있다. 정확한 단건은 없음과 복수를 구별하고 중복일 때 자식을 읽지 않는다. |
| 여러 키 | `.get(&ids)`, `.get([a, b, a])` | 모델·이름 있는 결과·[`values`로 선택한 열과 식](MODELS.md#여러-키를-한-번에-조회하기)에서 같은 방식으로 조회한다. 키 공개를 확인하고 SQL 매개변수 한도에 맞춰 분할한다. 누락·가림 위치, 중복과 요청 순서를 보존한다. |
| 범위 | `.offset(20).limit(10).await?` | 실행 전까지 지연한다. 같은 인자 재지정은 교체다. 0도 권한을 검사한다. 범위에 수정·삭제·잠금을 허용하지 않는다. |
| 전체 | `.all().await?` | 저장 조회의 전체 수집은 명시한다. 범위의 `all`은 재사용이 필요한 경우 유지한다. 동적 권한 목록의 기존 한도를 우회하지 않는다. |
| 번호 페이지 | `.page((1, 20))` | 번호는 1부터, 다음 행 하나로 has_next를 판정한다. 등록된 크기가 있는 리소스는 `.page(1)` 가능. 전체 건수는 별도 `count`다. |
| 커서 | `.cursor_page(&key, (after, 20))` | 실제 순서와 NULL, 필터, 사용자·조직·등록을 확인한다. 정렬값을 노출할 수 없으면 거절한다. |
| 결과 | `.values(\|p\| (p.id, p.price))`, `.select::<ProductCard>()` | 단발성 열·튜플과 재사용 구조체를 구별한다. 계산·관계 연결용 내부 키를 응답에 임의로 추가하지 않는다. |

Rust의 [IntoFuture](https://doc.rust-lang.org/std/future/trait.IntoFuture.html)로 제한된 조회를 실행한다. 소유한 계획은 await가 소비한다. 재사용하려면 저장 조회를 분기하거나 빌려 실행한다. 실행기·측정기·atomic은 기존 Future도 계속 받는다. 큰 Future의 크기, 할당과 컴파일 비용을 소비 앱에서 확인한다.

### 정렬, NULL과 조건 이름

- `order_by`는 매번 이전 정렬을 바꾼다. 방향을 생략한 열은 내림차순이다. 명시적인 열의 `asc()`와 `desc()`, 여러 키의 튜플, 열 상수와 `cols()`를 유지한다. 조립한 정렬식은 `order_by_expr`로 전달한다. 쿼리에서 이전에 쓰던 asc·desc·then_by·then_asc·then_desc는 제거했다. 조건부 동점 기준은 정렬식을 조립한 뒤 `order_by_expr(keys.as_slice())`로 전달한다.
- `clear_ordering()`은 조회의 명시적 순서를 지우며 기본 키 동점 기준과 등록 기본값을 보존한다. 직접 조회와 리소스가 공통으로 사용할 [모델 기본 정렬](ORDERING.md)은 `#[model(ordering = [price, name.asc()])]`로 지정한다. 리소스에 지정한 정렬이 모델 기본값보다 우선한다. 어느 쪽에도 순서를 지정하지 않으면 직접 조회의 기본 키 오름차순과 리소스의 기본 키 내림차순을 유지한다. UUID는 생성시각을 보장하지 않는다. 표시 순서를 위해 추가한 키가 집계나 순위의 동점을 바꾸지 않는다.
- `exclude`는 일치한 행을 집합에서 제외한다. 예를 들어 `exclude(|p| p.acknowledged.eq(Some(true)))`는 false와 NULL을 남긴다. `!`는 SQL의 NOT을 유지한다. 사용자와 조직 제한은 두 연산의 바깥에 둔다.
- 예약 이름과 잘못된 타입은 호출 또는 선언 위치에서 안내한다. 정렬을 생략할 수 있는 count·exists에서도 잘못된 선택 열이나 접근을 통과시키지 않는다. DISTINCT 목록은 선택한 값으로만 중복을 제거한다. `values(...).distinct().get(&ids)`는 각 키의 결과를 구하므로 키가 다르고 값이 같아도 각 위치에 담는다.

## 관계 조건, 로딩과 반환 형태

```rust
let matching = Product::filter(|p| {
    p.tags.name.eq("Rust") &
    p.reviews.any(|r| r.approved & r.rating.gte(4))
});
let rows = matching.prefetch(|p| p.tags).limit(20).await?;
```

조건은 부모를 고른다. 위 결과에는 부모에 연결된 공개 태그가 모두 포함된다. Rust 태그만 돌려주려면 같은 조건을 자식 쿼리에도 준다. 한 부모에 맞는 자식이 여러 개여도 부모를 늘리지 않는다.

- `p.category.belongs_to(id)`로 키를 비교하고 `p.category.shelf.name`으로 관련 열을 탐색한다. 조건의 경로 구성은 I/O를 하지 않는다. 역할이 다른 같은 대상 외래키와 자기참조를 구분한다.
- 외래키의 역방향과 다대다는 명시적으로 이름을 지정하고 기존 중간 모델을 활용한다. 여러 후보가 있으면 양쪽 열을 지정한다. 대상에서 보이지 않는 열을 경유한 검색·정렬·집계로 정보가 드러나지 않아야 한다.
- 다중 관계의 단일 조건은 EXISTS로 표현할 수 있다. 한 filter에서 같은 태그에 두 이름을 요구하면 결과가 없다. 서로 다른 두 태그는 `.filter(|p| p.tags.name.eq("Rust")).filter(|p| p.tags.name.eq("Web"))`로 찾는다. [같은 자식과 다른 자식](RELATION_PATHS.md#같은-자식과-서로-다른-자식-구분하기)의 범위를 지킨다. `any`와 `none`은 한 자식에 전체 조건을 적용한다. `exists`, `is_empty`, `count`는 허용된 자식만 본다. 다중 열을 단일 값으로 정렬하거나 선택할 때는 어떤 행 또는 집계를 사용할지 결정해야 한다.
- `with`는 접근 가능한 단일 관계를 JOIN하고 여러 자식은 부모 페이지를 확정한 후 묶는다. 단일 관계라도 정책을 JOIN 안에서 보존하지 못하면 적절한 별도 조회로 처리한다. `prefetch`는 단일 관계도 별도 일괄 조회하도록 지정한다. 같은 경로는 한 번만 읽고 명시한 별도 조회가 우선한다. 양립할 수 없는 자식 조건은 조용히 덮어쓰지 않는다.
- 자식 조회에 필터·정렬·선택·한도를 지정할 때는 보이는 부모별로 적용한다. Board의 최신 댓글 2개, 전체 공개 댓글 수와 태그 5개를 함께 읽을 때 미리보기 한도가 전체 수에 적용되지 않는다. Shop의 통화별 순위와 부모 페이지가 자식 수에 의해 바뀌지 않아야 한다. 이미 읽은 페이지에는 `attach_preview`, `attach_summary`와 `attach_children`으로 결과에 이름을 붙인다. 기존 페이지의 prefetch도 같은 실행기를 사용한다.
- 권한과 조건이 같은 범위에서만 키 중복을 제거하고 큰 읽기 결과의 불필요한 복제를 줄인다. 누락된 외래키, 접근할 수 없는 대상, 실제 NULL, 미조회, 빈 컬렉션과 조회 실패를 구분한다. 필요한 응답 바깥의 필드·관계를 미리 읽지 않는다.

### 결과 타입을 조회의 시작점으로 쓰기

```rust
projection! { ProductCard for Product { id, name, price } }
let card = ProductCard::get(id).await?;
let page = ProductCard::query().available().page((1, 20)).await?;
let brief = Product::available().select::<ProductCard>().first().await?;
```

단일 원본 결과 타입은 모델을 다시 적지 않아도 된다. 여러 모델이 공유하는 NamedRef는 원본을 명시한다. 결과 타입은 직접 쓰기 권한을 만들지 않는다. 보호된 모델은 해당 권한 조회에서 결과를 선택한다. `ProductCard`의 형태를 고르는 일과 관계의 조회 전략을 구별한다. 단일 관계 중첩, 선택 관계의 Option, 여러 관계의 Vec, DTO·별칭·표시 변환은 실제 JSON 형식과 스키마를 대조한다.

### 필요한 시점에 읽는 단일 관계

```rust
let product = Product::get(id).await?;
let name = product.load(|p| p.category.shelf.name).await?;
let loaded = Product::with(|p| p.category.shelf).get(id).await?;
let already_loaded = &loaded.category.shelf.name;
```

여기서는 두 관계가 모두 필수다. 일반 모델의 `Ref<T>`는 저장·직렬화·비교에 사용하는 복사 가능한 키다. 일반 필드 접근은 이미 데이터가 있는 객체의 값을 읽는다. [최적화 빌드와 세 DB의 직접 접근 비교](ORM_PERFORMANCE.md#실험-결과와-선택)를 거쳐 load를 유지했다. 지연 로딩은 `load`로 경로를 선택하고 마지막에 한 번 기다린다. 출력 타입은 필드와 경로의 NULL 가능성으로 결정한다. `let name: String`처럼 타입을 반복할 필요가 없다.

`product.category.shelf.name.await?`를 일반 모델에 넣으려면 키로부터 모델마다 다른 지연 객체를 만들어 참조를 돌려주거나, 조회 결과 자체를 별도 타입으로 바꿔야 한다. 전자는 일시적으로 만든 객체에 유효한 참조를 제공하기 어렵고 후자는 기존 키 필드와 타입, 앱의 함수 인자와 직렬화 의미를 바꾼다. 그래서 열 경로를 구성할 때만 모델별 열 묶음을 이용한다. `Deref`나 직렬화 안에서는 DB 작업을 하지 않는다.

[Django FETCH_PEERS](https://docs.djangoproject.com/en/6.1/releases/6.1/)와 마찬가지로, 묶음에서 첫 접근이 있을 때만 요청한 값을 읽는 전략을 제공한다. [지연된 열 읽기](RELATION_PATHS.md#필요할-때-한-열-읽기)는 현재 부모 범위의 **특정 경로**에만 적용한다. `Single`은 그중 한 행, `Peers`는 반환한 행, `Strict`는 추가 접근 거절이다. 전체 모델 목록이나 전체 자식 컬렉션을 자동으로 읽지 않는다. 다중 관계에는 부모별로 한도를 줄 수 있는 사전 로딩을 쓴다.

실제 페이지에 필요한 관계가 정해져 있으면 `with` 또는 `prefetch`로 같은 스냅샷 안에서 끝낸다. `fetch_mode`는 범위·번호 페이지·단건 모델 조회에서 선택한다. 보호된 리소스는 누락 가능한 필드와 정책을 이해하는 리소스 조회를 유지한다. 스트리밍에는 결과 전체를 보관하는 묶음 캐시를 만들지 않는다.

[세 DB의 48가지 관측](ORM_PERFORMANCE.md#실제-queryset에서-관계를-읽는-비용)에서 512개 중 첫 행의 설명만 읽는 경우에는 `Single`이 가장 빨랐다. 반대로 같은 브랜드를 모든 행에서 읽으면 `prefetch`가 중복 전송을 줄였다. 이 차이를 고려해 일반 모델은 조회하지 않은 관계를 자동으로 가져오지 않고, `Peers`는 결과 단위로 직접 선택한다.

## 계산, 저장 및 운영

[이름 있는 집계 결과](ANNOTATIONS.md)는 부모별 수치와 모델을 함께 반환한다. [Shop](../examples/shop/src/catalog.rs)에서 상품별 태그 수를 정렬에 쓰고, [Supply](../examples/supply/src/demand.rs)에서는 직원이 읽을 수 있는 발주 건수로 먼저 순위를 정한다. 집계 결과를 반환하지 않으면 `alias`를 사용한다.

[Shop의 구매자 순위](../examples/shop/src/approval.rs)는 통화별로 같은 사용자의 승인 주문을 모은다. 집계의 별칭은 출력과 정렬에서 재사용한다.

```rust
let total = Purchase::TOTAL_MINOR.sum().named("total");
let groups = approved
    .group_by(|p| (p.currency, p.buyer))
    .annotate(|p| (p.id.count(), total))
    .order_by_expr(total.desc())
    .top_per(|p| p.currency, 10);
let rows = cmd.run(groups.all()).await?;
```

그룹을 만들지 않은 `annotate`는 부모마다 관계별 값을 계산한다. 예를 들어 `Show::annotate(|s| (s.tickets.count(), s.speakers.count()))`는 입장권 수와 발표자 수를 서로 곱하지 않는다. 같은 조건에서 `first`, `get`, `one`과 `count`·`exists`를 사용할 수 있다. 건수와 존재 여부는 원본 부모 기준이다. 그룹의 `annotate`는 그룹 키와 결과 지표를 돌려준다.

- 셀렉터 클로저는 조립할 때 한 번 실행한다. 준비한 값에는 `values_expr`, `aggregate_expr`, `group_by_expr`, `annotate_expr`, `top_per_expr`를 쓴다. 조건부 집계의 `measure.filter(predicate)`는 해당 지표에 적용할 SQL 조건이다. 부모 조회에 거는 필터와 의미가 다르다.
- 기본 집계의 클로저, 조건부 집계, 관계별 독립 집계, group_by·annotate·top_per, 순위 및 누적 윈도 함수, 상관 서브쿼리, 집합과 스트리밍을 보존한다. 반복된 금액도 각각 한 건이다. 열·식 별칭을 정렬과 재사용에 연결한다.
- 일반 문자열 변환과 검색, NULL·날짜·숫자·JSON 표현식, 사용자 Lookup을 조합한다. 사용자 DB 함수는 타입·인자 수·NULL·지원 엔진과 참조 열을 검사하고 값은 바인딩한다. 함수 선언은 DB 서버의 함수 설치를 대신하지 않는다. 문자열의 임의 크기 상한을 만들지 않는다. DB별 함수·집계 확장은 명시된 표현 범위에서 제공하고 지원하지 않는 동작은 거절한다.
- 일반 CRUD는 현재 앱에서 자동 실행한다. 여러 변경은 `atomic` 블록 또는 `#[atomic]` 함수로 묶는다. 중첩은 저장점이다. 인증한 읽기에는 `ctx.read`, 명시한 작업에는 `cmd.run`과 `tx.run`을 활용한다. 별도의 in_tx 진입점은 보류한다. 고유 키 저장, 대량 쓰기, 잠금, 버전·감사, 재시도와 커밋 결과 불명을 보존한다.
- 사용자에게 필요한 SQL과 수신·바인드 수, 실행 계획을 확인할 수 있어야 한다. 비용이 큰 연산에 진단을 제공한다. [관계 비용](ORM_PERFORMANCE.md)과 소비 앱을 근거로 판단한다. 윈도·UNION ALL을 이용한 중복 억제, 페이지 우선 JOIN, 공유 메모리와 JSON 참조 응답은 상황별 최적화 후보다. 자동 추가 COUNT나 고정 크기 규칙으로 일반화하지 않는다.
- 단순한 조회 API 변경은 물리 열을 바꾸지 않는다. 과거 마이그레이션과 기존 데이터, 이력의 지문을 유지한다. 여러 변경의 단계 분리, 순환 외래키의 생성 순서, 과거 모델 일괄 처리, PostgreSQL 온라인 인덱스와 실패 복구, 오래된 이력 정리는 독립적인 후속 설계다. 독립 ORM 제품, 드라이버 교체, 임의 Rust 코드의 SQL 변환, 모든 관계 기본 조회와 배포는 이 작업에서 제외한다.
