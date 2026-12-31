# 이메일, 웹 주소, 경로와 선택값

[모델 값 타입](MODELS.md#사용자-정의-필드와-조회-조건) · [폼과 정규화](WEB.md#모델-문자열의-입력과-저장) · [Supply 발주](../examples/supply/src/purchasing.rs)

## 기본 타입을 선택할 때

```rust
#[derive(Model)]
#[model(name = "visits.Entry", table = "visit_entry")]
struct Entry {
    id: Key<Self>,
    #[column(unique, max_len = 36)]
    external: Uuid,
    ip: Option<IpAddr>,
    delay: TimeDelta,
    email: Email,
    page: Url,
    slug: Slug,
    topic: UnicodeSlug,
}
```

`external`은 키가 아닌 일반 UUID 값이다. 앱에서 `Uuid::new_v4()?`로 생성하거나 소문자 하이픈 문자열을 파싱한다. `IpAddr`는 표준 라이브러리의 IPv4·IPv6 주소를 사용한다. JSON과 DB에는 표준 표시 형식을 쓴다. 기존 값은 읽으면서 고치지 않는다.

`TimeDelta::from_micros(-1)`과 `TimeDelta::parse_duration("-PT0.000001S")?`는 같은 값이다. 달력의 월수와 구분한다. 기존 INTEGER 열에서 부호 있는 마이크로초를 읽으며 외부 표현은 i64와 같은 십진 문자열이다. 정밀도 손실이나 범위 초과를 거절한다.

`Email`은 ASCII 메일 주소, `Url`은 사용자 정보 없는 절대 HTTP(S) 주소다. `Slug`는 ASCII 영숫자·하이픈·밑줄을 허용하며 `UnicodeSlug`는 유니코드 영숫자도 허용한다. URL 라우트의 매칭 규칙을 자동으로 바꾸지 않는다. 쿼리 전에 `let slug: Slug = raw.parse()?;`처럼 검증한다. [Shop 조직](../examples/shop/src/models.rs)은 같은 저장 열과 인덱스를 유지한다. 기존 자유 문자열에 적용한다면 표준 표기와 중복을 먼저 확인한다. 값이 규칙에 맞지 않으면 조회에서도 오류를 받는다.

[입력·저장·조건 검사](../crates/nuages/tests/storage/forms/builtin.rs) · [재사용 타입](../crates/nuages/src/data/builtin.rs)

## 같은 규칙을 모델과 폼에서 사용하기

```rust
use nuages::prelude::*;

#[derive(ModelField)]
#[model_field(trim, email)]
struct Contact(String);

#[derive(ModelField)]
#[model_field(slug)]
struct Slug(String);

#[derive(ModelField)]
#[model_field(url, trim)]
struct Link(String);

#[derive(ModelField, PartialEq)]
enum Stage {
    #[model_field(value = "draft", label = "초안")]
    Draft,
    #[model_field(value = "in-print", label = "발행")]
    Published,
}

#[derive(Model)]
#[model(name = "news.Issue", table = "news_issue")]
#[schema(fields(id, route, contact, source, stage))]
struct Issue {
    id: Key<Self>,
    #[column(max_len = 80)]
    route: Slug,
    contact: Contact,
    source: Option<Link>,
    #[column(default = "draft", max_len = 16)]
    stage: Stage,
}

let submitted = Form::new()
    .field(Input::for_create(Issue::ROUTE))
    .field(Input::for_create(Issue::CONTACT))
    .field(Input::for_create(Issue::SOURCE))
    .field(Input::for_create(Issue::STAGE));
let drafts = Issue::filter(|row| row.stage.eq(Stage::Draft));
```

- `email`은 Nuages 메일 전송기에 전달할 수 있는 단일 ASCII 주소를 요구한다. 대소문자를 유지한다. 계정 확인·발송 여부나 주소 소유를 판정하지 않는다. 공백을 제거하려면 `trim`을 지정한다.
- `slug`는 경로 선택자와 같은 영문자, 숫자, 하이픈, 밑줄을 허용한다. 비어 있거나 경로 구분자가 들어간 값은 거부한다. 고유성은 모델의 제약으로 별도 선언한다.
- `url`은 호스트가 있는 `http://`, `https://` 절대 웹 주소를 받는다. 한글 도메인과 경로, 포트, 쿼리, 프래그먼트를 사용할 수 있고 저장할 때 주소를 다시 쓰지 않는다. 상대 주소, 사용자 이름이나 비밀번호가 포함된 주소, 잘못된 포트와 이스케이프, 제어 문자와 보이지 않는 방향 제어 문자를 거부한다. `trim`은 양끝 공백을 제거하며 탭이나 줄바꿈은 제거하기 전에 거부한다.
- 모델에 저장하지 않는 값에는 `Input::email("recipient")`, `Input::slug("handle")`, `Input::url("website")`을 직접 쓸 수 있다.
- 열거형은 데이터가 없는 variant를 문자열로 저장한다. `value`와 `label`을 생략하면 각 variant 이름을 사용한다. 외부 계약에는 `value`를 명시해 Rust 식별자 변경과 분리한다. 선택값은 모두 저장 길이에 맞아야 하며 기본값도 유효해야 한다.
- 폼과 관리자에는 선택 목록을 자동 생성한다. 정적 선택지나 요청별 제공자를 지정하면 해당 화면에서 더 좁은 목록을 사용할 수 있다. 제공자가 반환한 값도 원래 열거형 검사를 통과해야 한다. 읽기 전용 발주 상태는 화면에 표시되지만 일반 입력으로 변경할 수 없다.

저장된 문자열을 모델로 읽을 때 값이 규칙에 맞지 않으면 오류를 반환한다. 기존 열의 물리 형식을 유지한 채 적용할 수 있지만, 이전 데이터와 다른 앱에서 계속 쓰는 값도 함께 검토해야 한다. 예를 들어 기존 `pending`을 `awaiting`으로 바꾸려면 별도 데이터 이전과 구버전 앱 호환 계획이 필요하다.

[입력·관리자·OpenAPI·저장 검증](../crates/nuages/tests/storage/forms/choices.rs)에서는 같은 모델의 정규화, 허용 목록, 입력 오류와 관리자 편집을 대조한다.

## 공개 링크를 입력받을 때

위 모델의 `source`는 일반 HTML 폼과 관리자에서 `<input type="url">`로 표시된다. 비워서 제출하면 선택 필드의 값을 지운다. JSON에서는 `null`을 보내며 PATCH에서 필드를 생략하면 기존 주소가 유지된다. 한글을 포함하는 주소를 위해 OpenAPI에 `format: iri`와 HTTP(S) 패턴을 제공한다. [북마크 예제와 검사](../crates/nuages/tests/storage/forms/url.rs)에서 두 전송 방식과 ORM 저장을 비교할 수 있다.

이 검사는 문자열만 읽는다. 도메인 존재 여부나 접속 가능성을 확인하지 않으며 로컬 주소도 허용한다. 서버가 링크를 직접 요청하는 기능에는 허용 대상과 리다이렉트에 관한 별도 정책이 필요하다.
