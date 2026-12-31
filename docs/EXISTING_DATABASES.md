# 기존 DB에서 Nuages 시작하기

[연결 설정](LOCAL_DEVELOPMENT.md#서버-db를-사용하는-앱)과 DB 드라이버를 준비한 프로젝트에서 실행한다. 아래 세 작업 중 필요한 단계까지만 진행한다.

| 필요한 결과 | 진입점 | DB에 쓰는 내용 |
| --- | --- | --- |
| 검토할 Rust 모델과 열별 진단 | `nuages inspectdb` 또는 `nuages inspectdb --json` | 없음. 카탈로그 메타데이터만 읽는다. |
| 외부에서 관리하는 테이블 조회 | `project.existing()` 또는 [직접 SELECT](#신뢰하는-프로그램에서-직접-select-실행하기) | 없음. 전용 읽기 스냅샷을 사용한다. |
| 검증한 테이블의 이후 변경을 Nuages가 관리 | [기준점 등록](#기존-구조를-첫-이력으로-등록하기) | `--write`로 검증을 통과한 첫 이력을 등록한다. 기존 업무 테이블을 다시 만들거나 채번기를 초기화하지 않는다. |

## 모델 초안 생성

`DATABASE_URL`이 가리키는 DB의 테이블을 고른다. 사용 중인 모델 파일과 다른 경로에 저장하고, 경고를 확인한 다음 필요한 필드와 공개 범위를 정한다.

```sh
draft="$(mktemp)"
nuages inspectdb legacy_book legacy_publisher > "$draft"
cat "$draft"
```

앱에서 `cargo run -- inspectdb legacy_book legacy_publisher` 또는 `project.inspect_db(&["legacy_book", "legacy_publisher"]).await?`를 호출해도 된다. CLI는 Rust 코드를 표준 출력에, 진단을 표준 오류에 쓴다. API는 `ModelDraft.source`와 `warnings`를 돌려준다. 지정한 이름이 없으면 오류가 난다. 테이블 이름을 생략하면 사용자 테이블 전체를 검토한다. `nuages_`와 `sqlite_`로 시작하는 내부 이름은 제외한다. 기존 모델에서 공개 입력·출력 스키마를 만드는 `nuages schema init ModelName`과 용도가 다르다.

예를 들어 부호 있는 정수 기본 키 `id`와 다음 열이 있는 두 테이블을 함께 선택한다.

- `legacy_publisher`의 `code`는 길이 28의 고유 문자열이다.
- `legacy_book`의 `publisher_id`는 출판사를 참조하며 출판사가 삭제되면 NULL이 된다. `title`은 길이 80이고 `memo`는 NULL일 수 있다. `stock`은 부호 있는 정수다.
- 책에는 `(publisher_id, title)` 고유 제약과 `title` 인덱스가 있다.

[생성기](../crates/nuages/src/data/migration/catalog/draft.rs)는 이 정보를 다음과 같이 표현한다. 예시는 정렬과 공백만 다듬었다.

```rust
// Draft for read-only access. Verify keys, checks, collations and field semantics.
// Review the meaning of encoded dates, decimals, revisions and flags.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "legacy.LegacyBook", table = "legacy_book",
        unique(publisher, title), index(title))]
pub struct LegacyBook {
    pub id: Key<Self>,
    #[column(on_delete = SetNull)]
    pub publisher: Option<Ref<LegacyPublisher>>,
    #[column(max_len = 80)]
    pub title: String,
    pub memo: Option<String>,
    pub stock: i64,
}

#[derive(Model)]
#[model(name = "legacy.LegacyPublisher", table = "legacy_publisher", unique(code))]
pub struct LegacyPublisher {
    pub id: Key<Self>,
    #[column(max_len = 28)]
    pub code: String,
}
```

**초안에서 직접 확인할 내용**

- `i64`에 들어가는 단일 정수 `id`와 일반적인 정수·텍스트 열, 표현할 수 있는 인덱스와 단일 참조를 우선한다. 두 테이블을 함께 선택해야 타입이 있는 참조를 만들 수 있다. 대상이 빠졌거나 관계가 모호하면 물리 열과 경고를 남긴다.
- 구성 열을 정수·문자열·불리언으로 매핑할 수 있는 복합 기본 키는 카탈로그에 저장된 키 순서로 `primary_key(...)`를 선언한다. 키의 일부인 `id`도 해당 열의 스칼라 타입을 유지한다. `f64`와 `Binary`는 일반 열에 쓸 수 있고 기본 키 구성 열에서는 제외한다. NULL이 가능한 구성 열, DB가 자동 발급하는 구성 열, 의미가 모호한 단일 문자형 키, 지원하지 않는 타입·생성 열과 Rust 필드명으로 안전하게 쓸 수 없는 이름은 진단을 확인한다. PostgreSQL의 작은 부호 있는 정수는 `i64`로 읽는다. SQLite의 실제 값이 선언과 다른 경우에는 조회가 실패할 수 있다.
- 날짜·소수·불리언·버전으로 쓰는 정수를 자동으로 해석하지 않는다. 기본값 식, 조건부 인덱스, 검사식, 정렬 규칙과 권한은 별도로 검토한다. 조회 중 키가 양수인지, 문자열 길이와 사용 범위가 올바른지도 확인한다.
- 테이블 행이나 기본값 식을 소스에 복사하지 않는다. 테이블명과 열 이름은 소스에 들어가므로 공유 전에 확인한다. 리소스 공개, 권한, 감사와 조직 경계는 앱에서 별도로 선언한다.

### 테이블별 결과와 열별 판단 보기

```sh
nuages inspectdb --json legacy_book legacy_editions missing_table
```

앱에서는 `project.inspect_db_report(&["legacy_book", "legacy_editions", "missing_table"]).await?`를 호출한다. [판단 기준](../crates/nuages/src/data/migration/catalog/inspection.rs)은 Rust 초안과 JSON 보고서가 공유한다. `source`는 생성한 전체 모델의 코드이고 `warnings`는 검토할 사항이다. `tables`의 각 항목에서 `table`, `model`, `status`, `issue`, `columns`를 확인한다. 보고서 출력에 성공해도 모든 테이블을 읽을 수 있다는 의미는 아니다.

| `status` | 의미 | 다음 작업 |
| --- | --- | --- |
| `generated` | 모든 열을 물리 타입으로 표현할 수 있어 `source`에 포함했다. | 키 생성, 관계, 인덱스 경고와 실제 값의 의미를 확인한다. |
| `partial` | 키 전체와 일부 일반 열을 읽을 수 있지만 전체 선언에는 제약이 있다. | `columns`의 이유를 확인하고 [필요한 열만 직접 선언](#외부-테이블의-일부-열만-읽기)한다. |
| `skipped` | 조회할 수 있는 일반 테이블이 아니거나 키 또는 데이터 열을 매핑할 수 없다. | `issue.code`와 `issue.message`를 확인한다. `missing_table`이면 이름, 검색 대상과 DB 계정 권한을 점검한다. |

`columns`에는 순서, 이름, 인식한 물리 형태(`storage`), 길이, NULL 허용, 기본 키 순번과 스칼라 후보가 있다. `scalar`는 키·관계·선택값을 적용하기 전의 타입이다. `issue`는 매핑이 막힌 이유, `caution`은 읽을 수 있어도 해석을 검토해야 하는 이유다. 숫자 정밀도를 확인할 수 있으면 `decimal(12,2)`처럼 표시한다. SQLite의 `decimal`처럼 선언에 정보가 없으면 자릿수를 만들지 않는다. 기본값 수식, 열의 원래 DDL이나 행 데이터는 출력하지 않는다. 안전하게 표시할 수 없는 이름은 생략한다.

- SQLite의 `BOOL`·`BOOLEAN`은 `bool`로 제안한다. 실제로 읽은 값이 정수 0 또는 1이어야 한다. 명시적인 NULL 허용은 유지한다. PostgreSQL의 `boolean`은 일반 저장용 초안에 포함하지 않는다. `native_boolean` 진단을 확인하고 [네이티브 열 읽기](#서버-db의-네이티브-열-읽기)에서 명시적으로 선택한다.
- MySQL의 `TINYINT(1)`은 임의로 불리언으로 바꾸지 않는다. `UNSIGNED`인 `TINYINT`, `SMALLINT`, `MEDIUMINT`, `INT`는 드라이버에서 부호 없는 값으로 확인해 `i64`로 넓힌다. `BIGINT UNSIGNED`는 전체 범위를 표현할 수 없어 `unsigned_range`로 보류한다. [타입별 대조](../crates/nuages/src/data/migration/catalog/tests/types.rs)
- 보고서 모드에서는 찾지 못한 이름이 있어도 다른 테이블을 계속 진단한다. 잘못된 요청 식별자나 내부 예약 이름은 그대로 오류다. 기존 Rust 초안 명령은 지정한 이름이 누락되거나 출력할 모델이 없으면 실패한다.

## 기존 테이블을 읽기 전용으로 연결하기

외부 모델을 이 프로젝트의 `App::model`이나 리소스에 등록하지 않는다. 검토한 모델을 컴파일하고 [`Existing`](../crates/nuages/src/data/migration/catalog/existing.rs)에만 넣는다. 아래 함수는 DB 연결을 설정한 `Project`를 받는다.

```rust
async fn list_books(project: &nuages::Project) -> Result<Vec<LegacyBook>> {
    let tables = project.existing()
        .model::<LegacyBook>()
        .model::<LegacyPublisher>();
    let report = tables.compare().await?;
    for warning in &report.warnings {
        eprintln!("{warning}");
    }
    if !report.is_compatible() {
        return Err(Error::Schema(report.differences.join(", ")));
    }
    tables.read(async |tx| {
        tx.all(&LegacyBook::filter(|b| b.stock.gt(0)).order_by(|b| b.id.asc())).await
    }).await
}
```

`compare()`는 검토용이다. `read` 자체가 실제 조회와 같은 스냅샷에서 다시 대조하므로 정상 경로에서 두 번 읽을 필요는 없다. [비교 기준](../crates/nuages/src/data/migration/catalog/existing/compare.rs)은 선언한 열·타입 호환성·NULL·기본 키·참조 및 삭제 규칙·고유 제약·인덱스다. 기존 행 전체나 기본값·트리거·정렬 규칙·업무 의미는 보증하지 않는다. 초안 검토 후 물리 열이 추가되거나 빠지면 새 모델과 다시 맞춘다.

외부 DB의 계산식은 모델 초안에서 추론하지 않는다. 읽기 전용 모델에 [계산 열](MODEL_FIELDS.md#db가-계산하는-저장-열)을 직접 선언하면 일반 열과 생성 열이 뒤바뀐 매핑을 거부한다. 양쪽 모두 생성 열이면 읽기를 허용하고 `generated expression not compared` 경고를 남긴다. 식 자체와 저장 방식이 일치하는지는 원본 DB에서 확인한다. 이 대조 결과만으로 마이그레이션 기준점을 등록하지 않는다.

읽기 안에서는 매핑한 타입만 조회할 수 있다. 조직 모델의 필수 범위도 유지된다. 쓰기·잠금·커밋 후 처리와 현재 프로젝트가 관리하는 테이블의 별칭 등록은 거부한다. 이 API는 명시적인 관리 작업을 위한 것이다. 사용자의 요청에 데이터를 보여 줄 때는 앱의 권한과 필드 노출을 별도로 적용한다.

### 외부 테이블의 일부 열만 읽기

처음부터 모든 열을 이해하기 어려우면 `partial::<M>()`으로 그 테이블의 읽기 범위를 선언한다. [Books의 도서 코드 목록](../examples/books/examples/legacy_codes.rs)은 `legacy_editions`의 여섯 열 중 두 열만 사용한다. 아래 코드는 `use nuages::prelude::*;`와 DB 연결이 설정된 `project`를 사용한다.

```rust
#[derive(Model)]
#[model(name = "legacy.Edition", table = "legacy_editions")]
struct Edition {
    id: Key<Self>,
    #[column(max_len = 24)]
    code: String,
}

let editions = project.existing().partial::<Edition>();
let rows = editions.read(async |tx| {
    let e = Edition::cols();
    Edition::query()
        .order_by_expr(e.id.asc())
        .project((e.id, e.code))
        .page(tx, 1, 20)
        .await
}).await?;
```

- `compare().await?.omitted_columns`는 물리 테이블별로 읽지 않는 열 이름을 보여준다. `active`, `amount`, `sold_at`, `unit_id`를 해석하지 않아도 `id`와 `code`를 읽을 수 있다. 선언한 열이 사라지거나 호환되지 않으면 콜백을 실행하지 않는다.
- `partial`은 선언하지 않은 **기본 키 이외의 열**만 허용한다. 단일 키 전체와 선언한 열의 타입·NULL·생성 여부, 지정한 참조·인덱스는 기존 기준으로 확인한다. 구조 비교는 실제 데이터 형식의 보증이 아니다. 자료 형식이 확실하지 않으면 해당 열을 빼고 나중에 별도로 검토한다.
- 같은 핸들에 `.partial::<Edition>().model::<Publisher>()`를 함께 써도 `Publisher`에는 전체 비교가 적용된다. 두 모델 사이의 관계를 사용하려면 필요한 참조를 모두 선언한다. [비교와 조회 검사](../crates/nuages/src/data/migration/catalog/existing/tests/partial.rs)에서 선택 범위와 쓰기 거부를 확인한다.
- 매핑은 이 프로젝트가 관리하지 않는 테이블을 신뢰하는 운영자가 읽을 때만 사용한다. 운영 DB에는 최소 조회 권한의 계정을 사용하고, 부분 모델을 `App::model`에 등록해 마이그레이션을 만들지 않는다. 이 핸들에 등록한 타입은 프로젝트의 관리 대상, 초기 이력 등록, 쓰기 대상 또는 HTTP 응답에 추가되지 않는다.

### 복합 기본 키를 가진 외부 테이블

전체 선언을 대조하려면 `project.existing().composite::<CopyCode>()`를 쓴다. 일부 일반 열을 생략할 때는 [Books의 소장 자료 조회](../examples/books/examples/legacy_codes.rs)처럼 `partial_composite`를 사용한다. 두 경우 모두 기본 키의 **모든 열과 순서**가 일치해야 한다. 같은 열 조합의 고유 제약만으로는 통과할 수 없다.

```rust
#[derive(Model)]
#[model(name = "legacy.CopyCode", table = "legacy_copies", primary_key(branch, accession))]
struct CopyCode {
    #[column(max_len = 24)]
    branch: String,
    accession: i64,
    #[column(max_len = 24)]
    code: String,
}

let copies = project.existing().partial_composite::<CopyCode>();
let found = copies.read(async |tx| {
    CopyCode::query().get_in(tx, [("East".to_owned(), 7), ("West".to_owned(), 7)]).await
}).await?;
```

`get_in`과 `all_in`은 검증에 사용한 읽기 전용 스냅샷을 그대로 받는다. [검사 예제](../crates/nuages/src/data/migration/catalog/existing/tests/partial.rs)는 물리 열 순서가 기본 키 순서와 다른 테이블에서 키 순서를 잘못 지정한 모델과 등록하지 않은 모델을 거절한다. 이 방식은 [관리 대상 복합 키](DATABASES.md#복합-기본-키와-데이터-보존)로 자동 전환하거나 기준점 이력을 쓰지 않는다.

### 기존 PostgreSQL 배열과 구간

`text[]`, `integer[]`, `bigint[]`, `date[]`와 `int4range`, `int8range`, `daterange`는 [PostgreSQL 전용 타입](MODEL_FIELDS.md#postgresql-전용-배열과-구간)으로 제안한다. 이 타입은 원래부터 네이티브 열을 읽으므로 `existing().model::<Venue>()`를 사용한다. `native().column(...)`에 같은 컬렉션을 다시 지정하지 않는다.

초안 생성은 테이블의 실제 행을 읽지 않는다. `native_collection` 경고가 있으면 다차원 배열, 1 이외의 시작 첨자, NULL 원소와 표현 범위를 벗어난 날짜가 있는지 검토한다. 모델로 읽을 때 표현할 수 없는 행은 오류를 반환한다.

## 서버 DB의 네이티브 열 읽기

PostgreSQL이나 MySQL이 직접 관리하는 테이블에서 날짜·시각·금액·JSON이 Nuages의 일반 저장 표현과 다를 수 있다. [`NativeRead`](../crates/nuages/src/data/migration/catalog/existing/native.rs)는 선언한 외부 열에 한해 SELECT에서 단위를 변환한다. 연결과 모델을 프로젝트의 HTTP 리소스나 마이그레이션에 등록하지 않는다. `inspectdb`의 기본 Rust 초안은 이 해석을 자동으로 선택하지 않는다.

[Books의 외부 도서 조회](../examples/books/examples/native_editions.rs)는 서점에서 별도로 관리하는 `legacy_native_editions`의 대출·반납 시각과 금액을 읽는다. `project`는 조회 권한만 가진 계정으로 설정한 Books 프로젝트다.

```rust
let e = Edition::cols();
let catalog = project.existing().native_partial::<Edition>()
    .column(e.active)
    .column(e.issued_on)
    .column(e.reading_time)
    .column(e.received_at)
    .assume_utc(e.returned_at)
    .column(e.amount)
    .column(e.payload);

let minimum = "15.5000".parse::<Decimal<18, 4>>()?;
let titles = Edition::filter(|e| e.active & e.amount.gte(minimum))
    .order_by(|e| e.code.asc());
let page = catalog.page(&titles, 1, 20).await?;
```

- `native::<M>()`은 전체 구조를 확인한다. `native_partial::<M>()`은 [부분 매핑](#외부-테이블의-일부-열만-읽기)과 마찬가지로 추가된 일반 열만 허용한다. 두 경로 모두 기본 키 전체, NULL 허용, 생성 열, 선언한 참조·삭제 규칙·인덱스, 관리 대상과의 충돌을 검사한다. 명시하지 않은 열에는 기존 저장 형식 검사가 적용된다.
- `compare()`는 메타데이터만 대조한다. `all`, `page`, `stream`, `explain_page`는 각 호출의 읽기 전용 스냅샷 안에서 구조를 다시 확인한다. 서로 다른 호출 사이에 바뀐 내용까지 같은 시점으로 고정하려면 입력 DB의 별도 일관된 복사본을 사용한다. 큰 테이블은 전체를 수집하기 전에 `page` 또는 `stream`으로 확인한다.
- 이 경로는 한 모델과 그 모델의 열을 쓰는 조건·정렬에 한정한다. 관계 하위 쿼리, 조직을 선택해야 하는 모델, 필수 감사 모델이나 현재 프로젝트의 관리 테이블은 사용할 수 없다. 호출자에게 쓰기용 트랜잭션은 전달되지 않는다. HTTP 사용자 권한을 대행하는 기능도 없다.

### 열별 선언과 경계

| Rust 선언 | PostgreSQL | MySQL | 적용 기준 |
| --- | --- | --- | --- |
| `bool` | `boolean` | 부호 있는 `TINYINT(1)` | MySQL은 정수 0과 1만 불리언으로 읽는다. 일반 초안에서 1자리 정수를 자동으로 불리언으로 바꾸지 않는다. |
| `UuidKey<Self>`, `String` | `uuid` | 미지원 | 기본 키는 타입이 있는 UUID다. 일반 UUID는 36자 소문자·하이픈 표기의 문자열로 읽는다. |
| `Date` | `date` | `DATE` | 1970년 1월 1일 기준 일수로 변환한다. 지원 연도는 0001~9999다. |
| `LocalTime` | 시간대 없는 `time` | `TIME` | 자정 기준 마이크로초다. 음수, 24시, 24시간 이상인 기간은 시각으로 읽지 않는다. |
| `UtcDateTime`과 `column` | `timestamptz` | `TIMESTAMP` | UTC 시점으로 읽는다. 원래 입력한 지역명이나 오프셋을 복원하지 않는다. |
| `UtcDateTime`과 `assume_utc` | 시간대 없는 `timestamp` | `DATETIME` | 저장값이 이미 UTC임을 관리자가 확인했을 때만 선택한다. 현지 시각이라면 먼저 원래 지역과 일광 절약 시간의 모호성을 검토한다. |
| `Decimal<P, S>` | `numeric(P,S)` | 부호 있는 `DECIMAL(P,S)` | 정밀도와 소수 자릿수가 정확히 같고 `1 ≤ P ≤ 18`, `0 ≤ S ≤ P`여야 한다. 정수 배율을 사용하며 자릿수를 줄이거나 부동소수점으로 변환하지 않는다. |
| `WideDecimal<P, S>` | `numeric(P,S)` | 부호 있는 `DECIMAL(P,S)` | `1 ≤ P ≤ 38`이고 열과 P, S가 같아야 한다. MySQL은 `S ≤ 30`이다. 응답에 고정소수점 문자열을 유지한다. |
| `JsonDocument` | `json`, `jsonb` | `JSON` | UTF-8로 읽어 [문서 검증](../crates/nuages/src/data/document.rs)을 적용한다. `Option<JsonDocument>`의 SQL NULL은 `None`, JSON null은 `Some`인 문서다. |

소수 정밀도가 없는 `numeric`, `BIGINT UNSIGNED`의 전체 값 범위, 시간대가 붙은 시각 단독 값, SQLite 네이티브 변환은 지원하지 않는다. [일반 모델 읽기](#기존-테이블을-읽기-전용으로-연결하기)에서는 SQLite의 명시적인 불리언 선언을 계속 읽을 수 있다. 지원하지 않는 물리 타입이나 정밀도는 `compare().differences`에서 해당 열과 함께 확인한다.

메타데이터가 맞아도 행 전체가 유효하다는 보장은 없다. MySQL의 불완전한 날짜나 시각 범위 위반, PostgreSQL `json`의 중복 키처럼 실제 반환 시 해석할 수 없는 값은 실패한다. 서버가 이전에 JSON을 저장하며 정리한 중복 키, 공백, 숫자 표기 또는 이미 손실된 정밀도는 되살릴 수 없다.

### 실행 계획과 검증

형식이 맞는 열에만 변환식을 사용하고 검색값은 바인딩한다. 변환된 열에 조건을 걸거나 정렬하면 원래 열의 일반 인덱스를 DB가 쓰지 못할 수 있다. [책 예제](../examples/books/examples/native_editions.rs)는 코드 인덱스를 선언하고 `--explain`을 받으면 같은 페이지의 실행 계획을 출력한다. 인덱스 존재와 실제 스캔 방식은 구분한다. 데이터 분포에 따라 DB가 다른 계획을 고를 수 있다.

[격리된 서버 검사](../crates/nuages/src/data/migration/catalog/tests/native.rs)는 정밀도 양쪽 경계, 1970년 이전 날짜와 마이크로초, UTC 해석, 한글·이모지, SQL NULL과 JSON null, UUID 기본 키·조건, 잘못된 시각과 열 추가 후 구조 차이를 확인한다. 필요한 엔진만 선택해 `./db verify pg mysql --migrations=inspect`를 실행한다.

## 신뢰하는 프로그램에서 직접 SELECT 실행하기

[`Project::read_sql`](../crates/nuages/src/data/sql.rs)은 애플리케이션 코드에 고정된 조회문으로 보고서를 읽는다. 요청의 사용자·조직·필드 정책을 대신 적용하지 않는다. DB에서 볼 수 있는 비공개 열도 조회할 수 있으므로 필요한 데이터만 읽을 수 있는 계정을 사용한다.

```rust
async fn inventory(project: &nuages::Project, minimum: i64) -> Result<Vec<(i64, String)>> {
    let limit = Deadline::after(std::time::Duration::from_secs(3))?;
    project.read_sql("SELECT id, title FROM legacy_book WHERE stock >= ? ORDER BY id")
        .bind(minimum)
        .deadline(&limit)
        .fetch(|row| Ok((row.get::<i64>("id")?, row.get::<String>("title")?)))
        .await
}
```

`fetch`는 전체 결과를 모은다. 큰 보고서에는 `stream`으로 각 행을 처리한다. 조인 결과에는 고유한 별칭을 붙인다. 단일 SELECT에서 값은 `?`로 순서대로 바인딩한다. 드라이버별 매개변수 표현 차이를 피하기 위해 문자열 리터럴, 주석, 세미콜론, SELECT INTO, 번호나 이름이 붙은 매개변수 등은 받지 않는다. 이 규칙만으로 SQL이나 DB 함수의 외부 부작용을 격리할 수 없다. 외부에서 받은 SQL·식별자·정렬 조각을 실행하지 않는다.

## 기존 구조를 첫 이력으로 등록하기

[기준점 검사](../crates/nuages/src/data/migration/baseline.rs)는 Nuages가 만들었을 초기 구조와 일치하는 DB에만 사용한다. 일반 레거시 DB가 `existing().compare()`를 통과해도 물리 구조가 달라 등록을 거부할 수 있다. 그 경우에는 외부 조회를 유지하거나 별도의 검토된 데이터 이전을 준비한다.

1. 기존 DB와 파일을 백업한다. 앱에서 관리할 모델만 선언한 버전을 준비한다. 자동 생성한 초안을 검토하지 않은 채 바로 사용하지 않는다.
2. 이력 디렉터리에 초기 테이블 생성만 포함하는 파일 하나가 있어야 한다. 파일이 없으면 `nuages migrations make --dry-run`으로 검토하고 `nuages migrations make`로 작성한다. 형식 v1 또는 v2의 첫 파일만 허용한다. 계정 등 SQL 모듈, 뒤이은 변경과 데이터 이전은 이 단계에 섞지 않는다.
3. SQLite는 실제 CREATE 정의와 대조한다. 서버 DB는 별도의 신뢰하는 빈 DB에 **같은 첫 파일**을 먼저 적용한다. 대상은 `DATABASE_URL`, 비교용 설치는 `NUAGES_BASELINE_REFERENCE_URL`로 지정한다. 두 연결은 같은 DB 엔진을 사용해야 한다. SQLite에서는 비교용 환경 변수를 설정하지 않는다.
4. `nuages migrations baseline`으로 검토한다. 대상과 이력, 관계, 실제 행의 디코딩과 다음 키를 확인한다. 모든 행을 읽으므로 큰 DB의 실행 시간을 고려한다. MySQL은 프레임워크가 기록한 객체 주석과 트리거를 확인할 권한도 필요하다.
5. 앱·워커·관리 명령의 쓰기를 중지한다. `nuages migrations baseline --write`는 다시 대조한 후 첫 적용 기록만 남긴다. `nuages migrations status`로 결과를 확인한 다음 이후 변경을 별도 이력으로 준비한다.

앱에서는 `project.preview_baseline(reference).await?`로 확인하고 `project.baseline(reference).await?`로 등록한다. `reference`는 서버의 경우 `Some(&database)`, SQLite에서는 `None`이다. 채번기의 현재 상태가 기존 키보다 앞서는지 확인할 수 있지만 삭제된 모든 과거 번호의 발급 이력까지 복원할 수는 없다. [실패 시 처리](RECOVERY.md#p25-기존-db와-이력-복구) · [세 DB 검증 결과](RELEASE.md#p25-기존-프로젝트와-장기-유지)
