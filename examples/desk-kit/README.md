# Desk Kit · 두 앱에서 재사용하는 직원 공지

[Supply](../supply/README.md)와 [Board의 댓글 앱](../board/README.md)이 공유하는 소비자 모듈이다. [공지 모델과 등록 코드](src/lib.rs)는 호스트의 계정과 DB를 사용한다. 공지와 [버전별 읽음 확인](src/acknowledgment.rs)은 별도 테이블에 저장한다. 각 앱이 따로 실행되면 공지와 권한도 각 DB에 따로 저장된다.

## 호스트에 연결하기

호스트가 `nuages`의 DB 기능을 선택하고 기본 정수 키 계정을 등록한다. `desk-kit`에 `html`을 켜면 관리자, 전용 요약 화면, CSS가 포함된다. API 전용 구성에서는 `desk-kit`의 기본 기능을 끈다. 앱을 구성할 때 한 번 설치한다.

```rust
let app = App::new("Office").accounts(Accounts::username());
let app = desk_kit::install(app).admin_site("/admin/");
```

관리 홈은 호스트에서 한 번만 등록한다. 최초 설치 시 해당 앱의 작업 디렉터리에서 `migrations make`와 `migrations plan`으로 변경을 확인한 뒤 `migrations apply`를 실행한다.

### 기존 공지에 읽음 확인 추가하기

`desk_kit::install`은 `App::modules`에 읽음 확인과 공지를 이 순서로 전달한다. 읽음 확인 모듈이 `.requires("desk")`로 공지에 의존하므로 공지 모델과 리소스가 먼저 등록된다. 기존 공지의 모델 이름·필드, 경로와 직원 권한은 그대로 유지된다.

공지 기능만 설치한 호스트를 업데이트할 때는 기존 DB와 이력을 보존한다. 두 모듈을 따로 등록할 수도 있다.

```rust
let host = App::new("Office").accounts(Accounts::username());
let app = desk_kit::notices(host).modules([desk_kit::acknowledgments()]);
```

두 단계를 나눠 등록하는 경우 `desk_kit::install`을 다시 호출하지 않는다. 공지 모듈을 빠뜨리거나 두 번 설치하면 프로젝트 구성 단계에서 오류가 발생한다. [Supply](../supply/src/lib.rs)의 `supply::without_desk()`와 [Board 댓글 앱](../board/examples/discussion/comments.rs)의 `comments::without_desk()`는 공용 모듈을 설치하기 전의 호스트를 제공한다. 이전 공지 전용 선언은 각각 이 호스트에 `desk_kit::notices`를 적용한다.

각 호스트에서 `migrations make --dry-run`으로 `desk.Acknowledgment` 테이블 추가를 확인한 후 `migrations make`, `migrations plan`, `migrations apply`를 실행한다. 한 호스트의 이력 파일을 다른 호스트로 복사하지 않는다. 기존 공지의 과거 열람을 추정해 읽음으로 표시하지 않는다.

### 호스트와 공용 앱의 변경을 분리하기

[기존 게시판에 토론과 공지를 추가하는 예제](../board/tests/flows/discussion.rs)는 원래 이력에 `board.discussion`과 `desk.notices`를 따로 기록한다. 공지부터 적용하고 게시판 변경이 대기 중인지 확인한 뒤 나머지를 설치한다. [Supply 재고 앱](../supply/tests/restock/movements.rs)은 `nuages.services`, `desk.notices`, `supply.inventory`를 나눈다. 읽음 확인의 계정 참조로 공지 설치에 계정 모듈이 포함된다.

```sh
nuages migrations make --app desk --name notices
nuages migrations graph --target desk.notices
nuages migrations plan --target desk.notices
nuages migrations apply --target desk.notices
```

호스트의 기존 번호 이력 또는 앱별 이력에 계정과 호스트 모델이 먼저 기록돼 있어야 한다. 전체 앱을 시작하기 전에 남은 계획을 검토하고 `nuages migrations apply`로 설치한다. [앱별 의존성](../../docs/DATABASES.md#앱별-의존성과-기존-이력-이어-쓰기)

### 두 앱의 이전과 압축 설치 확인

저장소 루트에서 `./db verify sqlite pg mysql --desk`를 실행하면 [Board 댓글 앱](../board/tests/flows/discussion.rs)과 [Supply](../supply/tests/restock.rs)가 같은 [설치 검사](tests/support/history.rs)를 사용한다. 필요한 드라이버만 고를 수 있다. 예를 들어 `./db verify sqlite --desk`는 서버를 실행하지 않고 확인할 수 있다.

한 번 빌드한 두 검사 실행 파일로 엔진마다 네 개의 독립된 임시 DB를 사용한다. 일반 공지 검사에서는 이 절차를 자동으로 실행하지 않는다.

| 각 호스트의 설치 경로 | 확인하는 동작 |
| --- | --- |
| 기존 공지 전용 이력 → 읽음 확인 추가 | 공지와 담당자 권한, 게시 전후 감사 기록이 있는 DB에서 압축 설치를 거부한다. 기존 이력 순서대로 두 번째 변경을 적용하고 기존 ID와 본문, 버전, 감사 기록을 대조한다. |
| 빈 DB → 압축 설치 | 원본 파일 두 개와 압축 명세를 보존한다. 두 번째 변경까지 적용한 저장 정의가 최신 앱에서 바로 만든 정의와 같은지 확인한다. |

두 경로에서 모두 읽음 확인, 오래된 버전 거부, 재시작 후 같은 영수증 반환을 확인한다. 별도 공지를 확인한 뒤 삭제하면 그 공지의 확인 기록도 함께 삭제된다. [DB 실행 도구](../../db)가 남은 공지·직원·확인 행과 실제 적용 이력을 직접 조회한다. 기존 DB에는 이력 1·2가 남고 압축 설치한 DB에는 이력 2만 남는다. 이 번호는 두 단계로 만든 임시 예제의 값이다. 실제 운영 앱은 각 호스트의 이력과 검토한 압축 범위를 사용한다.

## 권한과 작업

[기본 직원 권한](../../crates/nuages/src/resource/permission.rs)을 선택한 모델은 `desk.Notice`다. 직원 자격과 `desk.Notice.view`가 필요하다. 다음 권한 중 맡은 작업만 추가한다.

| 권한 | 허용되는 작업 |
| --- | --- |
| `desk.Notice.view` | 공지 열람, 목록 검색, 게시 여부 필터, 상세 변경 이력과 요약, 본인의 게시 공지 읽음 확인 |
| `desk.Notice.add` | 새 공지 작성 |
| `desk.Notice.change` | 본문 수정과 게시 여부 변경 |
| `desk.Notice.delete` | 공지 삭제 |

게시한 공지도 열람 권한이 있는 직원에게만 보인다. 기본 게시값은 `false`다. 생성·수정·삭제 시 변경 기록이 같은 트랜잭션에 남는다.

- `/admin/notices/`에서 공지를 관리한다. [공지 현황](src/summary.html) 경로는 `/admin/notices/pages/summary/`다. 전체·게시 중·초안 수를 누르면 해당 목록으로 돌아간다.
- `/api/notices/`에 `{"title":"점검 안내","body":"금요일에 점검합니다.","published":false}`를 POST한다. 변경 시 현재 `version`을 보낸다. API에도 동일한 권한을 적용한다.
- 신뢰하는 터미널에서 실행 파일에 `app desk.summary --help` 또는 `app desk.summary <username>`을 전달한다. 명령은 DB에서 기존 계정의 현재 권한을 확인하며 새 권한을 부여하지 않는다. 예를 들어 게시된 공지 1건과 초안 1건이면 `total=2 published=1 drafts=1`이 출력된다.

### 게시 공지를 읽음으로 확인하기

공지 열람 권한이 있는 직원이 로그인한 상태에서 공지 내용을 읽은 뒤 해당 응답의 `version`을 보낸다. 예를 들어 1번 공지의 3번째 버전을 읽었다면 다음 요청을 보낸다.

```http
POST /api/notices/1/acknowledge/
Content-Type: application/json
X-CSRF-Token: <현재 세션의 토큰>

{"version":3}
```

읽은 사람은 로그인한 계정으로 결정한다. 읽은 시각은 서버가 정한다. 응답에는 본인의 공지 ID, 확인한 버전과 최초 확인 시각만 담는다.

```json
{"notice_id":"1","version":3,"acknowledged_at":"2026-12-26T18:00:00Z"}
```

| 요청 | 응답 |
| --- | --- |
| 이 직원이 해당 버전을 처음 확인 | 201, 확인과 별도 감사 기록을 함께 저장 |
| 같은 직원이 같은 현재 버전을 다시 확인 | 200, 최초 확인과 같은 응답 |
| 다른 직원이 같은 버전을 처음 확인 | 201, 기존 직원과 별개의 확인 |
| 공지가 수정된 뒤 이전 버전으로 요청 | 409, 최신 내용을 읽은 뒤 새 버전으로 확인 |
| 초안 또는 없는 공지 | 404 |
| 로그인하지 않았거나 공지 조회 권한이 없음 | 각각 401, 403 |

게시 공지를 다시 읽기만 해서는 확인 기록이 생성되지 않는다. 확인 API는 재전송에도 권한과 공개 상태를 점검한다. `ReadRevision`은 읽은 공지의 버전을 담는 `ModelField`다. 공지 자체의 수정 버전을 올리지 않고 `(notice, reader, revision)`에 고유 제약을 둔다. 공지나 계정을 삭제하면 연결된 확인 행도 삭제된다. 두 앱의 [공통 검사](tests/support/receipts.rs)는 같은 버전의 재전송, 다른 직원의 확인, 새 버전, 조회 권한 회수와 초안을 다룬다.

### 집계 시점

관리자 화면과 `desk.summary`는 [같은 집계 함수](src/lib.rs)를 사용한다. 관리 화면은 해당 요청의 읽기 스냅샷을 사용한다. 명령은 사용자명으로 키를 찾은 뒤 `app.snapshot_for(operator).await?`로 읽기 전용 스냅샷을 열어 계정 활성 상태와 공지 조회 권한을 다시 확인한다. 전체 건수와 게시 건수 사이에 다른 직원이 공지를 올려도 두 수치는 처음 시점을 기준으로 한다. 새 공지와 권한 변경은 다음 조회부터 반영되므로 서로 다른 시점에 실행한 화면과 명령의 합계는 다를 수 있다.

## 직원별로 설정하기

기본 Board 실행 파일과 CLI 생성 앱에는 이 모듈을 설치하지 않는다. 저장소 루트에서 두 소비 앱 중 필요한 실행 파일을 준비한다.

```sh
cargo build --locked -p supply --features french
cargo build --locked -p board --features french --example discussion
```

다음은 [Supply](../supply/README.md)에서 이미 가입한 `owner`와 `editor`를 쓰는 예다. 앱을 처음 시작할 때는 각 호스트의 설치 안내에 따라 이력과 DB부터 준비한다. 아래 명령은 저장소 루트에서 실행한다. 댓글 앱에서는 실행 파일을 `target/debug/examples/discussion`, 작업 디렉터리를 `.local/discussion`으로 바꾼다.

```sh
APP="$PWD/target/debug/supply"
cd .local/supply
"$APP" manage staff owner
"$APP" manage staff editor
"$APP" manage rights owner --manager on
```

1. `owner`로 다시 로그인한 뒤 관리 홈에서 **직원별 권한**을 연다. `editor`를 검색하고 공지에서 조회·추가·수정·삭제 중 맡길 작업을 선택해 저장한다. 권한 편집자는 자동으로 공지를 열람할 수 없다.
2. `editor`로 다시 로그인한다. 관리 홈에서 공지를 추가하고 수정한 뒤 상세 화면의 변경 이력과 관리 홈의 내 최근 작업을 확인한다.
3. 같은 디렉터리에서 `"$APP" app desk.summary editor`로 관리 화면과 같은 합계를 확인한다. 권한이 없는 계정은 명령으로도 읽을 수 없다.

화면 없이 `"$APP" manage rights editor desk.Notice view,add,change`로 직접 설정할 수도 있다. [권한 편집과 그룹 상속](../../docs/SECURITY.md#직원별-권한을-지정하는-방법)

## 공용 프랑스어 문구

`desk-kit/french`는 언어 팩을 빌드한다. 실제 등록은 [Supply](../supply/src/lib.rs)와 [Board 토론](../board/examples/discussion/comments.rs)이 각각 앱의 `french` 기능으로 선택한다. 한 번에 두 앱을 빌드해도 한 앱의 선택이 다른 앱의 OpenAPI 언어 목록을 바꾸지 않는다.

```rust
#[cfg(feature = "french")]
let app = app.locale(desk_kit::french_locale());
let app = desk_kit::install(app);
```

`/admin/notices/pages/summary/?lang=fr`을 열면 [같은 번역 팩](src/french.rs)이 두 앱의 현황 화면과 기본 버튼·필드·오류·비밀번호 재설정 메일에 적용된다. 공지 제목에는 `field.desk.notices.title`, 게시 안내에는 `help.desk.notices.published`가 적용된다. [현황 템플릿](src/summary.html)은 `label_or`로 현재 언어의 문구와 기본 문구를 선택한다. 그룹 이름처럼 별도로 번역하지 않은 텍스트는 유지한다. [누락과 상속 확인](../../docs/WEB.md#누락된-번역-확인하기)에는 `project.translation_report("fr")?`를 쓴다. 같은 앱에 `fr`을 두 번 등록하지 않는다.
