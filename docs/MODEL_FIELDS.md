# 입력과 저장에 공통으로 쓰는 필드 규칙

[모델과 ORM](MODELS.md) · [웹 입력](WEB.md) · [스키마 변경](DATABASES.md)

## 생략한 값 채우기

```rust
#[derive(Model)]
#[model(name = "archive.Entry", table = "archive_entry")]
struct Entry {
    id: Key<Self>,
    #[column(default = 0)]
    count: i64,
    #[column(default_fn = Uuid::new_v4, max_len = 36)]
    reference: Uuid,
    #[column(db_default = now())]
    issued: UtcDateTime,
}
```

- `default`는 상수다. `default_fn`은 인자 없이 필드 타입 또는 `nuages::Result<T>`를 반환한다. ORM이 생성할 후보 행에서 해당 필드를 생략했을 때만 호출한다. [Supply의 재고 이동](../examples/supply/src/inventory/movements.rs)처럼 기록 시각을 직접 지정할 수도 있다. 명시적으로 전달한 NULL을 바꾸지 않는다.
- 함수는 이력, 문서 생성, 조회나 수정에서 실행하지 않는다. INSERT가 충돌하거나 트랜잭션이 취소될 수 있으므로 전송·결제 같은 동작을 넣지 않는다. 충돌 갱신에서 생략한 필드는 기존 값을 유지하고 명시한 필드만 바꾼다. MySQL은 함수 기본값이 있는 충돌 처리에서 행 단위 경로를 사용한다.
- `db_default = now()`는 UTC 시각을 DB에서 정한다. SQL로 직접 넣은 행에도 적용한다. SQLite는 밀리초, 서버 DB는 마이크로초 단위다. 일반 표현과 서버의 `native` 시각 모두 지원한다. `auto_now_add`와 달리 직접 지정한 값을 받을 수 있다. 입력을 막으려면 `editable = false`를 사용한다.
- [복합 기본 키가 있는 저장 모델](MODELS.md#여러-열을-기본-키로-쓰는-저장-모델)도 일반 열에 상수·함수·DB 기본값과 `check`를 사용할 수 있다. 기본 키의 모든 구성 값은 직접 전달한다. [창고 선반 검사](../crates/nuages/tests/storage/query_flow/composite.rs)는 함수로 정한 값과 명시한 NULL을 구분하고, 변경 시 저장 시각과 기존 값을 유지한다.
- 기존 시각 열에는 `Upgrade::literal_default::<Entry>("issued")`를 사용한다. 과거 데이터에 대한 값 채우기는 별도 결정이다. [기존 값 보존](../crates/nuages/tests/storage/defaults.rs)과 [충돌·일괄 삽입](../crates/nuages/tests/storage/query_flow/automatic.rs)을 함께 확인한다.

## 열 설명과 인덱스 위치

```rust
#[derive(Model)]
#[model(name = "library.Shelf", table = "library_shelf")]
struct Shelf {
    id: Key<Self>,
    #[column(
        max_len = 32,
        db_comment = "Shelf code within a room",
        index,
        db_tablespace = "pg_default"
    )]
    code: String,
}
```

`db_comment`는 마이그레이션에 기록할 물리 열 설명이다. 화면의 `label`, 입력 안내인 `help`와 독립적이다. 주석은 DB 사용자와 마이그레이션 파일을 읽을 수 있는 사람에게 보인다. 자격 증명이나 개인 데이터는 넣지 않는다. 빈 설명과 NUL은 허용하지 않는다. 기존 설명을 지울 때는 속성을 제거한다.

`db_tablespace`는 같은 열의 `index`로 선언한 단일 인덱스에 적용한다. PostgreSQL에 준비된 테이블스페이스 이름 한 개를 쓴다. 이름은 영문자나 밑줄로 시작하고 이어서 영문자·숫자·밑줄을 쓸 수 있다. PostgreSQL 기본 식별자 한도인 63바이트까지 허용한다. 모델 등록이나 마이그레이션이 테이블스페이스를 생성하거나 권한을 부여하지 않는다.

| 엔진 | 열 설명 | 인덱스 위치 |
|---|---|---|
| PostgreSQL | 처음 만들거나 열을 추가하고, 기존 설명을 바꾸거나 삭제할 수 있다. | 명시한 위치에 만들고 기존 단일 열 인덱스의 위치를 변경한다. 위치 설정을 제거하면 `pg_default`로 이동한다. |
| MySQL | 테이블 최초 생성 시 사용한다. ADD·MODIFY가 열 주석을 복구 표식으로 써야 하는 경우에는 계획을 거절한다. | 위치 설정을 이력에만 기록하고 진단에 표시한다. |
| SQLite | 이력에만 기록하고 진단에 표시한다. | 인덱스 자체는 생성하고 위치 설정은 이력에만 기록한다. |

[서가 관리 소비 앱](../examples/books/src/shelves.rs) · [엔진별 변경과 실패 복구](DATABASES.md#열-설명과-인덱스-위치의-변경)

## 생성 시각과 수정 시각

```rust
#[derive(Model)]
#[model(name = "library.Entry", table = "library_entry")]
#[schema(fields(id, title, created_at, updated_at))]
struct Entry {
    id: Key<Self>,
    title: String,
    #[column(auto_now_add)]
    created_at: UtcDateTime,
    #[column(auto_now)]
    updated_at: UtcDateTime,
}
```

`Entry::create([Entry::TITLE.set(title)]).await?`를 실행하면 ORM이 두 열에 같은 UTC 시각을 기록한다. `auto_now_add`는 생성할 때만 채우고 `auto_now`는 생성과 수정 모두에 채운다. 일반 저장 방식과 `#[column(native, auto_now)]` 모두 기존 UTC 코덱과 마이크로초 정밀도를 따른다. 시계의 값이 항상 증가한다는 보장은 없다. 동시 변경을 판정할 때는 `Revision`을 사용한다.

| 경로 | 시각 처리 |
|---|---|
| 직접 생성, 일괄 생성 | 앱 시계로 두 종류의 열을 채운다. 일괄 생성 안의 여러 구문도 같은 값을 쓴다. |
| 키 수정, 조건부 수정, 키별 일괄 수정 | 수정 시각만 쓴다. 수정 대상이 없으면 기존 행은 그대로다. |
| `get_or_create`의 기존 행, 충돌 무시 | 두 시각 모두 보존한다. |
| `update_or_create`와 충돌 갱신 | 기존 행의 생성 시각을 보존한다. MySQL에서 충돌을 복구해 다시 쓰는 경우에는 새 쓰기 시점의 시계를 사용한다. |
| 폼, API, 관리자 | 공개한 시각을 응답에 포함할 수 있다. 생성·수정 입력 명세와 입력 폼에서 빼며 임의 제출은 거부한다. |

애플리케이션의 저장 시각이므로 직접 SQL이나 DB의 외래키 동작에는 자동으로 적용되지 않는다. 과거 영수증에 적힌 시각처럼 사용자가 값을 지정해야 하는 필드는 일반 `UtcDateTime`을 사용한다. 자동 시각에는 NULL 허용이나 별도 기본값을 선언하지 않는다.

이미 있는 필수 `UtcDateTime`에 옵션을 추가해도 테이블과 기존 이력 지문은 그대로다. 필수 열을 새로 추가한다면 기존 데이터에 어떤 시각을 부여할지 결정하고 단계별로 이전한다. [Agenda 문의](../examples/agenda/src/inquiries.rs)는 재제출을 판별하는 입력과 서버가 기록하는 시각을 분리한다. [구버전 행과 보호된 입력](../crates/nuages/tests/storage/defaults.rs) · [일괄 쓰기와 충돌 갱신](../crates/nuages/tests/storage/query_flow/automatic.rs)

## 38자리까지의 고정소수점

`Decimal<P, S>`가 지원하는 정밀도는 18자리까지다. 그보다 큰 금액이나 수량을 다룰 때는 `WideDecimal<P, S>`를 선택한다. 두 타입 모두 전체 자릿수 P에 소수점 아래 S자리를 포함한다. JSON은 고정 소수점 문자열을 쓴다.

```rust
type Amount = WideDecimal<38, 12>;
let unit: Amount = "12345678901234567890123456.000000000001".parse()?;
let total = unit.checked_mul_int(2)?;
assert_eq!(total.to_string(), "24691357802469135780246912.000000000002");
```

- 부호 있는 i128 단위로 1~38자리를 표현한다. 초과 자릿수·범위·음수 0을 거절한다. `checked_add`·`checked_sub`·`checked_mul_int`·`checked_mul`·`checked_sum`은 오류를 반환하며 곱셈에서 임의로 반올림하지 않는다.
- 일반 열은 10의 P제곱을 더하고 P+1자리 숫자로 맞춘다. 이 표현은 음수와 양수의 순서를 보존하고 SQLite에서도 실수 변환을 피한다. `#[column(native)]`는 PostgreSQL과 MySQL에서 정확한 NUMERIC/DECIMAL 열을 사용한다. MySQL 네이티브 소수 자릿수는 30까지다. 기존 DB에 같은 정밀도·스케일의 열이 있으면 [명시적인 기본 타입 연결](../crates/nuages/src/data/migration/catalog/tests/native.rs)을 사용한다.
- 모델 없이 금액을 입력받을 때는 `Form::new().field(Input::wide_decimal::<38, 12>("amount").non_negative())`를 쓴다. 사용자 정의 DTO의 필드에는 `WideDecimal<38, 12>`를 직접 지정한다. 같은 정밀도·소수 자릿수와 저장 방식을 쓰는 두 열의 관계는 `#[model(check(floor <= amount))]`처럼 DB 제약으로 선언할 수 있다.
- [직접 조회와 입력](../crates/nuages/tests/storage/query_flow/physical.rs)에서 값 비교, 순서, NULL과 최솟값을 다룬다. 64비트 단위에 의존하는 기존 SQL 합계·평균과 식 연산은 WideDecimal에 노출하지 않는다. 고정 폭의 기존 열을 바꾸려면 별도 새 열과 검증된 데이터 변환을 사용한다.

## 부동소수점과 바이트

```rust
#[derive(Model)]
#[model(name = "sensor.Sample", table = "sensor_sample")]
#[schema(fields(id, reading, packet))]
struct Sample {
    id: Key<Self>,
    reading: f64,
    packet: Option<Binary>,
}
```

`reading`은 JSON 숫자와 HTML 숫자 입력을 받아 SQLite REAL, PostgreSQL DOUBLE PRECISION, MySQL DOUBLE에 저장한다. 유한한 값만 허용하고 양수·음수 0은 같은 값으로 비교한다. 측정값과 금액의 오차 요구가 다르다. 정확한 계산은 고정소수점 타입을 쓴다.

`Binary::new([0, 255])`는 실제 바이트를 BLOB, BYTEA, LONGBLOB으로 저장한다. 노출할 때 스키마에 명시한다. 문자열 `"00ff"`로 전송하고 빈 바이트 `""`와 SQL NULL을 구분한다. 바이트열 자체에 대한 이식 가능한 인덱스나 고유 키를 제공하지 않는다. 파일 수명 주기와 다운로드 권한이 필요한 경우에는 [첨부 저장소](FILES.md)를 사용한다.

[세 DB에서 실행할 검사](../crates/nuages/tests/storage/query_flow/physical.rs)는 정렬, 0, 자리 표시자, 범위 밖 숫자, NUL을 포함한 바이트와 빈 값에 같은 계약을 사용한다. 기존 테이블 초안은 64비트 실수로 확인할 수 있는 열만 f64로 선택한다. PostgreSQL REAL은 별도의 단정밀도 타입이다.

## 정수의 범위와 저장 열

[Agenda 접수](../examples/agenda/src/talks.rs)는 정원과 남은 좌석을 `u32`로 선언한다. 확인할 때는 [입력·저장·집계 및 넘침 검사](../crates/nuages/tests/storage/forms/bounded.rs)를 참고한다.

```rust
#[derive(Model)]
#[model(name = "sales.Seats", table = "sales_seats", check(held <= seats))]
#[schema(fields(id, seats, held))]
struct Seats {
    id: Key<Self>,
    #[column(db_column = "capacity", index, min = 1)]
    seats: u32,
    #[column(default = 0)]
    held: u32,
}
```

- `i16`, `i32`, `u16`, `u32`는 JSON 정수, HTML에서 십진 정수 입력을 받는다. `i64`의 외부 표현은 계속 문자열이다. 모델 타입에 맞는 범위에 `min`·`max`로 추가 제약을 줄 수 있다. NULL은 `Option`으로 정한다. 좁은 열의 합계는 i64로 받는다.
- SQLite INTEGER, 서버 BIGINT에 범위 제약을 저장한다. `u32::MAX`도 부호 있는 BIGINT에 들어간다. 물리적인 열 너비를 16비트로 줄이지 않는다. 기존 열에 좁은 타입을 적용하기 전에 기존 최솟값·최댓값과 기본값을 확인한다. 상한은 기존 마이그레이션의 CHECK로 저장한다. 범위를 벗어난 값을 자르거나 새 값으로 바꾸지 않는다.
- `db_column`은 모델의 이름과 다른 기존 열을 지정한다. 위 예에서 조회·폼·명세는 seats, SQL과 제약은 capacity를 사용한다. `index`는 단일 열 인덱스다. 복합 인덱스는 `#[model(index(...))]`를 쓴다. 기존 열의 이름을 실제로 바꾸려면 마이그레이션에서 이름 변경을 지정한다.

## DB가 계산하는 저장 열

[Shop 주문 항목](../examples/shop/src/models.rs)은 상품의 현재 가격 대신 결제 당시 저장한 단가와 수량으로 소계를 계산한다.

```rust
#[derive(Model)]
#[model(name = "shop.Cost", table = "shop_cost")]
#[schema(fields(id, unit_price, quantity, subtotal))]
struct Cost {
    id: Key<Self>,
    #[column(db_column = "unit_price_minor", min = 0)]
    unit_price: i64,
    #[column(min = 1)]
    quantity: i64,
    #[column(generated = unit_price * quantity, min = 0)]
    subtotal: i64,
}

let item = Cost::create([Cost::UNIT_PRICE.set(450), Cost::QUANTITY.set(2)]).await?;
assert_eq!(item.subtotal, 900);
let item = Cost::update(item.id, None, [Cost::QUANTITY.set(3)]).await?;
assert_eq!(item.subtotal, 1350);
```

- DB는 행을 저장하거나 변경할 때마다 계산한 값을 저장한다. 조회, 조건, 정렬과 집계에서는 다른 정수 열처럼 사용할 수 있다. `#[schema]`에서 선택해도 생성·수정 입력이나 편집 대상으로 사용하지 않는다. 직접 대입과 일괄 쓰기, 과거 모델의 입력도 거절한다.
- 같은 행의 저장된 정수 열과 다른 정수 열 또는 정수 리터럴에 `+`, `-`, `*` 중 하나를 적용한다. 참조에는 Rust 필드 이름을 쓴다. 입력 중 NULL이 가능하면 결과도 `Option`이어야 한다. 복합 기본 키의 정수 열은 식의 입력으로 쓸 수 있다. 계산 열 자체를 키 구성 요소로 지정할 수 없다. 식의 피연산자나 결과로 자동 발급 키·UUID·다른 계산 열·고정 소수점은 지원하지 않는다. 다른 모델의 값, 여러 단계 연산이나 DB 함수가 필요하면 조회 식이나 서비스 로직을 사용한다.
- 기존 값에 한 번 적용하는 기본값과 달리 이후 행 변경에도 계속 적용된다. 계산 열에는 상수·함수·DB 기본값, 검증 함수, 날짜별 고유성 검사 또는 자동 시각을 함께 지정할 수 없다. 외부 DB의 임의 생성 식은 자동 추론하지 않는다. [이전, 범위 초과와 복구](DATABASES.md#저장-계산-열을-추가할-때)

## PostgreSQL 전용 배열과 구간

[Agenda 장소 검색](../examples/agenda/src/venues.rs)은 시설 목록과 대관 기간, 수용 인원을 모델에 지정한다. PostgreSQL을 쓰는 구성에서만 등록한다.

```rust
#[derive(Model)]
#[model(name = "agenda.Venue", table = "agenda_venue")]
struct Venue {
    id: Key<Self>,
    amenities: PgArray<String>,
    open_days: PgRange<Date>,
    group_size: PgRange<i32>,
}

let days = PgRange::new("2028-02-01".parse::<Date>()?, "2028-03-01".parse()?)?;
let venue = Venue::create([
    Venue::AMENITIES.set(PgArray::new(["piano".to_owned(), "stage".to_owned()])),
    Venue::OPEN_DAYS.set(days),
    Venue::GROUP_SIZE.set(PgRange::new(2, 6)?),
]).await?;

let day: Date = "2028-02-29".parse()?;
let rooms = Venue::filter(|v| {
    v.amenities.contains("piano") & v.open_days.contains(day) & v.group_size.contains(5)
}).await?;
```

| 선언 | 저장 열 | JSON 예 |
|---|---|---|
| `PgArray<String>` | `text[]` | `["piano","stage"]` |
| `PgArray<i32>` | `integer[]` | `[1,2]` |
| `PgArray<i64>` | `bigint[]` | `["1","9223372036854775807"]` |
| `PgArray<Date>` | `date[]` | `["2028-02-29"]` |
| `PgRange<i32>` | `int4range` | `[2,6]` |
| `PgRange<i64>` | `int8range` | `["-1","10"]` |
| `PgRange<Date>` | `daterange` | `["2028-02-29",null]` |

배열은 순서와 중복을 보존한다. 원소 한 개의 포함은 `contains`, 여러 개는 `contains_all`로 검사한다. 포함 여부는 PostgreSQL의 중복 처리 규칙을 따른다. `overlaps`는 원소가 하나라도 겹치는지, `contained_by`는 주어진 배열에 모든 원소가 포함되는지 검사한다.

구간은 시작을 포함하고 끝은 제외한다. `PgRange::new(2, 6)?`에 5는 포함되고 6은 포함되지 않는다. 두 끝이 같으면 빈 구간으로 정규화한다. 역순 입력은 거절한다. `PgRange::bounds(Some(2), None)?`처럼 한쪽을 열 수 있다. 구간끼리는 `overlaps`, `contains_range`, `contained_by`를 사용한다.

HTML 편집기와 모델 폼은 위 JSON을 텍스트로 받는다. 배열이나 구간 자체를 비워 둘 수 있으면 `Option`을 사용한다. 구간에서 `[]`는 빈 구간, `[null,null]`은 양끝이 열린 구간, `null`은 열 자체의 NULL이다. [DB와 기존 데이터 범위](DATABASES.md#postgresql-배열과-구간)

## 저장 타입과 입력 타입을 정하는 법

| 필요한 값 | 선언할 타입과 규칙 | 적용할 때 확인할 점 |
|---|---|---|
| 정수·측정값·금액 | 정수 폭과 `min`·`max`를 지정한다. 측정값은 `f64`, 금액은 `Decimal` 또는 `WideDecimal`과 통화 코드를 쓴다. | `f64` 입력에서 무한대와 NaN을 거절한다. 금액은 JSON 문자열로 주고받는다. SQL 합계와 평균은 고정소수점 타입에 따라 지원 범위가 다르다. |
| 날짜·시간 | `Date`, `LocalTime`, `UtcDateTime`과 생성·수정 시각을 지원한다. | 고정 길이 시간차에는 마이크로초 단위의 [TimeDelta](TEXT_FIELDS.md#기본-타입을-선택할-때)를 쓴다. 달력 간격과 일반적인 기간 산술은 포함하지 않는다. |
| 문자열과 열거형 | [공통 필드 규칙](TEXT_FIELDS.md)으로 정규화, 이메일·HTTP(S) 주소·슬러그, 표시 이름과 저장값을 나눈다. | 정규화 규칙을 추가하기 전에 예전 값의 유효성과 고유 값 충돌을 확인한다. |
| 생성 기본값 | 상수·함수·DB 기본값과 자동 시각을 구분한다. 사용자나 주문에 따라 달라지는 값은 서비스에서 지정한다. | 임의의 함수를 마이그레이션에서 재실행하지 않는다. 재시도와 충돌 갱신이 있는 서비스에서는 이미 처리한 요청을 확인한 뒤 새 값을 선택한다. |
| 문서·파일·관계 | JSON 문서는 [저장·경로 규칙](DATABASES.md)을 따른다. 문서 `File<Self>`와 대표 이미지 `Image<Self>`는 키와 첨부 이름을 담는 [가상 필드](FILES.md#모델에서-파일과-이미지를-선언하기)다. 파일 읽기와 변경은 리소스에서 권한을 확인한다. 일대일은 `OneToOne`을 쓰고 다대다는 단순한 연결 모델을 자동으로 생성하거나 업무 속성이 있는 중간 모델을 지정한다. | 직접 저장 모델은 여러 열로 한 행을 식별할 수 있다. 리소스와 관리자를 사용할 때는 정수·UUID 키와 업무용 복합 고유 제약을 함께 쓴다. |

`#[derive(ModelField)]`는 내부 스칼라의 저장 표현을 재사용한다. 물리적인 열 타입을 바꾸려면 기존 데이터를 보존하는 별도 마이그레이션을 작성한다.
