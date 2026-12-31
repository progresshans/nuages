# Lantern 만들기

Lantern은 주제별로 비공개 문의를 받는 서비스다. 회원은 자신의 글을 읽고 직원은 맡은 문의를 수정한다. 직원의 변경 이력과 접수 알림을 남긴다. 브라우저 화면과 JSON API가 같은 레코드를 바꾼다.

## 1. 빈 작업 위치에 독립 앱 만들기

안정 Rust와 Cargo가 있는 환경에서 Nuages 체크아웃 루트를 열고 시작한다. 첫 실행에는 의존성을 받을 네트워크가 필요하다. 로컬 SQLite, HTML과 세션으로 시작한다. 별도 프런트엔드 서버나 Node.js는 필요 없다.

```sh
export NUAGES_SOURCE="$PWD"
cargo install --locked --path crates/nuages-cli --root "$PWD/.local/cli"
export PATH="$PWD/.local/cli/bin:$PATH"
nuages new ../lantern --template minimal
cd ../lantern
```

이 작업은 새 디렉터리만 만든다. `Cargo.toml`은 설치한 체크아웃을 가리킨다. 앱의 패키지는 `lantern`이고 최소 템플릿의 라이브러리 이름은 `notes_app`이다. 아래 파일을 **방금 만든 앱에만** 적용한다. 생성된 `src/main.rs`는 그대로 쓴다. [앱 구성](../dev/lantern/src/lib.rs), [모델과 정책](../dev/lantern/src/models.rs), [리소스 등록](../dev/lantern/src/desk.rs), [실행 검사](../dev/lantern/tests/ownership.rs)를 참고해 단계별로 작성해도 된다.

```sh
cp "$NUAGES_SOURCE/dev/lantern/src/lib.rs" src/
cp "$NUAGES_SOURCE/dev/lantern/src/models.rs" src/
cp "$NUAGES_SOURCE/dev/lantern/src/admin.rs" src/
cp "$NUAGES_SOURCE/dev/lantern/src/desk.rs" src/
cp "$NUAGES_SOURCE/dev/lantern/tests/ownership.rs" tests/ownership.rs
cargo test --test ownership -- --nocapture
```

소스 패키지에 예시 폴더가 없으면 같은 리비전의 저장소에서 위 링크를 사용한다. 처음 생성한 개인 노트 앱의 이력이 남아 있는 프로젝트를 예제로 덮어쓰지 않는다.

## 2. 입력, 조회, 권한을 한 번씩 정하기

기본 앱의 모델은 `src/models.rs`, 소유자 정책과 라우트는 `src/routes.rs`, 설치 코드는 `src/lib.rs`에 있다. 최소 HTML 앱은 직원 화면 등록 함수가 비어 있고 API 전용 템플릿은 이 모듈을 만들지 않는다. 일반 모델의 독립 운영 화면은 [한 줄 등록](ADMIN.md)을 사용한다. Lantern에서는 회원별 접근과 편집 규칙이 있는 두 리소스를 유지하고 [관리자 표시](../dev/lantern/src/admin.rs)만 분리한다. Rust는 라이브러리에서 선언한 모듈만 포함하므로 기본 노트의 라우트는 Lantern에 설치되지 않는다.

[앱 진입점](../dev/lantern/src/lib.rs)에서 계정과 관리자 사이트를 준비하고 문의 모듈을 한 번 설치한다. 회원별 보고서는 계정 설정만으로 `ctx.read` 또는 `snapshot`을 사용할 수 있다. 별도 서비스 쓰기 명령을 추가할 때 `App::commands()`를 켠다.

```rust
fn accounts() -> Accounts {
    Accounts::username().signup().password_confirmation()
}

pub fn app() -> App {
    App::new("Lantern")
        .accounts(accounts())
        .admin_site("/admin/")
        .module("desk", desk::install)
}
```

`module`은 설치할 이름과 함수를 받는다. URL과 작업 이름은 각 리소스에서 정한다. 작은 앱은 한 파일에 함수를 나눠 써도 된다. 기능이 늘어나면 [Shop](../examples/shop/src/lib.rs)처럼 필요한 순서로 모듈을 더한다.

[모델과 정책](../dev/lantern/src/models.rs)에서 `Topic`과 `Question`을 분리한다. 질문에 주제의 이름을 복사하지 않는다. `owner`는 세션에서 넣고 `version`은 서버가 다음 값으로 올린다. `topic(create_only)`는 생성할 때만 주제를 선택하도록 한다. `on_delete = Restrict`는 사용 중인 계정이나 주제를 지우지 못하게 한다.

[desk.rs](../dev/lantern/src/desk.rs)의 `install`은 먼저 주제를 등록한 뒤 문의를 등록한다. `topics()`는 주제 자체를 관리하는 리소스를 만든다. `topic_picker()`는 문의와 함께 보여 줄 키와 이름만 선택한다.

```rust
schema!(TopicName for Topic, fields(id, name), read_only);
pub const QUESTIONS: ResourceHandle<Question> = ResourceHandle::new("desk.questions");

pub(super) fn install(app: App) -> App {
    app.mount(topics()).mount(questions())
}

fn topics() -> Resource<Topic> {
    Resource::new()
        .name("desk.topics")
        .default_api()
        .admin(crate::admin::topics())
}

fn topic_picker() -> RelationView<Topic> {
    Resource::new().read_as::<TopicName>().picker(Topic::NAME)
}

fn questions() -> Resource<Question> {
    QUESTIONS
        .builder()
        .nested(Question::TOPIC, topic_picker())
        .default_api()
        .default_pages()
        .admin(crate::admin::questions())
        .order_by(|q| q.id)
        .notify_on_create()
}
```

`desk.questions`의 마지막 이름이 `questions`이므로 위 호출은 `/api/questions/`, `/questions/`와 `/admin/questions/`를 만든다. 주제에는 일반 페이지를 등록하지 않았다. 이름과 다른 경로가 필요하면 `.api("/v2/inquiries/")`처럼 명시한다. [주소 선택과 중복 검사](WEB.md)

`nested`에 읽기 리소스를 넘기면 응답에 주제를 포함한다. 여기에 `picker(Topic::NAME)`를 붙이면 이름으로 검색해 선택할 수 있다. 같은 설정을 여러 참조에서 사용하려면 `topic_picker()`를 호출하거나 반환한 선언을 복제한다. 각 참조에서 현재 사용자의 접근 범위를 다시 확인한다. 기존 `nested_with_picker` 호출도 같은 경로를 사용한다. 목록은 기본값인 페이지당 20건을 쓴다.

등록 폼과 API는 `topic_id`를 받고 응답에는 `topic` 객체를 담는다. 폼에서 이름으로 주제를 고를 때와 저장할 때 같은 대상 정책을 적용한다. [필드 선택과 관계](MODELS.md#발표자를-중첩해서-조회하기)에 자세한 규칙이 있다.

이 예제의 `TopicName`은 주제의 ID와 이름을 선택한 읽기 전용 결과다. [독립 앱 검사](../dev/lantern/tests/ownership.rs)에서는 스냅샷을 연 뒤 `QUESTIONS.read(&mut db)?.page(1)`을 측정한다. 질문이 1건일 때와 20건일 때 모두 주제를 포함한 조회 1회로 읽는다. HTTP 요청의 인증과 세션 비용은 별도다. [조인과 묶음 읽기](MODELS.md#참조-객체를-한-번에-읽는-경우)

- `scope`로 본인 글과 직원이 볼 수 있는 글을 제한한다. 조회 권한이 없는 타인의 문의는 404다.
- `allows`는 일반 회원은 자기 글만 수정하도록 한다. 이 앱에서는 문의 조회 권한이 있는 직원에게 모든 화면과 API에서 직원용 작업 권한을 적용한다. 조회와 변경을 부여해도 추가 권한은 없다. 삭제는 허용하지 않았다. 직원의 기본 CRUD 권한과 관리자 이력은 `STAFF_PERMISSIONS`를 이용한다. 조직별 결재선은 이 앱에 필요 없다.
- 등록 시 [알림 이벤트](TASKS.md)를 데이터와 함께 저장한다. 이 앱의 수신함은 로컬 DB다. 이메일이나 외부 제공자가 같은 방식으로 정확히 한 번 발송된다고 가정하지 않는다.

## 3. 테이블 만들기와 반복 실행

```sh
nuages check
nuages migrations make --dry-run
nuages migrations make
nuages migrations check
nuages migrations plan
nuages migrations apply
nuages migrations status --json
nuages check --database
nuages run --no-workers
```

`migrations check`는 모델과 파일을 비교한다. `check --database`는 실제 DB도 본다. `Cargo.lock`과 생성된 이력은 앱 소스와 함께 보관한다. 이미 적용한 이력을 고치지 않는다. `--no-workers`는 알림이 대기하는 상황을 직접 관찰하기 위한 선택이다.

## 4. 회원, 직원, API로 같은 문의 처리하기

1. 서버가 표시한 같은 출처의 `/auth/signup/`에서 회원과 `operator`를 각각 가입시킨다. 별도 브라우저 프로필을 쓰면 세션을 번갈아 교체할 필요가 없다.
2. 앱 디렉터리의 다른 터미널에서 신뢰하는 운영자가 아래 명령을 실행한다. CLI 경로를 앞에서 설정한 터미널을 써도 된다.

```sh
nuages manage staff operator
nuages manage rights operator desk.Topic view,add
nuages manage rights operator desk.Question view,change
```

3. 직원으로 다시 로그인해 `/admin/topics/`에서 주제를 추가한다. 로그인한 회원은 `/questions/new/`에서 주제를 선택하고 문의를 등록한다. 제목을 비우면 422와 함께 수정할 입력값이 남는다.
4. `/api/questions/`에서 새 글과 중첩된 주제를 확인한다. `/admin/questions/1/change/`에서 직원이 수정하고 `/admin/questions/1/history/`에서 추가·수정 항목별 처리자 번호와 변경 필드를 확인한다. 사용자 이름은 기본 이력에서 생략한다. 실제 생성한 ID를 쓴다.
5. 회원이 이전 버전으로 다시 저장하면 409다. 최신 데이터를 읽고 사용자가 변경 내용을 확인한 뒤 다시 저장한다. [자동화한 시나리오](../dev/lantern/tests/ownership.rs)는 JSON과 두 HTML 화면에서 이 충돌을 확인한다.

처음 쓰는 클라이언트는 `GET /api/session/`에서 세션과 CSRF 값을 받는다. 로그인 후에는 새 값을 사용한다. 같은 출처 `Origin`과 `X-CSRF-Token`을 보내고 생성 결과의 ID와 버전으로 수정한다.

| 요청 | 입력 예 | 반환 |
| --- | --- | --- |
| `POST /api/questions/` | `{"subject":"Light","body":"Which socket fits?","topic_id":"1"}` | 201, 정수 키는 문자열, 버전은 수 |
| `PATCH /api/questions/1/` | `{"subject":"Updated","version":1}` | 200 또는 오래된 버전이면 409 |
| `GET /api/questions/?page=2` | 세션 쿠키 | 200, `items`, `page`, `has_next` |

`nuages describe`와 `/openapi.json`은 같은 선언에서 만든다. 이 앱의 작업 이름은 `desk.questions_list`, `desk.questions_create`, `desk.questions_update`다. [브라우저 클라이언트](../examples/react/README.md#새-앱에서-작업-id만-골라-쓰기)는 지원하는 JSON 형태에만 선택한다. 공개 작업 목록에 있더라도 실제 동작은 사용자별 정책에 따라 거절될 수 있다.

## 5. 중단, 복구와 진단

알림 처리 없이 서버를 종료한다. 문의를 하나만 등록했다면 처음 `jobs`가 한 건, 다음 호출은 0건을 처리한다. 일반 기동에서는 내장 작업자를 사용한다.

```sh
nuages jobs
nuages jobs
nuages run
```

- 권한이 예상과 다르면 직원 자격, `desk.Question`의 직접 권한, 그룹에서 얻은 권한, 해당 행의 `scope`와 `allows`를 확인한다. [권한 안내](SECURITY.md#직원별-권한을-지정하는-방법)
- DB 변경이 멈추면 `migrations status --json`에서 적용·대기·복구 상태를 먼저 확인한다. [잠금 실패와 독립 복원](../dev/orchard/README.md#p66에서-시작하는-전환)은 기존 DB에서 연습하는 방법을 보여 준다.
- 테스트는 임시 DB를 쓴다. `app().test()`로 시작해 실제 세션, 직원, 감사, 재시작, 전달 횟수를 검사한다. `measure_queries`의 출력은 문장 수, 결과를 요청한 수와 받은 행 수 순서다. 단일 요청의 비용과 이미 연 세션·권한 검사 이후의 리소스 조회 비용을 구분한다.
- 다음 작업은 [업무별 API 찾기](API.md#작업에-맞는-선언-고르기), [운영 점검](OPERATIONS.md), [현재 지원 범위](SUPPORT.md)에서 찾는다.
