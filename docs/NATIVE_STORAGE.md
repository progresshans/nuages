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

기존 기본 표현을 유지하려면 속성을 생략한다. 다른 필드에는 영향을 주지 않는다. SQLite에서는 해당 속성을 이력에 기록하고 이전과 같은 정수 단위를 사용한다. 서버에서 한 번 정한 타입을 앱 시작 설정으로 바꿀 수 없다.

| Rust 값 | PostgreSQL | MySQL | SQLite와 기본 표현 |
| --- | --- | --- | --- |
| `bool` | `BOOLEAN` | `TINYINT(1)`과 0·1 검사 | 정수 0·1 |
| `Date` | `DATE` | `DATE` | 1970년 1월 1일부터의 일수 |
| `LocalTime` | `TIME(6)` | `TIME(6)` | 자정부터의 마이크로초 |
| `UtcDateTime` | `TIMESTAMPTZ(6)` | `DATETIME(6)` | Unix 시각의 마이크로초 |
| `Decimal<P, S>` | `NUMERIC(P,S)` | `DECIMAL(P,S)` | 10의 S승을 곱한 정수 |
| `UuidKey<Self>`, `UuidRef<Parent>` | `UUID` | 소문자와 하이픈을 포함한 `VARCHAR(36)` | 동일한 표기의 텍스트 |
| `JsonDocument` | `JSONB` | `JSON` | 문서 텍스트 |

- MySQL의 날짜와 UTC 날짜·시각은 [서버에서 지원하는 범위](https://dev.mysql.com/doc/refman/8.4/en/datetime.html)에 맞춰 1000년부터 허용한다. 이보다 이른 값이 필요하면 기본 표현을 사용한다. MySQL의 `DATETIME(6)`에는 UTC의 날짜와 시각을 넣는다. SQL로 읽을 때도 현지 시간대가 적용된 것으로 해석하지 않는다. PostgreSQL의 `TIMESTAMPTZ`는 접속 도구의 세션 시간대에 따라 다르게 보일 수 있다.
- 시각은 자정 이상 다음 자정 미만이다. 금액은 총 1~18자리 범위를 유지한다. 입력·출력 때 부동소수점 초나 금액을 거치지 않는다. 통화는 앱이 구분한다.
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
