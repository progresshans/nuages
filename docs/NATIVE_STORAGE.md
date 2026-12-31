# 서버 DB에서 날짜와 금액을 직접 읽을 수 있게 저장하기

[Books의 구입 대장](../examples/books/src/acquisitions.rs)은 구입일에 대한 SQL 보고서가 필요하다. 모델의 논리 타입과 JSON, HTML 입력은 그대로 두고 DB가 직접 해석할 필드에만 `#[column(native)]`를 붙인다. 다음은 저장 필드만 남긴 예다.

```rust
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Acquisition", table = "library_acquisition", index(purchased_on))]
struct Acquisition {
    id: Key<Self>,
    #[column(native)]
    purchased_on: Date,
    #[column(native)]
    price: Decimal<12, 2>,
    #[column(native, default = false)]
    paid: bool,
}
```

기존 기본 표현을 유지하려면 속성을 생략한다. 다른 필드에는 영향을 주지 않는다. SQLite에서는 해당 속성을 이력에 기록하고 각 타입의 기본 표현을 사용한다. 서버에서 한 번 정한 타입을 앱 시작 설정으로 바꿀 수 없다.

| Rust 값 | PostgreSQL | MySQL | SQLite와 기본 표현 |
| --- | --- | --- | --- |
| `bool` | `BOOLEAN` | `TINYINT(1)`과 0·1 검사 | 정수 0·1 |
| `Date` | `DATE` | `DATE` | 1970년 1월 1일부터의 일수 |
| `LocalTime` | `TIME(6)` | `TIME(6)` | 자정부터의 마이크로초 |
| `UtcDateTime` | `TIMESTAMPTZ(6)` | `DATETIME(6)` | Unix 시각의 마이크로초 |
| `Decimal<P, S>` | `NUMERIC(P,S)` | `DECIMAL(P,S)` | 10의 S승을 곱한 정수 |
| `WideDecimal<P, S>` | `NUMERIC(P,S)` | `DECIMAL(P,S)` | 정렬 가능한 P+1자리 숫자 문자열 |
| `UuidKey<Self>`, `UuidRef<Parent>` | `UUID` | 소문자와 하이픈을 포함한 `VARCHAR(36)` | 동일한 표기의 텍스트 |
| `JsonDocument` | `JSONB` | `JSON` | 문서 텍스트 |

- MySQL의 날짜와 UTC 날짜·시각은 [서버에서 지원하는 범위](https://dev.mysql.com/doc/refman/8.4/en/datetime.html)에 맞춰 1000년부터 허용한다. 이보다 이른 값이 필요하면 기본 표현을 사용한다. MySQL의 `DATETIME(6)`에는 UTC의 날짜와 시각을 넣는다. SQL로 읽을 때도 현지 시간대가 적용된 것으로 해석하지 않는다. PostgreSQL의 `TIMESTAMPTZ`는 접속 도구의 세션 시간대에 따라 다르게 보일 수 있다.
- 시각은 자정 이상 다음 자정 미만이다. `Decimal`은 1~18자리, [WideDecimal](MODEL_FIELDS.md#38자리까지의-고정소수점)은 1~38자리다. MySQL 네이티브 소수 자릿수는 30까지다. [MySQL의 DECIMAL 저장 크기](https://dev.mysql.com/doc/refman/8.4/en/storage-requirements.html#data-types-storage-reqs-numeric)는 정수부와 소수부를 따로 계산한다. [인덱스 사전 검사](../crates/nuages/src/data/migration/server/plan.rs)도 이 크기와 일반 열의 최대 바이트 수를 구분한다. 입력·출력 때 부동소수점 초나 금액을 거치지 않는다. 통화는 앱이 구분한다.
- [저장 경계](../crates/nuages/src/data/native.rs)는 비교할 값을 DB 타입으로 바꾼다. 일반 동등·범위 조건에서 열 자체에 변환 함수를 씌우지 않는다. 계산과 그룹 키는 논리 단위로 바꾸므로 인덱스를 사용하는지는 실제 데이터와 실행 계획으로 확인한다.
- 같은 논리 타입의 원래 열과 새 열을 조회에서 비교할 수 있다. 두 표현을 섞는 모델 CHECK와 네이티브 열의 제자리 정밀도 변경은 허용하지 않는다. 필수 열로 즉시 추가할 수 없을 때는 아래 순서를 따른다.
- [외부 테이블의 네이티브 매핑](EXISTING_DATABASES.md#서버-db의-네이티브-열-읽기)은 별도 모델에 명시하는 읽기 전용 선택이다. 관리할 모델을 그 경로에 다시 등록하지 않는다.

## UUID와 구조화 문서의 선택 기준

- PostgreSQL에서 UUID 키를 지정하면 대상과 참조 양쪽에 같은 속성이 필요하다. 외래키의 두 표현이 다르면 이력 작성 전에 거절한다. MySQL과 SQLite에는 같은 UUID 열 타입이 없어 기존 문자열 키를 유지한다. HTTP ID는 모든 엔진에서 같은 문자열이다. 프레임워크의 계정 UUID 테이블과 그 참조에는 기존 표현을 유지한다.
- 일반 `JsonDocument`는 중복 키를 거부하고 큰 수의 정밀도를 유지한다. `#[column(native)]`를 붙이면 서버 DB가 문서의 구조를 해석하고 숫자 표기, 공백, 키의 순서를 정규화할 수 있다. 원래 데이터의 바이트 순서를 복원하는 용도로 사용하지 않는다.
- [PostgreSQL JSONB](https://www.postgresql.org/docs/current/datatype-json.html)는 문자열과 키에 포함된 U+0000을 표현할 수 없다. 이 경우 저장 전에 `jsonb_zero_character`를 돌려준다. 숫자는 PostgreSQL의 `numeric` 범위가 적용된다.
- PostgreSQL에서 텍스트 문서를 JSONB로 옮기는 `DataMigration::convert`는 [입력 형식 검사](https://www.postgresql.org/docs/16/functions-info.html)를 이용하므로 16 이상이 필요하다. 계획과 적용 모두 JSONB에 표현할 수 없는 값이면 해당 행의 키를 알려 준다. 이미 저장한 대상은 PostgreSQL의 JSONB 동등성으로 대조한다. 중첩 문서에서 `1e2`와 `100.00`은 같고 정밀 소수의 마지막 자리 차이는 충돌이다. SQL NULL과 JSON null은 구분한다. 원본 텍스트와 값이 일치하는 대상은 다시 쓰지 않는다. 일반 텍스트 대상에는 이 규칙을 적용하지 않는다.
- [MySQL JSON](https://dev.mysql.com/doc/refman/8.4/en/json.html)의 변환에서 소수와 큰 수가 부동소수점으로 바뀌어도 알아내기 어려우므로, 이 선택 저장 경로는 부호 있는 64비트 또는 부호 없는 64비트 범위의 정수 토큰만 숫자로 받는다. 소수점·지수 표기나 범위 밖의 숫자에는 `mysql_json_requires_integer`를 돌려준다. 정밀 금액이면 별도 `Decimal` 필드나 기본 문서 표현을 사용한다.
- 저장 전에 문서 전체를 검사할 수 있도록 네이티브 문서 갱신에는 `set` 또는 `patch_json`을 사용한다. 서버에서 임의로 계산하는 문서 대입식은 거절한다. 선택 문서의 SQL NULL은 일반 `null`이고 JSON null은 `{"value": null}`이다. [문서와 키 회귀 검사](../crates/nuages/src/data/migration/catalog/tests/managed/identifiers.rs)

## Books에서 확인하기

새 도서관 또는 현재 Books의 이력을 적용한 독립 개발 사본에서 [구입 대장을 등록한 실행 파일](../examples/books/examples/acquisitions.rs)을 사용한다. 같은 경로를 사용하는 기존 서버와 작업자는 먼저 중지한다. 다음 명령은 저장소 루트 기준이다. 서버 DB라면 대상 드라이버 기능과 [격리 DB](LOCAL_DEVELOPMENT.md)를 준비한다.

```sh
cargo run -p books --example acquisitions -- migrations make --dry-run
cargo run -p books --example acquisitions -- migrations make
cargo run -p books --example acquisitions -- migrations plan
cargo run -p books --example acquisitions -- migrations apply
cargo run -p books --example acquisitions -- run
```

도서 관리 권한 `library.manage`가 있는 직원이 `/admin/acquisitions/` 또는 `/api/staff/acquisitions/`에서 이미 등록된 책에 대한 구입을 기록한다. 예를 들어 ID가 1인 도서의 요청 본문은 다음과 같다.

```json
{
  "book_id": "1",
  "purchased_on": "2024-02-29",
  "delivery_slot": "16:10:00.123456",
  "price": "42.10",
  "paid": false
}
```

서버 DB의 읽기 전용 보고서에서 날짜와 금액을 직접 쓸 수 있다. SQL을 직접 실행할 때는 HTTP의 직원 권한이 자동으로 적용되지 않는다.

```sql
SELECT purchased_on, SUM(price)
FROM library_acquisition
WHERE paid = TRUE
GROUP BY purchased_on
ORDER BY purchased_on
```

같은 직원이 구입 번호 1에 배송 명세를 남긴다면 `POST /api/staff/shipments/`에 다음 본문을 보낸다.

```json
{
  "purchase_id": "1",
  "manifest": {"copies": 2, "codes": ["BK-01", "BK-02"], "comment": null}
}
```

반환한 UUID로 `GET /api/staff/shipments/{id}/`에서 구입 요약과 배송 명세를 볼 수 있다. 기존 구입 응답에는 공급업체 문서를 자동으로 추가하지 않는다.

## 이미 값이 있는 열 옮기기

1. 기존 파일을 보존하고 백업을 별도 DB에 복원해 본다. 기존 열에 속성만 덧붙인 자동 변경은 거절된다.
2. 이전 열을 유지한 채 같은 논리 타입의 새 선택 열을 `#[column(native)]`로 추가한다. 예를 들어 `price: Decimal<18, 4>`에 대응하는 `amount: Option<Decimal<18, 4>>`를 등록한다.
3. [이력 변환](DATABASES.md#p22-기존-열의-범위와-값-변환)으로 `DataMigration::convert("archive.price", 1, "archive.Receipt", "price", "amount")`를 등록한다. 이전 쓰기를 멈춘 상태에서 계획의 범위 검사와 충돌 확인을 먼저 실행한다. 기존 값과 다른 목적지 값이 있으면 중단하고 대조한다. 이 단계는 단일 데이터 이전 트랜잭션이며 대규모 온라인 백필과 구분한다.
4. 적용 후 NULL 수, 원본과 목적지 값, 키와 이력, 새 앱의 저장·조회 결과를 확인한다. 쓰기 전환과 필수 제약, 원본 열 제거는 개별 배포로 진행한다. 호환 실행이 필요하면 새 이력 형식을 읽도록 빌드한 기존 앱과 [전환 절차](RECOVERY.md#선택-열-추가-중-이전-앱-재기동)를 사용한다.

[타입·이전 검사](../crates/nuages/src/data/migration/catalog/tests/managed.rs)는 `./db verify pg mysql --migrations=inspect`에, [기존 도서관의 구입·수정·접근 거절·감사 사례](../examples/books/tests/library/acquisitions.rs)는 `--books`에 포함된다. 두 범위를 한 번에 선택할 수 있다.

### 날짜 검색의 실제 실행 계획

검사 DB에 서로 다른 구입일 4,097개를 넣고 1970년 이전의 한 날짜만 찾는다. 카탈로그에서 날짜 인덱스를 확인하고 조회할 날짜를 한 번 바인딩해 행 수와 해당 행의 ID를 대조한다. 같은 연결에서 `explain_count`로 선택된 인덱스와 접근 방식을 읽는다. 통계와 비용에 따라 옵티마이저가 다른 계획을 선택할 수 있다.

테스트 바이너리를 `NUAGES_NATIVE_EXPLAIN=1`과 `--nocapture`로 실행하면 `native-date-plan` 줄에 엔진, 선언한 인덱스, 사용 여부, 조회 행 수와 실행 계획 요약을 남긴다. 실행 계획의 예상 행 수와 실제로 일치한 행 수는 구분한다. SQL과 바인딩 값은 출력하지 않는다.

## 운영 중인 금액을 새 표현으로 구간 복사하기

[Books 견적](../examples/books/src/quotes.rs)은 `library.Quote.price`와 `native_price`에 같은 `Decimal<18, 4>`를 사용한다. 원래 열을 유지한 채 서버에서 직접 읽을 수 있는 금액 열을 추가한다. `POST /api/staff/books/{id}/quotes/`의 입력 `{"price":"179.9901"}`과 `GET /api/staff/quotes/{id}/`의 응답은 세 단계에서 같다. 도서 관리 권한이 있는 직원만 견적을 보거나 추가할 수 있다.

| `BOOKS_QUOTE_STAGE` | 새 견적 쓰기 | 응답이 읽는 금액 |
| --- | --- | --- |
| `portable` | 기존 필수 열 `price` | `price` |
| `both` | 기존 열과 선택 열 `native_price`를 같은 INSERT로 저장 | `price` |
| `native` | 둘 다 필수 열로 유지 | `native_price` |

기존 개발 DB를 건드리지 않도록 독립 개발 사본에서 시작한다. 현재 이력과 최신 백업을 보존한다. 예제는 저장소 루트에서 SQLite를 쓴다. 서버 DB의 경우 같은 드라이버 기능과 격리 DB 설정을 세 버전에 적용한다. 각 단계의 `run`은 해당 단계의 이력을 적용한 뒤에만 시작한다.

```sh
export BOOKS_QUOTE_STAGE=portable
cargo run -p books --example quote_prices -- migrations make
cargo run -p books --example quote_prices -- migrations apply
```

기존 회원과 도서로 견적을 등록한 후 이전 프로세스를 멈춘다. 다음 버전에서 열을 추가하고 읽기 전환보다 먼저 모든 쓰기 경로에 이중 쓰기를 배포한다. 기존 견적에는 새 금액이 없어도 된다.

```sh
export BOOKS_QUOTE_STAGE=both
cargo run -p books --example quote_prices -- migrations make
cargo run -p books --example quote_prices -- migrations plan
cargo run -p books --example quote_prices -- migrations apply
cargo run -p books --example quote_prices -- migrations backfill plan library.Quote price native_price
```

`plan` 결과의 전체 지문을 `PLAN`에 지정한다. 다음 `resume`은 최대 500행을 하나의 트랜잭션으로 처리한다. 작업이 끊기면 같은 지문과 체크포인트 이름으로 다시 실행한다. 성공하더라도 `complete`가 참일 때까지 구간을 이어 간다. 숫자 500은 이 예제의 구간 크기다.

```sh
cargo run -p books --example quote_prices -- migrations backfill resume library.Quote price native_price \
  --plan "$PLAN" --checkpoint quotes --limit 500
cargo run -p books --example quote_prices -- migrations backfill status library.Quote price native_price
```

- v3 저장 표현 복사는 한쪽에만 `native`를 선언한 필수 원본과 선택 목적지를 사용한다. 불리언·날짜·현지 시각·UTC 시점·금액의 양방향을 지원한다. 금액의 자릿수와 소수점 위치도 같아야 한다. SQL NULL인 원본, 문서와 키의 변환은 이 경로로 처리하지 않는다. 기존 정수 복사 v1과 덧셈·곱셈 v2의 지문 계산은 유지한다.
- 금액은 정수 단위로 대조한다. 목적지에 이미 다른 값이 있으면 해당 구간을 롤백하고 키를 보고한다. MySQL 날짜 범위에 맞지 않는 값도 기록 전에 거절한다. 이력이나 변환 지문이 바뀌었을 때는 원인을 확인하고 처음부터 다시 대사한다.
- 체크포인트는 완료를 보증하지 않는다. 기존 쓰기 프로세스를 모두 내리고 이중 쓰기도 잠시 멈춘 뒤에 `both` 버전에서 다시 전체 `status`를 확인한다. `pending`과 `mismatched`가 0이고 `complete`가 참이어야 한다. 차이가 있으면 해당 키와 원래 업무 결정을 확인하고 승인된 정정 작업으로 일치시킨다. 복사는 이미 저장한 값을 덮어쓰지 않는다.

`WideDecimal<P, S>`도 같은 P와 S를 선언한 두 열 사이에서 양방향으로 옮길 수 있다. 예를 들어 필수 `quoted: WideDecimal<38, 30>`과 `#[column(native)] booked: Option<WideDecimal<38, 30>>`를 함께 쓰는 동안에는 `Backfill::copy::<Prices>("quoted", "booked")`로 구간을 나눠 복사한다. 쓰기를 중지한 상태에서는 `DataMigration::convert`로 같은 변환을 한 트랜잭션에 기록할 수도 있다. [양방향 이전 검사](../crates/nuages/src/data/migration/catalog/tests/managed/wide.rs)에서는 마지막 소수 자리만 다른 기존 값도 충돌로 판정하고, 정정 후 재개해 원본과 결과를 대조한다. MySQL에서는 네이티브 열의 S가 30 이하여야 한다.

다음 버전에서는 **전체 대사를 통과한 뒤에만** `native_price`를 필수로 바꾼다. `--nullability`의 방향은 선언과 같아야 한다. `required`는 필수, `optional`은 선택이다. 이 옵션은 이력을 작성한다. 독립된 값 대사나 쓰기 중지를 대신하지 않는다.

```sh
export BOOKS_QUOTE_STAGE=native
cargo run -p books --example quote_prices -- migrations make --dry-run --nullability library.Quote native_price required
cargo run -p books --example quote_prices -- migrations make --nullability library.Quote native_price required
cargo run -p books --example quote_prices -- migrations plan
cargo run -p books --example quote_prices -- migrations apply
```

전환 전 문제가 생기면 선택 열과 기존 값을 유지한 채 `both` 단계에서 원인을 해결한다. 필수 제약 적용 후에는 새 열을 생략하는 버전을 시작하면 안 된다. MySQL에서 DDL이 중단됐으면 같은 이력을 사용해 `status`와 `plan`으로 적용 지점을 확인하고, 실제 정의가 예상과 일치할 때만 재개한다. 이전 단계로 돌아갈 때도 새 명시적 선택 전환과 기존 금액 대사가 필요하다. 이전 버전의 이력과 원본 열을 미리 제거하지 않는다.

[구간 재개·충돌 대사](../crates/nuages/src/data/migration/catalog/tests/managed/bridge.rs)와 [도서관의 직원 견적 전환](../examples/books/tests/library/quotes.rs)을 같은 `--migrations=inspect`와 `--books` 검사에서 실행한다.
