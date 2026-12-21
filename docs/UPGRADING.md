# Nuages 개발 버전 설치와 업그레이드

## 새 프로젝트

[첫 실행](../README.md#run-your-first-app)은 현재 체크아웃에서 CLI를 빌드해 새 프로젝트를 만든다. CLI를 별도 경로에 설치하려면 [설치 명령](../crates/nuages-cli/README.md)을 사용한다. Rust 1.95 이상이 필요하다. 아직 공개 레지스트리에 패키지를 발행하지 않아 생성 앱은 Nuages 선행 소스를 로컬 상대 경로로 참조한다. 팀에서 개발할 때는 앱과 같은 위치 관계에 체크아웃을 두고 버전을 함께 고정한다.

기본 구성은 SQLite, HTML, 이미지다. 처음부터 API 전용으로 시작한다면 새 앱에서 다음과 같이 실행한다.

```sh
cargo run --no-default-features --features sqlite -- migrations make
cargo run --no-default-features --features sqlite -- migrations plan
cargo run --no-default-features --features sqlite -- migrations apply
cargo run --no-default-features --features sqlite -- run
```

이 방식을 계속 사용할 때는 생성한 앱의 `Cargo.toml`에서 기본 기능을 `default = ["sqlite"]`로 바꾸면 `nuages run`에서도 같은 구성이 된다. [서버 DB](LOCAL_DEVELOPMENT.md#서버-db를-사용하는-앱)의 기능 이름은 `postgres`와 `mysql`이다. 드라이버를 바꾸어도 기존 DB의 데이터는 자동으로 옮겨지지 않는다.

## P0에서 만든 앱

1. 앱, Nuages 소스와 잠금 파일이 가리키는 버전을 기록한다. 쓰기와 작업 처리를 중지하고 DB, 적용한 `migrations/`와 로컬 미디어를 같은 시점에 백업한다. 원본을 보존한 복사본에서 전환을 검토한다.
2. `nuages` 의존성이 가리키는 경로를 새 체크아웃의 `crates/nuages`로 바꾼다. 기존 `src/`는 유지한다. 이미 존재하는 디렉터리에 `nuages new`를 실행하지 않는다.
3. 기존 `[features]`에 SQLite를 명시한다. 이미지 이력을 쓰던 앱에서는 `images`를 유지한다. 아래는 P0의 기본 게시판을 전환하는 예다.

```toml
[features]
default = ["sqlite", "html", "images"]
sqlite = ["nuages/sqlite"]
postgres = ["nuages/postgres"]
mysql = ["nuages/mysql"]
html = ["nuages/html"]
images = ["nuages/images"]
```

4. `DATABASE_URL`의 대상과 `NUAGES_ORIGIN`을 확인한다. 서버 DB를 지정하지 않으면 기본 SQLite 구성에서 `.local/nuages.sqlite3`를 사용한다. 이전 버전에서 설정해 두고 사용하지 않았던 `DATABASE_URL`이 있다면 제거하거나 목적에 맞게 바꾼다.
5. 앱 디렉터리에서 아래 명령으로 구성과 이력을 확인한다. 첫 실행에서 허용한 잠금 파일 변경도 검토해 소스와 함께 관리한다.

```sh
cargo run -- check
cargo run -- migrations status
cargo run -- migrations plan
cargo run -- describe
```

6. 게시판 모델이 같으면 P0의 v1 파일을 그대로 읽으며 미적용 변경이 없다. 예상하지 않은 DDL이나 이력 불일치가 있으면 이전 버전의 원본 파일과 실제 DB부터 대조한다. 새 모델 변경이 있다면 [논리 변경과 명시적 이름 변경](DATABASES.md#5-마이그레이션)을 참고한다. 검토한 변경만 `cargo run -- migrations apply`로 적용한다.
7. 기동 후 기존 사용자, 게시글 키, 비공개 필드, 첨부와 승인 이력, 새 키를 확인한다. P0의 Board로 확인한 전환에서는 새 이력 파일이 생기지 않았고 원래 게시물·축소본과 OpenAPI를 보존했다. 임의의 사용자 정의 앱·제3자 DB 변환까지 확인한 결과는 아니다.

## 앱 코드에서 확인할 것

- `Project::database_path()`는 SQLite에서 `Some(path)`, 서버에서 `None`을 반환한다. 경로로 엔진을 추측하지 않는다.
- 기존 `Policy` 구현과 `Resource::<Article>::new()`는 그대로 쓴다. 다른 크레이트에서 제공하는 모델에 앱 고유의 권한을 적용할 때는 [정책 타입](../examples/board/tests/flows/reuse.rs)을 고른다. 여러 번 추가한 `narrow`는 이전 조건과 AND로 연결된다.
- 화면이 없는 기존 앱도 첨부를 유지할 수 있다. 저장 이력을 유지한 채 화면만 제거하려면 `App::api_only()`로 HTML 경로를 비활성화한다.
- GET과 HEAD에서 받은 `Command`는 읽기 전용이다. 변경을 수행하는 뷰에서는 POST, CSRF 및 업무별 권한을 사용한다.

- [이미지 소유 모델](FILES.md#주문과-첨부를-한-번에-저장하기)의 외래키에 `Cascade`가 있다면 다른 행을 삭제할 때 파일 연결이 남을 수 있다. 소유자 삭제를 명시적으로 처리하도록 모델과 DB 제약을 함께 전환해야 한다. Nuages는 이 조합을 구성 단계에서 거부한다. 이미 남은 연결과 파일은 백업한 뒤 소유 행과 대조한다. 기존 파일을 자동으로 지우지 않는다.
- 기본 템플릿을 복사해 관리 동작을 직접 표시했다면 `publish_url`을 `action_url`로, `ui.publish(item)`을 `ui.action(item)`으로 바꾼다. 일반 리소스의 일괄 성공은 `completed`이며 게시판의 기존 승인 동작은 `published`를 유지한다. [예시](WEB.md#모델별-관리-작업과-표시)
- 매크로와 런타임은 같은 버전을 사용한다. 생성된 내부 경로와 SQLx 타입은 앱이 직접 호출할 공개 API에 포함하지 않는다.

## P6 폼과 경로를 사용하는 앱

[P5의 선택 입력 문제](RESEARCH.md#p5-범용성-검토)는 HTML 값 해석과 위젯에서 수정했다. 기존 Board·Shop 테이블과 이력의 변경은 없다.

- 기본 폼은 선택 숫자의 공백을 NULL로 읽고, 선택 불리언의 미결정을 보존한다. 예전 체크박스에서 키를 빼면 선택 불리언이 거짓으로 바뀌지 않는다. 미결정·거짓·참을 명시하려면 새 선택 입력을 사용한다.
- 직접 복사한 `fields.html`은 [기본 폼](../crates/nuages/src/ui/fields.html)과 비교한다. `tristate` 위젯과 `blank_name`·`blank_mode`를 사용하면 [선택값](MODELS.md#p6-선택-입력의-저장-의미)을 구분할 수 있다. 이전 구현이 이미 NULL을 거짓이나 빈 문자열로 저장한 행은 의도를 확인한 뒤 따로 정정한다.
- 기존 서비스는 계속 인증과 정수 인자를 사용한다. [`.public()`](WEB.md#p6-공개-경로와-입력-선언)은 익명 접근이 필요한 조회에만 추가한다. 일반 폼과 API의 자동 수정 감사에는 실제로 바뀐 열만 기록한다. 과거 감사는 다시 작성하지 않는다.

## P7 모델과 P8 변경 이력

- 기존 `Key<Self>`, `Ref<T>`, Shop의 정수 금액과 계정 키를 유지한다. 모델을 직접 구현한 코드에는 연관 타입 `type Id = Key<Self>;`가 필요하다. `#[derive(Model)]`이 생성하는 모델은 `id` 필드에서 키 타입을 선택한다. 일반화한 저장 서비스에는 `M::Id` 또는 `impl RecordKey<M>`를 사용한다.
- 새 [UUID 모델](DATABASES.md#uuid-키와-기존-정수-앱)은 `UuidKey<Self>`, 이를 가리키는 열은 `UuidRef<T>`를 선언한다. 기존 정수 기본 키를 UUID로 바꾸는 작업은 자동 지원하지 않는다. 감사·알림·첨부 모듈이 있는 앱은 UUID 대상 매핑도 이력에 들어가는지 확인한다.
- 이전 Agenda 프로젝트는 기존 이력을 보존한 채 `migrations make`를 실행하고 추가할 공연·예약·티켓·발표·입장 테이블과 작업 모듈, 열을 `migrations plan`으로 검토한다. 백업 후 적용한다. 선택 JSON 문서 필드는 [빈 값 규칙](DATABASES.md#json-문서와-없는-값)을 따르고, Decimal 값은 JSON 문자열로 보낸다.
- [기존 열 변경](DATABASES.md#기존-주문의-열-이름-변경과-통화-채우기)은 `make_with`로 의도를 기록한다. [키 변경 v4 및 검사식 변경 v5 파일](DATABASES.md#되돌리기와-재개)은 마지막 적용 한 건을 되돌릴 수 있다. 더 오래된 실행 파일이 새 연산을 해석할 수 있다고 가정하지 않는다. [분기한 이력](DATABASES.md#분기한-추가-이력-병합)은 먼저 적용한 쪽을 보존한다.

[기본값](DATABASES.md#일반-정수와-문자열의-기본값)을 바꿀 때는 과거 행을 채울 값과 이후 생성 시 생략한 값의 의미를 구분한다. 일반적인 `derive(Model)`은 메타데이터도 만든다. 직접 `Field`를 구성하는 앱은 기존 불리언 `default`를 유지하고 새 정수·문자열 기본값이 없으면 `literal_default: None`을 지정한다. 일반 기본값은 `Field::default_value()`로 읽을 수 있다.

긴 전환에서는 양쪽 열을 쓰는 호환 앱을 먼저 배포한다. [선택 열 채우기](DATABASES.md#온라인-구간별-복사와-대사)가 끝난 뒤 전체 대사와 [필수 제약](DATABASES.md#구간-복사-후-필수-열로-전환하기)을 분리한다. 금액이나 날짜의 [정수 단위 전환](DATABASES.md#정수를-금액과-날짜로-해석하기)은 단위가 이미 맞을 때만 사용한다. 비가역 변경 전 [복원 연습](OPERATIONS.md#이전-버전으로-복원하는-연습)에서 이전 버전의 파일과 권한도 확인한다.

## P9 쿼리와 서비스 명령

- [직원용 보고서](API.md#직원용-보고서와-입장-처리)는 같은 읽기 시점이 필요할 때 `ctx.snapshot()`을 사용한다. 기존 서버의 일반 조회는 READ COMMITTED를 유지한다. 로그인 여부에 더해 앱의 행·필드·조직 권한을 확인한다.
- 오류가 나도 계속할 하위 작업은 `savepoint`에서 처리한다. DB가 전체 작업을 취소했다면 그 뒤의 명령과 커밋은 실패한다. [DB별 오류와 저장점](DATABASES.md#p9-트랜잭션과-취소)을 검토한다. `after_commit`은 프로세스가 종료되면 사라질 수 있으므로 영구적인 작업은 발송 대기 이벤트로 기록한다.
- `Error`를 모두 나열해 처리하는 앱은 [시간 만료와 취소](DATABASES.md#서비스의-기한과-결과-스트리밍)도 구분한다. `Error::CommitUnknown`이면 결과를 조회해 대사하기 전까지 같은 쓰기를 재전송하지 않는다.
- 서명한 페이지 커서는 정렬 값을 담는다. 공개해도 되는 열만 사용하고 여러 인스턴스에서는 별도 비밀 키를 공유한다. 커서가 유효해도 해당 요청의 권한과 필터를 다시 적용한다.

## P14 이전 안내의 기준

다음 호환성 검토는 실제로 달라지는 항목만 다룬다.

- Rust 공개 타입·매크로·Cargo 기능과 CLI의 변경은 기존 소비 앱에서 진단과 대체 호출을 확인한다. 새로 생성한 앱과 이전 앱의 업그레이드를 별도로 확인한다.
- 폼 필드의 의미·템플릿·URL·JSON·OpenAPI가 바뀌면 기존 사용자 입력과 외부 클라이언트가 받는 값을 비교한다. 기존 인증 라우트의 접근 범위가 넓어지지 않게 한다.
- 저장 상태가 바뀌면 구버전의 마지막 호환 시점, 이력 판독 가능 범위와 [변경별 복구 경로](DATABASES.md#p8-기존-테이블-변경)를 명시한다. 앱 바이너리만 되돌릴 수 있는 경우와 데이터 복원이 필요한 경우를 구별한다.
- 지원할 버전이 정해지면 호환 기간과 폐기 예정 기능, 지원 종료 시점과 업그레이드 절차를 같은 공지에서 제공한다. 버전 번호만으로 지원 범위를 추정하지 않는다.

## 되돌리기

데이터 변경 전에 실패했다면 이전 앱과 설정으로 돌아간다. DB가 이미 변경됐다면 예전 실행 파일과 호환되는지 먼저 확인한다. 테이블 삭제·수동 이력 수정으로 되돌리기를 시도하지 않는다. 앱을 중지한 상태에서 호환되는 백업을 별도 DB에 복원해 무결성과 누락된 쓰기를 대조하고, 문제가 없을 때만 연결을 전환한다. MySQL의 진행 중인 변경은 먼저 `status`와 `plan`에서 재개 가능한 상태인지 확인한다.
