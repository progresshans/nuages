# 입력과 저장에 공통으로 쓰는 필드 규칙

[모델과 ORM](MODELS.md) · [웹 입력](WEB.md) · [스키마 변경](DATABASES.md)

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

| 필요한 값 | 현재 쓰는 방식 | 별도 설계할 부분 |
|---|---|---|
| 정수·금액 | 정수 폭과 `min`·`max`를 지정한다. 고정소수점은 `Decimal`과 통화 코드를 쓴다. | 부동소수점은 비유한 값, 비교·커서·외부 표현을 별도로 정한다. |
| 날짜·시간 | `Date`, `LocalTime`, `UtcDateTime`과 생성·수정 시각을 지원한다. | 앱에서 정한 고정 길이 시간차에는 마이크로초 단위의 [정수 래퍼](MODELS.md#사용자-정의-필드와-조회-조건)를 쓸 수 있다. 달력 간격과 일반적인 기간 산술은 포함하지 않는다. |
| 문자열과 열거형 | [공통 필드 규칙](TEXT_FIELDS.md)으로 정규화, 이메일·HTTP(S) 주소·슬러그, 표시 이름과 저장값을 나눈다. | 정규화 규칙을 추가하기 전에 예전 값의 유효성과 고유 값 충돌을 확인한다. |
| 생성 기본값 | 상수와 자동 시각은 필드에 둔다. 사용자나 주문에 따라 달라지는 값은 서비스에서 지정한다. | 임의의 함수를 마이그레이션에서 재실행하지 않는다. 재시도와 충돌 갱신이 있는 서비스에서는 이미 처리한 요청을 확인한 뒤 새 값을 선택한다. |
| 문서·파일·관계 | JSON 문서는 [저장·경로 규칙](DATABASES.md)을, 문서 `File<Self>`와 대표 이미지 `Image<Self>`는 키와 첨부 이름을 담는 [가상 필드](FILES.md#모델에서-파일과-이미지를-선언하기)다. 파일 읽기와 변경은 리소스에서 권한을 확인한다. 일대일은 고유 참조, 다대다는 명시한 연결 모델을 쓴다. | 복합 고유 제약과 복합 기본 키를 구분한다. 범용 복합 기본 키는 현재 정수·UUID 식별자 계약에 포함하지 않는다. |

`#[derive(ModelField)]`는 내부 스칼라의 저장 표현을 재사용한다. 물리적인 열 타입을 바꾸려면 기존 데이터를 보존하는 별도 마이그레이션을 작성한다.
