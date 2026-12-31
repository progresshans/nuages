# Nuages 모델·ORM·스키마·폼

## 모델에서 입력과 출력으로

[저장 필드·기본값](MODEL_FIELDS.md) · [텍스트와 열거형](TEXT_FIELDS.md) · [생성과 수정 폼](MODEL_FORMS.md) · [작업별 응답](API.md#하나의-api에서-작업별-응답-선택하기) · [관리자](ADMIN.md)

[모델 선언](ROADMAP.md#지금)에서 이름·저장 타입·기본값·NULL·관계·제약은 한 번 정의한다. 등록된 스키마는 입출력의 방향과 표현을 결정한다. 공통 외부 필드는 `fields`에 한 번 적고 read_only·write_only·create_only·update_only로 차이만 명시한다. 내부 조회에 read_all을 쓰는 선택과 고정된 외부 스키마를 구분한다. 추가 열이 기존 공개·수정 목록에 들어가지 않게 한다.

| 사례 | 확인할 계약 |
|---|---|
| 상품 생성·수정 | 코드 생성 전용, 수량은 일반 폼에서 읽기 전용, 가격과 이름의 저장 제약·기본값을 HTML과 JSON에서 공유한다. 누락·NULL·빈 문자열·false·0을 구별한다. |
| 가입 | 비밀번호 확인은 비교 후 버린다. 동의·초대 같은 추가 입력은 모델 열을 요구하지 않는다. 비밀값은 다시 표시하거나 감사 기록에 남기지 않는다. |
| 관계 | 입력에는 허용된 대상 키를, 응답에는 선택한 요약을 사용한다. 이름을 표시하는 권한과 연결을 변경하는 권한을 구분한다. 미조회·가림·NULL·빈 목록·저장 오류의 의미를 유지한다. |
| 목록과 상세 | 같은 URL의 작업별 결과를 선택한다. 기존 읽기 전용 read_as는 계속 쓰기를 막는다. 일반 화면에서 별도 응답을 고르는 기능으로 읽기 전용을 해제하지 않는다. |
| 보고서 | 공통 단일 값, 별칭·표시 변환·집계·관계·페이지의 실제 JSON과 OpenAPI 계약을 대조한다. 서버 내부 연결 키를 응답에 노출하지 않는다. |

필드 확장은 저장 형식과 입력 검증을 구분한다. 정수 폭과 부호, 정밀도·실수·기간, 자동 시각, enum, 이메일·주소·슬러그, JSON, 파일과 이미지, 일대일·다대다·복합 제약은 실제 저장·복원과 폼 사용처를 기준으로 결정한다. 저장소와 이미지 처리는 검증된 라이브러리를 사용한다. 범용 복합 기본 키, 다중 DB 라우터와 특수 DB 형식은 대상 앱의 요구에 따라 별도로 다룬다.

[공개 QuerySet 재설계 목표와 예시](QUERYSET.md) · [진행 단계](ROADMAP.md#지금) · [이전 안내](UPGRADING.md)

Nuages의 [게시판 예시](API.md#작업에-맞는-선언-고르기)에서는 `Article.title`의 타입과 길이를 한 번만 선언한다. ORM과 마이그레이션은 열 정의를, 폼과 JSON은 입력 검증 규칙을, 관리자는 제목 레이블을 같은 선언에서 얻는다. 저장할 수 있는 값, 클라이언트가 제출할 수 있는 값, 현재 사용자가 볼 수 있는 값은 구분한다.

**현재 구현**은 [SQLite·PostgreSQL·MySQL](DATABASES.md)에서 동작한다. [게시글 선언](../examples/board/src/articles.rs)과 [저장 전용 Tag](../crates/nuages/tests/storage/tag_app.rs)가 같은 `#[derive(Model)]`을 사용한다. [Shop](../examples/shop/src/models.rs)은 기존 연결 테이블을 사용하는 다중 태그와 조직별 복합 열 제약을 사용한다. 임의의 사용자 정의 저장 타입은 후속 설계다.

## 모델에서 조회하고 실행하기

저장 전용 모델에서는 평소 연결을 넘기지 않는다. 아래는 [판매 여부·가격·재고가 있는 Product](#모델에서-조건과-정렬-선택하기)를 등록한 앱의 예다. 모델의 `filter`나 `order_by`에서 시작하거나, 기존 조건을 보존하려면 그 조회에 이어서 쓴다. 모델 상수와 `cols()`도 사용할 수 있다.

```rust
projection!(ProductView for Product { id, stock, price });

let product = Product::get(id).await?;
let first_cards = ProductView::limit(20).await?;
let active = Product::filter(|p| p.is_active & p.stock.gt(0));
let products = active.clone().order_by(|p| p.price).limit(20).await?;
let cards = active.select::<ProductView>().order_by(|p| p.price);
let offers = cards.clone().limit(20).await?;
let card = cards.get(id).await?;
```

조건을 만들 때는 연결을 열지 않는다. 각 실행은 현재 앱과 권한을 다시 확인하며 결과를 암묵적으로 캐시하지 않는다. `get`은 필터를 보존하고 없으면 `NotFound`를 반환한다. `first`는 빈 결과를 허용하고 `one`은 둘 이상이면 `MultipleObjects`를 반환한다. `select`는 `FromQuery`의 열과 관계를 같은 스냅샷에서 읽는다. 전체 목록 대신 범위가 필요하면 `limit`이나 `page`를 사용한다. 전체 건수와 다음 페이지의 존재 여부를 구분한다.

### 같은 열 조건과 제외 조건

모델과 이미 시작한 조회 모두 `filter(|p| …)`와 `exclude(|p| …)`를 지원한다. 조립해 둔 식은 `query.filter_expr(condition)` 또는 `query.exclude_expr(condition)`으로 전달한다. `#[queryset]`으로 정의한 조건도 기존 사용자와 부모 범위에 이어서 적용된다.

[Shop의 구매 확인](../examples/shop/src/orders.rs)은 `exclude(|p| p.buyer_acknowledged.eq(Some(true)))`로 확인된 주문만 뺀다. 이전 주문의 NULL과 명시한 false가 모두 남는다. SQL의 `!` 연산은 기존 동작을 유지하므로 `!column.eq(Some(true))`는 NULL을 남기지 않는다. 제외 조건이 AND나 OR이면 전체 식을 한 번 판정한다. 사용자·조직·필드 가림은 그 밖에서 계속 적용된다.

### 조회 경로 고르기

| 필요한 결과 | 시작할 조회 | 실행 예 |
| --- | --- | --- |
| 직접 읽을 수 있는 저장 모델 | `Product::filter(…)` | `.first().await?`, `.get(id).await?`, `.limit(20).await?` |
| 고정 열과 단일·다중 관계 | `Product::select::<ProductView>()` | `.page((1, 20)).await?`로 부모를 먼저 정하고 [자식을 묶어 읽는다](#한-페이지에-관계를-연결하기). |
| 사용자마다 보이는 열이 다른 목록 | `view.objects()` 또는 `db.resource::<Product>(name)?` | `.page(1).await?`가 공개된 JSON과 행별 필드 생략을 보존한다. |
| 직원 보고서의 고정 열 | `STOCK.read(db)?.select::<StockLine>()` | `.page(1).await?` 또는 등록된 크기 안에서 `.limit(10).all().await?`로 읽는다. [고정 열의 조건](#권한을-적용한-열-선택과-집계) |
| 그룹과 지표 | 조건을 정한 조회의 `.group_by_expr(keys).annotate_expr(metrics)` | [결과 정렬과 조건](#조건부-집계와-상위-그룹)을 더한 뒤 `.all().await?` 또는 `.page(…)`로 읽는다. |

`QuerySet<M>`은 모델 조회, 권한 조회와 선택 결과가 공유하는 실제 구조체다. 일반 저장 조회는 `QuerySet<M>`만 적는다. 리소스와 결과 타입은 원래 소스와 출력 형태를 타입 인자로 유지한다. 실행할 때는 `limit(20).await?`처럼 범위를 소유한 채 기다리거나 `.all().await?`로 범위를 빌린다. 전자는 계획을 소비한다. 두 경우 모두 다음 페이지용 행을 요청하지 않는다. `select::<T>()`를 호출해도 조회를 처음부터 만들지 않는다. [이름 붙인 조건](#자주-쓰는-조회에-이름-붙이기)은 저장 조회와 권한이 있는 조회 모두에서 필요한 경우에만 붙인다. 기존 필터와 권한은 유지된다.

### 현재 앱과 트랜잭션 고르기

| 호출 위치 | 실행 문맥 |
| --- | --- |
| 앱 관리 명령, 독립 작업과 예약 작업 | 앱의 저장 전용 모델. 작업을 새로 생성하면 부모의 열린 연결과 권한을 물려받지 않는다. |
| 인증된 요청 | 계정을 등록하면 `ctx.read(…)`와 `ctx.snapshot()`에서 자격을 다시 확인한다. 이 범위 밖에서 모델을 호출하거나 서비스 명령을 사용하려면 `App::commands()`를 켠다. 읽기 전용 요청은 쓸 수 없다. 비회원 페이지와 등록한 리소스는 해당 뷰 또는 허용된 리소스 조회를 사용한다. |
| 사용자 명령에서 생성한 작업 | 원래 계정을 다시 확인한다. 조직이나 리소스가 지정된 작업은 기존 작업 API에서 멤버십과 정책을 다시 확인해야 한다. |
| 테스트, 별도의 호출자 | `app.scope(Product::get(id)).await?`처럼 선택한다. 앱 두 개로 서로 다른 DB를 사용할 때도 호출할 앱을 고른다. 실행 문맥이 없으면 오류를 반환한다. |
| 이미 권한·조직을 확인한 서비스 | `cmd.run(Product::select::<ProductView>().get(id)).await?`처럼 실행한다. [Shop](../examples/shop/src/catalog.rs)은 조직 회원을 확인한 같은 명령을 소비한다. 명시적으로 시작한 저장 트랜잭션도 `tx.run(...)`으로 마칠 수 있다. |

로그인한 사용자의 보고서에서 권한과 여러 조회가 같은 시점의 값을 봐야 하면 `ctx.read`에 비동기 블록을 전달한다. [Agenda 문의함](../examples/agenda/src/inquiries.rs)은 스냅샷 안에서 다시 확인한 계정으로 공개 여부를 판단한다.

```rust
let inbox = ctx.read(async {
    let user = Actor::current()?;
    if !editor(&user) {
        return Err(Error::Forbidden);
    }
    Inquiry::order_by(|i| i.id)
        .select::<Message>()
        .page((ctx.page()?, 20))
        .await
}).await?;
```

POST에서도 이 블록은 읽기 전용이다. 블록 안에서 연결을 새로 얻지 않고 모델의 필터·집계·관계 조회를 이어 간다. [Books 대출](../examples/books/src/loans.rs)은 `Command::with(async |db| …)`로 현재 명령을 잠시 빌려 보호된 도서에서 허용된 공개 여부만 읽고, 반납되지 않은 대출은 같은 스냅샷에서 모델로 읽는다. `Actor::current()`는 이 명령이나 쓰기 서비스 안에서 확인한 계정으로, 요청을 처음 받았을 때의 계정과 권한이 다를 수 있다. 인증된 명령 없이 실행하는 로컬 저장 작업에는 계정이 없다.

[Orchard 비용표](../dev/orchard/v0.7/orchard/src/tickets/costs.rs)와 [Shop 지출 보고서](../examples/shop/src/routes.rs)처럼 이미 `&mut Command`를 받는 함수는 `ctx.read_with(async |db| report(db).await)`에서 실행한다. 이 콜백은 명령을 직접 빌리므로 `db.resource::<M>(…)`, `db.prefetch(…)`처럼 받은 명령만 사용한다. 같은 시점에 두 번째 연결을 열거나 `Product::get(id)`로 이미 빌린 연결을 다시 받으려 하면 대기 없이 오류가 난다. 기한이나 종료 시점을 직접 지정할 때는 `ctx.snapshot_with(…)` 또는 `ctx.snapshot()`을 사용한다.

한 번의 실행은 성공할 때 자동으로 확정된다. 하나의 호출이 여러 SQL을 사용해도 한 단위다. 여러 호출의 성공과 실패를 묶을 때는 `atomic`을 사용한다.

```rust
let saved = atomic(async {
    let item = Product::create([Product::TITLE.set(title)]).await?;
    Stock::create([Stock::PRODUCT.set(Ref::new(item.id))]).await?;
    Ok(item)
}).await?;
```

위 예는 제목과 상품 참조 외의 열에 기본값이 있는 간단한 모델을 가정한다. 함수 전체가 한 단위라면 `#[atomic]`을 `async fn`에 붙이고 `nuages::Result`를 반환한다. 중첩 호출은 같은 연결의 세이브포인트다. 안쪽 오류를 처리하면 안쪽만 되돌리고 계속할 수 있다. 바깥 실패는 안쪽에서 성공한 변경도 취소한다. 진행 중인 작업을 취소하거나 연결이 불확실해진 경우에는 바깥 단위를 계속 쓰지 않는다. 한 연결에서 작업은 순서대로 기다린다. 트랜잭션을 공유하는 병렬 연산은 거절할 수 있다. 다른 앱의 트랜잭션으로 교체하거나 사용자 함수를 자동 재시도하지 않는다.

`atomic` 또는 `cmd.run` 안에서 별도의 `app.transaction()`, `ctx.command()`, 연결을 다시 얻는 세션 작업 등을 시작하면 두 번째 연결을 기다리기 전에 차단한다. 기존 명시적 코드는 한 명령 안에서 끝내거나 이미 연 명령을 `run`으로 넘겨 모델 메서드로 작업한다. 별도로 생성한 태스크, 외부 I/O와 이미 열려 있는 독립 연결은 자동 롤백 대상에 포함되지 않는다.

직접 조회에는 모델 등록·필수 범위·감사 제약이 똑같이 적용된다. 앱의 업무 권한은 계속 앱이 판단한다. [Shop 주문](../examples/shop/src/orders.rs)은 `Command::with`에서 회원 자격을 잠근 뒤 모델 메서드로 상품·주문을 처리하고 다시 같은 명령으로 이력을 남긴다. 쓰기 서비스가 재실행 가능할 때만 [`retry_atomic`](DATABASES.md#행-잠금과-재시도)으로 묶는다. 일회성 파일 같은 입력은 재시도하지 않는다. `App::mount`로 보호한 모델은 `Product::all()`로 정책을 우회할 수 없다. [독립적인 HTTP·관리자 등록](ADMIN.md)은 일반 모델의 기존 업무 코드에 직접 접근을 유지한다. [중첩과 취소 검사](../crates/nuages/tests/storage/query_flow/current.rs) · [작업자](../crates/nuages/tests/storage/tasks.rs)

## 모델 선언 오류를 고칠 때

앱 루트에서 `nuages check`를 실행하면 먼저 Cargo가 선언을 컴파일한다. [도서 예제](../examples/books/README.md)의 `#[column(max_length = 120)]`처럼 지원하지 않는 옵션을 쓰면 해당 이름을 가리키고 `max_len` 등 가능한 이름을 보여 준다. 이 경우 `#[column(max_len = 120)]`으로 고친다.

`fields(...)`와 `index(...)`에는 Rust 모델의 필드 이름을 쓴다. 예를 들어 `published_at`을 찾지 못하면 선언 목록과 대조해 `published_on`으로 맞춘다. 여러 스키마 필드를 잘못 입력하면 한 번에 각 위치를 표시한다. 목록은 컴파일러가 보는 모델의 선언이다. 비공개 필드와 접근 정책은 별도로 적용된다.

매크로가 중단되면 해당 모델의 트레이트나 연관 상수가 없다는 후속 진단이 나올 수 있다. 먼저 선언 위치의 오류를 고치고 다시 실행한다. 선언을 빌드한 뒤에는 앱 등록·설정을 검사한다. 실제 DB와 적용 이력은 `nuages migrations status`와 `nuages migrations plan`으로 확인한다.

## 1. 모델 정보의 원본

Rust 모델 선언을 컴파일해 정적 설명자와 모델별 타입을 만든다. 앱을 등록하면 설명자를 결합해 모델과 관계를 정규화한다. 이 결과를 **모델 중간 표현**이라고 부른다. 현재 모델의 의미는 이 표현 한 곳에서 얻으며 과거 마이그레이션은 [버전이 있는 스냅샷](DATABASES.md)을 사용한다.

첫 모델부터 이 정보를 ORM과 마이그레이션이 공유한다. 타입·열 이름·키·기본값·NULL·제약·비교 규칙을 두 경로에서 별도로 추론하지 않는다. 현재 조회와 쓰기는 등록된 표현을 쓰고, 변경 계획은 직전 이력과 새 저장 상태를 대조한다. 과거 이력은 이후 모델의 함수나 새로 바뀐 기본값에 의존하지 않는다. [게시판과 Tag 데이터 보존](ROADMAP.md)

게시판의 `Article`은 같은 선언에서 키·관계·입력·표현·관리자 필드와 변경 이력을 얻는다. `Tag`는 계정과 버전이 없어도 같은 선언 방식이 통하는지 보여 준다. 첨부를 선택한 경우에도 일반 필드 수정과 [파일 연결](FILES.md)은 구분한다. 사용자 입력이 저장 키나 파일 소유자를 임의로 설정할 수 없다.

현재 [`Model::FIELDS`와 `Field`](../crates/nuages/src/data/mod.rs)는 저장 열, 키, 관계, 제약과 공개 입출력 정보를 제공한다. 다음 표는 정밀도·복합 제약·조직 등 후속 기능까지 포함한 책임 구분이다.

| 정보 | 주요 내용 | 소비하는 곳 |
| --- | --- | --- |
| 모델 | 앱 이름 공간, 논리 이름, 저장 이름, 기본 키, 소유 모듈, 선언 순서 | 조회·마이그레이션·관리자 |
| 필드 | 논리 타입, DB 매핑, null, 기본값의 출처, 생성·계산 여부, 길이·정밀도, 레이블 | 타입 코드·입력·폼·DB |
| 관계 | 대상 모델과 키, 방향, 연결 개수, 중간 모델, 삭제 정책, 역참조 이름 | 관계 조회·입력·DDL |
| 제약 | 안정적인 이름, 고유성·검사·인덱스, 필드 조합과 조건 | 유효성 설명·오류 변환·마이그레이션 |
| 추가 기능 | 버전, 조직, 소유자, 시간 기록, 감사 등 명시한 기능 | 서비스·정책·저장 명령 |

공개 스키마는 모델 중간 표현을 참조하는 별도의 표현이다. 외부 JSON 키를 바꿔도 불필요한 DB 이름 변경이 발생하지 않아야 한다. 반대로 DB 열을 바꿔도 키 별칭을 유지하면 외부 API를 계속 제공할 수 있어야 한다.

매크로는 타입이 있는 열과 입력 타입을 생성한다. 공통 런타임이 검증·쿼리 조립·실행을 맡는다. 런타임 메타데이터는 관리자, CLI, 동적 필터, 문서 생성에 사용한다. 하나의 조건을 동적 경로와 정적 경로가 서로 다르게 해석하지 않도록 공통 조건 표현을 사용한다.

### 사용자 정의 필드와 조회 조건

업무에서 같은 정수라도 재고와 가격을 구분하고 싶다면 튜플 구조체로 감싼다. [`ModelField`](../crates/nuages-derive/src/lib.rs)는 안쪽 저장 타입의 DB 정의, 디코딩과 JSON 형식을 사용한다. 아래 예제의 `Units`는 실제로 `i64`로 저장한다. 같은 열을 `i64`에서 이 타입으로 감싸기만 하면 새 DDL이 필요하지 않다.

```rust
use nuages::prelude::*;

#[derive(ModelField, Debug, PartialEq, Eq)]
struct Units(i64);

#[derive(Model)]
#[model(name = "inventory.Bin", table = "inventory_bin")]
struct Bin {
    id: Key<Self>,
    #[column(min = 0)]
    stock: Units,
    reserve: Option<Units>,
}

struct Reorder(Units);

impl Lookup<Units> for Reorder {
    fn filter<M: Model>(self, column: Column<M, Units>) -> Filter<M> {
        let Units(threshold) = self.0;
        column.storage().lte(threshold)
    }
}

async fn low_stock(tx: &mut Transaction) -> Result<Vec<Bin>> {
    let bins = Bin::filter(|b| b.stock.matches(Reorder(Units(5))));
    tx.all(&bins).await
}
```

- 일반 입력과 비교는 `Bin::STOCK.set(Units(8))`, `Bin::STOCK.eq(Units(8))`처럼 감싼 타입을 받는다. `storage()`로 원래 열의 비교·계산을 명시적으로 사용한다. `Lookup`은 타입이 맞는 열을 받아 일반 `Filter`를 반환한다. 바인딩과 조직 범위, 접근 검사는 기존 조회와 같다.
- NULL은 `Option<Units>`처럼 바깥에 둔다. 기본 키·참조·버전처럼 모델 관계나 수정 규칙을 정하는 타입은 감쌀 수 없다. 추가 검증은 모델 제약이나 입력 폼에서 처리한다. 이 기능으로 DB 전용 타입이나 임의의 변환 함수를 등록하지 않는다.
- [Desk Kit](../examples/desk-kit/src/acknowledgment.rs)은 공지를 읽은 시점의 버전을 `ReadRevision(i64)`로 구분한다. [사용자 필드 검사](../crates/nuages/tests/storage/expr_update/custom.rs)는 선택 열, 검색, 값 갱신과 하한 위반을 다룬다.
- 외부 테이블을 보고 모델을 작성한다면 [기존 DB에서 Nuages 시작하기](EXISTING_DATABASES.md)에서 물리 타입과 앱에서 붙이는 의미를 구분한다.

### 내장 필드 타입을 추가할 때

[Agenda의 `fee_usd: Option<Decimal<18, 2>>`](../examples/agenda/src/performances.rs)를 따라가면 관리자가 입력한 `"-1.5"`가 정수 `-150`으로 저장되고 JSON에서 `"-1.50"`으로 나온다. 자리수와 단위의 의미는 [Decimal](../crates/nuages/src/data/decimal.rs)이 정한다. 다음은 프레임워크에 이런 타입을 추가할 때 살펴볼 코드다.

| 경계 | 구현과 확인할 동작 |
| --- | --- |
| 선언과 저장 | [`Kind`와 `Field`](../crates/nuages/src/data/mod.rs)에 논리 타입과 필요한 매개변수를 보존한다. [`Store`](../crates/nuages/src/data/types.rs)의 `KIND`, `read`, `scalar`, `json`을 [모델 매크로](../crates/nuages-derive/src/lib.rs)가 사용한다. `Option<T>`는 같은 타입에 NULL 허용을 더한다. 앱에 공개할 타입은 [내보내기와 prelude](../crates/nuages/src/lib.rs)도 확인한다. |
| 쿼리 | [`query.rs`](../crates/nuages/src/data/query.rs)의 `scalar`는 동적 입력을 변환하고 `validate`와 `bind`는 저장값과 SQL 매개변수 타입을 처리한다. NULL 바인딩도 포함한다. [비교](../crates/nuages/src/data/query/comparison.rs)와 [합계](../crates/nuages/src/data/query/aggregate.rs)는 각각 순서와 합산이 정의되는 타입에만 제공한다. |
| DDL과 이력 | [`Table::from_model`과 `Schema::changes_from`](../crates/nuages/src/data/migration/schema.rs)이 저장 스냅샷과 자동 변경을 결정한다. 같은 파일의 SQLite DDL과 [서버 DB의 `column_definition`](../crates/nuages/src/data/migration/server/plan.rs)은 날짜와 고정 소수점의 범위를 `Kind::encoded_range`에서 얻는다. 기존 정수를 새 단위로 해석하려면 [변환 규칙](../crates/nuages/src/data/migration/units.rs)과 [MySQL 재개 시 실제 열 대조](../crates/nuages/src/data/migration/server/mysql.rs)도 필요하다. |
| 입력과 검증 | [리소스 바인딩](../crates/nuages/src/resource/bind.rs)은 허용된 입력을 `decode_form`·`decode`로 읽고 `Model::assignment`에서 저장값으로 변환한다. [독립 폼의 `Input::clean`](../crates/nuages/src/forms.rs)은 저장 없이 끝날 수 있어 날짜·시각·소수의 파싱을 직접 요청한다. 두 경로 모두 같은 파서를 사용해야 한다. |
| 표시와 명세 | [리소스 조회](../crates/nuages/src/resource/read.rs)는 모델을 읽은 경우 `Model::value`를 사용한다. 필요한 열만 읽을 때는 [열별 디코더](../crates/nuages/src/data/query/columns.rs)가 같은 `Store`를 통해 값을 변환한다. HTML의 `form_fields`와 `Form::widgets`는 각각 리소스와 독립 폼의 입력 모양을 정한다. [관리자 목록 필터](../crates/nuages/src/resource/listing.rs)와 [목록 편집](../crates/nuages/src/resource/list_edit.rs)은 지원 타입을 따로 정한다. 두 입력 경로가 공유하는 [`spec::field_type`](../crates/nuages/src/spec.rs)에서 입력·응답의 형식, NULL과 정밀도를 구분한다. |

새 테이블을 만들 수 있어도 기존 테이블의 필수 열 추가에는 [기존 행을 채울 명시적 변경](DATABASES.md#기존-주문의-열-이름-변경과-통화-채우기)이 필요하다. [Agenda의 기존 DB 전환과 왕복 검사](../examples/agenda/tests/types/portable.rs)는 선택 열을 추가하고, JSON·관리자 입력과 OpenAPI, 재시작 후 값을 확인한다. 해당 동작은 `cargo test -p agenda --test agenda portable::`로 확인하고, 엔진별 저장 동작까지 바뀌면 `./db verify sqlite pg mysql --types`로 같은 사례를 실행할 수 있다.

### 앱에 저장 전용 Tag 등록하기

`App::new("Catalog").model::<Tag>()`로 모델을 등록하고 [마이그레이션](DATABASES.md)을 적용한다. 실행 중인 `Application`에서는 SQLx 타입을 가져올 필요가 없다.

```rust
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
struct Tag {
    id: Key<Tag>,
    #[column(max_len = 60, unique)]
    name: String,
}

async fn add_tag(app: &Application, name: String) -> Result<Key<Tag>> {
    let mut tx = app.transaction().await?;
    let values = TagCreate { name }.into_assignments();
    let tag = tx.insert::<Tag>(values).await?;
    tx.commit().await?;
    Ok(tag.id)
}
```

매크로는 타입이 있는 열 `Tag::ID`와 `Tag::NAME`, 생성용 `TagCreate`, 수정용 `TagPatch`를 만든다. `TagPatch::default()`의 각 필드는 `Change::Keep`이다. 값을 바꾸려면 `Change::Set(value)`, NULL로 지우려면 NULL을 허용하는 필드에 `Change::Set(None)`을 쓴다.

`Model`을 다른 이름으로 가져올 수 있고 Cargo 의존성 별칭도 해석한다. [Tag 테스트](../crates/nuages/tests/storage/tag_app.rs)는 `Model as Record`로 가져온 매크로와 `#[model]`의 `crate = "cloud"` 옵션으로 직접 지정한 런타임 경로를 함께 사용한다.

[`Transaction`](../crates/nuages/src/data/transaction.rs)의 직접 조회와 쓰기는 직접 접근이 허용된 모델에 사용한다. 등록한 화면의 허용 범위로 조회하려면 [리소스 이름으로 조회](API.md#등록한-리소스를-보고서에서-읽기)한다. 보호 리소스에 연결했거나 필수 감사를 선언한 모델은 중첩된 관계 존재 조건에서도 직접 조회할 수 없다. 게시판의 변경은 [권한과 감사를 적용하는 리소스 명령](../crates/nuages/src/resource/command.rs)을 거친다.

## 2. 모델 키와 관계

- `id: Key<Self>`는 양의 64비트 자동 증가 정수다. `id: UuidKey<Self>`를 선언하면 Nuages가 새 행마다 UUIDv4를 발급한다. `Model::Id`와 `RecordKey<M>`는 모델별 키 타입을 보존한다. `Key<Article>`과 `Key<User>`는 타입이 다르다. 키의 복사 가능성과 비교는 저장 표현에 달려 있다. `String`을 갖는 모델 때문에 정수 키를 다시 전달할 수 없게 만들지 않는다. 공개 키의 재사용과 이전은 [발급 이력](DATABASES.md) 규칙을 따른다.
- 정수 키를 가리킬 때는 `Ref<T>`, UUID 키를 가리킬 때는 `UuidRef<T>`를 선언한다. 두 참조 모두 키만 가진다. 관계 접근만으로 DB에 접속하지 않는다. 조회하지 않은 값은 허용된 null로 가장하지 않는다.
- [일대일 관계](RELATION_PATHS.md#일대일-관계-양쪽에서-읽기)는 `OneToOne<T>`와 `has_one`으로 선언한다. 대상 모델에 맞는 정수·UUID 참조를 저장하며 DB에서 중복을 막는다. 일반 참조에 고유 제약이 이미 있으면 같은 저장 형식으로 전환할 수 있다. [가입 프로필](../crates/nuages/tests/storage/login/profile.rs)의 `OneToOne<User>`도 생성 시 로그인한 계정의 키를 사용한다.
- 저장 열은 `String`, `bool`, `i64`, `Date`, `LocalTime`, `UtcDateTime`, [`JsonDocument`](DATABASES.md#json-문서와-없는-값), `Revision`과 일반 필드의 `Option<T>`를 지원한다. [정수의 범위, 유한한 실수, 바이트와 고정소수점](MODEL_FIELDS.md), [일반 UUID·IP·기간과 문자 형식](TEXT_FIELDS.md#기본-타입을-선택할-때)에서 값에 맞는 타입을 고른다. [PostgreSQL 배열과 구간](MODEL_FIELDS.md#postgresql-전용-배열과-구간)은 해당 엔진에서만 쓴다.
- 단일 키는 `Key<M>`와 [`UuidKey<M>`](DATABASES.md#uuid-키와-기존-정수-앱)다. `Ref<T>`와 `UuidRef<T>`에는 `on_delete`를 지정한다. HTTP 리소스나 필수 감사 모델의 외래키는 `Restrict`를 요구한다. 각 계정 참조에서 공개할 `id`·`username`을 선택한다. [신청자와 검토자](../crates/nuages/tests/storage/nested_reads.rs)처럼 복수 참조나 미지정 검토자도 지원한다. [현재 타입 변환](../crates/nuages/src/data/types.rs) · [P7 확장](DATABASES.md#p7-타입별-왕복과-호환)

다음은 관계를 확장할 때도 적용할 규칙이다.

- 선택 관계는 외래키 null과 대상 부재를 구분한다. 권한으로 가린 대상에 대해 반환할 모양은 [보안 계약](SECURITY.md)을 따른다.
- 1:N은 명시된 외래키의 역방향이다. N:M은 중간 테이블의 키·고유성·삭제 규칙을 정의하고, 추가 속성이 있을 때 중간 모델을 직접 지정한다.
- 조직 내부 참조에는 여러 열이 참여할 수 있다. 관계와 제약의 설명자는 순서가 있는 원본·대상 열 쌍을 보존한다. 이 기능을 위해 첫 모델부터 범용 복합 기본 키 문법 전체를 만들 필요는 없다.
- `Restrict`, `Cascade`, `SetNull`과 서비스 수준 보호를 구분한다. `SetNull`은 nullable 외래키에서만 가능하다. DB 전파 삭제와 앱의 이벤트·감사 대상이 다르면 계획 단계에서 드러낸다.
- 일반 모델에 작성자, 게시 여부, 버전, 생성·수정 시각, 소프트 삭제를 요구하지 않는다. 그중 하나를 켰을 때 기본 조회·고유성·복구·감사에 어떤 영향을 주는지 해당 기능이 설명해야 한다.

### 여러 열을 기본 키로 쓰는 저장 모델

[Supply](../examples/supply/src/shelves.rs)에서는 창고마다 같은 선반 번호를 다시 사용한다. 두 값을 함께 지정해야 한 행을 찾을 수 있다.

```rust
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "supply.Shelf", table = "supply_shelf", primary_key(warehouse, bin))]
struct Shelf {
    #[column(max_len = 32)]
    warehouse: String,
    #[column(min = 1)]
    bin: i32,
    #[column(max_len = 80)]
    label: String,
}

let app = App::new("Supply").composite::<Shelf>();
```

기본 키를 선언하면 derive가 저장 전용 `CompositeModel`을 구현한다. `App::composite` 또는 오프라인 이력의 `Migrations::composite`에 등록한다. 쿼리 실행 전까지 현재 연결이 필요하지 않다.

```rust
let shelf = Shelf::create([
    Shelf::WAREHOUSE.set("West".into()),
    Shelf::BIN.set(1),
    Shelf::LABEL.set("Paper".into()),
]).await?;
let key = shelf.pk();
let label = Shelf::get(key.clone()).await?.label;
let keys = [key.clone(), ("East".to_owned(), 1), key.clone()];
let rows = Shelf::get(&keys).await?;
let matching = Shelf::filter(|s| s.warehouse.eq("West")).all().await?;
Shelf::update(key.clone(), [Shelf::LABEL.set("Notebooks".into())]).await?;
Shelf::delete(key).await?;
```

키 타입은 선언 순서의 튜플이다. 한 건이 없으면 `Error::NotFound`, 배열·벡터·슬라이스는 요청 순서대로 `Vec<Option<Shelf>>`를 받는다. SQL 실행 시 키의 중복을 제거하고 바인딩 여유에 맞춰 분할한다. `all`은 키 순서대로 읽고 `count`는 행 개수를 센다. `filter`에 일반 모델과 같은 열 조건을 쓴다. 생성할 때 키를 전부 지정한다. 기존 행의 키를 바꾸는 `update`는 거절한다. 여러 쓰기를 묶으려면 같은 `atomic` 안에서 호출한다.

이 경로는 일반 저장과 직접 호출하는 서비스에 쓰인다. 단일 객체 키에 의존하는 리소스·관리자·조직 범위·필수 감사·파일·버전 및 역참조 선언은 지원하지 않는다. 이 기능들이 필요한 경우 단일 정수 또는 UUID 키를 유지하고 업무 키에 `unique(warehouse, bin)`을 선언한다. [물리 기본 키와 기존 이력](DATABASES.md#복합-기본-키와-데이터-보존) · [재시작과 롤백 검사](../crates/nuages/tests/storage/query_flow/composite.rs)

### 조직 범위와 복합 참조

`#[model(scope = organization, unique(organization, code), index(organization, category))]`에서 이름은 Rust 필드명이다. 첫 필드는 등록된 조직 모델을 가리키는 필수 참조다. 각 상품은 한 조직에 속하고 같은 상품 코드를 서로 다른 조직에서 사용할 수 있다. [Shop 상품·분류·중간 모델](../examples/shop/src/models.rs)

```rust
let mut tx = app.transaction().await?;
tx.scope(org)?;
let rows = tx.page(&Product::order_by(|p| p.id.asc()), 1, 20).await?;
tx.commit().await?;
```

- `scope`는 신뢰하는 앱이 한 트랜잭션에 고정한다. HTTP 서비스는 `cmd.membership`으로 현재 회원 행을 확인한다. [조직별 자동 리소스](SECURITY.md#조직별-자동-리소스)는 `Resource::membership`을 명시한다. [회원 자격 검사](../examples/shop/src/catalog.rs)
- 조직 범위가 없거나 다른 타입의 조직 키를 사용하면 거부한다. `OR`·부정 조건으로 범위가 넓어지지 않고 관련 행의 존재 검사에도 같은 조직 조건을 적용한다. [범위 검사](../crates/nuages/tests/storage/scoped.rs)
- 생성할 때 조직 열은 선택한 범위에서 주입한다. 다른 조직을 지정하거나 수정으로 조직을 바꿀 수 없다. `lock`과 `lock_one`은 같은 트랜잭션에서 변경할 행을 잠근다.
- `i64`와 `#[column(min = 0)]`을 재고나 금액에 쓸 수 있다. 정수는 숫자 정밀도 손실을 피하려고 JSON에서 부호와 숫자로 된 십진 문자열로 주고받는다. `-0`, 양수 부호, 불필요한 선행 0과 지수 표기는 받지 않는다. 환산·반올림이나 통화 변환은 앱에서 결정한다.

## 3. 스키마를 만드는 규칙

저장 속성에서 허용한 범위에 스키마, 작업, 주체, 행별 정책을 차례로 적용한다. 뒤의 권한 규칙은 앞에서 제외한 필드를 되살리지 못한다. 아래 표는 앱 개발자가 **쓰기 가능한 스키마에 직접 선택한 일반 필드**를 기준으로 한다. 스키마 전체가 `read_only`이면 모든 입력을 거부한다.

| 설정 | 응답 | 생성 요청 | 수정 요청 |
| --- | --- | --- | --- |
| 일반 선택 필드 | 포함 | 허용 | 허용 |
| `read_only` | 포함 | 거부 | 거부 |
| `write_only` | 제외 | 허용 | 허용 |
| `create_only` | 포함 | 허용 | 거부 |
| `update_only` | 포함 | 거부 | 허용 |
| `write_only + create_only` | 제외 | 허용 | 거부 |
| `write_only + update_only` | 제외 | 거부 | 허용 |
| `private` 또는 해당 스키마에서 제외됨 | 제외 | 거부 | 거부 |

표는 입력 가능성만 설명한다. 현재 생성 요청에서 쓰기 가능한 필드 중 NULL을 허용하지 않고 DB 기본값이 없으면 입력이 필수다. 작업별로 필수 키를 추가하려면 [`required_on_create()`와 `required_on_update()`](#등록과-수정에서-다른-입력-받기)를 사용한다. `read_only`와 `write_only`, `create_only`와 `update_only`, 읽기 전용과 쓰기 시점 지정의 모순은 앱을 시작하기 전에 오류로 알린다.

[기본값을 지정한 일반 열](DATABASES.md#일반-정수와-문자열의-기본값)은 `#[column(default = -7)]` 또는 `#[column(default = "draft")]`처럼 선언한다. 생성 시 키를 생략하면 DB 기본값이 적용된다. 선택 열에 명시한 `null`은 NULL로 저장하고 수정 시 생략한 열은 유지한다. [폼·JSON·OpenAPI 예제](../crates/nuages/tests/storage/defaults.rs)에서 읽을 수 있는 정수·문자열 기본값을 생성 폼의 초깃값으로 쓰고 공개 생성 요청 명세에 표시한다. 익명 사용자에게 숨긴 값과 쓰기 전용 값은 명세에 싣지 않는다. 필수 문자열은 폼에 빈 값을 직접 제출하면 검증 오류다. 생략한 경우에만 허용되는 빈 문자열 기본값은 `x-insert-default`로 표시한다.

### 읽기 전용 표현을 추가할 때

`nuages schema init Article`은 공개한 일반 필드에서 `schema!(..., read_only)` 선언을 제안한다. 관계는 검토 후 직접 추가한다. 게시판은 작성자 정보를 포함한 카드용 [`ReadSchema<Article>`](../crates/nuages-derive/src/projection.rs)을 만든다.

```rust
schema!(ArticleCard for Article, fields(id, title, author), read_only);
```

[게시판 등록 코드](../examples/board/src/lib.rs)에서 `.read_as::<ArticleCard>()`가 응답 필드를 제한하고 `.narrow(|_| Article::PUBLISHED.eq(true))`가 기존 정책에 게시 조건을 추가한다. 카드에는 작성자 본인의 초안도 나오지 않는다. `author`의 하위 필드는 모델이 선택한 범위를 유지한다. 매크로는 알 수 없거나 중복된 필드와 읽을 수 없는 필드를 거부한다. 독립 HTTP 리소스에는 `id`를 포함한다. [중첩해서 표시할 하위 대상](#발표자를-중첩해서-조회하기)은 이름처럼 필요한 필드만 고를 수 있다. 이 매크로는 현재 읽기 전용 선언만 지원한다.

- `.read_only()`는 선택한 필드를 그대로 두고 쓰기를 닫는다. `.read_as::<ArticleCard>()`는 필드도 지정한 목록으로 좁힌다. 두 경우 모두 원래의 편집 경로는 별도 리소스로 유지할 수 있다.
- `.with_schema(...)`로 같은 리소스의 표시도 조정할 수 있다. [Agenda 공개 일정](../examples/agenda/src/workshops.rs)은 `read_as`로 워크숍과 발표자의 필드를 고르고 `with_schema`로 레이블과 요약을 지정한다. 공개한 값만 요약 계산에 사용한다.
- `schema!`는 리소스에서 선택할 필드를 정한다. 앱에서 각 행을 Rust 구조체로 다루려면 [`projection!` 또는 `FromQuery`](#이름-있는-조회-결과와-관계)를 사용한다.

### 선택을 생략할 때

- 모델 선언만으로 외부 엔드포인트가 생기지 않는다. 스키마를 선언하지 않으면 공개 필드는 비어 있다. 모델에 열을 추가해도 기존 응답과 쓰기 목록은 그대로 유지된다.
- **쓰기**는 앱이 편집을 허용할 필드를 검토해 한 번 선택하고 예외에만 방향을 지정한다. 스키마에 `fields`가 있어도 자동 키·생성값·`from_actor`·서버 관리 필드는 일반 입력에서 제외한다. `Revision`은 기대 버전으로만 받는다. 특정 전이에서 바꿀 수 있는 상태 열은 명령이 결정한다.
- **동적 읽기**는 `#[schema(read_all, exclude(draft, notes))]`처럼 명시적으로 선택한다. 제외가 필요 없으면 `#[schema(read_all)]`을 사용한다. `private`, 참조와 JSON 문서는 자동 선택에서 빠진다. 현재 요청의 행·필드 정책을 계속 적용한다. 이 모델의 자동 리소스에는 생성·수정·삭제 경로가 생기지 않는다.
- 동적 읽기에서는 **나중에 추가한 일반 열도 공개 후보**다. 이름만으로 비밀값을 걸러 내지 않는다. 비공개 정보에는 `#[column(private)]`를 명시한다. 고정된 외부 계약에는 `fields(...)`를 사용한다. `fields`와 `read_all`을 섞거나 `exclude`만 쓰는 선언, 기본 키 제외, 중복·미등록 이름은 거부한다. [실제 조회·명세 검사](../crates/nuages/tests/storage/drafts.rs)
- `private`는 일반 입출력에서 제외한다. 직원만 보는 검토 메모는 정책으로 다룬다. 비밀번호 해시는 관리자에게도 자동 공개하지 않는다. 열을 추가하거나 이름을 바꿔도 고정한 API·관리자 입력 목록은 사용자가 명시적으로 변경할 때만 바뀐다. 별도 스냅샷과 같은 목록을 이중 관리하지 않는다.

[카드와 편집 스키마 예시](API.md) · [OWASP 입력 바인딩 지침](https://cheatsheetseries.owasp.org/cheatsheets/Mass_Assignment_Cheat_Sheet.html)

### P10 스키마 확장

[`schema init`](../crates/nuages/src/app.rs)은 모델에 공개 선언이 없어도 검토할 코드를 출력한다. [저장 전용 Note](../crates/nuages/tests/storage/drafts.rs)라면 `#[schema(fields(id, title(read_only), version))]`을 모델 위에 붙인 뒤 정책과 `Resource::read_only()`를 명시한다. 명령은 소스나 DB를 수정하지 않는다. 기존 필드 선택이 있으면 그 범위에서만 `schema!` 초안을 만든다.

저장 전용 초안에 관계, JSON 문서, `private`과 흔한 비밀번호·토큰 이름을 제안하지 않는다. 이름만으로 민감한 값을 모두 알아낼 수 없으므로 해당 필드는 `#[column(private)]`로 표시하고 출력 전에 직접 검토한다. 짧은 이름이 모호하면 `archive.Note`처럼 등록 이름을 사용한다.

### 등록과 수정에서 다른 입력 받기

먼저 모델의 `#[schema(fields(...))]`가 정한 읽기·쓰기 범위를 사용한다. 한 화면의 표시 이름이나 입력 조건만 다르면 [리소스별 스키마](../crates/nuages/src/resource/schema.rs)로 좁힌다.

```rust
let schema = Schema::new()
    .field(Post::TITLE, FieldOptions::new().alias("headline").label("Headline").trim().max_len(8))
    .field(Post::SERIES, FieldOptions::new().create_only().required_on_create())
    .field(Post::EDITOR_NOTE, FieldOptions::new().alias("notes").multiline().update_only())
    .create_inputs(Form::new()
        .field(Input::text("invite").secret().required())
        .field(Input::text("repeat").confirms("invite")))
    .update_inputs(Form::new().field(Input::text("reason").required()));
let posts = Resource::<Post>::new().api("/api/posts/").with_schema(schema);
```

[실제 입력과 응답](../crates/nuages/tests/storage/contracts.rs)에서 `headline`이 HTML·JSON·오류·OpenAPI의 이름이고 저장 열과 감사 필드 이름은 `title`이다. 별칭이 있으면 원래 이름으로 입력하지 못한다. 저장된 제목이 8자를 넘을 수 있으므로 응답 명세는 모델 한도를 쓴다. `trim`은 입력에만 적용한다. 모델에 공개하지 않은 열·다른 필드의 이름·더 넓은 길이 한도는 등록할 수 없다. 이 설정은 마이그레이션을 추가하지 않는다.

- `create_only`와 `update_only`는 **쓰기 시점**을 정한다. 응답에서 숨기려면 `write_only`를 지정한다. 모든 입력에서 제외하려면 `read_only`를 사용한다. 필수 저장값을 누락하게 만드는 설정은 거부한다.
- 사용자가 입력 중에 확인해야 하는 일반 값을 현재 리소스의 응답에서만 빼려면 [`FieldOptions::omit_from_response()`](WEB.md#기존-응답에-새-입력을-추가할-때)를 선택한다. 비밀 입력의 가림은 유지된다.
- `required_on_create`와 `required_on_update`는 요청에 그 키가 있어야 한다는 뜻이다. 명시한 NULL은 열의 타입을 따른다. 명시적인 필수 입력을 정책이 숨기면 작업 자체를 거부한다. PATCH에는 버전과 가상 입력 외에 저장할 변경도 필요하다.
- 가상 입력은 생성과 수정에서 각각 `Form`을 지정한다. 확인값은 비교 후 버린다. `validate_with`에서 선택한 입력끼리 비교할 수 있다. 금지된 키가 하나라도 섞이면 전체 요청을 거부한다. [초대 코드 사용처럼 저장이 필요한 검사](API.md#p10-자동-처리를-교체하는-경계)는 변경 명령에서 다시 확인한다.

### 발표자를 중첩해서 조회하기

[공개 디렉터리 예제](../crates/nuages/tests/storage/nested_reads.rs)에서 발표자 이름만 보여 주려면 다음과 같이 읽기 범위를 고른다.

```rust
schema!(NameOnly for Speaker, fields(name), read_only);

let talks = Resource::<Talk>::new()
    .api("/api/talks/")
    .with_schema(Schema::new().computed_text(
        "listing", "발표", &["title", "speaker"], |row| {
            Some(format!("{} · {}", row["title"].as_str()?, row["speaker"]["name"].as_str()?))
        }))
    .nested(Talk::SPEAKER, Resource::<Speaker>::new()
        .read_as::<NameOnly>()
        .narrow(|_| Speaker::LISTED.eq(true)));
```

발표자가 보이면 `"speaker": {"name": "Jo"}`를 반환한다. 외래키가 없거나 자식의 행·필드 정책으로 공개할 내용이 없으면 `null`로 응답한다. 부모 정책에서 `speaker`를 숨기면 그 항목 자체를 생략한다. 자식에게 독립 URL이나 쓰기 권한이 생기지 않는다. 발표자 연결을 편집할 수 없도록 이 예제에서는 `speaker(read_only)`를 선택했다.

다음 단계가 필요하면 자식에 다시 `.nested(...)`를 등록한다. [읽기 구현](../crates/nuages/src/resource/nested.rs)은 각 단계의 키를 모아 같은 연결에서 DB 인자 한도에 맞춰 조회한다. 자동 HTML과 관리자, JSON, 사용자 지정 목록과 OpenAPI가 같은 공개 선언을 쓴다. 관계를 함께 변경하는 업무에는 별도 명령이 필요하다.

### 관계 키를 입력하고 중첩 객체로 읽기

기존 상품을 주문에 연결하려면 주문 모델의 `#[schema(fields(id, product, quantity))]`에서 `product: Ref<Product>`를 쓰기 가능하게 둔다. 상품 모델에서는 `id`와 `title`을 공개한다. 주문 응답에 상품명만 표시하는 경우는 다음과 같다.

```rust
schema!(ProductCard for Product, fields(title), read_only);

let orders = Resource::<Order>::new()
    .api("/api/orders/")
    .nested(Order::PRODUCT, Resource::<Product>::new().read_as::<ProductCard>());
```

`{"product_id":"7","quantity":"2"}`로 기존 상품을 연결하면 응답의 `product`는 `{"title":"Coffee"}`다. 정수와 UUID 키 모두 JSON 문자열로 전송한다. 등록 때만 키를 받으려면 `product(create_only)`를 사용한다. 중첩 객체 자체를 입력하거나 자식의 열을 바꾸는 작업은 허용하지 않는다.

- **이름** · 쓰기 가능한 중첩 참조의 기본 입력 이름은 `<필드명>_id`다. `Schema::new().field(Order::PRODUCT, FieldOptions::new().relation_key("sku_id").alias("item"))`을 `.with_schema(...)`로 적용하면 입력은 `sku_id`, 출력은 `item`이다. HTML과 API, 입력 오류, OpenAPI가 같은 이름을 쓴다. 중첩하지 않은 참조의 기존 이름은 유지한다.
- **권한** · 부모가 쓸 수 있는 키만 받는다. 저장 트랜잭션에서 대상의 조회 조건과 조직 범위를 적용해 행을 잠그고 대상 ID와 선택된 필드의 가시성을 확인한다. 대상이 없거나 접근할 수 없으면 키 필드에 같은 `invalid_value` 오류가 생긴다. 기존 연결을 읽을 때도 항상 현재 권한으로 다시 조회한다.
- **수정** · JSON PATCH에서 키를 생략하면 기존 연결을 유지하고 선택 관계에 `null`을 보내면 연결을 해제한다. 일반 HTML 편집 폼은 기존 키를 채우지 않으며 빈 입력으로 기존 값을 유지한다. `required_on_update`이면 새 입력이 필요하다. 같은 참조에 서로 다른 선택기와 중첩 응답을 따로 등록하면 거절한다.

[Books의 도서 편집](../examples/books/src/book.rs)처럼 관계를 객체로 읽고 편집할 때는 이름으로 검색하려면 하나의 대상을 공유한다.

```rust
schema!(PressCard for Publisher, fields(id, name), read_only);
let books = Resource::<Book>::new()
    .nested_with_picker(Book::PRESS, Resource::new().read_as::<PressCard>(), Publisher::NAME);
```

- 응답과 상세 템플릿은 `press` 객체를 유지한다. 목록에서는 같은 대상을 읽어 둔 결과를 사용하고, 검색 후보는 폼에서만 조회한다.
- 검색과 저장에는 권한이 있는 ID와 비어 있지 않은 표시 이름이 모두 필요하다. 수정 폼은 현재 선택이 검색 결과에 없어도 권한을 다시 확인한 뒤 표시한다. 선택기에서 기존 값 유지를 고르면 관계를 보존하고, 선택 가능한 빈 항목은 연결을 해제한다.
- 편집 URL의 `?pick=press_id`, 검색·버전 확인과 제출은 동일한 입력 이름을 사용한다. 사용자 지정 `relation_key`를 선택하면 그 이름으로 바뀐다. [직원과 일반 독자의 편집 검사](../examples/books/tests/library/picker.rs)

[실행 예제](../crates/nuages/tests/storage/admin_relation/assignments.rs)는 필수 행사와 선택 행사, 다른 조직의 행사 및 공개가 중단된 연결을 함께 다룬다. 입력과 응답 구분은 기존 외래키의 저장 표현이나 이력을 바꾸지 않는다.

중첩한 `speaker`의 기본 입력 키가 `speaker_id`이고 별개 참조에도 같은 이름이 쓰이면, 하나의 요청 값이 두 연결을 바꿀 수 있다. 생성과 수정에 실제로 쓰이는 키를 각각 검사해 충돌 시 등록을 거부한다. `FieldOptions::new().relation_key("first_speaker")`처럼 별도 입력명을 정한다. [키 충돌과 해소 사례](../crates/nuages/tests/storage/nested_reads.rs)

### 신청자와 검토자를 함께 보여 주기

`#[schema(fields(id, requester(fields(id, username)), reviewer(fields(username))))]`에서 신청자는 `#[column(from_actor, on_delete = Restrict)] requester: Ref<User>`, 검토자는 `#[column(on_delete = Restrict)] reviewer: Option<Ref<User>>`로 선언할 수 있다. 신청자는 요청자로 채운다. 검토자 지정은 앱이 맡고 일반 생성·수정 요청으로 두 계정을 바꿀 수 없다.

검토자가 미지정이면 `"reviewer": null`이다. 행 정책에서 관계를 가리면 해당 키를 생략한다. 계정의 공개 키만 필요하면 추가 조인이 없고 이름을 선택한 참조는 같은 조회에 각각 조인한다. UUID 계정도 앱에서 설정한 공개 식별자를 사용한다.

### 공개한 값으로 텍스트 계산하기

위 `computed_text`는 제목과 발표자 이름을 합쳐 `listing`을 만든다. 함수는 [행·필드 권한을 적용한 응답](../crates/nuages/src/resource/read.rs)에서 선언한 입력만 받는다. 별칭을 썼다면 `title` 대신 `headline`처럼 실제 응답 이름을 지정한다. 입력이 빠지거나 `null`이면 함수 호출을 건너뛴다. 중첩 객체에서 이름이 가려진 경우처럼 함수가 `None`을 반환해도 결과를 생략한다. 같은 입력에 같은 결과를 주도록 DB 조회나 외부 작업 없이 작성한다.

결과는 해당 리소스의 일반 HTML 목록·상세와 JSON, 직접 작성한 목록에 적용된다. OpenAPI에는 선택적인 읽기 전용 문자열로 표시한다. 입력 폼, 저장 열, 관리자 열은 추가하지 않는다. [선언 검사](../crates/nuages/tests/storage/contracts.rs)는 저장 필드·별칭·추가 입력과 겹치는 이름, 비공개 열이나 다른 계산 필드에 의존하는 구성을 거부한다.

### 데이터와 화면 조작을 구분하는 템플릿

[기본 상세](../crates/nuages/src/ui/detail.html)와 [도서 상세 예제](../examples/books/detail.html)는 `record`에서 공개한 필드를 읽는다. [목록](../crates/nuages/src/ui/list.html)에서는 `{% for row in records %}` 안에 같은 구조로 `row.record`, `row.links`, `row.fields` 등이 제공된다. 이 형식은 자동 HTML 화면용이다. JSON은 기존처럼 모델의 공개 이름으로 응답한다.

| 상세 화면 | 전달하는 값 |
| --- | --- |
| `record` | 해당 사용자가 볼 수 있는 데이터와 선택한 관계. 관리자 화면은 지정한 열로 한 번 더 제한한다. 선택기로 보호하는 참조는 허용한 표시값을 사용한다. |
| `caption`, `fields` | 제목과 일반 화면에서 순서대로 표시할 열. `field.heading`인 열은 제목과 중복되므로 본문에서 생략할 수 있다. 전용 게시글 레이아웃은 제목·본문을 따로 그린다. 입력 폼의 `fields`는 기존처럼 입력 위젯이다. |
| `links` | 행별로 만든 `detail`, `edit`, `delete`, `history` 등. 권한이나 경로가 없으면 해당 키가 없다. 목록·관리자 등 화면 전체의 주소는 `urls`에서 읽는다. |
| `actions`, `revision` | 허용된 이름 있는 작업의 주소와 레이블, 변경 시 확인할 현재 버전. 서버는 실제 요청에서 권한과 버전을 다시 확인한다. |
| `key` | 관리 행을 식별하는 키. 목록 열에서 ID를 빼도 선택과 작업에 쓸 수 있다. 모델의 공개 값은 `record`에서 읽는다. |
| `read_only_fields` | 관리 수정 폼에서 현재 권한상 변경이 제한된 표시 열. `fields`는 제출 가능한 입력이다. |
| `media.cover` | 등록된 대표 이미지의 표시 정보. 교체와 삭제 주소는 `links.cover`와 `links.cover_delete`에 있다. |

자동 HTML 화면은 제목을 `record.title`에서, 수정 주소를 `links.edit`에서 읽는다. [이전 템플릿 변경](UPGRADING.md#p59-리소스와-화면-이전)에는 DB 변경이 필요 없다. 일반 열이나 별칭에 `cover`, `detail_url`, `action_url` 같은 이름을 써도 해당 데이터는 `record` 안에서만 그 이름을 갖는다. 예를 들어 `record.cover`는 사용자가 작성한 값일 수 있으므로 이미지 주소로 쓰지 않는다. [같은 이름을 쓴 데이터와 조작 링크의 분리](../crates/nuages/tests/storage/contracts.rs)를 확인할 수 있다. `id`, `version`, `csrf`, `selected` 등 식별·전송 규칙은 유지한다.

### 모델 필드를 폼과 직접 만든 API에서 재사용하기

```rust
let submit = Form::new()
    .field(Input::for_create(Article::TITLE).trim())
    .field(Input::for_create(Article::CONTENT))
    .field(Input::text("confirmation").required());

let edit = Form::new()
    .field(Input::for_update(Article::TITLE).trim())
    .field(Input::for_update(Article::CONTENT));
```

`for_create`는 모델에서 생성 시 빠질 수 없는 필드를 필수로 둔다. `for_update`는 기본적으로 누락을 허용한다. 필요하면 `.required()`로 특정 작업의 필수 키를 정한다. 명시적으로 고른 열의 타입, 레이블, 여러 줄 표시, null 허용, 길이·최솟값을 가져온다. 저장 기본값을 요청에 주입하거나 문서에 공개하지 않는다. `max_len`을 더 짧게 정할 수 있으나 모델의 길이·최솟값·null 허용 범위를 넓힐 수 없다.

선택한 작업에서 쓸 수 있는 일반 문자열·정수·불리언·날짜·시간·소수 필드에 사용한다. 키, 버전, 관계, 계정 자동 할당, JSON 문서나 비공개 열을 일반 폼으로 가져오지 않는다. 관계를 저장할 때는 [기존 대상의 ID 입력](#관계-키를-입력하고-중첩-객체로-읽기)을 사용한다. 리소스별 별칭과 현재 사용자의 권한은 모델 속성이 아니다. 직접 만든 핸들러는 저장 권한을 확인하고 허용된 값만 사용한다.

위 `Form`을 [직접 만든 JSON 경로](WEB.md#직접-작성한-json-경로의-계약)나 `FormView`에 넘긴다. [동일한 열에서 만든 폼과 요청 사례](../crates/nuages/tests/storage/json_contracts.rs)

공개 이름이 다르면 `Input::for_create(Profile::NICKNAME).alias("badge")`처럼 전송 키만 지정한다. 필드의 저장 열이나 모델 이름을 바꾸지 않고 길이·표시 이름·생성 또는 수정 규칙을 가져온다. [입력 별칭과 프로필 등록 검사](../crates/nuages/tests/storage/signup_profile.rs)

### P27 모델의 입력 규칙을 폼에서 좁히기

[Agenda 발표 접수](../examples/agenda/src/talks.rs)처럼 필드마다 허용할 작업을 먼저 정한다. `#[schema(fields(...))]`에 입력으로 허용한 열 중 실제 명령에 필요한 것만 `Form`에 넣는다. 저장 모델의 모든 열이 자동으로 폼에 들어가지는 않는다. `App::model` 등록이나 폼 선언만으로 HTTP 경로가 열리지도 않는다.

```rust
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "events.Talk", table = "events_talk")]
#[schema(fields(id, title, track, price_usd, capacity, remaining(read_only)))]
pub struct Talk {
    pub id: Key<Self>,
    #[column(max_len = 120)]
    pub title: String,
    #[column(max_len = 48)]
    pub track: String,
    pub price_usd: Decimal<18, 2>,
    #[column(min = 1)]
    pub capacity: u32,
    pub remaining: u32,
}

pub fn talk_form() -> Form {
    let t = Talk::cols();
    Form::new()
        .field(Input::for_create(t.title).non_blank())
        .field(Input::for_create(t.track).pattern(r"^[A-Za-z0-9_-]+$"))
        .field(Input::for_create(t.price_usd).non_negative())
        .field(Input::for_create(t.capacity))
}
```

`title`의 120자, `track`의 48자, 정원 최솟값 1과 금액의 정밀도·소수 자릿수는 모델에서 가져온다. 잔여 좌석은 서버가 계산하고 외부 입력으로 받지 않는다. 등록과 수정의 필드가 다르면 같은 열의 `for_update`를 별도 수정 폼에 선택한다. 조건에 맞는 열은 `Talk::CAPACITY`와 `Talk::cols().capacity`로 동일하게 지정할 수 있다.

| 입력 규칙 | HTML·JSON에서 적용하는 동작 |
| --- | --- |
| `non_blank()` | 공백 문자만 있는 문자열을 거부한다. 값 자체를 자르려면 `trim()`을 별도로 선택한다. |
| `pattern(...)` | 텍스트에 JSON Schema 정규식을 적용한다. 전체 값을 확인할 때는 시작과 끝을 지정한다. 잘못된 식은 폼 구성 오류다. |
| `non_negative()` | 고정 소수점의 음수를 거부한다. `"8"`과 `"8.5"`를 받고 소수 둘째 자리 금액으로 표시할 수 있다. 음수 0·초과 자릿수는 기존 소수 규칙에서도 허용하지 않는다. |
| `json_u32()` | 정수 열의 모델 최솟값과 0 중 큰 값부터 4,294,967,295까지 받는다. HTML은 정규 십진 표기, JSON은 숫자 토큰을 사용한다. `Values::integer`로 읽거나 `u32`에 역직렬화한다. |

`i64` 입력은 기존대로 십진 **문자열**이다. 모델이 `i16`·`u16`·`i32`·`u32`를 선언하면 [해당 범위의 숫자](MODEL_FIELDS.md#정수의-범위와-저장-열)를 받는다. `i64` 저장 열에서 입력만 32비트 부호 없는 숫자로 제한할 때 `json_u32()`를 사용한다. `"2"`, `2.0`과 `2e0`은 정수 토큰 `2`와 구분한다. `x-integer-token: true`로 이 요구를 표시한다. 표준 JSON Schema의 `integer`는 수학적으로 정수인 `2.0`도 인정할 수 있다.

`Form::json`과 `Form::encoded`는 같은 규칙으로 검증한다. HTML에서는 컨트롤이 보낸 문자열을 해석하고 JSON에서는 누락·빈 문자열·명시적 NULL·숫자·불리언을 구분한다. 예를 들어 `trim`을 켠 필드의 길이와 패턴은 정규화 후 검사한다. 클라이언트가 전송 전 검사를 한다면 `x-trim`부터 반영한다. [실제 HTML 제출과 JSON 요청 비교](../crates/nuages/tests/storage/forms/contracts.rs)

다른 명령에서 십진 문자열을 직접 받는 경우 `Line::QUANTITY.parse_integer(raw)`로 정수 형식, `i64` 범위와 열 최솟값까지 확인한다. [Shop의 주문 명령](../examples/shop/src/orders.rs)은 이 결과로 같은 상품의 수량을 더할 때도 오버플로를 별도로 확인한다. 허용된 조직과 상품, 재고와 금액은 저장 시점에 확인한다.

### 모델 없는 입력 폼

[Form과 Input](../crates/nuages/src/forms.rs)은 모델에 저장하지 않는 값도 같은 스칼라 형식으로 검증한다. 예를 들어 방문자 이름, 인원과 재확인 코드를 한 번 선언한다.

```rust
let booking = Form::new()
    .field(Input::text("guest").label("Guest name").trim().max_len(10).required())
    .field(Input::integer("count").min(1).required())
    .field(Input::text("entry").secret().required())
    .field(Input::text("verify").confirms("entry"));
```

- `json(bytes)`와 `encoded(bytes)`는 중복 키와 잘못된 입력을 거부하고 `Values`를 반환한다. `get`은 누락과 명시적 NULL을 구분한다. `text`·`integer`·`boolean`은 검증한 값을 읽는다. 키 생략은 기본 허용이며 `required`는 키를 요구한다. `nullable`은 명시적 NULL을 허용한다. HTML에서 비워 둔 일반 선택 입력은 생략으로, `nullable` 입력은 NULL로 해석한다. JSON에서 직접 보낸 빈 문자열은 해당 타입의 검증을 그대로 받는다.
- `trim`은 지정한 일반 문자열에만 적용한다. `secret`과 `confirms`는 화면에 입력값을 다시 표시하지 않는다. `confirms`를 선언한 작업에서는 확인값과 비교 대상이 모두 비어 있지 않은 필수 문자열이다. 비교 대상은 별칭을 적용한 입력 이름으로 지정한다. 확인값은 비교 후 버리며 `validate_with`에는 변환과 비교가 끝난 값만 전달한다.
- [실제 폼과 JSON 테스트](../crates/nuages/tests/storage/forms.rs)는 `FormView::new("booking.check", booking, output_schema, submit).page("/book/", "Check reservation").api("/api/book/")`을 `App::form`에 등록한다. HTML은 GET·POST, API는 POST를 처리한다. 로그인과 CSRF를 확인하고 같은 핸들러에 `Context`와 `Values`를 넘긴다. `ctx.is_form()`으로 성공 후 HTML 이동과 JSON 응답을 구분한다. `Error::field`를 반환하면 폼은 공개 입력을 유지하고 API는 필드 오류를 반환한다. 업무 권한은 해당 핸들러에서 확인한다.

목록이나 승인 대상을 확인하고 폼을 그려야 할 때는 `.page(...)` 대신 `.submit_at("/review/{id}/")`을 사용한다. 같은 주소의 GET은 앱이 `Route::page`로 등록하고 이 폼은 POST만 처리한다. 실패하면 일반 오류 화면을 사용해 예전에 허용된 화면이나 제출값을 다시 보여 주지 않는다. POST 명령에서 현재 회원 자격과 승인 대상 버전을 다시 확인한다. `.api(...)`를 함께 등록해 JSON도 같은 명령에 연결할 수 있다.

### 여러 행을 받는 FormSet

[Shop의 주문 폼](../examples/shop/src/routes/checkout.rs)은 한 번에 여러 상품과 수량을 받는다. 같은 폼을 `Route::post`의 JSON 입력과 `FormView::page`에 전달한다. `FormSet`은 입력을 행별로 검사하고 저장은 앱이 맡는다.

```rust
let line = Form::new()
    .field(Input::positive_i64("product_id").required())
    .field(Input::positive_i64("quantity").required());

let order = Form::new()
    .field(Input::text("idempotency_key").required().non_blank())
    .formset(FormSet::new("lines", line).label("주문 상품").min_rows(1).extra(3));
```

- `Input::positive_i64`는 양의 64비트 정수를 십진 문자열로 받는다. `"2"`는 유효하고 `2`, `"02"`, `"0"`은 거절한다. `Values::list("lines")?`로 배열을 읽거나 `values.into_typed::<PlaceOrder>()?`로 역직렬화한다.
- HTML의 `lines.2.quantity`와 JSON의 `lines[2].quantity` 오류는 `["lines","2","quantity"]`다. 브라우저가 보낸 새 행이 완전히 비었을 때만 건너뛴다. 행 중간에 공백이 있어도 다음 행의 번호는 원래 위치다. JSON의 빈 객체도 검사한다. 선택 그룹은 키 생략과 명시한 빈 배열을 구분한다.
- `extra(3)`은 처음 보여 줄 행 수다. `min_rows`와 `max_rows`로 유효한 제출 행 수를 정할 수 있다. 최대 행 수를 지정하지 않아도 요청 본문 예산과 폼 파서의 제한이 적용된다.
- 행의 `Form::validate_with`는 행 안의 필드를, `FormSet::validate_with`는 정리된 행 전체를 본다. 그룹 검사에서 `row.error("quantity", "invalid_quantity")`로 원래 행을 가리킨다. 상위 폼과 저장 명령에는 빈 행을 뺀 배열이 전달된다. 그 배열의 인덱스로 만든 필드 오류는 기본 HTML 폼이 제출 당시 위치로 복원한다.
- 중복 상품은 [Shop 명령](../examples/shop/src/orders.rs)이 합산하고 오버플로를 거부한다. 다른 앱은 중복을 별도로 처리할 수 있다. 이 폼셋은 독립 폼에 한 단계만 둔다. 모델을 함께 저장할 때는 [자식 쓰기](WEB.md#일반-폼과-api의-자식-저장)를 선언한다.

### 선택지와 반복 입력, 사용자 위젯

```rust
let topics = &[("news", "소식"), ("books", "도서")];
let report = Form::new()
    .field(Input::text("topic").choices(topics).repeated().required()
        .help("한 개 이상의 주제를 고르세요."))
    .field(Input::text("format").required().choices_for(|actor| {
        let mut choices = vec![("short".into(), "요약".into())];
        if actor.is_some_and(Actor::is_staff) {
            choices.push(("full".into(), "전체".into()));
        }
        choices
    }))
    .field(Input::text("caption").widget("reports/caption.html"));
```

`Input`과 모델의 `FieldOptions`는 `help`, `choices`, `choices_for`, `widget`을 함께 제공한다. 예를 들어 `Schema::new().field(Story::TOPIC, FieldOptions::new().choices(topics))`는 일반 폼과 관리 화면에 선택 목록을 만들고 생성·수정 API도 같은 선택지를 검사한다. 선택지는 한 줄 문자열 또는 정수의 전송값과 레이블 쌍이다. 정수는 `"3"`처럼 정규화한 문자열을 사용한다. nullable인 단일 선택의 빈 HTML 값은 NULL이다. 기존 DB의 열이나 제약은 변경하지 않는다.

- `choices`는 고정 선택지를 선언한다. 공개 요청 스키마의 `enum`에 값이 포함된다. `choices_for`는 폼 표시와 제출 시 현재 계정에 맞는 값을 다시 구한다. 공개 스키마에는 `x-dynamic-choices`만 표시한다. DB를 조회하지 않는 동기 함수이며, 직접 호출하는 `Form::json`·`encoded`와 가입 전 추가 폼에는 계정이 없다. 사용자의 실제 작업 권한은 저장 명령에서 따로 확인한다.
- `Input::repeated`는 추가 입력 또는 독립 폼에서 쓴다. HTML은 `topic=books&topic=news`, JSON은 `{"topic":["books","news"]}`처럼 보내고 `values.list("topic")?`로 순서가 유지된 값을 읽는다. 항목별 변환·길이·선택지 오류는 `["topic","1"]`처럼 0부터 세는 위치를 포함한다. 키 생략과 빈 배열은 구분하고 `required`이면 둘 다 거부한다. 배열에 NULL이나 비밀값은 허용하지 않는다. 고정 항목 수 상한은 추가하지 않는다.
- 선택지가 있는 반복 입력은 다중 선택이다. 선택지가 없는 반복 입력의 기본 위젯은 줄마다 한 항목을 받고 빈 줄을 건너뛴다. 여러 줄을 하나의 항목으로 보내려면 사용자 위젯에서 같은 이름의 컨트롤을 여러 개 보낸다. 단일 입력에 같은 키를 두 번 제출하면 계속 거부한다.

사용자 위젯은 앱이 등록한 템플릿으로 표시 부분만 바꾼다. 예를 들어 `app.template_in("reports", "caption.html", source)`의 `source`에는 아래와 같이 작성한다. `attrs`에 입력 이름과 ID, 필수 여부, 도움말·오류 연결이 있다. 레이블과 도움말은 기본 폼이 그린다. `value`와 `field.options`는 템플릿의 HTML 자동 이스케이프를 유지한다. 비밀값에 사용자 위젯을 붙일 수 없다.

```html
<input class="heading" {{ attrs }} value="{{ value if value is not none else '' }}">
```

[선택지·동적 계정·반복 입력·템플릿과 모델 폼 사례](../crates/nuages/tests/storage/forms.rs)

### 오버라이드와 추가 값

현재는 `#[column(label = "제목", max_len = 120)]`과 `#[column(multiline)]`처럼 모델에 표시·검증 규칙을 지정한다. 다음은 스키마별 오버라이드와 추가 입력을 확장할 때의 규칙이다.

레이블·위젯·별칭·입력 한도를 부분 변경해도 기존 모델 제약은 유지한다. 그대로 저장할 값의 입력 한도가 저장 가능한 범위를 넘으면 선언 오류다. 변환이 있으면 변환 전과 저장 직전의 제약을 구분한다. 그 외의 사용자 정의 타입은 명시적인 변환기와 스키마 설명을 제공한다.

`password_confirm` 같은 추가 입력은 모델의 저장 후보와 분리한다. 비교가 끝나면 확인값을 버린다. 계산 필드와 집계는 출력 전용이며, 필요한 관계·쿼리와 읽기 권한을 선언한다. 두 개 이상의 모델을 바꾸는 업무 작업은 독립 입력을 받을 수 있다. 중첩 응답을 켰다고 중첩 쓰기까지 허용하지 않는다.

### 검증과 표현

아래는 입력이 지켜야 할 의미다. JSON PATCH와 생성된 수정 타입에서는 누락과 명시적 null을 구별한다. HTML은 아래의 [P6 규칙](#p6-선택-입력의-저장-의미)으로 선택값을 처리한다. [P5의 문제](RESEARCH.md#p5-범용성-검토)와 [현행 회귀 검사](../examples/agenda/tests/agenda.rs)를 구분한다.

1. 현재 [입력 파서](../crates/nuages/src/input.rs)는 최상위와 중첩 객체에서 같은 이름으로 해석되는 JSON 키의 중복을 거부하고 [리소스 바인더](../crates/nuages/src/resource/bind.rs)는 필드별 스칼라 값, JSON 문서와 허용된 null을 받는다. 일반 텍스트에 줄바꿈이 이미 들어 있으면 단일행 필드도 편집할 때 여러 줄 입력으로 표시한다. 폼 제출로 줄바꿈 형식만 바뀌었다면 원래 저장한 값을 보존한다. 폼은 다중 값을 선언한 필드만 여러 값을 허용한다. 허용 목록 밖의 입력은 조용히 버리지 않는다.
2. 누락·명시적 null·빈 값·거짓을 구분해 변환한다. PATCH에서 필드가 없으면 기존 값을 유지하고 있으면 해당 필드 타입을 읽어 변경한다. 생성된 Rust 수정 타입에서는 이를 `Keep`과 `Set`으로 구분한다. 기본 `Option<Option<T>>`만으로 이 구분을 기대하지 않는다. 공백 제거·빈 문자열 변환의 필드별 설정은 확장 목표다. 비밀번호를 임의로 trim하거나 정규화하지 않는다. [바인딩 실험](RESEARCH.md) · [Serde 필드 처리](https://serde.rs/field-attrs.html)
3. 필드 규칙 → 필드 간 비교 → 업무 검사를 적용한다. 필요한 값의 변환에 실패했다면 그 값에 의존하는 검사는 수행하지 않는다. 외부에서 볼 수 없는 필드의 값과 존재 여부를 오류에 노출하지 않는다.
4. 저장 시 서버 공급 값과 허용된 입력을 합치고 최신 권한·상태를 확인한다. 고유성 사전 검사는 사용자 피드백을 돕는다. 최종 무결성은 DB의 실제 제약으로 보장한다.
5. 필드 경로와 안정적인 코드, 지역화 가능한 매개변수를 반환한다. 폼은 비밀값을 제외하고 입력을 다시 보여 준다. JSON은 [공통 오류 계약](WEB.md)을 사용한다.

### P6 선택 입력의 저장 의미

[행사 폼](../examples/agenda/src/lib.rs)의 좌석 수 `Option<i64>`, 내부 메모 `Option<String>`, 승인 여부 `Option<bool>`가 일반 화면과 관리자에서 같은 [바인더](../crates/nuages/src/resource/bind.rs)와 [위젯](../crates/nuages/src/ui/fields.html)을 사용한다. 빈 숫자는 NULL, `0`은 숫자 0이다. 일반 선택 참조의 빈 입력은 NULL이며 정수 키는 양수여야 한다. [중첩 관계의 수정 폼](#관계-키를-입력하고-중첩-객체로-읽기)은 키를 채워 보내지 않으므로 빈 입력으로 기존 연결을 유지한다.

| 사용자의 의도 | HTML 폼에서 구분할 것 | JSON PATCH | 저장 결과 |
| --- | --- | --- | --- |
| 제목만 수정 | 원래 비어 있던 좌석·메모·승인 상태는 그대로 둔다 | 해당 키 생략 | `Keep`. NULL과 빈 문자열을 서로 바꾸지 않는다. |
| 선택 숫자 제거 | 기존 숫자를 비우기 | `null` | `Set(None)`. 숫자 0과 다르다. |
| 빈 메모와 메모 삭제 | 빈 텍스트 저장과 명시적 지우기를 구분할 수 있는 선택 제공 | `""`와 `null` | 필드가 허용하면 각각 빈 문자열과 NULL |
| 승인 여부 변경 | 미결정·승인·거절을 구별하는 컨트롤 | `null`·`true`·`false` | 세 상태를 그대로 왕복 |
| 잘못된 숫자 또는 필수값 누락 | 입력 위치와 재표시 값 보존 | 잘못된 값 또는 허용되지 않는 null | 검증 오류. 행·버전·성공 감사가 바뀌지 않는다. |

- 선택 불리언은 미결정(빈 값)·예(`1`)·아니요(`0`)를 선택한다. 폼에서 키 자체가 빠지면 수정값을 유지하고 생성 시 저장 기본값을 따른다. 일반 불리언은 기존 체크박스 규칙을 유지한다.
- 읽고 쓸 수 있는 선택 텍스트는 입력이 빈 경우만 `note:blank`와 같은 보조 선택을 사용한다. `null`이면 값 없음, `empty`이면 빈 문자열이다. 원래 값과 동일한 선택이 기본이다. 텍스트가 있으면 그 내용을 저장한다. [이전 템플릿](UPGRADING.md#p6-폼과-경로를-사용하는-앱)에 보조 선택이 없으면 신규 또는 기존 NULL은 NULL을, 기존 문자열을 비우면 빈 문자열을 쓴다.
- 보조 키는 실제 해당 입력과 함께 보낸 폼에서만 유효하다. 보조 키 단독, JSON 요청, 권한이 없는 입력에 붙인 경우는 403이다. 모르는 선택값은 422로 해당 보조 입력에 표시한다.
- [쓰기 전용 필드](../crates/nuages/tests/storage/hidden_controls.rs)는 HTML과 관리자 수정 폼에 저장값이나 이전 제출값을 채우지 않는다. 입력을 생략하거나 비워 두면 기존 값이 유지된다. 불리언은 일반 체크박스와 달리 ‘기존 값 유지·예·아니오’ 중에서 선택한다. `required_on_update`나 확인 입력을 지정한 경우에는 새 값을 명시해야 한다. NULL을 허용하는 열을 지우려면 JSON `null`을 보낸다.
- 값 유지는 저장한 결과 기준이다. 유효한 일반 수정 요청은 기존 버전 증가 규칙을 따른다. 승인 여부를 포함해 실제로 달라진 열만 성공 감사에 기록한다. 잘못된 값이나 버전 충돌의 경우 변경·성공 감사가 남지 않는다.

현재 일반 수정 API는 PATCH를 사용한다. 이후 전체 교체를 지원하는 리소스만 PUT을 등록한다. PUT의 누락 처리를 PATCH와 공유하지 않는다. 필수값이 없으면 오류를 반환하고 나머지는 리소스의 교체 규칙에 명시한 값으로 채운다. 비표시·비활성 필드를 초기화하지 않는다.

### 저장 모델과 조회 결과

[리소스 조회](../crates/nuages/src/resource/read.rs)는 모델과 리소스가 선택한 필드, 현재 사용자에게 허용한 필드의 교집합을 JSON으로 반환한다. 가린 필드는 키를 생략해 허용된 NULL과 구분한다. 저장 모델의 범용 `Serialize`나 멤버의 Rust 가시성으로 공개 범위를 결정하지 않는다. 이 결과를 별도 타입으로 표현하는 `Item<M>`은 후속 설계다.

읽기 전용 리소스에서 `Policy::ROW_ACCESS`와 `Policy::FIELD_MASKS`가 모두 없으면 응답에 필요한 열을 앞서 결정할 수 있다. [SQL 선택](../crates/nuages/src/data/query/columns.rs)은 자동 JSON 목록·상세, `ListView`, `Transaction::resource`와 중첩 조회의 마지막 대상에 적용한다. 기존 조직 범위·정책·검색 조건·정렬·페이지 처리를 그대로 사용한다.

- [Board 카드](../examples/board/tests/flows/policy.rs)는 게시 조건을 SQL에서 검사하고 글 ID·제목·작성자 키와 JOIN한 사용자 이름만 읽는다. 본문과 검토 메모는 DB에서 앱으로 가져오지 않는다. [Supply 카탈로그](../examples/supply/src/inventory.rs)는 v1에서 ID와 이름을, v2에서 품번까지 읽는다. 직원도 이 경로에서 재고 수량을 받지 않는다.
- [중첩 조회](../crates/nuages/tests/storage/nested_reads.rs)는 부모들이 참조한 키를 모아 한도에 맞춰 나누어 읽는다. 관계를 연결하는 기본 키는 응답에서 숨겨도 내부적으로 읽는다. 계정 이름은 공개할 때만 함께 조회한다. 열마다 모델 선언의 `Store::read`와 `Store::json`을 사용해 키, 큰 정수와 선택값의 표현을 보존한다. 별칭을 적용하고 공개한 값으로 계산 필드를 만든다.
- 행마다 필드를 가리거나 관계 선택기·하위 대상의 판정이 필요하면 해당 단계는 모델을 읽는다. 자동 HTML 화면, 쓰기 가능한 리소스, 열별 디코더가 없거나 줄일 열이 없는 모델도 기존 전체 조회를 사용한다.

일부 열만 읽은 결과를 완전한 모델로 취급하지 않는다. 조회하지 않은 필수 문자열을 빈 값으로 채우거나 가린 열을 NULL로 저장하면 데이터가 손상된다. 전체 모델이 필요한 명령은 권한이 있는 경로에서 필요한 값을 다시 읽는다. 관계 접근·직렬화 도중 암묵적으로 쿼리하지 않는다.

## 4. 쿼리 의미

### 권한을 적용한 열 선택과 집계

상품을 API나 관리자에 등록한 뒤에도 직원 화면과 보고서가 같은 조건을 사용할 수 있다. [Supply의 상품 등록](../examples/supply/src/inventory.rs)과 [재고 현황](../examples/supply/src/restock.rs)은 등록 이름과 모델을 묶은 `ResourceHandle<Product>` 하나를 공유한다. `builder()`에서 리소스를 구성하고 앱에 마운트한다. 직접 등록 이름을 고르는 기존 `tx.resource::<Product>("inventory.items")?`도 그대로 사용할 수 있다.

```rust
const STOCK: ResourceHandle<Product> = ResourceHandle::new("inventory.items");

fn low_stock() -> Filter<Product> {
    Product::ON_HAND.compare_column(Compare::Lte, Product::REORDER_AT)
}

let (counts, rows, by_threshold) = ctx.read_with(async |db| {
    let mut products = STOCK.read(db)?.filter_expr(low_stock());
    let p = Product::cols();
    let counts = products
        .aggregate(|p| (p.id.count(), p.id.count().filter(p.on_hand.eq(0))))
        .await?;
    let rows = products.branch().values_expr((p.id, p.name, p.on_hand)).page(1).await?;
    let groups = products
        .group_by(|p| p.reorder_at)
        .annotate(|p| (p.id.count(), p.on_hand.sum()))
        .page(1)
        .await?;
    Ok((counts, rows, groups))
}).await?;
```

[핸들](../crates/nuages/src/resource/report.rs)은 이름과 타입만 보관한다. 실행하는 앱에 그 이름이 없으면 `NotFound`, 등록한 모델이나 정책 타입이 다르면 `Forbidden`이다. 별도 정책 표식은 `ResourceHandle<Product, Site>`로 지정한다. 일반 트랜잭션은 익명이고 명령은 해당 트랜잭션에서 확인한 사용자를 쓴다. 조직 리소스는 `in_organization`이나 현재 범위로 멤버십을 확인한다. 다른 앱이나 다음 명령으로 사용자 판정을 넘기지 않는다.

- [직접 작성한 목록](../crates/nuages/src/resource/read.rs)의 `view.objects()`는 `Objects`를, [등록된 조회](../crates/nuages/src/resource/report.rs)의 `STOCK.read(&mut report)?`는 `ResourceQuery`를 반환한다. [`impl ReadScope<Product>`](API.md#화면과-명령에서-같은-보고서-쓰기)를 받는 함수에서 양쪽에 같은 `filter`, `filter_expr`, `refine`과 열 선택·집계를 적용할 수 있다. 범위, 추가 조건, 관리자에서 선택한 열, 접근 가능한 부모 조건을 유지한다. 원본 모델의 저장 권한은 추가되지 않는다.
- `values_expr(columns).page(number)`는 조회 순서와 리소스 페이지 크기에 맞춰 실제 열의 Rust 값이나 튜플을 돌려준다. `ResourceQuery::stream(columns, visit)`은 선택한 열을 순서대로 읽고 방문자 처리를 기다린다. 이때 연결을 점유하므로 오래 걸리는 외부 I/O는 피한다. 이름 변경이나 계산 필드가 적용된 JSON은 기존 `page`를 사용한다.
- 예제의 세 실행은 같은 스냅샷에서 각자 SQL을 실행한다. `group_by`는 전달받은 리소스 조회를 사용한다. 이후에도 원본을 사용하려면 먼저 `products.refine(조건)`으로 분기한다. [정렬과 상위 그룹](#조건부-집계와-상위-그룹)에서 지표를 기준으로 결과를 줄이는 방법을 볼 수 있다.
- `aggregate`는 조건에 맞는 전체 행을 한 번에 줄인다. `group_by_expr(keys).annotate_expr(measures)`로 그룹과 지표를 정한다. `all()`은 모든 그룹을 읽고 `page(n)`은 집계 후 그룹 단위로 자른다. 그룹은 하나의 열 또는 열 튜플이다. 수량 합계는 값이 하나도 없으면 `None`이다. SQL 한 번으로 처리하는 [예제](../crates/nuages/tests/storage/reports/resource.rs)에서는 상품 6개 중 비공개와 재고 0인 상품을 제외하고 두 그룹의 합계 5개와 11개를 읽는다. 조직 및 부모 확인은 별도 조회가 필요할 수 있다.
- 열과 그룹 키는 해당 화면에 공개한 로컬 스칼라만 허용한다. 지표의 식, 조건 분기, 필터가 참조하는 열도 모두 확인한다. `Policy::fields`에서 `fields.deny_aggregate(Product::SKU)`를 지정하면 품번은 볼 수 있어도 그룹 키·지표·지표 내부 조건으로 사용할 수 없다. 일반 필터와 건수 조회까지 제한해야 하는 민감한 열은 `hide`를 사용한다.
- [행별 가림](../crates/nuages/tests/storage/resource_reads.rs)이 있는 `Policy::ROW_ACCESS`에서는 타입을 고정한 위 연산을 `Error::Invalid`로 거절한다. `Policy::FIELD_MASKS`만 쓰면 요청한 필터·정렬에 [SQL로 판단하는 가림](WEB.md#검색-열의-공개-여부를-sql로-판단하기)을 적용할 수 있다. Rust 콜백이 필요한 입력이나 가림 대상인 선택 열·그룹 키·지표·지표 내부 조건은 거부한다. 숨김을 SQL NULL로 간주하거나 앱에서 전체 모델을 읽어 자동 합산하지 않는다. 행별 판단이 필요한 [일반 목록과 건수](../crates/nuages/tests/storage/listing.rs)는 보이는 값으로 판정한다.

### 같은 조회를 여러 형태로 읽기

```rust
projection!(StockLine for Product { id, name, on_hand });
let mut inventory = STOCK.read(db)?.filter(|p| p.on_hand.gt(0));
let first_ids = inventory.branch().values(|p| p.id).limit(5).await?;
let first_cards = inventory.branch().select::<StockLine>().page(1).await?;
let total = inventory.count().await?;
```

요청이나 트랜잭션에 연결된 조회의 `branch()`는 같은 연결과 사용자를 빌린다. 한 분기의 읽기를 마친 뒤 다른 분기를 실행한다. 저장 조회는 `clone()`으로 계획만 복사한다. 두 방식 모두 기존 필터와 정렬을 유지한다. 추가 조건이 필요한 분기에는 `refine(predicate)`나 `branch().filter(|p| …)`를 쓴다.

직접 읽는 저장 모델과 단일 원본 결과 타입은 같은 시작 문법을 쓴다. `Product::limit(5).await?`, `ProductView::limit(5).await?`, `ProductView::get(id).await?`가 예다. `one()`은 결과가 없으면 `NotFound`, 여러 행이면 `MultipleObjects`다. 스키마에 맞춘 표시 변환은 결과를 읽을 때 적용한다. `count()`와 `exists()`는 자식 데이터 조회를 생략해도 선언한 열과 관계의 접근 가능성을 먼저 검사한다.

### 여러 키를 한 번에 조회하기

`get(id)`는 단일 결과를, `get([id])`는 한 칸짜리 목록을 돌려준다. 정수 키와 UUID 키 모두 모델에 맞는 배열, 슬라이스, 벡터와 배열·벡터의 참조를 받는다. 문자열에서 변환할 때 단건인지 목록인지 모호하면 `let id: Key<Product> = text.parse()?;`처럼 키의 타입을 먼저 지정한다. 명시적인 `get_many(&ids)`도 계속 쓸 수 있다. 트랜잭션의 저수준 `tx.get`과 `tx.get_many`는 그대로 유지한다.

키를 직접 넣어 찾는 `ResourceQuery::get`, `ListView::get`과 `view.objects().get`도 일괄 조회와 같은 ID 선택 권한을 요구한다. 등록된 조회가 ID를 공개하지 않으면 `Forbidden`이다. 해당 행에서만 가려진 ID는 단건 조회에서 `NotFound`, 일괄 조회에서 그 위치의 `None`으로 처리한다. `first`나 목록에서 해당 행을 볼 수 있어도 가려진 키로 결과를 연결하지 않는다. [개별 키와 일괄 조회의 대조](../crates/nuages/tests/storage/resource_reads.rs)

[Supply 직원의 재고 확인](../examples/supply/src/stock_check.rs)은 스캔한 순서대로 같은 상품을 여러 번 요청할 수 있다. `get`은 요청한 키가 있는 위치에 공개 결과를 놓는다. 아래 예시는 앞의 `STOCK`과 `Product`를 사용한다.

```rust
let mut report = ctx.snapshot().await?;
let mut products = STOCK.read(&mut report)?;
let a = Key::<Product>::new(1)?;
let b = Key::<Product>::new(2)?;
let first = products.get(a).await?;
let rows = products.get([b, a, b]).await?;
assert_eq!(rows[1].as_ref(), Some(&first));
assert_eq!(rows[0], rows[2]);
report.commit().await?;
```

| 출발점 | 입력한 키와 같은 길이로 받는 값 |
| --- | --- |
| `Product::get(&ids)`, `query.get(&ids)`, `tx.get_many(&query, &ids)` | `Vec<Option<Product>>`. 직접 접근이 허용된 모델에 한한다. |
| `query.select::<Card>().get(&ids)`, `Card::get(&ids)` | `Vec<Option<Card>>`. 저장 조회의 이름 있는 결과는 단일 참조와 컬렉션을 함께 읽을 수 있다. 내부 식별 키는 결과에 추가하지 않는다. |
| `Product::annotate_as::<TaggedProduct>().get(&ids)` | [태그 수를 포함하는 결과](ANNOTATIONS.md#집계-조건으로-여러-키-찾기)를 입력 위치대로 돌려준다. `alias::<TaggedProduct>()`는 조건을 만족한 상품만 같은 위치에 담는다. |
| `Product::with(\|p\| p.category).prefetch(\|p\| p.tags).get(&ids)` | 각 위치에서 미리 읽은 관계에 접근한다. 중복된 부모가 같은 자식 목록을 공유할 수 있다. |
| `items.get(&ids)` | 권한이 적용된 `Vec<Option<Value>>`. 행마다 공개하는 열이 달라도 된다. |
| `items.select::<Card>().get(&ids)` | 고정된 열을 선택한 리소스에서 `Vec<Option<Card>>`를 받는다. |
| `items.values(\|p\| (p.id, p.sku, p.on_hand)).get(&ids)` | [Supply 스캐너](../examples/supply/src/stock_check.rs)가 사용하는 세 열의 튜플을 각 위치에서 받는다. |

필드 하나를 선택하면 `values(...).get(id)`는 그 필드의 타입을 반환한다. 여러 키를 넘기면 같은 조회와 필터를 사용해 각 키의 결과를 담는다. 예를 들어 `Product::values(|p| p.price).get(&ids).await?`는 가격이 `i64`일 때 `Vec<Option<i64>>`를 돌려준다. 저장 모델에서는 [계산식](../crates/nuages/tests/storage/reports/resource/values.rs)과 [단일 관계 경로](../crates/nuages/tests/storage/relations/paths.rs)도 선택할 수 있다. 리소스에서는 역할별로 허용된 로컬 열을 선택한다. 행마다 열이 달라지는 조회는 동적 결과를 사용한다.

선택한 값 자체가 `Option<T>`이면 바깥쪽 `None`은 일치하는 행이 없음을, `Some(None)`은 행이 있지만 선택한 값이 NULL임을 뜻한다. 관계가 없어서 NULL이 된 경우도 같다. `distinct().get(&ids)`는 키별로 값을 찾으므로 서로 다른 상품의 가격이 같거나 한 상품을 여러 번 요청해도 각각의 자리를 보존한다. 여러 상품의 **서로 다른 가격 목록**을 원한다면 `Product::filter(|p| p.id.is_in(ids.iter().copied())).values(|p| p.price).distinct().all().await?`를 사용한다.

조회한 행이 한 건이어야 하면 `one().await?`를 사용한다. 허용된 행이 없으면 `NotFound`, 두 건 이상이면 `MultipleObjects`다. 순서상 첫 결과만 필요하면 `first().await?`를 사용한다. 명시적인 키 조회, 고정 열을 선택한 결과와 권한이 적용된 동적 결과 모두 [기존 필터를 유지](../crates/nuages/tests/storage/resource_reads/first.rs)한다.

[Shop 장바구니](../examples/shop/src/catalog.rs)는 조직 회원 자격을 확인한 뒤 `ProductView::get(lines)`로 상품과 분류, 태그를 함께 읽는다. 같은 상품을 두 번 요청해도 고유 부모 키만 조회하고 일치한 상품의 태그만 묶는다. 다른 조직의 항목은 `None`이다. [관계 결과 검증](../crates/nuages/tests/storage/relations/named.rs)에서 중복 위치마다 소유한 자식 벡터를 반환하며 선택한 타입에 `Clone`이 필요하지 않다. 리소스 조회는 등록된 자식 정책을 유지한다. 저장 모델의 관계 조회로 변환하지 않는다.

- [등록한 리소스](../crates/nuages/src/resource/report.rs)와 `view.objects().get(&ids)`의 결과는 `Vec<Option<Value>>`다. 입력의 순서와 중복을 보존하며, 없는 키·범위 밖의 키·행별로 가려진 키는 모두 `None`이다. 공개 스키마나 호출자의 권한이 ID 자체를 공개하지 않으면 요청 전체를 `Forbidden`으로 거부한다. 조직 선택과 부모 확인도 기존 조회와 같다.
- [조회 실행](../crates/nuages/src/resource/nested.rs)은 중복을 제거한 뒤 조건과 페이지용 바인딩을 제외한 여유에 맞춰 키를 나눈다. 한 묶음을 읽을 때는 일반 목록의 페이지 크기를 적용하지 않는다. 외부 입력으로 받을 목록의 크기는 각 엔드포인트에서 판단한다. 같은 키의 여러 위치를 복원할 때 모델이나 투영 타입에 `Clone`을 요구하지 않는다. 여러 관계의 결과는 같은 연결에서 관계별로 모아 읽는다. 내부 조인에 키를 사용하더라도 이를 공개 필드에 추가하지 않는다.
- [직렬 조회와 대조](../crates/nuages/tests/storage/reports/resource.rs)한 예시에서 서로 다른 상품 4건, 중복 1건과 없는 키 1건은 `get`을 각각 호출하면 SQL 6회·반환 5행, `get(&ids)`로는 SQL 1회·반환 4행이다. 조직·부모 확인이나 [중첩 읽기](../crates/nuages/tests/storage/nested_reads.rs)의 추가 조회는 별도로 센다.
- 여러 SQL의 결과가 같은 시점을 반영해야 하면 스냅샷을 사용한다. `view.objects()`에서는 해당 요청의 스냅샷을 사용한다. SQL 묶음 크기와 별개로 모든 결과를 메모리에 보관하므로 긴 전체 목록은 페이지나 `stream`으로 읽는다.

#### 등록한 크기 안에서 페이지 선택하기

저장 모델의 `query.page((2, 5))`는 5건씩 두 번째 페이지를 요청한다. 권한이 있는 리소스는 `items.page(2)`로 등록한 기본 크기를 쓰고, `items.page((2, 5))`로 이번 조회에서만 더 작은 단위를 지정할 수 있다. 키와 함께 읽는 `load_page`, 열이나 고정 타입을 선택한 페이지, 그룹 결과에도 같은 인자를 쓴다. 커서는 기존 정렬과 범위에 묶인 별도 호출이다.

`PageRequest { number, size }`로도 전달할 수 있다. [Board의 내 글](../examples/board/src/views.rs)은 `/api/mine/?page=2&size=5`를 이 값으로 변환한다. 이 앱이 정한 최대 크기는 10이다. 크기를 생략하면 10건이 기준이고, 0이나 10을 넘는 수를 보내면 400으로 응답한다. 요청한 페이지 크기로 건너뛸 항목 수를 계산한다. [일반 목록과 보고서 비교](../crates/nuages/tests/storage/resource_reads/leaf.rs)

#### 권한이 적용된 정확한 범위

목록의 다음 페이지 유무가 필요하면 `items.page(1).await?`를 사용한다. 이미 표시할 범위가 정해졌다면 `items.offset(5).limit(3).all().await?`로 앞의 다섯 행을 건너뛰고 세 행까지 받는다. `ctx.objects()`와 트랜잭션의 리소스 조회에서 모두 쓸 수 있다. `ReadScope`는 프렐류드에 들어 있다.

- 동적 JSON과 고정 결과 모두 명시적인 `limit`이 필요하고 등록된 페이지 크기를 초과할 수 없다. `limit`과 `offset`을 다시 지정하면 마지막 값이 앞의 값을 대체한다. `limit(0)`은 빈 결과를 요청하며 접근 검사를 생략하는 방법이 아니다.
- 행마다 조건에 필요한 필드가 가려질 수 있으면 노출 가능한 결과를 기준으로 건너뛴다. DB에서 검사할 수 없는 정책은 실제로 더 많은 행을 읽을 수 있다. [행별 가림과 두 실행 경로](../crates/nuages/tests/storage/resource_reads.rs)
- 정확한 범위는 다음 페이지 존재 여부를 알아내기 위한 행을 요청하지 않는다. 조건과 정렬은 범위를 지정하기 전에 정한다. 범위를 선택한 뒤 그 제한을 무시하고 쓰기나 전체 행 수 조회로 돌아갈 수 없다. [관계 값이 있는 범위](../crates/nuages/tests/storage/resource_reads/leaf.rs)

### 모델에서 조건과 정렬 선택하기

저장 전용 모델을 등록했다면 `use nuages::prelude::*`로 시작한다. 다음은 판매 여부와 재고를 따로 저장하는 상품 예다. 실제 [Shop 상품](../examples/shop/src/models.rs)은 가격을 통화별 최소 단위인 `price_minor`에 저장하고 판매 여부 필드는 두지 않는다.

```rust
#[derive(Model)]
#[model(name = "catalog.Product", table = "catalog_product")]
struct Product {
    id: Key<Self>,
    is_active: bool,
    stock: i64,
    price: i64,
}

async fn available() -> Result<Vec<Product>> {
    Product::filter(|p| p.is_active & p.stock.gt(0))
        .order_by(|p| p.price)
        .limit(20)
        .await
}
```

`p`는 모델의 열을 모은 값이다. `p.stock.gt(0)`은 DB에서 평가할 조건을 만든다. 클로저는 쿼리를 구성할 때 한 번 호출되고 행을 읽지 않는다. `await`할 때 현재 실행 범위에서 권한과 조직을 확인한 뒤 가격이 높은 순으로 최대 20행을 읽는다.

| 하려는 일 | 작성법 |
| --- | --- |
| 조건 없이 시작 | `Product::query()` |
| 첫 조건으로 시작 | `Product::filter(\|p\| p.is_active)` |
| 기존 조건에 추가 | `query.filter(\|p\| p.stock.gt(minimum))` 또는 `query.filter_expr(Product::STOCK.gt(minimum))` |
| 원본을 보존하며 분기 | `query.refine(Product::STOCK.gt(minimum))` |
| 가격이 높은 순으로 교체 | `query.order_by(\|p\| p.price)` 또는 `query.order_by_expr(Product::PRICE)` |
| 가격이 같으면 재고가 적은 순으로 | `query.order_by(\|p\| (p.price, p.stock.asc()))` |
| 위 순서를 한 번에 지정 | `query.order_by_expr((Product::PRICE.desc(), Product::STOCK.asc()))` |
| 명시한 정렬 지우기 | `query.clear_ordering()` |

같은 열을 여러 곳에서 쓰면 `cols()`로 한 번만 가져온다. 다음 코드는 위와 같은 조건과 정렬을 만든다. [Shop의 구매자 집계](API.md#통화별로-상위-구매자-조회하기)도 이 방식으로 여러 그룹과 합계를 구성한다.

```rust
let p = Product::cols();
let query = Product::query()
    .filter_expr(p.is_active & p.stock.gt(0))
    .order_by_expr(p.price.desc());
let rows = tx.all(&query.limit(20)).await?;
```

- `p.stock`과 `Product::STOCK`은 같은 타입의 열이다. 상수·열 묶음·클로저는 한 조회 안에서 섞어 쓸 수 있다. 이미 만든 쿼리에서 `.filter_expr(...)`는 조건을, `.filter(...)`는 열에서 조건을 만드는 클로저를 받는다.
- `bool` 열은 위 필터에서 그대로 쓰면 `.eq(true)`, `!p.is_active`는 `.eq(false)`다. 조건을 합칠 때는 `&`, `|`와 괄호를 쓴다. `Option<bool>`은 `.eq(Some(true))`, `.eq(Some(false))`, `.is_null()`로 구분한다. `refine`이나 집계의 조건처럼 `Filter`를 직접 받는 곳에서는 명시적 비교를 쓴다.
- `order_by`는 이전 정렬을 교체한다. 방향을 생략한 열은 내림차순이다. 동점 기준까지 튜플 하나에 담는다. 준비한 정렬은 `order_by_expr`에 단일 열·튜플 또는 정렬 목록의 슬라이스로 전달한다. 조건과 권한은 어느 경우에도 바뀌지 않는다.
- [모델 기본 정렬](ORDERING.md)은 `#[model(ordering = [price, name.asc()])]`로 지정한다. 조회나 리소스에서 명시한 순서가 우선한다. 일반 모델 조회는 기본 키가 빠져 있으면 마지막에 기본 키 오름차순을 추가한다. 이미 키로 순서를 정했다면 이후 기준은 결과에 영향을 주지 않는다.
- [목록과 보고서](API.md#5-orm-자동-처리와-직접-작성한-뷰)에서는 `ctx.objects()`나 `tx.resource::<M>(...)?`에서 이어서 `filter`와 정렬을 쓴다. 이 경로의 필드 공개 정책과 행별 제한은 그대로다. `Model::filter`로 다시 시작하면 원래 조회에 붙은 조건을 물려받지 않는다.

### 정해진 행 수와 페이지 구분하기

페이지 정보가 필요 없으면 필터와 정렬을 마친 뒤 `limit`·`offset`을 지정한다. 예를 들어 가격순으로 21번째부터 최대 10개를 가져오려면 다음과 같이 쓴다.

```rust
let base = Product::filter(|p| p.is_active).order_by(|p| p.price);
let range = base.clone().offset(20).limit(10);
let sql = tx.preview_all(&range)?;
let rows = tx.all(&range).await?;
let total = tx.count(&base).await?;
```

`limit(0)`은 권한 검사를 거쳐 빈 결과를 돌려준다. `offset(n)`만 지정하면 처음 n행을 건너뛴 뒤 나머지를 읽는다. 두 인자는 `u32`이며 호출 순서를 바꿔도 같다. 각각 다시 지정하면 해당 값만 교체한다.

첫 제한을 지정하면 [읽기 전용 범위](../crates/nuages/src/data/rows.rs)인 `BoundedRows<M>`이 된다. `all`, `stream`, `preview_all`에만 전달할 수 있다. 전체 건수·집계·수정이나 다른 페이지에는 원래의 `QuerySet<M>`을 사용한다. 투영과 그룹 조회는 각자 결과에 맞는 제한을 제공한다.

다음 페이지가 필요한 화면은 기존처럼 `page`로 한 행을 더 요청한다. 다음은 이름에 `rust`가 들어가는 태그의 첫 페이지다.

```rust
let query = Tag::filter(|t| t.name.contains("rust")).order_by(|t| t.id);
let page = tx.page(&query, 1, 10).await?;
```

`tx.count(&query).await?`와 `tx.exists(&query).await?`도 같은 조건을 쓴다. [쿼리 구현](../crates/nuages/src/data/query.rs)은 동등·범위·열 비교, `is_in`, `is_null`, `contains`, `icontains`, `belongs_to`, 논리 조합과 `Filter::related`를 지원한다. [Tag와 Link 조회](../crates/nuages/tests/storage/tag_app.rs)에서는 `Filter::related(Link::TAG, Filter::all())`로 연결이 하나라도 있는 태그를 찾는다.

```text
타입 열 또는 허용 목록을 통과한 동적 이름
 → 모델·관계 경로 해석
 → 필수 범위와 요청 필터 조합
 → 투영·정렬·페이지·관계 로딩 계획
 → DB 능력 확인과 SQL 생성
 → 바인딩·실행·행 변환
 → 허용된 출력
```

- 쿼리 빌더는 값으로 조합한다. 복제한 뒤 조건을 바꿔도 원본에 전파하지 않는다. 실행 전까지 I/O가 없으며 한 번 실행된 결과를 다른 요청·사용자에게 공유하지 않는다.
- 조건식은 참·거짓·비교·논리 조합·NULL 판정·관계 존재를 구분한다. 필수 범위는 외부 OR로 풀 수 없는 최상단 AND 조건이다. 빈 IN은 거짓으로 처리한다. 부정과 nullable 컬럼은 SQL의 세 값 논리를 임의로 뒤집지 않는다.
- SQL 식별자는 등록된 모델과 열에서만 얻고 방언에 맞게 인용한다. 값은 바인딩한다. 임의 쿼리 문자열을 필터 문법이나 SQL 식별자로 사용하지 않는다.
- `get`은 기본 키가 범위 안에 없으면 `Error::NotFound`를 반환한다. 조건으로 한 건을 요구하는 `one`은 결과가 둘 이상이면 `Error::MultipleObjects`를 반환한다. `first`는 안정 정렬 후 선택값을 반환한다.
- `page`는 범위·필터를 적용한 뒤 유일한 보조 정렬 키를 더한다. 기본은 한 행을 더 읽어 다음 페이지 유무를 얻는다. 전체 건수는 요청 시에만 조회한다. 깊은 페이지에는 [커서 조회](#커서로-다음-페이지-읽기)를 사용할 수 있다.
- 게시판은 작성자 이름을 JOIN으로 함께 읽고 권한 범위 안의 초안 수를 집계한다. 작성자별로 보이는 글이 있는지 확인하는 EXISTS는 [ORM 테스트](../crates/nuages/src/data/tests.rs)에 있다.

### 자주 쓰는 조회에 이름 붙이기

한 번만 쓰는 조건은 그대로 `Product::filter(...)`로 시작한다. 여러 곳에서 반복하는 조건에는 직접 이름을 붙일 수 있다. 아래 예에서 `available()`은 앱이 선택한 조건이다. 모든 상품을 조회할 때는 생략한다.

```rust
use nuages::prelude::*;

#[queryset(Product)]
impl ProductQueries {
    pub fn available(self) -> Self {
        self.filter(|p| p.is_active & p.stock.gt(0))
    }

    pub fn scarce(self, maximum: i64) -> Self {
        self.available().filter(|p| p.stock.lte(maximum))
    }
}

let all: QuerySet<Product> = Product::query();
let ready = Product::available();
let low = Product::scarce(3).order_by(|p| p.stock.asc());
let budget = Product::filter(|p| p.price.lt(100)).available();
let cards = Product::select::<ProductView>().available().order_by(|p| p.price);
let budget_card = cards.refine(Product::PRICE.lt(100)).first().await?;
```

매크로가 `ProductQueries`라는 확장 트레이트와 모델에서 바로 호출하는 함수를 만든다. 다른 모듈에서 `.available()`처럼 이어 쓰려면 그 모듈에 `use crate::catalog::ProductQueries;`처럼 정의한 트레이트를 가져온다. `Product::available()`에는 모델만 있으면 된다.

- 메서드는 같은 공개 범위로 선언하고 `self`를 값으로 받는다. 조건과 정렬은 `Self`를 돌려준다. 다른 공개 범위가 필요하면 이름이 다른 블록으로 분리한다. 추가 인자는 `maximum: i64`처럼 이름과 타입을 지정한다. 메서드에 타입 매개변수나 `where`를 붙이지 않는다.
- 본문에서 `self.filter`, `self.filter_expr`, `self.order_by`, `self.order_by_expr`와 정렬 클로저를 조합한다. [Shop 주문](../examples/shop/src/orders.rs)의 `Purchase::owned_by(member.user)`는 수신한 조직과 회원 자격을 확인한 뒤 사용한다.
- [Shop 상품 목록](../examples/shop/src/catalog.rs)처럼 `select::<ProductView>()` 뒤에도 이름 붙인 조건과 정렬을 이어 쓸 수 있다. 조건과 정렬은 결과 구조체에 없는 원본 열도 사용할 수 있다. 조회에 이어서 쓸 때는 선택 전후 모두 `filter_expr(Product::STOCK.gt(0))` 또는 `filter(|p| p.stock.gt(0))`을 사용한다. 모델에서 시작하는 클로저는 `Product::filter(|p| …)`로 쓴다. 기존 조회를 유지하면서 조건을 더할 때는 `refine(조건)`으로 분기한다. `clone()`은 데이터나 연결을 복사하지 않으며 결과 타입이 `Clone`일 필요도 없다.
- 관계를 포함한 결과에서 `one()`은 부모를 최대 두 행 확인한다. 여러 부모가 일치하면 자식 목록을 가져오기 전에 `MultipleObjects`를 반환한다. 한 부모가 일치하면 별도 건수 조회 없이 해당 관계를 읽는다. `first()`와 `page(1, 1)`는 여러 건이 일치해도 첫 행의 관계를 읽는다. [같은 조회에서 SQL 횟수와 결과 비교](../crates/nuages/tests/storage/relations/named.rs)
- 등록 리소스에서는 `view.objects().available()` 또는 `report.resource::<Product>("catalog.items")?.available()`처럼 기존 조회에 붙인다. 메서드는 호출한 조회의 권한, 부모, 조직, 필터를 유지한다. 예제의 `is_active`와 `stock`이 이 리소스에서 허용된 열이어야 한다. [Supply](../examples/supply/src/inventory.rs)는 이 방식으로 관리자 목록과 보고서에 같은 재고 조건을 적용한다.
- `Product::available()`은 저장 모델에서 새 조회를 시작한다. 이름을 붙여도 직접 조회 권한이 생기지 않는다. [범위 검사](../crates/nuages/tests/storage/reports/resource.rs)는 같은 메서드를 조건이 다른 직접 조회, 화면, 트랜잭션, 제한된 공개 열에서 호출해 결과를 대조한다.

### 이름 있는 결과와 실행 메서드

한 블록에서 조건, 이름 있는 결과, 합계와 단건 실행을 함께 선언할 수 있다.

```rust
projection!(ProductCard for Product { id, name, price });

#[queryset(Product)]
impl ProductReports {
    pub fn cards(self) -> Selected<Product, ProductCard> {
        self.select::<ProductCard>()
    }

    #[aggregate]
    pub async fn total_stock(self) -> Result<i64> {
        Ok(self.aggregate(|p| p.stock.sum()).await?.unwrap_or(0))
    }

    pub async fn cheapest(self) -> Result<Option<Product>> {
        self.order_by(|p| p.price.asc()).first().await
    }
}

let cards = Product::available().cards().limit(20).await?;
let total = Product::available().total_stock().await?;
let first = Product::cheapest().await?;
```

- `Selected<Product, ProductCard>`는 호출자가 선택한 원본에 필드를 지정한다. [Shop 상품](../examples/shop/src/catalog.rs)은 관계가 포함된 결과를 사용한다. [Supply 재고](../examples/supply/src/inventory.rs)는 관리자의 권한을 유지하면서 공개된 열을 선택한다. 리소스에서 응답을 읽을 때는 기존 `select()`와 같은 필드 제한을 지킨다.
- `#[aggregate]`를 붙인 실행 메서드는 모델 조회와 `ReadScope`에서 같은 집계식을 사용할 수 있다. 예를 들어 `view.objects().total_stock().await?`는 현재 사용자에게 보이는 행만 합산한다. 집계가 금지된 필드는 SQL을 실행하기 전에 거절한다.
- 일반 `async fn`은 직접 모델 조회에서만 호출한다. 전체 모델을 반환할 수 있는 `cheapest()`를 이미 고른 결과나 보호된 리소스에 호출하면 컴파일되지 않는다. 각 실행은 받은 `self`에서 시작한다. 조회를 재사용하려면 호출 전에 분기한다.

### 조회 분기와 SQL 미리보기

`Model::query()`는 저장 모델에서 `QuerySet::new(Filter::all())`로 시작한다. `filter`는 조건을 추가하고 `order_by`는 정렬을 교체한다. `refine`은 기존 조건과 정렬을 유지한 새 계획을 돌려준다. 조건 노드를 공유하며 결과 행과 연결은 저장하지 않는다. [Shop 지출 보고서](../examples/shop/src/spending.rs)처럼 원본의 합계와 페이지에 포함된 주문만의 관계 조회를 나눌 때 유용하다.

```rust
let all = Tag::query().order_by_expr(Tag::ID.desc());
let matches = all.refine(Tag::NAME.contains("rust"));
let planned = tx.preview_page(&matches, 2, 10)?;
let total = tx.count(&all).await?;
let subset = tx.page(&matches, 2, 10).await?;
```

`preview_all`, `preview_page`, `preview_count`는 실행할 트랜잭션에서 직접 조회 권한과 조직 조건을 적용한 뒤 `SqlPreview { sql, bind_count }`를 반환한다. 대상 SELECT는 실행하지 않는다. PostgreSQL의 번호 매개변수와 페이지의 다음 행 확인용 한도·오프셋도 실제 빌더를 따른다. 계정이나 조직 검사를 건너뛰는 저장소 API는 제공하지 않는다. 이름으로 등록한 리소스는 [권한을 적용하는 조회](API.md#등록한-리소스를-보고서에서-읽기)를 사용한다.

SQL은 바인딩 값 없이 진단에 쓴다. 대소문자 비교 SQL의 따옴표 안 값도 가린다. 테이블·열 이름과 조건 구조가 있으므로 외부 응답에 노출하지 않는다. DB의 실행 계획과 구분한다. [세 엔진의 미리보기와 조회 대조](../crates/nuages/tests/storage/reports.rs)

### 필요한 열을 벡터로 받기

목록에 ID와 상품 코드만 필요하면 두 값만 선택할 수 있다. 기존 `project((Item::ID, Item::SKU))`, `let c = Item::cols()`를 쓰는 방식과 `project_with`에서 열을 고르는 방식은 같은 계획을 만든다. 기존 쿼리의 필터·정렬과 조직 범위를 이어 간다.

```rust
use nuages::{data::measure_queries, prelude::*};

#[derive(Model)]
#[model(name = "store.Item", table = "store_item", index(stock, id), check(stock >= 0))]
pub struct Item {
    pub id: Key<Self>,
    #[column(unique, max_len = 24)]
    pub sku: String,
    pub title: String,
    pub description: String,
    pub stock: i64,
}

pub async fn in_stock(tx: &mut Transaction) -> Result<Vec<(Key<Item>, String)>> {
    let available = Item::filter(|i| i.stock.gt(0)).order_by(|i| i.stock.asc());
    let selected = available.project_with(|i| (i.id, i.sku)).limit(20);
    let (items, stats) = measure_queries(selected.all(tx)).await;
    let items = items?;
    assert_eq!(stats.statements, 1);
    assert_eq!(stats.rows_returned, items.len() as u64);
    Ok(items)
}
```

위 함수는 `App::model::<Item>()`으로 등록한 저장 모델의 트랜잭션을 받는다. [리소스로 공개한 모델](API.md#등록한-리소스를-보고서에서-읽기)은 현재 사용자와 함께 `Command::resource`로 접근한다. 조회를 계측하거나 실행 계획을 요청해도 저장 API의 권한은 달라지지 않는다.

- `tx.all(&query)`는 완전한 모델을, `query.project_with(...).all(tx)`는 선택한 값의 벡터를 돌려준다. `.distinct()`, `.limit(n)`이나 [집합 연산](#조회-결과의-집합-연산) 후에도 `.all(tx)`를 호출할 수 있다. 다음 페이지 확인용 행은 추가하지 않는다.
- 열 선택은 원본 쿼리를 빌린다. 나중에 재사용하려면 위처럼 원본을 지역 변수에 보관한다. 선택 열만으로 불완전한 모델을 만들어 쓰기에 넘기지 않는다.
- 결과를 오래 보관할 필요가 없으면 [스트리밍](#대량-조회와-sql-조합)을 고른다. `all`은 최종 벡터의 크기만큼 메모리가 필요하다. 반환 개수는 앱의 요구에 맞춰 `limit`이나 페이지로 결정한다.

### SQL 실행 횟수와 계획 확인하기

같은 `Item` 예제에서 [실행 계획](../crates/nuages/src/db/statement/explain.rs)과 실제 조회를 따로 볼 수 있다. 아래 함수는 열린 트랜잭션을 사용한다.

```rust
pub async fn inspect_items(tx: &mut Transaction) -> Result<()> {
    let q = Item::filter(|i| i.stock.gt(0)).order_by(|i| i.stock.asc());
    let preview = tx.preview_page(&q, 1, 20)?;
    let plan = tx.explain_page(&q, 1, 20).await?;
    assert_eq!(preview.bind_count, plan.bind_count);
    for node in &plan.nodes {
        eprintln!("{} {:?} {:?}", node.operation, node.table, node.index);
    }

    let (page, stats) = measure_queries(tx.page(&q, 1, 20)).await;
    let page = page?;
    assert_eq!(stats.fetches, 1);
    assert_eq!(stats.rows_returned, page.items.len() as u64 + u64::from(page.has_next));
    Ok(())
}
```

| 필요한 정보 | 호출 방식 | DB에서 하는 일 |
| --- | --- | --- |
| SQL 모양과 바인딩 개수 | `preview_all`, `preview_page`, `preview_count` | 쿼리 구성만 한다. |
| DB가 선택한 접근 방법 | `explain_all`, `explain_page`, `explain_count`, `explain_grouped`, `explain_cursor` | 해당 조회를 실제 인자로 준비하고 EXPLAIN을 한 번 실행한다. ANALYZE를 요청하지 않는다. |
| 선택 열·집합 | `selected.explain_stream(tx)`, 기본 열 선택의 `explain_cursor` | 선택·정렬·제한과 커서 위치까지 해당 조회 경로를 따른다. |
| 실제로 실행한 문장과 행 | [`nuages::data::measure_queries(future).await`](../crates/nuages/src/data/measurement.rs) | 원래 작업 결과와 `QueryStats`를 함께 반환한다. 관측을 위한 SQL을 보내지 않는다. |

`QueryPlan.nodes`는 엔진별 연산, 테이블 또는 별칭, 인덱스 이름과 선택적 추정 행 수를 담는다. PostgreSQL은 노드의 예상 출력 행, MySQL은 접근 한 번에 조사할 예상 행을 표시한다. SQLite는 이 수치를 생략한다. 옵티마이저의 조건식·인자·전체 계획은 공개하지 않는다. 객체 이름과 선택도 자체에도 운영 정보가 있으므로 신뢰하는 개발 환경에서만 사용한다.

| `QueryStats` 필드 | 읽는 방법 |
| --- | --- |
| `statements` | 프레임워크가 드라이버에 전달한 시도 횟수다. 오류와 재시도를 포함한다. |
| `fetches` | 위 문장 중 결과 행을 요청한 횟수다. 빈 조회, 스트림, `RETURNING` 쓰기도 포함한다. |
| `bind_count` | 드라이버에 보낸 모든 시도의 매개변수 개수를 더한다. 같은 값도 다른 위치에 다시 바인딩하면 따로 센다. |
| `max_bind_count` | 한 문장에 사용한 최대 매개변수 개수다. 전체 입력이 커져도 묶음 크기가 적절히 유지되는지 본다. 두 값 모두 매개변수의 내용이나 바이트 수를 수집하지 않는다. |
| `rows_returned` | 모델 변환·정책 판정·다음 페이지 확인 행 제거 전 받은 행 수다. `COUNT(*)`가 0을 돌려줘도 결과 행은 하나다. |
| `rows_affected` | 결과 행을 요청하지 않은 실행에서 드라이버가 보고한 값이다. 읽기나 나중에 롤백한 쓰기도 영향을 줄 수 있어 커밋된 변경 건수로 사용하지 않는다. |

측정 범위 안에서 기다린 작업과 중첩 계측을 포함한다. 두 범위를 더하면 중복될 수 있다. 별도 `tokio::spawn` 작업, 연결 초기화, 직접 실행한 마이그레이션 SQL과 드라이버 트랜잭션 제어는 범위 밖이다. 전체 요청에는 인증·권한 확인, 세션 갱신, 스냅샷 고정 SQL이 더해질 수 있다. ORM 자체를 비교할 때는 스냅샷을 먼저 연다. 원본 SQL·행·바인딩 값은 계측기가 보관하지 않는다.

[실제 앱별 측정](ORM_PERFORMANCE.md) · [열 선택과 조직 경계 검사](../crates/nuages/tests/storage/reports/projections.rs) · [동시성·오류 검사](../crates/nuages/tests/storage/resource_reads/measurement.rs)

### 번호 기반 페이지와 커서

`tx.page`와 열 선택·관계·순위 조회의 `Page<T>`는 `items: Vec<T>`, `page: u32`, `has_next: bool`을 제공한다. [리소스 조회](API.md#등록한-리소스를-보고서에서-읽기)에서 T는 정책을 적용한 공개 값이다. `previous_number()`와 `next_number()`는 이동할 수 있는 번호를 `Option<u32>`로 돌려준다. 첫 페이지, 마지막 페이지, 최대 번호에서 경계를 넘어가지 않는다. `map`은 각 행을 바꾸고 이동 정보는 유지한다.

페이지 번호는 1부터 시작한다. 다음 데이터 존재 여부는 한 행을 더 확인하며, 전체 건수는 요청할 때만 센다. 유효한 마지막 페이지보다 큰 번호를 요청하면 빈 목록이 올 수 있다. [커서](#커서로-다음-페이지-읽기)는 정렬된 다음 위치를 전달하므로 별도의 `CursorPage<T>`를 사용한다. 수집 시점 사이의 동시 변경과 페이지 이동을 하나의 스냅샷으로 보장하지 않는다.

### 한 트랜잭션에서 여러 행을 변경할 때

조건부 갱신 `update_where`는 단독으로 실행하면 그 변경을 자동으로 확정한다. 이미 트랜잭션 안에 있으면 그 연결과 범위를 그대로 사용한다. 아래는 이미 권한과 양수 수량을 확인한 뒤 버전 열이 없는 상품의 재고만 바꾸는 경우다.

```rust
let changed = Product::filter(|p| p.id.eq(id) & p.stock.gte(quantity))
    .update_where(|p| p.stock.set_expr(p.stock.expr() - quantity))
    .await?;
```

같은 재고로 주문도 저장하려면 여러 단계를 `atomic`이나 `#[atomic]`으로 묶는다. 이미 연 명령은 `cmd.run` 또는 `tx.run`으로 이어 간다. `for_update`는 조회 후에도 잠금을 유지해야 하므로 쓰기 단위 안에서만 실행한다. 읽기 전용 스냅샷에서는 빈 키 목록을 포함해 잠금과 변경을 거절한다.

```rust
let stock = Product::filter(|p| p.stock.gt(0));
cmd.run(async {
    let products = stock.for_update().get(&ids).await?;
    validate_cart(&products)?;
    save_order(&products).await
}).await?;
```

- `Product::for_update().get(id)`는 행 한 건을 반환한다. 단건과 목록 모두 조건에 맞지 않거나 현재 조직에 없는 키가 하나라도 있으면 `NotFound`다. 권한과 트랜잭션 오류는 그대로 전달된다.
- `for_update().get(&ids)`는 키 오름차순으로 잠근 뒤 입력 순서대로 `Vec<Product>`를 돌려준다. 중복 키는 요청 오류다. 일반 `get(&ids)`는 중복을 유지하고 누락 위치를 `None`으로 남긴다.
- [Shop 구매 확인](../examples/shop/src/spending.rs)은 조직과 회원 확인을 마친 명령에 `cmd.run`으로 구매자별 조건부 변경을 연결한다. 변경 뒤에는 `Command::with`에서 감사나 파일 연결을 같은 명령에 남길 수 있다. 로컬 저장 트랜잭션의 커밋 이후 콜백은 `Transaction::with(async |tx| tx.after_commit(notify))`처럼 등록한다. 저장점 실패 시 해당 범위의 콜백·첨부·감사도 함께 되돌린다.

`tx.lock_many(&query, &ids)`는 겹치지 않는 키를 오름차순으로 잠근다. 누락된 키와 현재 조직 범위 밖의 키를 구분해 노출하지 않는다. `Product::set_many(Product::STOCK, changes)` 또는 필터를 붙인 `query.set_many(Product::STOCK, changes)`는 버전 필드가 없는 모델의 같은 열에 서로 다른 값을 기록한다. `changes`는 `(키, 새 값)`의 목록이다. 현재 행을 기준으로 계산할 때는 아래의 조건부 갱신이나 잠근 값을 사용한다.

`Line::create_many(rows)`는 같은 입력 열을 쓰는 연속 행을 묶어 저장하고 건수를 돌려준다. 누락한 열과 명시적인 NULL을 구분하고 자동 발급한 키가 연속이라고 가정하지 않는다. 각 메서드는 드라이버의 매개변수 수를 고려해 SQL을 나누되 트랜잭션은 유지한다. 저장 도중 일부 키가 누락되거나 제약이 실패하면 후속 커밋도 거부한다. [권한과 부분 실패 검사](../crates/nuages/tests/storage/scoped.rs) · [실제 주문](../examples/shop/src/orders.rs)

### 고유 키로 생성과 갱신 구분하기

조회와 저장을 분리하면 두 요청이 모두 행이 없다고 판단할 수 있다. [고유 키 연산](../crates/nuages/src/data/transaction/unique.rs)은 모델에 선언한 고유 제약을 사용한다. 아래 코드는 `use nuages::prelude::*;`로 시작하고 앱에 등록한 저장 전용 모델을 사용한다. 접근 정책과 감사가 필요한 리소스는 기존 서비스와 [쓰기 처리기](API.md#p10-자동-처리를-교체하는-경계)를 거친다.

```rust
#[derive(Model)]
#[model(name = "warehouse.Bin", table = "warehouse_bin")]
struct Bin {
    id: Key<Self>,
    #[column(unique, max_len = 32)]
    code: String,
    units: i64,
}

#[derive(Model)]
#[model(name = "warehouse.Count", table = "warehouse_count")]
struct Count {
    id: Key<Self>,
    units: i64,
    note: Option<String>,
    version: Revision,
}
```

[현재 앱](#현재-앱과-트랜잭션-고르기)에서 모델 이름으로 호출하면 각 작업이 자체 쓰기 트랜잭션을 사용한다. 이미 열린 `atomic`, `tx.run`, `cmd.run` 안에서는 같은 연결과 조직 범위를 유지한다. 기존 행도 잠그므로 읽기 전용 스냅샷에서는 두 메서드 모두 거절한다.

```rust
let b = Bin::cols();
let (bin, created) = Bin::get_or_create(
    [b.code.set("A".into())], [b.units.set(12)],
).await?;
let (other, inserted) = Bin::update_or_create(
    [b.code.set("B".into())], [b.units.set(8)],
).await?;
```

[Shop 배송 담당자 등록](../examples/shop/src/delivery.rs)은 조직을 선택한 명령의 `cmd.run`에서 회원을 찾거나 생성하고, 권한 검사까지 성공해야 확정한다. 재시도 콜백처럼 쓰기 트랜잭션 `tx`를 빌려 쓰는 경우에는 `tx.get_or_create(key, defaults)`와 `tx.update_or_create(key, values)`를 호출한다. 다음은 같은 트랜잭션에서 여러 행을 삽입하는 예다.

```rust
let b = Bin::cols();
let inserted_rows = tx.insert_many_on_conflict(
    vec![
        vec![b.code.set("A".into()), b.units.set(15)],
        vec![b.code.set("C".into()), b.units.set(2)],
    ],
    b.code, OnConflict::Ignore,
).await?;
```

- 두 단건 메서드는 저장된 모델과 이번 호출에서 생성했는지를 반환한다. `get_or_create`는 기존 행의 수량을 보존한다. `update_or_create`는 일치하는 행을 잠그고 키 외에 지정한 값만 바꾼다. 삽입 시 다른 요청이 먼저 생성하면 저장점을 복구한 뒤 같은 키를 다시 조회한다. 그 키에 행이 없으면 다른 고유 제약 위반을 그대로 돌려준다.
- 키는 단일 고유 열 또는 선언한 복합 고유 제약의 열 전부다. 현재 조직은 트랜잭션이 채운다. 조직 모델은 조직 열까지 포함한 고유 제약을 사용한다. 기본 키·버전·NULL 값·계산식은 검색 키로 받지 않는다. [Shop의 반복 설치](../examples/shop/src/catalog.rs)는 기존 상품의 가격과 재고, 회원의 권한을 보존한다.
- 대량 삽입은 한 호출 안에 같은 대상 키가 반복되면 거부한다. 생성 가능한 값을 모두 준비한다. `Ignore`는 새 행 수만, `Update`는 생성하거나 일치한 행 수를 합쳐 돌려준다. 수량이 그대로여도 일치한 행으로 센다. 복합 키는 `(c.aisle, c.slot)`처럼 열 묶음으로 지정한다. 버전 모델을 기대 버전 없이 덮어쓰는 연산은 거부한다.
- PostgreSQL과 SQLite에서는 지정한 열의 `ON CONFLICT`를 사용한다. MySQL은 고유 키를 지정할 수 없어 먼저 묶음 삽입을 시도한다. 중복으로 실패한 묶음은 저장점에서 복원한다. 단일 정수·텍스트 키에 별도 고유 제약이나 자체 참조가 없고 기본 변환을 사용하면 현재 조직의 기존 키를 한 번에 잠근다. 새 행은 묶음 삽입하고 기존 행은 잠근 기본 키로만 갱신한다. 추가 고유 제약, 복합 업무 키, DB 문자열 비교 차이 등으로 정확한 대응이 어려우면 기존의 행별 키 확인을 사용한다. 조직 키는 모든 방식에서 별도로 적용한다. [동시 생성·조직·중복·실패 검사](../crates/nuages/tests/storage/query_flow/unique.rs)

### 행마다 다른 수정과 삭제

```rust
let c = Count::cols();
let first = tx.insert(vec![c.units.set(8)]).await?;
let second = tx.insert(vec![c.units.set(4)]).await?;
let query = Count::query();
let changed = tx.update_many(&query, vec![
    (first.id, Some(first.version), vec![c.units.set_expr(c.units.expr() - 2)]),
    (second.id, Some(second.version), vec![c.note.set(Some("checked".into()))]),
]).await?;
let current = tx.get(&query, second.id).await?;
let removed = tx.delete_many(&query, &[(current.id, Some(current.version))]).await?;
```

[일괄 변경](../crates/nuages/src/data/transaction/batch.rs)에서 각 키는 한 번만 지정한다. 버전이 없으면 기대 버전에 `None`을 전달한다. 키가 없거나 범위 밖이면 `NotFound`, 접근 가능한 행의 버전이 다르면 `StaleVersion`이다. 쓰기 도중 일부 행이 실패하면 전체 커밋을 막는다. 앞서 완료한 다른 업무를 보존해야 한다면 호출 전체를 [저장점](DATABASES.md#p9-트랜잭션과-취소)으로 감싼다.

- `update_many`에서 생략한 필드는 유지하고 `set(None)`은 NULL로 바꾼다. 버전 모델은 각 행의 버전을 한 번 올린다. 같은 행에서 동시에 변경하는 다른 열의 값을 읽는 식은 DB별 평가 순서 차이 때문에 허용하지 않는다.
- `delete_many`는 모든 대상과 기대 버전을 먼저 확인하고 잠근다. 부모와 자식을 모두 요청하면 연쇄 삭제된 자식도 한 건으로 센다. 요청하지 않은 자식은 건수에서 제외한다. 연쇄 삭제·참조 해제·삭제 제한은 선언한 외래키 규칙을 따른다.
- `tx.delete_where(&query)`는 직접 삭제한 행 수를 반환한다. 버전 또는 명령 첨부 이미지가 있는 모델에는 `delete_many`를 사용한다. [관계·버전·동시 접근 검사](../crates/nuages/tests/storage/expr_update/batch.rs) · [이미지 처리](../crates/nuages/tests/storage/uuid_service.rs)

### 값과 DB 함수

아래 예제는 저장 전용 공연 모델에 조건과 계산을 더한다. `use nuages::prelude::*;`를 사용하고 트랜잭션 `tx`는 애플리케이션이 연다. 실제 Agenda에서는 [등록된 공연 리소스의 권한](../examples/agenda/src/performances.rs)을 거친다.

```rust
#[derive(Model)]
#[model(name = "stage.Showing", table = "stage_showing")]
struct Showing {
    id: Key<Self>,
    title: String,
    starts_at: Option<UtcDateTime>,
    price: Decimal<12, 2>,
    details: JsonDocument,
    version: Revision,
}
```

문자열 열과 계산식은 `s.title.eq("Rust")`처럼 빌린 문자열을 받는다. 입력은 조회를 만들 때 복사한다. 선택 열은 `s.starts_at.eq(now)`와 `s.starts_at.eq(Some(now))`가 같으며, `eq(None)`은 `is_null()`과 같다. 범위 비교에는 NULL을 받지 않는다. 기존 `eq("Rust".into())`는 `eq("Rust")`로 쓰고, 파싱 결과를 바로 비교할 때는 `s.price.lte("12.00".parse::<Decimal<12, 2>>()?)`처럼 입력 타입을 지정한다.

#### 문자 수와 문자열 검색

```rust
let s = Showing::cols();
let query = Showing::filter(|s| s.title.trim().starts_with("서울") & s.title.ends_with("공연"));
let label = s.title.replace("_", " ").substr(1, 24).concat("…");
let rows = query
    .project((s.id, label, s.title.length(), s.title.byte_length()))
    .page(&mut tx, 1, 20)
    .await?;
```

- `length()`는 유니코드 스칼라 값의 개수, `byte_length()`는 UTF-8 바이트 수다. 결합 문자나 여러 코드 포인트를 사용한 이모지는 한 글자로 보이더라도 여러 개로 셀 수 있다.
- `lower()`와 `upper()`는 세 DB에서 ASCII 알파벳만 바꾼다. `trim()`, `ltrim()`, `rtrim()`은 양쪽·왼쪽·오른쪽에서 일반 공백(U+0020)을 제거한다. 탭·줄바꿈은 남긴다.
- `starts_with`와 `ends_with`는 대소문자를 구분해 문자열의 시작과 끝을 검사한다. `%`와 `_`를 문자 그대로 찾는다. 빈 문자열은 NULL을 제외한 모든 값과 일치하고, NULL과의 비교는 미정이다. 계산식에서도 `s.title.lower().contains("rust")`처럼 검색할 수 있다.
- `position`은 대소문자를 구분하는 첫 일치 위치를 1부터 세고, 없으면 0을 반환한다. `%`와 `_`도 문자 그대로 찾는다. `substr(start, count)`의 시작 위치도 1부터다. 길이가 0이면 빈 문자열이다. 시작 위치 0은 오류이며 PostgreSQL의 두 인자는 부호 있는 32비트 정수 범위여야 한다.
- `concat`과 `replace`는 같은 모델의 필수 문자열 열·계산식 또는 문자열 값을 받는다. 빈 문자열을 찾는 치환은 원래 값을 유지한다. 첫 열이 SQL NULL이면 결과도 NULL이다. [세 DB 문자 처리 사례](../crates/nuages/tests/storage/expr_update/scalar/text.rs)
- 앱 고유의 변환은 아래처럼 타입이 있는 표현식을 반환하는 함수로 조합한다. 호출은 쿼리를 구성할 때 끝나고 실제 문자열은 DB에서 계산한다. DB에 이미 있는 연산은 [함수와 집계로 선언](DB_FUNCTIONS.md)할 수 있다.

```rust
fn ticket_label<M>(title: ValueExpr<M, String>) -> ValueExpr<M, String> {
    title.replace("_", " ").concat(" 입장권")
}

let label = ticket_label(Showing::TITLE.expr());
```

#### 현지 날짜와 경과 시간

```rust
let day: Date = "2024-11-03".parse()?;
let s = Showing::cols();
let during = s.starts_at.in_local_day(day, "America/New_York")?;
let query = Showing::query().filter_expr(during).order_by(|s| s.starts_at.asc());
let shows = tx.all(&query).await?;
```

`day.day_range(zone)?`과 `day.month_range(zone)?`는 현지 날짜와 그 날짜가 속한 달의 시작을 포함하고 다음 시작을 제외하는 UTC 구간이다. `in_local_day`와 `in_local_month`가 이 경계를 바인딩한다. 확정 시각이 NULL인 행은 이 조건에 들어오지 않는다. 위 날짜는 뉴욕에서 25시간이어서 두 번 나타나는 01시 30분이 모두 포함된다. [Agenda 공연 조회](../examples/agenda/README.md#현지-날짜로-공연-찾기) · [Shop 승인 월 집계](../examples/shop/README.md#승인-시각-기준-월별-매출)

| 입력 | 사용할 수 있는 연산과 결과 |
| --- | --- |
| `Date`와 `UtcDateTime` | `year`, `month`, `day`는 정수, `trunc_year`와 `trunc_month`는 첫 날짜를 반환한다. |
| `UtcDateTime` | `date`, `time`은 각각 UTC 날짜와 시각을 돌려준다. `UtcDateTime::now()?`는 앱 시계를 한 번 읽어 마이크로초로 저장할 값을 만든다. |
| `LocalTime`과 `UtcDateTime` | `hour`, `minute`, `second`, `microsecond`는 해당 성분을 반환한다. `trunc_hour`, `trunc_minute`, `trunc_second`는 더 작은 단위를 버리고 입력 타입을 유지한다. |
| 같은 타입끼리의 차이 | `end.days_since(start)`는 두 날짜 사이의 일수, `end.micros_since(start)`는 두 시각의 마이크로초 차이다. 부호를 유지하며 자정을 넘어갔다고 가정하지 않는다. |

절대 시각의 성분을 추출하거나 절삭할 때는 UTC를 쓴다. 뉴욕 기준 월별 매출에는 UTC의 `month()` 대신 해당 현지 월의 구간을 사용한다. 시간대는 내장한 IANA 규칙에서 찾는다. 통째로 생략된 날짜의 구간은 비어 있고, 한 UTC 구간으로 표현할 수 없는 역사적 날짜는 `disjoint_local_range` 오류를 돌려준다. UTC 경계가 지원 범위 밖이면 잘라내지 않고 거부한다. [경계와 연산 검사](../examples/agenda/tests/types/calendar_sql.rs)

#### 금액과 반올림

```rust
let s = Showing::cols();
let rows = Showing::query()
    .project((s.price.round(1, Rounding::HalfEven),
              s.price.as_integer(Rounding::HalfAwayFromZero)))
    .page(&mut tx, 1, 20)
    .await?;
```

`abs`는 정수와 고정 소수에 사용할 수 있다. `floor`와 `ceil`은 각각 내림과 올림을 적용한 정수를 반환한다. `round`는 선언한 타입과 소수 자릿수를 유지한다. 예컨대 `19.05`를 소수 첫째 자리로 반올림하면 `HalfEven`은 `19.00`, `HalfAwayFromZero`는 `19.10`이다. `Exact`는 버려지는 값이 있을 때 오류를 반환한다.

`as_integer(mode)`는 소수를 정수로 변환한다. 정수 `7`에 `as_decimal::<8, 2>()`를 적용하면 `7.00`이 된다. 금액 단위 환산은 앱에서 정한다. 중간에 부동소수점을 거치지 않으며, 결과가 들어갈 수 없으면 실패한다. 선택 열은 NULL을 전파한다. [경계값과 버전이 있는 갱신](../crates/nuages/tests/storage/expr_update/number.rs)

#### JSON 경로와 부분 수정

```rust
let s = Showing::cols();
let path = JsonPath::new().key("rooms").index(0).key("label");
let label = s.details.json_path(&path);
let rows = Showing::query()
    .filter_expr(label.exists())
    .project((s.id, label.text()))
    .page(&mut tx, 1, 20)
    .await?;
```

`key("0")`은 객체 키이고 `index(0)`은 첫 배열 원소다. 빈 경로는 전체 문서를 가리킨다. `kind()`는 `object`, `array`, `string`, `number`, `boolean`, `null` 중 하나 또는 SQL NULL을 반환한다.

| 위치의 상태 | `exists()` | `is_missing()` | `is_json_null()` |
| --- | --- | --- | --- |
| 문서 열이 SQL NULL | 거짓 | 거짓 | 거짓 |
| 문서는 있고 해당 경로가 없음 | 거짓 | 참 | 거짓 |
| 해당 위치의 값이 JSON null | 참 | 거짓 | 참 |
| 그 밖의 값 | 참 | 거짓 | 거짓 |

`text()`, `boolean()`, `integer()`는 요청한 종류와 맞지 않으면 SQL NULL을 반환한다. NUL 문자가 들어간 문자열은 `kind()`가 `string`을 반환하지만 `text()`로는 SQL NULL을 돌려준다. 원래 값은 `JsonDocument::get_path`로 읽는다. 정수는 부호 있는 64비트 범위만 받고 소수, 지수 표기, 숫자 모양의 문자열은 자동 변환하지 않는다. JSON 숫자 `-0`의 정수값은 0이다. [조회 사례](../crates/nuages/tests/storage/expr_update/json_edit/lookups.rs) · [엔진별 범위](DATABASES.md#json-문서와-없는-값)

```rust
let changed = tx.patch_json(
    &Showing::query(), row.id, Some(row.version),
    Showing::DETAILS, &path,
    JsonPatch::Set(r#""Main""#.parse()?),
).await?;
```

현재 행 `row`의 버전과 범위를 검사하고 잠금을 얻은 뒤 문서를 읽어 [한 위치를 수정](../crates/nuages/src/data/document/edit.rs)한다. 숫자 정밀도를 보존하려고 수정된 문서 전체를 같은 트랜잭션에서 다시 저장한다. `Set`은 객체의 값을 추가하거나 교체하고 기존 배열 원소 또는 루트를 교체한다. `Remove`는 존재하는 항목을 지우며 뒤의 배열 원소를 당긴다. 부모가 없거나 문서가 SQL NULL이거나 루트를 지우려 하면 쓰지 않는다. JSON null을 저장하는 일과 키를 지우는 일은 구분한다.

#### NULL 위치 고르기

```rust
let s = Showing::cols();
let query = Showing::query()
    .order_by_expr((s.starts_at.asc().nulls_first(), s.id.asc()));
```

`nulls_first()`와 `nulls_last()`는 오름차순·내림차순과 독립적이다. 기본은 양방향 모두 NULL 마지막이다. 모델 열, 선택한 계산식, 집계 정렬과 관계 조회에도 적용한다. 순위나 그룹별 상위 결과에서 구간 키 자체에 정렬을 지정했다면 구간 간 순서에도 반영한다. 커서를 사용할 때는 같은 순서와 NULL 위치를 유지한다. [정렬과 커서](../crates/nuages/tests/storage/seek/ordering.rs)

### 대량 조회와 SQL 조합

직접 조회가 허용된 모델을 예로 든다. `use nuages::prelude::*;`로 시작하고, 예제의 `tx`는 호출자가 연 트랜잭션이다. 여러 페이지에서 같은 시점의 결과가 필요하면 같은 읽기 스냅샷을 사용한다.

```rust
#[derive(Model)]
#[model(name = "desk.Session", table = "desk_session")]
struct Session {
    id: Key<Self>,
    track: String,
    title: String,
    fee: i64,
}

#[derive(Model)]
#[model(name = "desk.Visit", table = "desk_visit")]
struct Visit {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    session: Ref<Session>,
    track: String,
    fee: i64,
    note: Option<String>,
}
```

#### 서브쿼리와 첫 값

발표별로 입장 기록이 있는지와 최신 기록의 요금을 가져온다. 한 발표에 여러 기록이 있어도 발표는 한 번만 나온다.

```rust
let s = Session::cols();
let v = Visit::cols();
let sessions = Session::query();
let visits = Visit::query().order_by(|v| v.id);
let related = visits.subquery::<Session>()
    .related(v.session)?
    .where_outer(v.track, Compare::Eq, s.track)?;
let attended = sessions.refine(related.exists());
let rows = tx.annotate_page(
    attended.project((s.id, s.title)),
    (related.first(v.fee)?, related.first_optional(v.note)?),
    1, 20,
).await?;
```

- `subquery::<Session>()`은 안쪽 조회에서 바깥 행의 모델을 지정한다. `related`는 외래키로, `where_outer`는 같은 타입의 두 열로 연결한다. 둘을 생략하면 바깥 행과 독립적으로 계산한다. 중첩하면 바로 위 행을 참조한다.
- `exists()`는 조건을 만족하는 행의 존재를 확인한다. `!related.exists()`로 없는 경우를 고른다. `s.track.in_query(&visits, v.track)?`는 독립적인 IN, `related.contains(v.track, s.track)?`는 연결 조건이 있는 IN이다. IN의 입력이나 후보에 NULL이 있으면 부정해도 참이 되지 않을 수 있다.
- `first`와 `first_optional`은 안쪽 정렬에 따라 하나를 선택한다. 동점은 기본 키로 정한다. 계산값에는 `first_expr`와 `first_optional_expr`를 쓴다. 일치하는 행이 없거나 선택한 값이 NULL이면 `None`이다. 정렬은 EXISTS·IN의 포함 여부를 바꾸지 않는다.
- 트랜잭션은 실행할 때마다 각 모델의 접근과 조직을 확인한다. 안쪽 조회의 조건·상관 열·결과와 첫 값의 정렬에 공개하지 않은 열을 사용할 수 없다. 일반 서브쿼리는 직접 저장 조회에 사용한다. 리소스의 접근 정책이나 로컬 열만 허용하는 계산식에 임의의 모델을 끼워 넣을 수 없다. [중첩·권한·갱신 검사](../crates/nuages/tests/storage/reports/subqueries.rs)

#### 윈도와 누적 계산

```rust
let v = Visit::cols();
let visits = Visit::query().order_by(|v| v.fee);
let report = visits.project((v.id, v.fee)).window_by(v.session, (
    v.fee.sum().over(Rows::running()),
    v.fee.avg().over(Rows::preceding(2)),
    v.fee.lag(1),
    v.fee.lead(1),
    Ranking::RowNumber,
    Ranking::Rank,
    Ranking::DenseRank,
));
let page = report.page(&mut tx, 2, 20).await?;
```

각 행은 `partition`, `value`, `computed`를 가진다. 필터를 통과한 전체 행에서 구간별 결과를 계산하고 마지막에 페이지 범위를 적용한다. 21번째 행에서도 앞의 두 행을 포함한 평균을 구한다. 합계나 평균에 따로 적용한 조건은 다른 지표와 이웃 행을 제거하지 않는다. 평균은 [합계와 건수](#평균의-정밀도)를 유지한다.

| 범위 | 현재 행에 포함하는 값 |
| --- | --- |
| `Rows::running()` | 구간의 처음부터 현재 행까지 |
| `Rows::preceding(n)` | 앞의 최대 n행과 현재 행 |
| `Rows::between(a, b)` | 앞의 최대 a행, 현재 행, 뒤의 최대 b행 |
| `Rows::all()` | 구간의 모든 행 |

범위는 행 수로 지정한다. `lag(n)`과 `lead(n)`은 같은 구간의 앞·뒤 n번째 값을 읽는다. 해당 행이 없거나 값이 NULL이면 `None`이다. PostgreSQL의 이웃 행 오프셋은 `i32::MAX` 이하여야 한다. `RowNumber`와 행 단위 연산은 동점에서 기본 키로 순서를 정한다. `Rank`와 `DenseRank`는 명시한 정렬값으로 동점을 판단한다. 예를 들어 요금이 20, 20, 10이면 순번은 1·2·3, 순위는 1·1·3, 밀집 순위는 1·1·2다.

구간과 반환할 열은 모델 열로 지정하고 계산할 지표는 최대 여덟 개까지 튜플로 묶는다. DISTINCT 윈도 집계는 지원하지 않는다. `report.stream(&mut tx, visit)`로 한 행씩 읽을 수 있다. [실제 재고 이동](../examples/supply/src/inventory/movements.rs) · [윈도 경계와 동점 검사](../crates/nuages/tests/storage/reports/windows.rs)

#### 조회 결과의 집합 연산

```rust
let sessions = Session::query();
let visits = Visit::query();
let tracks = sessions.project(Session::TRACK)
    .intersection(visits.project(Visit::TRACK))
    .order_by_expr(Session::TRACK.asc())
    .limit(50);
let total = tracks.count(&mut tx).await?;
let page = tracks.page(&mut tx, 1, 20).await?;
```

두 `project`의 결과가 같은 Rust 타입이면 모델이 달라도 결합할 수 있다. `union`은 합집합, `union_all`은 중복을 보존한 결합, `intersection`은 교집합, `difference`는 왼쪽에서 오른쪽의 값을 뺀 차집합이다. `a.union(b).intersection(c)`는 `(a ∪ b) ∩ c` 순서로 계산한다. 각 입력의 권한·범위·필터를 따로 확인한다.

입력별 정렬은 결합 결과에 전달되지 않는다. 결합 후 첫 조회의 열 또는 이름을 붙인 계산식으로 순서를 지정한다. `count`와 `exists`도 같은 선택 열과 정렬 키를 검사하며 SQL에서 결과를 정렬하지는 않는다. 동점은 남은 결과 열로 정한다. 중복 여부는 선택한 결과 열만으로 판단한다. `limit`은 전체 결과에 적용하고 `count`와 `exists`에도 반영한다. `page`, `stream`, `preview_stream`을 지원한다. JSON 문서 전체는 결합할 수 없다. [중복·NULL·여러 모델 검사](../crates/nuages/tests/storage/seek/projected/sets.rs)

#### 선택 열 스트리밍과 커서

```rust
let sessions = Session::query().order_by(|s| s.fee);
let listing = sessions.project((Session::ID, Session::TITLE));
let plan = listing.preview_stream(&mut tx)?;
let mut bytes = 0_u64;
let count = listing.stream(&mut tx, |(_, title)| {
    bytes += title.len() as u64;
    std::future::ready(Ok(()))
}).await?;

let key = CursorKey::generate()?;
let first = listing.cursor_page(&mut tx, &key, None, 20).await?;
if let Some(after) = first.next.as_deref() {
    let next = listing.cursor_page(&mut tx, &key, Some(after), 20).await?;
}
```

한 번 모두 순회할 때는 필요한 열만 `stream`으로 읽는다. 방문 함수가 끝난 후 다음 행을 전달한다. 방문 함수에서 결과를 계속 모으면 그만큼 앱 메모리를 더 쓴다. 중간 오류·취소 시 해당 트랜잭션을 커밋할 수 없다. 조회 중 외부에 전달한 결과는 롤백되지 않는다. `distinct()`·결과 정렬·`limit`을 적용한 조회도 스트리밍할 수 있다.

사용자가 다음 화면을 요청할 때는 `project` **앞에서** 모델 열로 정렬하고 `cursor_page`를 쓴다. 위 예제의 커서에는 요금과 기본 키가 필요하다. 반환하는 튜플에는 ID와 제목만 포함한다. `preview_cursor(&mut tx, &key, after, size)`로 실제 선택 열을 확인한다. 토큰에 담기는 정렬값도 공개 가능한 열이어야 한다. 다른 선택 열·필터·조직의 커서로 이어서 읽을 수 없다. 여러 요청에 걸친 조회는 [같은 커서 키](#커서로-다음-페이지-읽기)를 유지하고 매번 현재 권한을 확인한다. [대량 조회 측정](LOAD.md#p23-대량-조회와-메모리)

### P9 복합 조회와 집계

[Agenda 발표 접수와 보고서](../examples/agenda/README.md#발표-입장과-행사별-보고서)는 직원 권한, 조건부 좌석 변경, 배지 중복 방지와 입장 감사, 행사별 인원·매출·발표 순위를 하나의 앱에서 사용한다. [실제 요청과 응답](../examples/agenda/tests/types/talks.rs)

[조회 조건](../crates/nuages/src/data/query.rs)은 동등·IN·NULL·문자열 포함·참조·논리 조합·관계 EXISTS와 [순서·범위 비교](../crates/nuages/src/data/query/comparison.rs)를 제공한다. `Session::REMAINING.between(1, 5)`는 양끝을 포함한다. `lt`, `lte`, `gt`, `gte`는 값 하나를 받으며 `Session::REMAINING.compare_column(Compare::Lt, Session::CAPACITY)`는 같은 모델과 타입의 두 열을 비교한다. 선택 열의 비교에도 값 자체를 넘긴다. NULL은 `is_null()`과 `is_not_null()`로 확인한다. `ne`와 `!`는 SQL의 NULL 논리를 따른다. 저장 하한은 조회 경계값을 제한하지 않는다. [세 엔진 사용 예](../crates/nuages/tests/storage/comparisons.rs)

`contains`는 대소문자를 구별한다. `icontains`는 세 DB에서 공통으로 ASCII 대문자 A~Z를 소문자와 같게 본다. 그 밖의 문자는 원래 값으로 비교한다. 두 연산 모두 `%`와 `_`를 일반 문자로 찾는다. 언어별 정렬이나 Unicode 전체의 대소문자 변환이 필요한 검색은 별도 기준을 정한다.

#### 커서로 다음 페이지 읽기

`tx.cursor_page(&query, &key, after, size).await?`는 OFFSET 없이 마지막 정렬값 뒤를 읽는다. 첫 요청은 `after = None`, 다음 요청은 받은 `page.next.as_deref()`를 넘긴다. `next`가 없으면 마지막 페이지다. 일반 페이지와 마찬가지로 한 행을 더 읽고 기본 키를 마지막 순서로 보완하며, 기본값은 양방향 모두 NULL 마지막이다. [NULL 위치](#null-위치-고르기)를 바꾸면 새 커서로 시작한다.

[커서](../crates/nuages/src/data/query/cursor.rs)는 실제 필터·바인딩 값, 모델, 정렬 순서와 조직을 포함해 HMAC으로 인증한다. 이 키는 인가를 대신하지 않는다. 매번 호출자의 현재 권한으로 쿼리를 다시 만들고 조직을 확인한다. 변경된 조건에 예전 커서를 보내면 `Error::Invalid("cursor")`다. `CursorKey::new`에는 앱이 별도로 관리하는 32바이트 비밀을 사용한다. `CursorKey::generate()?`로 실행 시 준비한 키는 해당 인스턴스에서만 유효하다.

토큰의 경계값은 암호화하지 않는다. 비공개 열이나 JSON 문서로 커서를 만들 수 없다. 클라이언트에게 정렬값을 보여 줄 수 없는 경우 서버 내부에서 커서를 보관한다. [경계 행 삭제와 삽입 검사](../crates/nuages/tests/storage/seek.rs)처럼 앞쪽 행의 위치가 달라져도 마지막 값에서 계속한다. 읽는 도중 정렬값 자체가 바뀌는 경우까지 고정하는 스냅샷은 아니다.

[등록된 리소스의 커서](API.md#권한이-적용된-목록을-커서로-이어-읽기)는 `view.objects().cursor_page(&key, after)` 또는 `tx.resource::<M>(name)?.cursor_page(&key, after)`로 읽는다. 자동 기본 키와 요청 정렬 모두 모델·출력 스키마·계정에 공개돼 있어야 한다. 정렬값이 행마다 숨겨질 수 있으면 번호 페이지를 사용한다.

#### 관계별 읽기와 페이지

[관계 조회](../crates/nuages/src/data/query/relations.rs)는 저장 서비스에서 등록과 조직을 확인한 부모·자식 쿼리를 받는다. `project`에는 공개한 열이나 그 튜플을 넘긴다. 결과 타입도 같은 구조다. 모델 전체를 다시 만드는 과정이 없다.

```rust
let shows = QuerySet::new(Show::OPEN.eq(true)).order_by_expr(Show::PRIORITY.asc());
let speakers = QuerySet::new(Speaker::LISTED.eq(true));
let page = tx.join_page(
    shows.project((Show::ID, Show::NAME)),
    Show::LEAD, speakers.project(Speaker::NAME), 1, 20,
).await?;
let ids: Vec<_> = page.items.iter().map(|((id, _), _)| *id).collect();
let tickets = QuerySet::new(Ticket::VALID.eq(true)).order_by_expr(Ticket::SEAT.asc());
let seats = tx.prefetch(&shows, &ids, Ticket::SHOW, tickets.project(Ticket::SEAT)).await?;
```

- 직접 조회에서는 `shows.project(Show::ID).page(&mut tx, 1, 20)`으로 지정한 열의 한 페이지를 읽는다. [권한이 적용된 조회](#권한을-적용한-열-선택과-집계)는 `scope.values(|s| s.id).page(1)`을 사용한다. `join_page`는 자식 조건을 LEFT JOIN의 ON에 넣는다. 참조가 비어 있거나 조건을 통과한 대상이 없으면 `None`이다. 대상은 있지만 선택한 열이 NULL이면 `Some(None)`이다.
- `prefetch`의 결과는 부모 키를 기준으로 묶은 목록이다. 보이는 자식이 없는 키는 결과 맵에서 빠진다. 부모 조건을 다시 검사하므로 다른 조직의 키를 섞거나 페이지 조회 후 접근 권한이 바뀌어도 범위를 넓히지 않는다.
- `prefetch_through`는 중간 모델의 필터와 정렬도 적용한다. 다중 관계마다 별도 목록을 얻으며 페이지를 증식시키지 않는다. 키를 중복 제거하고 기존 필터의 바인딩 수를 반영해 나눈다. [혼합 키와 조회 횟수 검사](../crates/nuages/tests/storage/relations.rs)는 1개, 20개, 905개의 부모를 읽는다.

#### 공통 열 선택과 권한

[`projection!`의 선택 옵션](API.md#리소스와-응답이-열을-공유할-때)은 읽을 열을 직접 열거한다. 자동 리소스의 `read_as`, 구조체를 반환하는 `page_as`, 관리자가 표시할 `columns`는 같은 모델 열을 참조한다. 각 호출에서 필요한 기능만 선택하며, 입력 폼과 수정 가능한 필드는 모델·스키마·권한에 따라 결정한다.

| 상황 | 호출과 처리 |
| --- | --- |
| 고정된 공개 필드 | `#[projection(read)]`를 선언하고 `.read_as::<Card>()`로 리소스를 읽기 전용으로 만든다. 관리 화면만 고를 때는 `.columns::<Card>()`를 사용한다. |
| 직원별 열 또는 행별 권한 | `select::<Card>()`는 현재 리소스와 직원에게 허용된 고정 열만 조회한다. 행마다 달라지는 열이나 중첩 객체, 선택기와 문서 열은 리소스의 `page`로 읽는다. [제한 검증](../crates/nuages/tests/storage/reports/resource.rs) |
| 자동 HTML 입력 배치 | `Card::columns()`를 `field_order`나 `fieldset`에 전달한다. 이때는 모든 열이 해당 폼에서 수정 가능한 입력이어야 한다. 키·읽기 전용 열까지 포함한 목록은 표시용으로 두고 입력 열은 따로 고른다. |
| 타입으로 고정한 JSON 응답 | `#[projection(dto)]`는 저장 열의 변환과 공개 스키마를 따른다. 선택한 속성은 모두 포함하며, SQL NULL은 JSON `null`로 나타낸다. 선택 문서의 JSON null은 `{"value":null}`로 구별한다. 입력용 역직렬화는 생성하지 않는다. |

#### 관계까지 포함하는 사용자 정의 DTO

[Shop 카탈로그](../examples/shop/src/catalog.rs)는 전체 모델을 직렬화하지 않는다. ID·코드·통화는 원본 저장 형식으로, 표시 수량은 지정한 문자열 규칙으로, 카테고리와 태그는 별도의 타입으로 응답한다.

```rust
projection! {
    #[projection(dto)]
    pub ProductView for Product {
        id, code, name, currency,
        #[projection(wire = dto::NonNegativeInteger)]
        #[from_query(display)] price_minor,
        #[projection(wire = dto::NonNegativeInteger)]
        #[from_query(display)] stock,
        #[from_query(one = Category)] category: Option<NamedRef>,
        #[from_query(many = Tag, through = Product::TAGS)] tags: Vec<NamedRef>,
    }
}
```

DTO만 선언하면 자체 공개 스키마가 없는 저장 모델에서도 명시적으로 선택한 조회 가능 열을 쓸 수 있다. 비공개 열, 쓰기 전용 열과 원시 외래키는 선택할 수 없다. 이 선언은 모델의 공개 필드나 저장 조회 범위를 변경하지 않는다. 관계는 기존 FromQuery가 선택한 결과를 직렬화한다. 자식의 Serialize와 JsonSchema가 같은 구조를 표현해야 한다. 선택 참조가 없으면 null, 컬렉션이 비었으면 빈 배열이다. 저장 열을 그대로 노출하지 않으며 관계 조회 권한과 업무별 회원 확인은 유지한다. 표시 문자열의 형식을 직접 지정하는 wire는 출력 명세용이므로 실제 표시 변환과 일치해야 한다.

`projection(read)`는 계속 리소스의 로컬 필드 집합이다. 사용자별로 관계가 가려지는 화면은 대상 리소스와 선택기를 명시하고 요청자의 범위 안에서 조회한다. DTO가 사용자나 소유자를 추론하지 않는다.

#### 같은 다대다 관계 읽고 변경하기

상품과 태그처럼 두 대상의 연결만 필요한 경우 부모의 모델 선언에 관계 이름과 대상을 적는다.

```rust
#[derive(Model)]
#[model(name = "shop.Product", table = "shop_product", many_to_many(tags = Tag))]
struct Product {
    id: Key<Self>,
    name: String,
}

let app = App::new("Shop").model::<Product>().model::<Tag>();
let products = Product::filter(|p| p.tags.name.eq("Paper"));
Product::TAGS.edit(&mut tx, product_id)?.add(&tag_ids).await?;
Product::TAGS.edit(&mut tx, product_id)?.replace(&new_ids).await?;
Product::TAGS.reverse().edit(&mut tx, tag_id)?.remove(&[product_id]).await?;
```

양쪽 모델을 등록하면 `ProductTagsLink`가 함께 등록된다. `App`과 `Migrations`에서 같은 스키마를 생성한다. 이 예에서는 `shop_product_tags` 테이블에 정수 기본 키, 두 필수 참조 `source_id`와 `target_id`, 쌍의 고유 제약과 역방향 색인을 둔다. 정수와 UUID 참조는 각 대상의 저장 타입과 일치한다. 같은 모델로 향하는 `many_to_many(related = Self)`도 방향을 유지한다. 한 방향을 추가해도 반대 방향이 자동으로 생기지 않는다.

- 범위가 없는 모델에서는 한쪽을 삭제하면 연결 행만 함께 삭제한다. 캐시를 사용하는 보고서는 양쪽 모델과 연결 모델을 모두 무효화 대상으로 등록한다. 조직별 모델은 부모의 조직 열을 포함한 고유 제약·색인과 복합 외래키를 사용하며, 연결이 있는 동안 삭제를 제한한다.
- 양쪽 모델에 모두 직접 접근할 수 있을 때만 자동 연결 모델을 직접 조회하고 편집할 수 있다. 연결 자체에 감사나 정책이 필요하거나 수량·상태 등 별도 속성이 있으면 중간 모델을 직접 선언한다.
- 기존 테이블을 채택할 때는 이름과 열의 순서, 키, 고유 제약, 색인과 삭제 정책까지 비교한다. [Shop](../examples/shop/src/models.rs)은 `many_to_many(tags = Tag, link = ProductTag, table = "shop_product_tag", from = product, to = tag)`로 기존 `shop.ProductTag`와 `product_id`, `tag_id`를 그대로 쓴다. [이전 검사](../examples/shop/tests/commerce/upgrade.rs)는 변경 전 연결 키와 조직·태그가 일치하는지 확인한다.

직접 만든 중간 모델과 핸들을 쓰는 경우에는 `many_to_many(tags = Tag, through = Product::TAGS)`로 기존 관계를 연결한다. 이 선언은 새 테이블을 추가하지 않는다.

```rust
use nuages::data::ManyToMany;

impl Product {
    pub const TAGS: ManyToMany<Product, ProductTag, Tag> =
        ManyToMany::new(ProductTag::PRODUCT, ProductTag::TAG);
}

Product::TAGS.edit(&mut cmd, product.id)?.add(&tags).await?;
let named = Tag::filter(|t| t.name.eq("Paper"));
let products = Product::query().filter_expr(Product::TAGS.matching(&named)?);
```

- [상품 카드](../examples/shop/src/catalog.rs)의 `#[from_query(many = Tag, through = Product::TAGS)]`는 페이지에 포함된 상품의 태그만 묶어 읽는다. `query`와 `links`로 대상과 연결에 각각 조건을 붙일 수 있다. 직접 조합하는 `through(ProductTag, product, tag)`도 지원한다.
- `edit`은 현재 트랜잭션의 조직 범위를 유지한다. 상품이나 태그에 추가 조건이 있으면 `edit_filtered(tx, &products, id, &tags)`를 사용한다. 교체할 때 기존 대상도 확인하며, 중간 모델에 별도 업무 값이나 필수 감사가 있으면 집합 단위 쓰기를 거절한다. [UUID와 교체 실패 검사](../crates/nuages/tests/storage/through.rs)
- `links_for(id)`는 연결 행 자체의 조회를 만든다. 부모 리소스의 조회 권한은 호출자가 확인해야 한다. [Books](../examples/books/src/authors.rs)는 같은 스냅샷에서 책의 공개 여부를 먼저 확인하고 저자와 연결 키를 함께 조회한다. 연결별 감사와 삭제는 앱 명령이 담당한다.

#### 참조 객체를 한 번에 읽는 경우

[Books의 출판사](../examples/books/tests/library.rs)와 [Lantern의 주제](../dev/lantern/tests/ownership.rs)처럼 한 참조가 좁은 읽기 전용 스키마로 끝나면 단건 키 조회와 번호 페이지가 그 값을 함께 읽을 수 있다. 자식의 계정·조직·추가 조건은 LEFT JOIN의 ON에 적용한다. 부모의 정렬과 다음 페이지 여부는 달라지지 않는다. 참조가 비었거나 대상이 보이지 않으면 중첩 값은 null이다. 보이는 대상의 일부 값만 null인 경우에는 객체를 유지한다.

행별 가림, 더 깊은 관계, 별도 선택기나 합친 SQL의 매개변수 한도가 걸리면 기존 묶음 조회를 사용한다. 자식의 조직 조건 등을 결합할 수 없을 때도 부모를 먼저 조회한다. 반환할 참조 키가 없으면 자식 조회를 생략하고, 키가 있으면 자식의 접근 조건을 검사해 오류를 그대로 전달한다. DB 실행이나 결과 해석에서 발생한 오류는 재시도하지 않는다. 커서와 복수 키 조회, 쓰기 후 응답도 별도 경로다. 요청 안에서 필요한 스냅샷과 권한 검사는 그대로 유지한다. [단건과 묶음 결과 비교](../crates/nuages/tests/storage/resource_reads/leaf.rs)

#### 리소스 페이지에 자식과 집계 연결하기

[Board의 토론 목록](../examples/board/examples/discussion/tags.rs)은 공개 글에서 최신 댓글 두 개와 전체 댓글 수, 게시글 태그와 그 이름을 가져온다. `load_page`는 JSON 별칭을 역으로 해석할 필요 없이 조회 시점의 공개 키를 보존한다.

```rust
let posts = report.resource::<Article>("board.cards")?
    .order_by(|p| p.id).load_page(number).await?;
let comments = report.resource::<Comment>("board.comments")?.order_by(|c| c.id);
let threads = posts.prefetch_with(comments, Comment::POST, 2, Comment::ID.count()).await?;
let tags = report.resource::<ArticleTag>("board.article_tags")?;
let result = threads.prefetch(tags, ArticleTag::POST, 5).await?.into_page();
```

페이지 순서와 다음 페이지 여부는 그대로 유지한다. 모든 부모의 키가 공개돼야 `load_page`를 쓸 수 있다. 키가 가려질 수 있는 일반 화면에는 `page`를 사용한다. 자식 리소스에도 부모를 `nested`로 등록해야 한다. 각 자식 범위는 중첩 부모의 공개 여부와 계정·조직별 권한을 다시 확인한다. 같은 시점의 결과가 필요하면 예시처럼 동일한 스냅샷을 사용한다.

`prefetch_with`의 집계 대상은 미리보기보다 큰 전체 자식 범위다. 자식이 없거나 중첩 부모가 숨겨졌으면 빈 페이지와 `None`을 돌려준다. 보이는 그룹에서 집계 값만 SQL NULL인 경우는 `Some(None)`이다. [페이지별 SQL 수와 숨긴 키 검사](../crates/nuages/tests/storage/nested_reads/batches.rs)

#### 이름 있는 조회 결과와 관계

`select::<T>()`는 원래 조회에 결과 타입을 붙인다. 선택 전후에 같은 조건과 정렬을 쓸 수 있다. `order_by`에 동률을 가르는 기준까지 함께 전달한다. `refine`으로 범위를 좁힌 뒤에도 원래 조회를 다시 사용할 수 있다.

[Supply의 재고 CSV](../examples/supply/src/inventory.rs)는 `view.objects().select::<StockLine>().low_inventory().page(number)`를, [재고 화면](../examples/supply/src/restock.rs)은 `STOCK.read(report)?.low_inventory().select::<StockLine>().page(number)`를 사용한다. 둘 다 같은 재고 수량을 `i64`로 읽어 부족분을 계산한다. 권한과 연결은 각각 호출한 화면과 보고서에서 가져온다.

| 조회 경로 | 호출 | 선택할 수 있는 값 |
| --- | --- | --- |
| 리소스의 `ReadScope` | [`scope.select::<StockLine>().page(number)`](API.md#보이는-열을-구조체로-읽기) | 현재 리소스와 사용자가 읽을 수 있는 고정된 로컬 열. 행별 생략이나 중첩 응답이 필요하면 `scope.page(number)`를 쓴다. |
| 직접 접근이 가능한 모델의 `QuerySet` | `query.select::<Message>().page((number, size))` | 모델의 일반 열과 명시한 관계. 관계를 포함할 때는 연결 모델과 대상도 직접 읽을 수 있어야 한다. |

- `select::<T>().first()`는 부모를 최대 한 행 읽고 `one()`은 최대 두 행으로 중복을 확인한다. [관계가 있는 결과](../crates/nuages/tests/storage/relations/named.rs)에서 `one()`은 여러 부모가 일치하면 자식 조회를 시작하지 않는다. `get(id)`는 기존 조건을 유지한다. 리소스에서 키를 조회하려면 해당 키에도 접근할 수 있어야 한다.
- `select::<T>().offset(10).limit(20).all()`은 요청한 부모 범위만 가져온다. `page(…)`는 다음 페이지 여부를 확인하려고 부모를 한 행 더 읽을 수 있다. 관계가 있는 저장 모델은 부모에 먼저 범위를 적용한 뒤 선택된 부모의 자식만 읽는다. 저장 모델은 `all()`로 전체를 읽을 수 있다. 리소스에서는 등록한 페이지 크기 이하의 `limit`을 명시해야 한다.
- 로컬 열만 고정한 결과는 `cursor_page(&key, after, size)`로 이어 읽는다. 리소스에서는 `cursor_page(&key, after)`가 등록한 페이지 크기를 사용한다. 결과 구조체에서 빠진 정렬 열과 기본 키도 읽기 권한을 확인한다. 정렬이나 리소스가 달라지면 이전 커서를 거절한다. [정렬 열을 생략한 결과와 다른 리소스로 이동한 커서](../crates/nuages/tests/storage/resource_reads/first.rs)
- 권한 리소스는 `scope.select::<StockLine>().page(number)`로, 직접 빌린 트랜잭션은 `query.page_as::<Message>(&mut tx, number, size)`로 실행한다. 권한이 걸린 입력에서 앞선 조건을 여러 보고서에 쓸 때는 `scope.branch()`로 빌린다.

모델 열의 타입을 그대로 사용할 때는 `projection!`에서 열을 선택한다. 아래 예시의 `id`는 `Key<Inquiry>`, `contact`는 `Option<String>`이다. `as`는 결과 필드 이름만 바꾼다. 모델에 열을 추가해도 응답 범위는 늘어나지 않는다.

```rust
projection! {
    #[derive(serde::Serialize, schemars::JsonSchema)]
    pub Message for Inquiry {
        id,
        subject as title,
        message,
        contact,
        received_at,
    }
}

let page = Inquiry::query().order_by(|i| i.id)
    .page_as::<Message>(&mut tx, 1, 20).await?;
```

- 선언 앞의 `pub` 또는 `pub(crate)`가 구조체와 결과 필드에 함께 적용된다. 같은 모듈에서만 쓰면 생략한다. JSON이나 문서용 derive는 앱에서 선택한다.
- 위 예시의 `subject as title`은 응답 이름도 `title`로 바꾼다. [Agenda의 문의함](../examples/agenda/src/inquiries.rs)은 별칭 없이 `subject`를 유지한다. 타입은 매크로로 작성한 모델의 열 선언에서 컴파일할 때 가져오며, DB나 선언을 만든 소스 파일을 읽지 않는다. 사용자 정의 필드는 감싼 Rust 타입을 유지한다. 문자열 표현을 원할 때만 `#[from_query(display)]`를 선택한다.
- 아래의 `one`, `many`도 사용할 수 있다. 관계의 실제 표시 범위를 정하려면 `#[from_query(one = Category)] category: Option<Label>`처럼 관계 속성과 결과 타입을 함께 적는다. [관계 실습](../crates/nuages/tests/storage/relations/named.rs)에서 필터를 둔 참조와 두 컬렉션을 한 페이지로 묶는다. 저장용 쿼리에 필요한 권한과 조직 범위를 유지한다.
- 여러 모델이 결과를 공유하거나 타입 자체를 명시적으로 고정하려면 기존 `#[derive(FromQuery)]`를 사용한다. 두 선언은 같은 필드 선택과 SQL 생성 경로를 쓴다. API 리소스의 노출 범위를 선언하는 `schema!`의 역할은 그대로 유지된다.

[Shop 상품 목록과 상세](../examples/shop/src/catalog.rs)는 같은 결과 구조체를 사용한다. `FromQuery`가 구조체와 같은 이름의 열을 선택한다. 서버가 조직 소속을 확인한 뒤 만든 쿼리와 스냅샷은 호출자가 전달한다.

```rust
#[derive(FromQuery)]
#[from_query(Category, Tag)]
struct Label {
    #[from_query(display)]
    id: String,
    name: String,
}

#[derive(FromQuery)]
#[from_query(Product)]
struct ProductCard {
    id: Key<Product>,
    #[from_query(column = name)]
    title: String,
    #[from_query(one = Category)]
    category: Option<Label>,
    #[from_query(many = Tag, through(ProductTag, product, tag))]
    tags: Vec<Label>,
}

let products = Product::filter(|p| p.stock.gt(0)).order_by(|p| p.id.asc());
let page = products.page_as::<ProductCard>(&mut tx, 1, 20).await?;
```

- `column`은 다른 이름의 모델 필드를 선택한다. 기본값은 Rust 타입을 그대로 유지한다. `display`를 선택한 필드만 문자열로 변환한다. [Agenda의 문의함](../examples/agenda/src/inquiries.rs)은 같은 이름의 다섯 열을 선택하고 내부 제출 키를 읽지 않는다.
- `one`은 부모의 참조를 따라 LEFT JOIN한다. 참조가 없거나 대상이 조건을 통과하지 못하면 `None`이다. 별도 결과 타입 `Person`에서 이름을 `Option<String>`으로 선언했다면 이름이 NULL인 행은 `Some(Person { name: None })`으로 구분된다.
- `many = Ticket, via = show`는 자식의 `show` 참조를 기준으로 묶는다. `through(ProductTag, product, tag)`는 연결 모델, 부모를 가리키는 필드, 대상을 가리키는 필드 순서다. 현재 페이지에 속한 부모 키로 묶음 조회하며 일치하는 자식이 없으면 빈 벡터다. 한 페이지가 바인딩 한도 안에 들면 상품과 분류는 SQL 한 번, 태그 목록은 추가 한 번이다.
- 관계 대상의 기본 쿼리는 해당 모델의 `query()`다. 연결 모델의 기본 쿼리도 마찬가지다. 추가 조건과 정렬은 아래처럼 `QuerySet<T>`를 돌려주는 인자 없는 함수로 지정한다. 대상의 순서와 연결 모델의 순서는 [기존 관계 조회](#한-페이지에-관계를-연결하기)와 같다. 부모 쿼리에서 사용한 별도 조건이 대상 모델에 자동 전파되지는 않는다.

```rust
fn visible_tags() -> QuerySet<Tag> {
    Tag::filter(|t| t.name.ne(String::new())).order_by(|t| t.name.asc())
}

fn ordered_links() -> QuerySet<ProductTag> {
    ProductTag::query().order_by(|l| l.id)
}

#[derive(FromQuery)]
#[from_query(Product)]
struct Tagged {
    id: Key<Product>,
    #[from_query(many = Tag, through(ProductTag, product, tag),
                 query = visible_tags, links = ordered_links)]
    tags: Vec<Label>,
}
```

부모 열을 하나 이상 선택한다. `many`의 결과 타입은 자식의 일반 열과 `one` 관계를 함께 선언할 수 있다. 예를 들어 행사별 출연 순서와 공개된 발표자 이름은 출연 목록 SQL 하나로 읽는다. 발표자가 숨겨지면 출연 기록은 남고 발표자만 `None`이다. `one`의 대상은 일반 열만 선택한다. 컬렉션 아래에 다른 컬렉션이 필요한 경우에는 해당 키를 모아 별도 묶음으로 읽는다. 요청별 값이나 별도로 만든 대상 쿼리를 전달하려면 `project`, `select_related`, `prefetch`, `prefetch_through`를 직접 조합한다. 직접 읽을 수 없는 모델과 비공개 열은 이 경로로도 읽지 못한다. 권한을 적용하는 리소스에는 기존 보호된 조회 API를 사용한다. [NULL·필터·정렬·빈 페이지와 SQL 횟수 검사](../crates/nuages/tests/storage/relations/named.rs)

#### 한 페이지에 관계를 연결하기

[Shop 카탈로그](../examples/shop/src/catalog.rs)는 상품에 분류 한 건과 태그 여러 개를 붙인다. 회원 자격을 확인한 같은 스냅샷에서 분류를 LEFT JOIN으로 읽고, 그 페이지의 상품에 연결된 태그만 추가로 읽는다.

```rust
let products = Product::query().order_by_expr(Product::ID.asc());
let categories = Category::query();
let links = ProductTag::query();
let tags = Tag::query().order_by(|t| t.name.asc());
let rows = products.project(Product::NAME)
    .select_related(Product::CATEGORY, categories.project(Category::NAME))?
    .load_page(&mut tx, 1, 20).await?
    .prefetch_through(&links, ProductTag::PRODUCT, ProductTag::TAG,
                      tags.project(Tag::NAME)).await?
    .into_page();
for ((name, category), tag_names) in rows.items {
    // String, Option<String>, Vec<String>
}
```

- `select_related`는 부모의 외래키를 따라간다. `select_reverse`는 대상 모델에서 부모로 돌아오는 외래키가 단독 또는 현재 조직 내에서 고유할 때만 쓴다. 한 부모에 여러 건이 연결될 수 있으면 `prefetch`를 사용한다. 같은 부모에서 두 번 연결하면 `((부모, 첫 번째 대상), 두 번째 대상)` 순서다. 같은 테이블을 여러 번 참조하거나 자기 자신을 참조해도 각 대상의 조건과 열을 독립적으로 적용한다.
- 필터에 맞는 대상이 없어도 부모는 남고 그 대상은 `None`이다. 대상이 명시한 정렬 열은 연결 순서대로 먼저 사용하고 지정이 없으면 NULL을 뒤에 둔다. 그다음 부모 쿼리의 순서와 기본 키로 동점을 푼다. 기존 `tx.join_page`는 계속 부모 순서만 적용한다. 단일 관계만 읽을 때는 결합한 계획에 `.page(&mut tx, 번호, 크기).await?`를 호출한다.
- `load_page`는 직접 선택한 열이나 결합한 계획으로 한 페이지를 읽는다. 묶음 조회에는 부모 키를 사용하므로 공개 선택 가능한 기본 키가 필요하다. `prefetch(자식의_부모열, 자식_열선택)` 또는 `prefetch_through`를 이어서 호출하면 각각 현재 결과와 정렬된 자식 목록을 묶는다. 대상이 없으면 빈 벡터다. 관계마다 부모 조건과 조직 제한을 다시 확인하고 바인딩 한도에 맞춰 키를 나눈다. `into_page()`는 추가 I/O 없이 번호, 순서와 다음 페이지 여부를 보존한다.
- 이 API는 직접 저장이 허용된 모델에 쓴다. 여러 SQL에서 같은 시점의 데이터를 보려면 [읽기 스냅샷](DATABASES.md#p9-트랜잭션과-취소)을 사용한다. [세 DB용 검사](../crates/nuages/tests/storage/relations.rs)는 1·20·905개 부모의 관계 결과와 쿼리 수를 기존 명시적 방법과 비교한다.

[Shop 지출 보고서](../examples/shop/src/spending.rs)는 통화별로 주문 금액 순위를 매긴 뒤 `load_page`로 현재 페이지의 키를 보관한다. 다음 페이지를 확인하려고 읽은 주문은 항목 조회에서 제외한다. `orders`의 구매자와 조직 조건은 각 묶음에서 다시 검사한다.

```rust
projection! {
    SpendingLine for Line {
        quantity,
        #[from_query(one = Product)]
        product: Option<NamedRef>,
    }
}

let orders = Purchase::owned_by(member.user).order_by_expr(Purchase::TOTAL_MINOR.desc());
let lines = Line::select::<SpendingLine>().order_by(|line| line.product.asc());
let purchases = orders
    .project((Purchase::ID, Purchase::TOTAL_MINOR, Purchase::BUYER_ACKNOWLEDGED))
    .partition_by(Purchase::CURRENCY, Ranking::Rank)
    .load_page(cmd, page, PAGE_SIZE).await?
    .prefetch(Line::PURCHASE, &lines).await?
    .into_page();
```

`purchases.items`의 각 항목은 순위 행과 주문 항목 목록의 쌍이다. 순위의 동점 처리와 `top` 제한을 먼저 적용하고 페이지를 나눈다. 현재 페이지가 비어 있으면 자식 조회 SQL을 실행하지 않는다. [동점·빈 관계와 SQL 횟수 검사](../crates/nuages/tests/storage/reports/windows.rs)

저장 모델의 `prefetch`와 `prefetch_through`는 이름 붙인 결과의 참조나 `select_related`로 만든 계획도 받을 수 있다. 주문 항목마다 상품을 조회하지 않고 한 묶음의 SQL에서 상품을 LEFT JOIN한다. 상품이 대상 조건에서 빠지면 항목의 수량은 유지되고 `product`는 `None`이다. 직접 전달한 키만으로는 접근할 수 없다. 부모와 자식, 중간 모델과 추가 조인 대상의 직접 조회 권한과 조직 조건을 각각 확인한다. 자식의 조인과 필터에 쓰이는 매개변수를 제외하고 남은 범위에서 부모 키를 나눈다. [단일·다대다 경로와 NULL 검사](../crates/nuages/tests/storage/relations/named.rs) · [1·20·905개 부모의 SQL 수](../crates/nuages/tests/storage/relations.rs)

#### 부모를 한 번만 세는 관계 조건

```rust
let paper = tags.refine(Tag::NAME.eq("Paper"));
let matching = links.refine(paper.referenced_by(ProductTag::TAG)?);
let tagged = products.refine(matching.related(ProductTag::PRODUCT)?);
let untagged = products.refine(!matching.related(ProductTag::PRODUCT)?);
let totals = tx.annotate_page(
    products.project(Product::ID),
    matching.related_count(ProductTag::PRODUCT)?,
    1, 20,
).await?;
```

`referenced_by`는 해당 대상을 가리키는 행을, `related`는 해당 자식이 있는 부모를 찾는다. 둘 다 원래 필터와 조직 조건을 적용한다. 순서는 존재 여부에 영향을 주지 않는다. 선택 참조가 비어 있으면 대상이 없으므로 부정한 조건에는 포함된다. 중간 행이 여럿이어도 `tagged`에서 상품 하나는 한 번만 나온다. `related_count`는 조건에 맞는 중간 **행** 수를 센다. 서로 다른 태그 수가 필요하면 연결 쌍의 고유성을 선언하거나 `related_measure`와 `count_distinct`를 사용한다. [다중 관계와 집계 예제](../crates/nuages/tests/storage/relations/eager.rs)

#### 한 행에서 값을 계산하고 결과별로 정렬하기

[공연 판매 내역](../crates/nuages/tests/storage/expr_update/scalar.rs)의 수량·단가·할인은 정수 단위다. 할인이 없는 행은 0을 빼고, 같은 구역에서 최종 금액이 같은 내역을 한 번씩만 표시한다. 트랜잭션에는 해당 공연 범위를 먼저 지정한다.

```rust
let net = (Line::UNITS.expr() * Line::PRICE.expr()
    - Line::DISCOUNT.expr().coalesce(0)).named("net");
let lines = Line::query().filter_expr(net.clone().gt(0));
let top = lines.project((Line::AISLE, net.clone()))
    .distinct()
    .order_by_expr(net.desc())
    .limit(10);
let first = top.page(&mut tx, 1, 5).await?;
let second = top.page(&mut tx, 2, 5).await?;
```

- `project`에 열과 계산식을 섞으면 입력 순서와 타입을 유지한 튜플을 받는다. 위 결과는 `Page<(String, i64)>`다. 페이지를 읽을 때는 `lines.project(net).page(&mut tx, 1, 5).await?`를 호출한다. 계산식은 저장 열을 추가하지 않는다.
- `named`에는 영문자·숫자·밑줄로 구성한 1~63바이트 이름을 쓴다. PostgreSQL의 기본 식별자 한도를 넘겨 잘리거나 대소문자만 다른 이름이 충돌하지 않도록 모델 필드·저장 열·같은 결과의 다른 별칭과 비교한다. 정렬할 계산식에는 별칭을 주고 그 별칭을 선택에 포함한다. 필터와 대입에는 원래 식을 사용한다.
- `project`는 원래 조회의 정렬을 물려받는다. 결과에서 `order_by`를 쓰면 원래 정렬까지 교체한다. 결과에 없는 열로 정렬하려면 모델에서 순서를 지정한 다음 필요한 열을 선택한다. 예를 들어 `Talk::order_by(|t| (t.rating, t.title.asc())).values(|t| t.title)`는 평점 순으로 제목만 읽는다. 원본 조회는 그대로다. 일반 조회에서는 마지막 동률을 기본 키로 결정한다. `distinct()`는 **선택한 값만으로** 중복을 제거하므로 모든 정렬 열이 결과에 있어야 한다. 이때 동률은 남은 결과 열을 선택 순서대로 오름차순 비교해 결정한다. 명시한 NULL 위치가 없으면 마지막에 둔다. `limit`은 페이지를 모두 합한 상한이다. 10번째에서 끝나면 그 다음 원본 행이 있어도 두 번째 페이지의 `has_next`는 거짓이다.
- 직접 조회할 수 있는 모델과 열만 사용한다. `CASE`의 조건·양쪽 분기와 변환 전의 열도 검사한다. [리소스 조회](API.md#등록한-리소스를-보고서에서-읽기)의 필터에 계산식을 쓰면 해당 입력 열의 행별 가림 규칙까지 적용한다. [그룹 키](#계산식으로-그룹-나누기)에는 계산식을 사용할 수 있다. 관계 조인의 참조와 `top_per`의 구분 기준에는 실제 모델 열을 지정한다.

```rust
let discount = Line::DISCOUNT.expr().null_if(0);
let special = discount.clone().is_not_null()
    & (Line::UNITS.gt(1) | Line::PRICE.gt(100));
let label = ValueExpr::when(
    special.clone(),
    ValueExpr::literal("sale".to_owned()),
    Line::AISLE.expr(),
);
let rows = lines.project((label, special.expr(), discount)).page(&mut tx, 1, 20).await?;
```

- `compare_expr(Compare::Gt, other)`는 같은 타입의 열이나 식과 비교한다. 조건을 `&`, `|`, `!` 또는 `and`, `or`로 합친다. SQL에서 NULL 비교를 부정해도 결과가 미정이면 해당 행은 필터를 통과하지 않는다. `Filter::expr()`은 미정을 `None`으로 보존한다. 명시적인 거짓이 필요하면 `.coalesce(false)`를 붙인다. `when`의 조건이 미정이면 두 번째 분기를 택한다.
- `null_if(0)`은 0을 NULL로 바꾼다. NULL이면 `or_else`로 다른 선택 값을 시도하거나 `coalesce`로 마지막 기본값을 지정한다. 정수의 `as_text()`는 십진 문자열을 만든다. 텍스트의 `try_integer()`는 정규화된 부호 있는 64비트 십진수만 읽는다. 빈 문자열, 공백, 소수, 양수의 `+`, 불필요한 선행 0, `-0`, 범위 초과와 NULL은 모두 `None`이다. 계산 자체에서 일어난 정수 오버플로는 변환 전에 오류가 된다.

정수 식에서 `+`, `-`, `*`는 한쪽이라도 `Option<i64>`이면 결과도 `Option<i64>`다. NULL은 그대로 전파된다. 몫과 나머지는 정수로 계산한다.

```rust
let quantity = Line::UNITS.expr().null_if(0);
let rate = net.clone().quotient(quantity.clone()).named("unit_rate");
let left = net.remainder(quantity);
let rows = lines.project((rate.clone(), left))
    .order_by_expr(rate.desc()).page(&mut tx, 1, 20).await?;
```

`quotient`는 0을 향해 소수 부분을 버리고 `remainder`의 부호는 나누어지는 수를 따른다. 예를 들어 -7과 3의 몫은 -2, 나머지는 -1이다. 두 메서드 모두 입력에 NULL이 있거나 0으로 나누면 `None`을 반환하므로 위 예의 `null_if(0)`은 생략할 수 있다. `i64::MIN`을 -1로 나누면 몫을 표현할 수 없어 두 메서드 모두 `Error::Constraint`로 실패한다. 이 오류는 `coalesce`로 대체되지 않는다.

#### 현재 값으로 조건부 수정하기

[마지막 좌석 검사](../crates/nuages/tests/storage/expr_update.rs)는 같은 공연의 마지막 좌석을 두 트랜잭션에서 요청한다. 아래 UPDATE의 결과가 1이면 그 트랜잭션에서 좌석을 배정했다. 0이면 조건을 만족하는 행이 없다. 요청 처리자는 결제 등 후속 작업을 진행하기 전에 커밋 결과도 확인한다.

```rust
let available = Event::filter(|e| e.id.eq(event_id) & e.remaining.gt(0));
let matched = tx.run(available.update_where(|e| [
    e.remaining.set_expr(e.remaining.expr() - 1),
    e.used.set_expr(e.used.expr() + 1),
])).await?;
```

- `update_where`는 단일 할당이나 할당의 배열·벡터를 받아 일치한 행 수를 돌려준다. 미리 만든 할당은 `update_where_expr(values)`에 전달한다. 둘 다 `tx.update_where`와 같은 필터·조직 조건·수정 시각 규칙을 적용한다. 버전이 있으면 키와 기대 버전을 받는 `tx.update`를 사용한다. 보호된 리소스와 감사가 필수인 모델은 기존 정책과 감사 명령을 거친다.
- [열과 식](../crates/nuages/src/data/query/change.rs)은 `i64` 덧셈·뺄셈·곱셈, 같은 타입의 `Decimal` 덧셈·뺄셈과 `ValueExpr::when(condition, yes, no)`를 지원한다. `Column::expr()`는 현재 열을, `ValueExpr::literal(value)`는 상수를 뜻한다. 다른 행을 읽는 CASE 조건과 INSERT의 열 계산은 거부한다.
- MySQL과 다른 DB에서 같은 결과를 얻기 위해 한 UPDATE 안에서 **함께 바꾸는 다른 열**을 참조하지 않는다. 자기 열을 기준으로 계산하는 것은 가능하다. 범위 초과를 반올림하거나 남은 수량을 자동으로 0에 맞추지 않는다.

- [하위 폴더를 조건으로 부모 변경하기](../crates/nuages/tests/storage/expr_update.rs)처럼 변경 대상과 관계 필터의 테이블이 같을 수 있다. 이때 SQLite와 MySQL은 한 SQL 문장 안에서 조건을 만족하는 부모 키를 먼저 구한다. NULL 참조는 제외하므로 자식이 없는 행을 고르는 부정 조건도 유지된다. 여러 문장으로 나뉜 대량 변경은 각 문장이 실행될 때 조건을 다시 평가한다.

#### 그룹 집계

[현재 앱](#현재-앱과-트랜잭션-고르기)에서는 `aggregate`에 열 묶음을 받는 함수를 전달한다. 이 함수는 조회를 구성할 때 한 번 실행한다. 지표나 지표 튜플을 미리 만들었다면 `aggregate_expr(metrics)`로 전달한다. 아래 예는 조직을 이미 선택한 스냅샷 `tx`에서 공개된 발표의 매출과 평점별 건수를 읽는다.

```rust
let talks = Talk::filter(|t| t.visible);
let (totals, groups) = tx.run(async {
    let totals = talks.aggregate(|t| (t.id.count(), t.price.sum())).await?;
    let groups = talks.group_by(|t| t.rating).annotate(|t| t.id.count()).page((1, 20)).await?;
    Ok((totals, groups))
}).await?;
```

그룹을 모두 읽으려면 `talks.group_by(|t| t.rating).annotate(|t| t.id.count()).all().await?`를 사용한다. 그룹을 만들지 않고 행별 결과를 읽을 때는 [Shop 배송 이력](../examples/shop/src/delivery.rs)처럼 `values(|n| (n.id, n.status)).page((number, size))`로 필요한 열을 고른다. 권한이 적용된 `ReadScope`에서는 등록한 페이지 크기를 사용하므로 번호와 선택 함수만 전달한다. [필터·NULL·조직 범위 대조](../crates/nuages/tests/storage/reports/aggregates.rs)

[행사별 보고서](../crates/nuages/tests/storage/reports.rs)는 저장 서비스에서 조직을 선택하고 공개된 발표만 집계한다. `tx.aggregate(&visible, totals)`는 전체 한 행을 반환하고 `tx.grouped`는 선택한 키와 지표를 튜플로 반환한다. 열 이름은 모델 선언에서 가져오고 지표에는 `named`로 중복되지 않는 별칭을 줄 수 있다.

```rust
let visible = QuerySet::new(Talk::VISIBLE.eq(true));
let totals = (
    Talk::ID.count().named("talks"),
    Talk::PRICE.sum().named("total"),
    Talk::PRICE.max().named("highest"),
);
let groups = tx.grouped(
    visible.group_by(|t| t.event).having(Talk::ID.count().gte(2)),
    totals,
).await?;
```

- 원래 필터와 조직 조건은 그룹을 만들기 전에 적용한다. `having`은 그룹을 만든 뒤 적용한다. 명시한 지표 정렬 뒤에는 남은 그룹 키를 오름차순으로 붙여 동점을 푼다. 기본값은 NULL 마지막이다.
- `count`와 `count_distinct`는 NULL을 제외하고 센다. 행 수를 구하려면 기본 키를 센다. `sum`은 정수와 고정 소수점을, `min`과 `max`는 순서 비교가 가능한 열을 받는다. 합산할 값이 없으면 `None`이다.
- 같은 금액을 가진 두 행은 따로 더한다. 고정 소수점은 저장 단위로 합산하며 최종 결과를 선언한 타입에 담을 수 없으면 `Error::Constraint`를 반환한다. SQLite 정수 합계가 계산 중 64비트 범위를 벗어나도 실패한다. 앱에서 가져온 전체 행을 부동 소수점으로 합산하지 않는다.

#### 조건부 집계와 상위 그룹

`group_by`로 묶을 열을 정하고 `annotate`로 반환할 지표를 선택한다. `having`과 `order_by`는 지표를 선택하기 전후 모두 쓸 수 있다. [Shop의 통화별 상위 구매자](../examples/shop/src/approval.rs)는 회원 권한을 확인한 명령에서 조회를 마친다.

```rust
let total = Purchase::TOTAL_MINOR.sum().named("total");
let groups = approved.group_by(|p| (p.currency, p.buyer))
    .annotate(|p| (p.id.count(), total))
    .order_by_expr(total.desc())
    .top_per(|p| p.currency, 10);
let buyers = cmd.run(groups.all()).await?;
```

[Supply의 관리자 집계](../examples/supply/src/inventory.rs)도 같은 순서를 사용한다. `view.objects().low_inventory().group_by(|p| p.reorder_at).annotate(|p| (p.id.count(), p.on_hand.sum())).page(number)`는 공개된 기준 수량별로 상품 수와 재고를 구한다. 등록한 페이지 크기를 사용하며 기존 행 범위와 열 권한을 보존한다. 직접 접근하는 저장 모델은 `page(number, size)`를 사용한다.

리소스에서는 반환 지표 외에 `having` 안의 모든 조건 분기와 정렬에만 쓰는 지표까지 검사한다. 노출하지 않은 열과 집계를 금지한 열은 결과에서 빠져도 그룹의 포함 여부나 순서에 영향을 줄 수 있기 때문이다. [페이지·순위와 접근 거부 검사](../crates/nuages/tests/storage/reports/resource.rs)

[조건부 보고서](../crates/nuages/tests/storage/reports/aggregates.rs)는 같은 행사 안에서 평점별로 묶고 각 그룹의 총액 순으로 조회한다. `filter`는 해당 지표에만 적용한다. 조건에 맞는 행이 없는 그룹도 남으며 해당 건수는 0이고 합계는 `None`이다.

```rust
let talks = Talk::query().filter_expr(Talk::VISIBLE.eq(true));
let total = Talk::PRICE.sum().named("total");
let highly_rated = Talk::ID.count().filter(Talk::RATING.gte(5));
let groups = talks.group_by(|t| (t.event, t.rating))
    .having(highly_rated.gt(0).or(total.gt("10.00".parse()?)))
    .order_by_expr(total.desc())
    .top_per(|t| t.event, 3);
let metrics = (total, highly_rated);
let plan = tx.preview_grouped(&groups, &metrics)?;
let rows = tx.grouped(groups, metrics).await?;
```

- 한 지표의 `filter`에 여러 조건을 붙이면 AND로 결합한다. 조건은 같은 모델에서 읽을 수 있는 열에만 적용한다. 관계 조건은 원래 쿼리에 지정하고 자식별 지표는 `related_measure`로 연결한다. 선택·정렬·그룹·조건에서 권한을 검사한다.
- `having`을 반복하면 AND로 결합한다. 조건끼리 `.and()`, `.or()`, `!`를 사용한다. 합계와 최솟값·최댓값에는 `.is_null()`과 `.is_not_null()`도 쓴다. 별칭은 영문자·숫자·밑줄로 1~63자다. 같은 결과에서 대소문자만 다른 중복 별칭을 거부한다.
- `count().distinct()`는 `count_distinct()`와 같다. `sum().distinct()`와 `avg().distinct()`는 NULL을 제외하고 같은 **값**을 한 번만 사용한다. 금액이 같은 두 결제의 합계를 구할 때는 일반 `sum()`을 쓴다.
- `order_by_expr(total.desc())`는 DB에서 숫자로 정렬한다. 여러 지표로 순서를 지정할 수 있다. `top_per(|p| p.currency, n)`은 `HAVING` 이후 `ROW_NUMBER()`로 각 기준값마다 최대 n개 그룹을 골라 기준값과 순위 순으로 반환한다. 동점에서도 n개를 넘지 않는다. `limit(n)`은 전체 결과의 상한이다. `tx.grouped_page(groups, metrics, 페이지, 크기)`는 같은 제한 안에서 다음 행을 하나 더 읽어 `has_next`를 계산한다.
- `preview_grouped`는 `grouped`에 사용할 SQL과 바인딩 수를 보여 준다. 필터 값과 제한은 매개변수로 전달하고 미리 보기에 노출하지 않는다.

계산식을 집계의 입력으로 사용할 수 있다. 아래는 NULL 평점을 0으로 처리하고 각 평점에 1을 더한 뒤, 결과가 1보다 큰 행의 점수를 더하는 예다. `sum`, `avg`, `count`, `count_distinct`, `min`, `max`에 일반 열과 같은 타입 규칙을 적용한다. 식의 별칭은 집계에 이어지고 `sum().named(...)`로 바꿀 수 있다. `CASE`에서 선택되지 않은 분기의 읽기 권한도 확인한다. 그룹 키로도 모델 열과 계산식을 함께 지정할 수 있다.

```rust
let score = Talk::RATING.expr().coalesce(0) + 1;
let points = score.clone().named("points").sum().filter(score.gt(1));
let groups = talks.group_by(|t| t.event)
    .having(points.gte(10))
    .order_by_expr(points.desc());
let totals = tx.grouped(groups, points).await?;
```

#### 계산식으로 그룹 나누기

`group_by`는 모델 열, 같은 모델의 계산식 또는 둘을 섞은 튜플을 받는다. 예를 들어 공개 발표를 행사별로 나눈 뒤 평점이 5 이상인 발표와 나머지 발표를 묶는다. 각 행사에서 발표가 많은 그룹을 하나씩 고르고 동점이면 그룹 이름으로 결정한다.

```rust
let band = ValueExpr::when(
    Talk::RATING.gte(5),
    ValueExpr::literal("premium".to_owned()),
    ValueExpr::literal("standard".to_owned()),
).named("band");
let count = Talk::ID.count();
let groups = talks.group_by_expr((Talk::EVENT, band.clone()))
    .having(count.gte(1))
    .order_by_expr((count.desc(), band.asc()))
    .top_per(|t| t.event, 1);
let rows = tx.grouped(groups, count).await?;
```

- `Talk::RATING.expr().coalesce(0)`을 그룹 키로 쓰면 NULL과 0이 한 그룹이 된다. NULL을 그대로 두려면 원래 열을 지정한다. `grouped_page`도 같은 그룹과 정렬을 사용한다.
- 계산식에 별칭을 주면 해당 키를 명시적으로 정렬할 수 있다. 별칭은 모델의 필드명·물리 열 이름이나 다른 그룹·지표의 별칭과 대소문자만 다르게 중복될 수 없다. 선택하지 않은 키의 정렬은 거부한다. 별칭 없는 계산식도 그룹 키가 되며 동점 정렬에 참여한다.
- `top_per`의 구분 기준은 그룹 키로 지정한 모델 열이다. JSON 문서 자체로 그룹을 나눌 수 없다. 관계를 통한 조건은 원본 조회에서 지정하고 그룹 키에는 같은 모델에서 읽을 수 있는 열만 사용한다.
- [그룹 SQL 생성](../crates/nuages/src/data/query/aggregate/group.rs)은 원래 범위를 적용한 입력 쿼리에서 계산 키에 이름을 붙인다. 그룹화와 정렬은 그 이름을 참조해 같은 매개변수를 다시 바인딩하지 않는다. [세 DB 공통 검사](../crates/nuages/tests/storage/reports/aggregates.rs)에서 키 혼합, 동점 페이지, 바인딩 수와 비공개 열 거부를 다룬다.

#### 평균의 정밀도

```rust
let mean = tx.aggregate(&talks, Talk::PRICE.avg()).await?;
let amount = mean.map(|m| m.decimal::<12, 2>(Rounding::HalfEven)).transpose()?;
```

정수와 고정 소수점의 `avg()`는 `Option<Average>`다. 세 DB에서 동일한 조건의 합계와 건수를 받고 `sum_units()`, `count()`, `scale()`로 정확한 비율을 보존한다. 예를 들어 소수 둘째 자리까지 저장한 49.99를 네 건으로 나누면 12.4975다. `decimal::<12, 4>(Rounding::Exact)`는 12.4975를, `decimal::<12, 2>(Rounding::HalfEven)`는 12.50을 반환한다. `integer`로 정수도 얻는다. 나머지가 있을 때 `Exact`는 오류를 반환하고 `HalfAwayFromZero`는 절반에서 0과 먼 쪽을 택한다. 대상 타입의 자릿수를 초과하면 오류다.

평균은 결과와 관계 주석으로 읽을 수 있다. 비율 자체에 대한 SQL 정렬·HAVING은 지원하지 않는다. SQLite는 집계 도중 정수 합계가 64비트 범위를 넘으면 평균도 실패한다. PostgreSQL과 MySQL은 넓은 정수 합계를 받아 평균을 계산할 수 있다. [값 변환과 반올림](../crates/nuages/src/data/query/aggregate/average.rs)

#### 여러 관계의 독립 집계

[행사 모델](../crates/nuages/tests/storage/reports.rs)에 `has_many(talks = Talk::EVENT)`와 `has_many(attendance = Attendance::EVENT)`를 선언하면 행사별 입장 인원, 공개 발표 금액과 평균 평점을 함께 읽을 수 있다.

```rust
let events = Event::filter(|e| e.published).annotate(|e| (
    e.attendance.id.count().filter(|a| a.checked_in),
    e.talks.price.sum().filter(|t| t.visible),
    e.talks.rating.avg().filter(|t| t.visible),
));
let rows = events.limit(20).await?;
```

각 행은 `(event, (checked_in, total, rating))`이다. [공개 발표 세 건과 입장 두 건](../crates/nuages/tests/storage/reports/aggregates.rs)이 있는 행사에서 발표 금액이 19.99, 19.99, 0.02라면 총액은 40.00이다.

- `all()`, `page((1, 20))`, `offset(10).limit(20)`은 부모 행에 적용한다. 집계별 필터는 다른 집계나 부모를 제거하지 않는다. 대상이 없으면 건수는 0이고 합계와 평균은 `None`이다.
- [다대다 경로](../crates/nuages/tests/storage/relations/annotations.rs)의 `team.shows.speakers.count()`에서 여러 공연에 나온 발표자는 한 번 센다. `sum()`은 서로 다른 대상의 값이 같아도 각각 더한다. 같은 값까지 한 번만 더하려면 `sum().distinct()`를 쓴다.
- 경로의 중간 모델과 마지막 모델 모두 직접 읽기 권한과 현재 조직 범위를 확인한다. 등록된 리소스의 자식 지표에는 [권한이 적용된 묶음 조회](#리소스-페이지에-자식과-집계-연결하기)를 쓴다.

미리 조립한 지표는 `annotate_expr(metrics)`로 넘긴다. 부모의 일부 열만 선택하는 명시적 트랜잭션에서는 `tx.annotate_page`로 읽는다.

[상관 서브쿼리](../crates/nuages/src/data/query/correlate.rs)는 부모 한 건마다 조건을 만족하는 자식의 값을 구한다. 여러 결과를 요청해도 부모 페이지 전체를 한 SQL 문으로 읽는다. 아래의 세 값은 출석한 사람 수, 보이는 발표의 총액, 가장 비싼 발표의 제목이다.

```rust
let expensive = visible.clone().order_by_expr(Talk::PRICE.desc());
let metrics = (
    checked.related_measure(Attendance::EVENT, Attendance::ID.count()),
    visible.related_measure(Talk::EVENT, Talk::PRICE.sum()),
    expensive.related_first(Talk::EVENT, Talk::TITLE),
);
let page = tx.annotate_page(events.project((Event::ID, Event::TITLE)), metrics, 1, 20).await?;
```

각 서브쿼리는 자기 모델의 필터와 현재 조직을 다시 적용한다. 관련 행이 없거나 전부 필터에서 제외돼도 부모는 남고 결과는 `(0, None, None)`이다. 숨겨진 행의 존재 여부는 추가로 노출하지 않는다. `related_first`는 NULL이 아닌 공개 열을 선택하고 동점에서 기본 키로 순서를 확정한다. 발표가 3건이고 참석자가 2명이어도 합산되는 발표는 3건이다. 상관 조회의 비용은 데이터 분포와 자식의 외래키 인덱스에 따라 달라진다.

#### 그룹별 순위

[윈도 조회](../crates/nuages/src/data/query/window.rs)는 조직과 공개 조건을 먼저 적용한다. 발표를 가격 내림차순으로 정렬한 `expensive`에서 행사별 최고가 발표를 동점까지 포함하려면 다음처럼 조회한다.

```rust
let top = expensive.project((Talk::ID, Talk::TITLE))
    .partition_by(Talk::EVENT, Ranking::Rank)
    .top(1);
let page = tx.ranked_page(top, 1, 20).await?;
```

결과 항목은 `partition`, `value`, `rank`를 가진다. `RowNumber`는 1·2·3, `Rank`는 1·1·3, `DenseRank`는 1·1·2처럼 순위를 부여한다. 두 순위 방식은 지정한 정렬 열로 동점을 판단하므로 고유 키를 직접 추가하면 동점이 사라진다. 동점 안에서 표시할 순서는 기본 키로 정한다. `top`을 생략하면 전체 순위를 대상으로 하며, 페이지 제한은 순위와 상위 조건을 적용한 뒤에 계산한다.

**조회 사례** · 행사와 발표의 단일 관계 조인, 여러 참가자·태그의 묶음 조회, 행사별 수·금액·최고가 발표와 그룹별 순위를 다룬다. 선택한 열과 계산 결과에는 이름과 타입을 부여한다. 값이 같은 별도 결제도 합계에 포함하고, 자식이 없거나 권한으로 가려졌을 때의 결과를 구분한다. 여러 관계를 추가해도 부모 페이지와 합계가 변하지 않는지 확인한다.

- 단일 관계는 필요 열만 JOIN한다. 다중 관계는 페이지의 상위 키를 먼저 정하고 묶음 조회한다. N:M JOIN으로 상위 행이 중복돼 페이지가 깨지지 않게 한다. 대량 키는 엔진 매개변수 한도를 고려해 분할한다.
- 선택 관계에서 자식만 가릴 때는 LEFT JOIN의 ON 또는 범위를 적용한 하위 쿼리에 자식 조건을 둔다. 일치하는 자식이 있는 부모만 고르면 EXISTS처럼 그 의도를 표현한다. WHERE에 자식 조건을 옮겨 보이는 부모가 사라지지 않게 한다.
- 집계의 단위가 주문인지 주문 항목인지 정한다. 여러 다중 관계를 동시에 합칠 때는 관계별 사전 집계나 존재 조건을 쓴다. `SUM(DISTINCT 값)`은 가격이나 수량이 같은 별도 항목까지 없앤다. [실측 예제](RESEARCH.md) · [Django의 다중 집계](https://docs.djangoproject.com/en/6.1/topics/db/aggregation/#combining-multiple-aggregations)
- OFFSET은 동시 삽입·삭제 사이에 결과가 이동할 수 있다. 피드, 부모·관계 묶음, 내보내기에서 단일 시점이 필요한지 구분한다. 커서는 정렬·필터·범위와 결합하고, 재사용 시 현재 권한을 다시 적용한다.
- 관리자가 초안 여러 개를 승인할 때는 선택한 ID마다 같은 권한·버전·감사 명령을 적용한다. `update_where`는 이 명령을 대신할 수 없다.
- 구현하지 못한 연산은 명시적 오류로 알린다. 전체 행을 메모리로 가져와 묵시적으로 대신 계산하지 않는다.

## 5. 실제로 확인할 경계

[첫 개발 순서](ROADMAP.md)에서는 Tag와 Article이 같은 기반에서 동작해야 한다. 새 비공개 필드 미노출, 생성 전용 키 수정 거부, 누락·null·빈 값 분리, 필드 재정의 후 기존 제약 유지, 권한 적용 뒤 페이지 크기, 관계 수가 늘어도 행마다 추가 조회가 생기지 않는지를 해당 경로에서 확인한다. 같은 의미를 매크로·위젯·관리자마다 전수 복제하지 않는다.
