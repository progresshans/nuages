# 모델 열에서 입력 폼 만들기

[모델과 폼](MODELS.md#p27-모델의-입력-규칙을-폼에서-좁히기) · [등록 요청](API.md) · [추가 입력과 검증](../crates/nuages/tests/storage/forms/fields.rs)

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
