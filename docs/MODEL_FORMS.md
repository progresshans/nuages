# 모델 열에서 입력 폼 만들기

[모델과 폼](MODELS.md#p27-모델의-입력-규칙을-폼에서-좁히기) · [등록 요청](API.md) · [추가 입력과 검증](../crates/nuages/tests/storage/forms/fields.rs)

## 모델 규칙 공유

```rust
fn pairs(value: &u16) -> std::result::Result<(), &'static str> {
    if value % 2 == 0 { Ok(()) } else { Err("pairs") }
}

#[derive(Model)]
#[model(name = "desk.Settings", table = "form_settings")]
#[schema(fields(id, caption, note, seats, internal))]
struct Settings {
    id: Key<Self>,
    #[column(blank, help = "빈 문자열도 저장할 수 있습니다.")]
    caption: String,
    #[column(blank = false)]
    note: Option<String>,
    #[column(validate = pairs, error_messages(pairs = "짝수로 입력하세요."))]
    seats: u16,
    #[column(editable = false, default = "system")]
    internal: String,
}
```

- `blank`는 명시한 빈 문자열을 입력으로 받는다. 생략 시 기존 값 유지, 생성 시 필수 여부와 구분한다. `Option`은 SQL NULL 허용 여부다. 기본 규칙은 비어 있는 필수 문자열을 거절하고 nullable 문자열의 빈 값과 NULL을 구분한다. `blank = false`는 nullable 값의 빈 문자열도 거절한다. URL·선택지 등 형식 검사도 통과해야 한다.
- `editable = false`는 자동 입력에서 제외한다. 조회 권한과 별개다. 필수 열은 저장 시 채울 기본값 또는 전용 생성 동작이 필요하다. `help`는 폼·리소스·직원 화면에서 재사용하며 용도별 설명을 우선한다. [Agenda의 연락처](../examples/agenda/src/inquiries.rs)에서 예를 볼 수 있다.
- `validate`는 타입이 지정된 값에 대해 정적 오류 코드를 돌려주는 순수 함수다. 직접 쓰기와 입력 검사 모두에서 호출할 수 있으므로 DB 접속·메일 발송 등 부수 효과를 넣지 않는다. 폼에서 받은 값은 저장 시에도 확인한다. 임의의 SQL 식으로 이 검사를 우회할 수 없으며 DB 제약으로 보장할 규칙은 CHECK도 사용한다.
- `error_messages`는 코드별 기본 설명을 지정한다. API는 오류 코드와 경로를 유지하고 설명을 `params.message`로 내보낸다. 화면은 해당 언어에서 번역한 문구를 우선한다. [동일 값의 입력과 직접 갱신](../crates/nuages/tests/storage/forms/fields.rs)을 비교한다. 표시·검증 설정은 저장 이력에 포함하지 않는다.

## 날짜 기준 중복 검사

```rust
#[derive(Model)]
#[model(name = "journal.Post", table = "journal_post")]
struct Post {
    id: Key<Self>,
    #[column(unique_for_date = published)]
    title: String,
    #[column(unique_for_month = published)]
    series: Option<String>,
    #[column(unique_for_year = published)]
    edition: i32,
    published: UtcDateTime,
}
```

날짜 또는 UTC 시각을 기준으로 문자열·정수의 중복을 확인한다. 날짜는 연월일, 월은 연도에 관계없이 월 번호, 연도는 달력 연도를 비교한다. 값이나 날짜가 NULL이면 건너뛴다. 같은 행을 제외하고 변경한 값 또는 날짜에 대해서만 비교한다.

직원·API·HTML의 리소스 저장은 접근이 허용된 대상 안에서 같은 트랜잭션으로 검사한다. 중복이면 422를 반환하며 변경을 취소한다. 현재 사용자에게 숨겨진 필드나 행별 가림이 필요한 입력은 중복 조회로 우회하지 않는다. 일반 저장 모델에서는 `atomic` 안에서 생성·수정한 결과에 `row.validate_unique_periods().await?`를 호출할 수 있다. [생성·수정과 서비스에서의 실패 처리](../crates/nuages/tests/storage/forms/periods.rs)

이 규칙은 [Django의 날짜별 검증](https://docs.djangoproject.com/en/6.1/ref/models/fields/#unique-for-date)처럼 동시 요청을 직렬화하는 DB 제약을 설치하지 않는다. 각 트랜잭션에 보이는 행을 검사하므로 업무에서 반드시 유일해야 하면 기간 키를 모델에 두고 데이터베이스의 복합 고유 제약으로 보장한다. 조건부 일괄 변경과 직접 SQL에 자동 적용하지 않는다.

복합 기본 키를 가진 저장 모델에서는 `unique_for_date`, `unique_for_month`, `unique_for_year`를 선언할 수 없다. 이 검증은 단일 객체 키를 기준으로 현재 행을 제외한다. 여러 열이 한 행을 식별한다면 필요한 기간을 별도 열로 저장하고 업무 조건에 맞는 `unique(...)` 제약을 선언한다.

## 입력받을 열 고르기

```rust
#[derive(Model)]
#[model(name = "desk.Profile", table = "desk_profile")]
#[schema(fields(id, code(create_only), name, note, version))]
struct Profile {
    id: Key<Self>,
    #[column(max_len = 12)]
    code: String,
    #[column(max_len = 48)]
    name: String,
    note: Option<String>,
    version: Revision,
}

let create = Form::for_model::<Profile>()
    .fields(|p| (p.code, p.name.input(Input::trim), p.note))
    .field(Input::text("invite").secret().required())
    .field(Input::boolean("terms").required())
    .validate_with(|values| {
        if !values.boolean("terms")? {
            return Err(Error::field("terms", "required"));
        }
        Ok(())
    });

let update = Form::for_model::<Profile>()
    .update()
    .fields(|p| (p.name.input(Input::trim), p.note));
```

`fields`는 열 하나나 튜플을 받고 선택한 순서의 일반 `Form`을 반환한다. 기본은 생성이고 `.update()`는 수정이다. 제목·길이·타입·기본값에 따른 필수 여부와 모델의 정규화 규칙은 `Input::for_create`, `Input::for_update`와 같다. 열마다 예외가 필요할 때만 `.input(|i| i.trim().non_blank())`처럼 입력을 조정한다. 폼 정의 시 한 번 실행되며 다른 열이나 쓰기 방향으로 바꾸면 선언 오류를 낸다.

입력 목록은 명시적으로 선택한다. 모델에 새 필드를 추가해도 기존 폼은 그대로다. 키, 서버가 설정할 시각·작업자·버전, 관계 객체와 비공개 열을 일반 스칼라 쓰기 입력으로 선택할 수 없다. 모델에서 `create_only`로 정한 열을 수정 폼에 넣거나 모델의 길이 한도를 넓히는 것도 거부한다. 기존 코드에서 하나의 열만 가져오거나 여러 모델의 입력을 조합할 때는 `Input::for_create`와 `Input::for_update`를 계속 쓸 수 있다.

## 검증과 저장을 구분하기

같은 폼을 HTML과 JSON에서 사용한다. 확인값에는 `Input::text("password_confirm").confirms("password")`를 쓸 수 있다. 값이 일치해야 하며 비교 후에는 확인값을 버린다. 초대 코드나 약관처럼 모델에 없는 필드는 `.field(...)`로 추가한다. `validate_with`는 개별 값 변환과 확인이 끝난 뒤 실행한다.

업무 코드에서 초대 및 변경 권한을 확인한 다음 `values.create_assignments::<Profile>()?` 또는 `values.update_assignments::<Profile>()?`로 선택한 모델과 동작에 맞는 값만 꺼낸다. 요청에 포함된 가상 입력·비밀값은 자동 저장하지 않는다. 폼을 만드는 것만으로는 권한 검사, 비밀번호 해시, 동시성 제어, DB 쓰기가 실행되지 않는다. 수정할 행과 기대 버전은 해당 명령에서 지정한다.

- 수정에서 생략한 필드는 유지한다. 선택 열에 보낸 JSON `null`은 값을 지운다. HTML에서는 NULL을 허용하는 일반 입력을 비워 같은 요청을 보낼 수 있다.
- `Input::text("tier").nullable().choices(&[("pro", "Pro")]).empty_as_null()`은 JSON의 `""`도 `null`로 처리한다. OpenAPI의 입력 선택지에도 `""`를 포함한다. 모델 열거형에서 가져온 선택지에도 같은 규칙을 적용한다. `empty_as_null()`을 생략하면 빈 문자열은 유효한 선택값이 아니다.
- 필수가 아닌 불리언 모델 입력에는 선택하지 않음·예·아니요를 구분하는 컨트롤을 사용한다. 생략하면 기존 값이나 저장 기본값이 유지되고 `false`와 `0`은 실제 변경으로 남는다.
- [Agenda 프로필](../examples/agenda/src/profile.rs)은 서버가 결정할 소유자를 제외하고 가입 폼에 명찰과 자기소개만 추가한다. [발표 접수](../examples/agenda/src/talks.rs)는 열마다 값 변환을 선택한다. [방문자 문의](../examples/agenda/src/inquiries.rs)는 같은 정규화를 두 입력에 재사용하고 서버가 접수 시각을 채운다.
