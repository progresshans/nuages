# DB에 준비된 함수와 집계 호출하기

`db_function!`은 행마다 계산하는 함수, `db_aggregate!`는 한 식을 여러 행에서 모으는 집계를 선언한다. 아래 앱은 PostgreSQL과 MySQL에 `canonical_title`을 미리 설치했다고 가정한다. `min`은 DB에 이미 있는 집계를 예로 든 것이다.

아래 모델은 저장 전용 공연 정보다.

```rust
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "stage.Showing", table = "stage_showing")]
struct Showing {
    id: Key<Self>,
    title: String,
    price: Decimal<12, 2>,
}

db_function! {
    CanonicalTitle(String) -> String {
        sql_name = "canonical_title", backends = [postgres, mysql]
    }
}
db_aggregate! {
    LowestPrice(Decimal<12, 2>) -> Option<Decimal<12, 2>> { sql_name = "min" }
}

async fn lowest_price(tx: &mut Transaction) -> Result<Option<Decimal<12, 2>>> {
    let rows = Showing::filter(|s| CanonicalTitle::call(s.title).eq("rust"));
    tx.aggregate(&rows, LowestPrice::call(Showing::PRICE)).await
}
```

## 함수 계약과 권한

- 인자에는 같은 모델의 열·계산식과 바인딩할 값을 넣는다. 인자 수, 타입, 선택 여부가 맞아야 한다. `Substitute(text: String, from: String, to: String) -> String`처럼 여러 인자에 이름을 붙일 수 있다. 필수 인자에 선택 열을 쓰려면 먼저 `coalesce`로 기본값을 준다.
- 이름은 ASCII 영문·숫자·밑줄로 된 한 식별자를 문자열 리터럴로 지정한다. 첫 글자는 숫자일 수 없다. `backends`를 생략하면 세 DB에 같은 함수를 호출한다. 지정 가능한 이름은 `sqlite`, `postgres`, `mysql`이다. 제외한 DB에서는 SQL을 실행하기 전에 오류가 난다.
- 선언은 서버에 함수를 설치하거나 함수 본문을 검사하지 않는다. 앱이 신뢰하는 함수만 사용하고, 실제 DB에서 인자와 결과의 저장 형식이 맞는지 확인한다. 예를 들어 고정 소수점은 정수 단위로 주고받는다. 전달한 모든 열에 조회와 집계 권한이 적용된다. 함수 본문이 별도로 읽는 데이터에는 DB 자체의 권한 관리가 필요하다.
- NULL을 반환할 수 있으면 `Option<T>`로 선언한다. 필수 결과 열에서 예상하지 못한 NULL을 읽으면 저장 오류가 난다. 집계는 빈 입력도 고려하고, `.filter(...)`와 함께 쓰려면 조건에서 빠진 행의 NULL을 무시해야 한다. [타입 검사와 실행 예](../crates/nuages/tests/storage/expr_update/scalar/functions.rs)

## 여러 인자와 NULL

`replace`와 `coalesce`처럼 DB에 이미 있는 연산도 선언할 수 있다. 문자열을 치환할 때는 Nuages의 [기본 문자열 식](MODELS.md#문자-수와-문자열-검색)으로 같은 작업을 할 수 있다.

```rust
db_function! {
    Substitute(text: String, from: String, to: String) -> String { sql_name = "replace" }
}
db_function! {
    Fallback(Option<String>, String) -> String { sql_name = "coalesce" }
}

fn display_title() -> ValueExpr<Showing, String> {
    let title = Substitute::call(Showing::TITLE, "_", " ");
    Fallback::call(title.trim().null_if(""), "제목 없음")
}
```

인자 이름은 선언에서 타입을 구분하는 데 쓰인다. 호출할 때는 순서대로 전달한다. 인자가 세 개 이하면 타입만 나열해도 된다. 모든 값은 기존 식과 같은 방식으로 바인딩한다. 필드 권한은 함수에 전달하는 각 인자와 집계 조건까지 확인한다.
