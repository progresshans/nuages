# 이메일, 경로와 선택값

[모델 값 타입](MODELS.md#사용자-정의-필드와-조회-조건) · [폼과 정규화](WEB.md#모델-문자열의-입력과-저장) · [Supply 발주](../examples/supply/src/purchasing.rs)

## 같은 규칙을 모델과 폼에서 사용하기

```rust
use nuages::prelude::*;

#[derive(ModelField)]
#[model_field(trim, email)]
struct Contact(String);

#[derive(ModelField)]
#[model_field(slug)]
struct Slug(String);

#[derive(ModelField, PartialEq)]
enum Stage {
    #[model_field(value = "draft", label = "초안")]
    Draft,
    #[model_field(value = "in-print", label = "발행")]
    Published,
}

#[derive(Model)]
#[model(name = "news.Issue", table = "news_issue")]
#[schema(fields(id, route, contact, stage))]
struct Issue {
    id: Key<Self>,
    #[column(max_len = 80)]
    route: Slug,
    contact: Contact,
    #[column(default = "draft", max_len = 16)]
    stage: Stage,
}

let submitted = Form::new()
    .field(Input::for_create(Issue::ROUTE))
    .field(Input::for_create(Issue::CONTACT))
    .field(Input::for_create(Issue::STAGE));
let drafts = Issue::filter(|row| row.stage.eq(Stage::Draft));
```

- `email`은 Nuages 메일 전송기에 전달할 수 있는 단일 ASCII 주소를 요구한다. 대소문자를 유지한다. 계정 확인·발송 여부나 주소 소유를 판정하지 않는다. 공백을 제거하려면 `trim`을 지정한다.
- `slug`는 경로 선택자와 같은 영문자, 숫자, 하이픈, 밑줄을 허용한다. 비어 있거나 경로 구분자가 들어간 값은 거부한다. 고유성은 모델의 제약으로 별도 선언한다.
- 모델에 저장하지 않는 값에는 `Input::email("recipient")`과 `Input::slug("handle")`을 직접 쓸 수 있다.
- 열거형은 데이터가 없는 variant를 문자열로 저장한다. `value`와 `label`을 생략하면 각 variant 이름을 사용한다. 외부 계약에는 `value`를 명시해 Rust 식별자 변경과 분리한다. 선택값은 모두 저장 길이에 맞아야 하며 기본값도 유효해야 한다.
- 폼과 관리자에는 선택 목록을 자동 생성한다. 정적 선택지나 요청별 제공자를 지정하면 해당 화면에서 더 좁은 목록을 사용할 수 있다. 제공자가 반환한 값도 원래 열거형 검사를 통과해야 한다. 읽기 전용 발주 상태는 화면에 표시되지만 일반 입력으로 변경할 수 없다.

저장된 문자열을 모델로 읽을 때 값이 규칙에 맞지 않으면 오류를 반환한다. 기존 열의 물리 형식을 유지한 채 적용할 수 있지만, 이전 데이터와 다른 앱에서 계속 쓰는 값도 함께 검토해야 한다. 예를 들어 기존 `pending`을 `awaiting`으로 바꾸려면 별도 데이터 이전과 구버전 앱 호환 계획이 필요하다.

[입력·관리자·OpenAPI·저장 검증](../crates/nuages/tests/storage/forms/choices.rs)에서는 같은 모델의 정규화, 허용 목록, 입력 오류와 관리자 편집을 대조한다.
