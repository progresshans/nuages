# Nuages 보안과 접근 권한

Board의 계정 서비스는 SQLite, PostgreSQL 17, MySQL 8.4 InnoDB에 같은 인증·권한 규칙을 적용한다. [연결·마이그레이션](DATABASES.md)과 [후보 검증](RELEASE.md#p66-통합-후보와-배포-판단)은 엔진별로 확인한다. [현재 비밀번호 동작](#비밀번호와-시도-제한)과 [다음 버전의 저장 정책](#비밀번호-저장-정책-전환)을 구분한다. 실제 운영 환경에 대한 보안 감사와 정식 발행 결정은 남아 있다.

**민감한 정보는 공개하지 않는다.** 공개 이슈·PR·CI 로그에 실제 비밀번호, 쿠키, 복구 링크, 인증 헤더, 개인 정보, DB 파일이나 취약점 악용에 필요한 세부 정보를 올리지 않는다. 테스트에는 격리한 계정과 데이터를 사용한다. 공개 릴리스의 지원 범위와 취약점 대응 절차는 [제보 안내](../SECURITY.md)와 [발행 전 결정](RELEASE.md#발행하기-전에-남은-결정)에서 다룬다.

## 계정과 식별자

[Board의 설정](../examples/board/src/lib.rs)은 `Accounts::username().signup().password_confirmation().login_failure_limit(10, 300).local_mailbox()`다. `Accounts::username()`만 등록하면 공개 가입은 꺼져 있다. 이 예의 로컬 가입 응답에는 문자열 `id`와 `username`만 보내며, 가입 성공 후 별도로 로그인한다. [소셜 가입](#신규-가입과-같은-이메일의-계정-연결)은 제공자 인증과 최종 승인을 거쳐 새 세션을 발급한다. 두 가입 방식 모두 직원 자격이나 권한 필드가 섞이면 요청 전체를 거부한다.

- 기본 계정은 `User`와 `nuages_user`다. 첫 마이그레이션 전에 [계정 타입과 테이블](../crates/nuages/src/auth/model.rs)을 바꾸려면 앱의 `Member`에 `Entity`를 구현하고 `Accounts::username().user_model::<Member>()`를 등록한다. 작성자 관계도 `Ref<Member>`로 선언한다. `Actor::key_for::<Member>()`는 실제 등록한 Rust 타입에만 키를 반환한다.
- `user_model`은 내부 계정 타입과 테이블 이름을 바꾼다. 인증 저장소에는 공통으로 양의 정수 키와 사용자명이 남는다. 앱에 공개할 키는 [UUID로 선택](#uuid-계정-식별자)할 수 있다. `Entity::COLUMNS`에는 `id`와 `username`만 선언하며 추가 프로필은 별도 관계로 둔다. 테이블 이름은 ASCII 식별자로 검증하고 예약된 이름을 거부한다. 값은 SQL 매개변수로 전달한다.
- `App::project`는 `#[column(from_actor)]`와 `editor(fields(username))` 같은 계정 조회에 등록된 Rust 타입을 확인한다. `type Editor = Member`는 쓸 수 있다. 같은 테이블과 열을 선언해도 별도의 `struct Editor`는 다른 계정 타입이므로 등록 단계에서 거부한다. 이 검사는 일반 외래키에 적용하지 않는다.
- 기본 사용자명은 양끝 공백을 제거한다. 사용자명과 확인한 이메일 주소는 ASCII 대소문자만 무시한다. 예를 들어 `Guest`와 `guest`는 같은 이름이고 `Ä`와 `ä`는 다르다. `identifier`로 정규화 함수를 바꿀 때는 첫 계정 생성 전에 정하고, 반복해도 결과가 같은 함수를 쓴다. 가입·로그인·복구·시도 제한이 같은 규칙을 사용한다.

SQLite는 기존 `NOCASE` 열을 유지한다. [PostgreSQL](../crates/nuages/src/auth/schema_postgres.sql)과 [MySQL](../crates/nuages/src/auth/schema_mysql.sql)에서는 사용자명·이메일의 원문을 보존하고, ASCII 대문자만 소문자로 바꾼 값의 SHA-256 조회 키에 고유 제약을 둔다. 긴 이름을 인덱스 길이에 맞추어 자르지 않는다. 사용자명 조회 시 찾은 원문도 다시 비교한다. 그룹명과 권한명은 대소문자를 구분한다. 직접 SQL로 계정 행을 바꾸면 조회 키와 세션 회수 규칙이 어긋날 수 있으므로 [계정 서비스](../crates/nuages/src/auth/accounts.rs)를 사용한다.

### 가입 프로필의 소유자와 재시도

[가입과 함께 저장할 리소스](API.md#신규-가입과-프로필을-함께-저장하기)에는 조직 범위가 없어야 한다. 고유하고 NULL을 허용하지 않는 `from_actor` 계정 참조가 하나 필요하다. 소유자나 다른 관계 키, 비밀번호와 확인 티켓은 추가 가입 필드로 선언할 수 없다. 계정·프로필·별도 가입 조건에 같은 이름을 중복 선언하지 않는다. 필수 생성 입력이 비거나 등록한 리소스 이름과 타입이 다르면 앱을 시작할 수 없다.

- 신규 계정의 권한으로 생성 가능한지 검사한다. 프로필 행, 필수 감사와 가입 시 사용한 메일 확인 또는 소셜 연결 정보는 같은 트랜잭션에 있다. 저장 실패와 계정 중복을 구분하고 확인 절차가 유효할 때만 다시 제출한다. [이메일과 사용자명 검사](../crates/nuages/tests/storage/login/profile.rs) · [소셜 검사](../crates/nuages/src/auth/github/tests/enrollment/profile.rs)
- 가입 프로필 설정 시 추가 입력이 없는 `Auth::signup`과 신규 가입용 `Auth::confirm_email`로는 완료할 수 없다. 공개 가입 경로를 사용한다. 관리 작업의 `create_user`는 신뢰하는 별도 계정 생성 경로다. 기존 사용자, 관리 작업으로 생성한 계정과 외부 계정을 연결할 때의 프로필 보충은 앱에서 처리한다.
- [Supply의 권한 전환 검사](../examples/supply/tests/restock/rights.rs)는 개인 권한을 회수해도 그룹이 허용한 작업이 남을 수 있음을 보여 준다. 권한이 바뀌면 새 세션에서 유효한 권한을 확인한다. 이전 화면의 제출, 조회와 변경 이력은 각각 다시 판정한다.

### UUID 계정 식별자

로그인 자격 증명을 저장하는 내부 계정과 앱이 참조하는 계정 키를 분리할 수 있다. [사용 예제](../crates/nuages/tests/storage/account_identity.rs)의 `Person`은 별도 테이블, `KEY_KIND = Kind::UuidKey`와 공개 열 `id`, `username`을 선언하는 `Entity`다. 처음부터 UUID를 쓰면 `Accounts::username().uuid_identity::<Person>()`을 선택하고 작성자를 `UuidRef<Person>`으로 선언한다.

- UUID는 계정 식별자 테이블의 실제 기본 키다. 내부 로그인 번호와의 대응은 고유 외래키로 유지한다. `actor.uuid_key_for::<Person>()`은 이 앱이 선택한 Rust 타입에만 키를 돌려준다. `app.command_uuid(key)`는 신뢰하는 로컬 작업의 주체를 다시 확인한다.
- 응답·계정 관계·조직 회원 자격과 공개 감사 행위자는 UUID를 쓴다. 직접 작성한 핸들러는 `actor.public_id()`를 사용한다. `actor.id`는 내부 인증 관리용 정수이며 사용자에게 직접 전달하지 않는다.
- 준비 단계인 `prepare_uuid_identity`는 기존 정수 참조를 유지하면서 사용자별 UUID를 한 번씩 배정한다. 활성화 전 기존 외래키 전환이 필요하다. 최초 활성화가 세션·복구 링크·API 토큰과 대기 중인 외부 로그인 요청을 폐기한다. [인증기](#직원-다중-인증과-복구)와 이미 연결한 소셜 계정은 내부 계정을 기준으로 유지한다.

### 기존 계정 앱을 바꾸기 전에

- **Rust 타입 이름만 바꿀 때** 계정 등록, 작성자·회원 관계, `Actor::key_for`와 권한 검사를 함께 바꾼다. 같은 저장 정의라면 `nuages check`가 성공하고 `nuages migrations make`가 새 파일을 만들지 않아야 한다. [타입 교체 검사](../crates/nuages/tests/custom_app.rs)처럼 Rust 타입 이름과 `TypeId`는 이력에 저장하지 않는다.
- **로그인 식별자를 바꿀 때** `identifier` 함수는 이력에 저장되지 않고 기존 사용자명과 조회 키를 자동으로 다시 쓰지도 않는다. `nuages check`는 기존 데이터의 충돌을 판정하지 않는다. 복원한 사본에서 새 규칙으로 기존 이름마다 `Auth::find_user`를 호출해 같은 계정 키를 돌려받는지, 중복이나 조회할 수 없는 계정이 없는지 대조한다. 충돌을 해결하기 전에는 기존 규칙을 유지한다. 확인된 이메일로 옮기는 절차는 [다음 절](#확인된-이메일로-로그인하기)을 따른다.
- **계정 키를 UUID로 바꿀 때** 기존 `accounts` 인증 테이블과 내부 번호를 유지한 채 [공개 키와 업무 참조를 두 단계로 전환](DATABASES.md#공개-계정-키를-uuid로-전환하기)한다. [전환 검사](../crates/nuages/tests/storage/account_identity/transition.rs)처럼 기존 키와의 일대일 대응, 앱 외래키·조직별 권한·감사·첨부 소유 관계를 대조한다. 기존 이력 파일을 수정하거나 인증 테이블 자체를 임의 교체하지 않는다.

### 확인된 이메일로 로그인하기

`Accounts::email()`은 로그인과 비밀번호 복구에 확인된 이메일 주소를 사용한다. `username`은 표시 이름과 관리 명령에서 쓰는 식별자로 유지한다. 앱의 계정과 세션은 하나의 방식을 선택한다.

```rust
let accounts = Accounts::email()
    .signup()
    .password_confirmation()
    .local_mailbox();
```

[개발용 메일함](#개발용-비밀번호-복구)을 사용한 HTML 예다. 메모리 메일함에서 `is_verification()`으로 주소 확인용 메일을 구별한다. 외부로 보낼 때는 [Accounts::mailer와 SMTP](MAIL.md)를 설정한다. 웹 페이지가 없는 앱에서 확인 메일을 발급하려면 프런트엔드가 토큰을 받을 `verification_url`을 지정한다. 비밀번호 복구는 `reset_url`로 별도 설정한다.

| JSON 요청 | 입력과 결과 |
| --- | --- |
| `POST /api/auth/signup/` | `username`, `email`, `password`와 설정한 경우 `password_confirm`을 받는다. 사용 가능한 주소로 확인을 요청한다. 처리 결과는 202이며 이 단계에서 계정이나 로그인 세션을 발급하지 않는다. |
| `POST /api/auth/email/confirm/` | 메일의 `token`과 비밀번호를 제출한다. 아래의 비밀번호 없는 주소 변경만 예외다. 성공하면 204다. 가입 확인 후 별도로 로그인한다. |
| `POST /api/auth/login/` | `email`과 `password`를 사용한다. 사용자명으로 대체하지 않는다. |
| `POST /api/auth/email/change/` | 로그인한 사용자가 새 `email`을 보낸다. 비밀번호가 있으면 현재 `password`도 보낸다. 새 주소를 확인하기 전에는 기존 주소가 유지된다. 확인 후 기존 세션과 복구 링크를 회수한다. |

[비밀번호 없는 사용자의 이메일 변경](../crates/nuages/src/auth/github/tests/address.rs)은 로그인 수단에서 기존 제공자로 본인 확인을 마친 뒤 시작한다. 신규 가입 직후에도 한 번 가능하다. 새 주소로 받은 링크를 요청한 브라우저에서 열고 승인한다. API에서도 두 요청에 `password`를 생략한다. 같은 계정으로 로그인한 다른 브라우저나 세션을 교체한 뒤에는 승인할 수 없다. 변경하면 기존 복구 키가 만료된다. 일반 비밀번호 가입과 비밀번호 보유자의 주소 변경에서는 이전과 같이 비밀번호 증명이 필요하다.

[주소 확인](../crates/nuages/src/auth/email.rs)은 ASCII 이메일에서 앞뒤 공백을 제거하고 대소문자를 구별하지 않는다. 새 가입자의 표시 이름에는 `@`를 허용하지 않는다. 입력을 정규화한 뒤 기존 고유 제약을 사용한다. 계정 정보를 합치지 않는다. 토큰은 한 번만 사용하며 같은 주소의 가입 재요청 또는 같은 계정의 변경 재요청으로 대체된다. 확인 전 계정 추가나 주소 변경에 사용되는 정보와 토큰의 해시, 만료 시각은 별도 테이블에 둔다. 발급된 링크는 로그에 남기지 않는다.

[기존 사용자명 앱 전환](../crates/nuages/tests/storage/login.rs)에서는 사용자명·권한·정수 키가 보존된다.

1. `verified_email`이 없거나 새 형식으로 로그인할 수 없는 계정은 소유자를 확인한 뒤 `nuages manage verify`로 주소를 등록한다. 이메일을 표시 이름으로 사용하던 앱은 기존 공개 범위를 점검한다. 로그인 방식을 바꾸면 이전 방식에 묶인 소셜 연결과 복구 키로는 로그인하거나 복구할 수 없다. 비밀번호가 없는 사용자는 이전 설정에서 로컬 비밀번호를 추가하고 검증된 주소로 로그인할 준비를 먼저 한다. 주소만 등록해도 비밀번호가 생기지 않는다.
2. 새 설정으로 `nuages migrations make`를 실행하고 `nuages migrations plan`에서 `email_login` 모듈의 `nuages_email_proof` 테이블 추가를 확인한다. 기존 프로세스를 종료하고 백업한 뒤 `nuages migrations apply`, `nuages migrations status`를 거쳐 새 서버에서 로그인과 복구를 확인한다.
3. 새 모드에서는 이전 모드의 세션과 복구 링크를 받지 않는다. 전환만으로 기존 자격 증명이 모두 삭제되지는 않는다. 영구 회수가 필요한 계정에 `Auth::revoke_all`을 적용하고 백업을 복원할 때도 회수 상태를 확인한다.

### GitHub로 로그인하기

기존 로컬 계정에 GitHub.com 로그인을 연결하려면 `nuages/github` 기능을 켜고 `Accounts::username().github(client_id, client_secret)` 또는 `Accounts::email().github(client_id, client_secret)`을 `App::accounts`에 등록한다. [GitHub OAuth 앱 등록](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/creating-an-oauth-app)에서 콜백 URL은 `App::origin`에 `/auth/github/callback/`을 붙인 주소로 지정한다. 기존 `github_login` 모듈과 연결 기록은 그대로 사용한다.

로그인 전용 OAuth 앱을 쓴다. 다른 용도와 공유하면 추가 권한을 요청하지 않아도 전에 허용한 권한이 포함될 수 있다. [GitHub 인가 코드 흐름](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps)으로 받은 접근 토큰은 [인증된 사용자](https://docs.github.com/en/rest/users/users#get-the-authenticated-user)의 숫자 ID와 표시용 계정명을 조회한 뒤 보관하지 않는다. 연결 기준은 숫자 ID다.

[GitHub 어댑터](../crates/nuages/src/auth/github/provider.rs)는 제공자가 발급자(`iss`)를 보내면 `https://github.com/login/oauth`인지 대조한다. GitHub는 [사용자용 ID 토큰을 발급하지 않으므로](https://docs.github.com/en/apps/github-authentication-discovery-endpoints) 매번 `/user`로 계정을 확인한다. 기존 `github_login` 이력과 숫자 ID 연결은 유지한다.

### Google과 Microsoft로 로그인하기

필요한 제공자의 Cargo 기능을 켜고 `Accounts::username()` 또는 `Accounts::email()`에 아래 메서드를 이어서 호출한다. 두 제공자는 OpenID Connect(OIDC) 구현과 `oidc_login` 모듈을 공유한다. 콜백은 API 전용 앱에서도 **외부에 공개한 `App::origin`과 아래 경로를 합친 전체 URL**로 등록한다. 마지막 `/`까지 일치해야 한다.

| 기능과 계정 설정 | 제공자 등록 | 콜백 경로 |
| --- | --- | --- |
| `nuages/google` · `.google(client_id, client_secret)` | Google Cloud에서 [동의 화면](https://developers.google.com/identity/openid-connect/openid-connect)을 설정한다. [웹 애플리케이션 클라이언트](https://developers.google.com/identity/protocols/oauth2/web-server)를 만들고 승인된 리디렉션 URI에 콜백을 추가한다. | `/auth/google/callback/` |
| `nuages/microsoft` · `.microsoft(client_id, client_secret)` | [Microsoft Entra 앱 등록](https://learn.microsoft.com/en-us/entra/identity-platform/quickstart-register-app)에서 지원할 계정 유형을 정하고 [Web 플랫폼의 리디렉션 URI](https://learn.microsoft.com/en-us/entra/identity-platform/how-to-add-redirect-uri)에 콜백을 추가한다. | `/auth/microsoft/callback/` |

Nuages는 Microsoft 공개 클라우드의 v2.0만 지원한다. 기본 `common`은 앱 등록에서 허용한 조직·학교·개인 계정을 받는다. 한 조직으로 한정하려면 앱을 단일 테넌트로 등록하고 `.microsoft(client_id, client_secret).microsoft_tenant(tenant_id)`에 해당 디렉터리의 테넌트 GUID를 전달한다. 도메인이나 임의 발급자 URL은 받지 않는다. [Microsoft 어댑터](../crates/nuages/src/auth/social/oidc/microsoft.rs)는 디렉터리 ID와 발급자를 대조하고 해당 테넌트에 유효한 공개키만 사용한다. [Microsoft 테넌트 선택](https://learn.microsoft.com/en-us/entra/identity-platform/v2-protocols-oidc)

두 제공자에 `openid profile email`을 요청한다. `offline_access`와 별도 API 권한은 요청하지 않는다. [OIDC 어댑터](../crates/nuages/src/auth/social/oidc.rs)는 ID 토큰의 서명·발급자·대상 클라이언트·만료·`nonce`를 검증하고 발급자(`iss`)와 사용자 식별자(`sub`) 쌍으로 연결한다. Nuages가 허용하는 Google 발급자는 `https://accounts.google.com`뿐이다. 콜백에 `iss`가 있으면 대조하며 `hd`나 `session_state` 같은 쿼리 값으로 사용자나 조직의 권한을 정하지 않는다.

### 소셜 로그인 연결과 확인

제공자별 클라이언트 ID와 비밀값은 서버 설정에서 읽는다. 비밀값을 소스·브라우저·로그에 넣지 않는다. Microsoft는 애플리케이션(클라이언트) ID와 새 클라이언트 암호의 **값**을 사용한다. 현재 Nuages는 클라이언트 암호만 지원한다. 운영 환경에는 인증서나 페더레이션 자격 증명을 권장하는 [Microsoft 자격 증명 지침](https://learn.microsoft.com/en-us/entra/identity-platform/how-to-add-credentials)을 배포 전에 검토한다.

`nuages migrations make`와 `nuages migrations plan`으로 처음 사용하는 모듈을 확인한 뒤 `nuages migrations apply`를 실행한다. 등록한 제공자만 로그인 화면과 [API 명세](../crates/nuages/src/spec/social.rs)에 나타난다. 아래 `{provider}` 자리에는 `github`, `google` 또는 `microsoft`를 넣는다.

1. **연결**할 때는 먼저 로컬 계정으로 로그인한다. 상단의 로그인 수단 메뉴 또는 `/auth/{provider}/`에서 시작한다. 기존 비밀번호가 있으면 제공자 인증 후 현재 비밀번호를 입력한다. 없으면 이미 연결한 제공자로 먼저 [본인 확인](#로그인-수단과-복구-키)을 마친다. 이메일이나 표시 이름이 같아도 계정을 자동 생성하거나 합치지 않는다. 연결해도 직원 자격이나 조직 권한이 추가되지 않는다.
2. **로그인**할 때는 `/auth/login/`에서 연결한 제공자 버튼을 누른다. 콜백은 확인 대기 상태만 만든다. 같은 브라우저에서 사용자가 확인해야 새 세션을 발급한다. [직원 MFA](#직원-다중-인증과-복구)가 적용되는 직원은 로컬 비밀번호와 추가 인증으로 로그인해야 한다.
3. **연결 해제**에도 같은 본인 확인이 필요하다. 마지막으로 남은 로그인 수단은 해제할 수 없다. 연결하거나 해제하면 모든 기기의 기존 세션·복구 링크·계정 복구 키·API 토큰이 무효화된다. 제공자 측 앱 승인은 별도로 취소한다. 연결은 제공자·출처·클라이언트 ID·계정 테이블·로그인 방식별로 구분한다. Microsoft는 테넌트 설정도 포함한다. 설정 변경으로 이전 연결이 삭제되지는 않으므로 영구 해제가 필요하면 전환 전에 해제한다.

**API 전용 앱**은 `App::api_only()`로 HTML 화면을 끄고 [브라우저 세션과 POST 보호](#브라우저-세션과-요청)를 그대로 사용한다. `GET /api/session/`으로 받은 쿠키를 유지하고 JSON POST마다 현재 `X-CSRF-Token`과 `Origin`을 보낸다. [공통 경로](../crates/nuages/src/web/social.rs)의 기준은 `/api/auth/{provider}/`다.

1. `POST start/`에 익명 세션은 `{"action":"login"}`, 로그인한 세션은 `{"action":"link"}`를 보낸다. 브라우저를 응답의 `authorization_url`로 이동시킨다.
2. 콜백 후 기본 목적지는 `GET pending/`이다. 프런트엔드 확인 화면이 있으면 `.github_return_path(path)`, `.google_return_path(path)`, `.microsoft_return_path(path)`로 같은 출처의 고정 경로를 지정한다. 거절 시 `?denied=1`을 확인하고 다시 시작한다. 성공 시 `GET pending/`의 `login`을 사용자에게 텍스트로 보여 준다.
3. 사용자가 확인하면 `POST confirm/`에 대기 응답의 `action`과 `ticket`을 보내고 `link`에서는 기존 비밀번호가 있는 경우에만 `password`를 추가한다. 로그인은 200과 새 세션 정보, 연결은 204를 반환한다. `POST unlink/`에도 같은 본인 확인이 필요하다. 가입을 열었다면 아래 분기를 처리한다.

**운영 점검**에서는 제공자별로 HTTPS 콜백, 연결·거절·로그인·해제, 비밀값 만료와 교체 절차를 확인한다. [GitHub 검사](../crates/nuages/src/auth/github/tests.rs)와 [OIDC 검사](../crates/nuages/src/auth/social/oidc_tests.rs)로 실제 제공자 등록과 운영 계정을 검증할 수는 없다.

- [공통 인증 요청](../crates/nuages/src/auth/social/mod.rs)은 브라우저 세션과 제공자별로 마지막 한 건만 5분간 유효하다. [OAuth 클라이언트](https://docs.rs/oauth2/5.0.0/oauth2/)의 S256 PKCE를 사용하며 상태값의 해시와 임시 검증값을 DB에 저장한다. 코드 교환 전에 검증값을 한 번만 소진한다. 프록시 로그에서 콜백 쿼리를 제외하고 대기 응답과 `ticket`을 캐시하거나 URL에 싣지 않는다.
- [제공자 통신](../crates/nuages/src/auth/social/transport.rs)은 리디렉션을 따라가거나 인가 코드를 자동 재전송하지 않는다. 요청별 대기 시간은 8초, 응답 크기는 64 KiB로 제한한다. [OIDC 서명 검증용 공개 키 집합](../crates/nuages/src/auth/social/oidc/keys.rs)은 `Cache-Control`과 `Age`를 반영해 기본·최장 1시간 캐시하며 미등록 키를 만나면 갱신을 시도한다. 통신 장애는 원격 응답을 숨기고 `503 unavailable`로 알린다. 재시도는 시작 단계부터 진행한다.

### 신규 가입과 같은 이메일의 계정 연결

`.social_signup()`을 사용하면 익명 `login`에 처음 보는 제공자 식별자가 들어왔을 때 같은 브라우저에서 가입을 이어 간다. 콜백 GET은 아무도 로그인시키지 않는다. 서비스는 `GET pending/`의 `action`을 읽고 사용자가 실제로 선택할 때만 `POST confirm/`을 보낸다.

| 대기 상태 | 처리 |
| --- | --- |
| `login` | 이미 연결된 식별자다. 표시 이름을 확인하고 `action`과 `ticket`을 보낸다. |
| `email` | 표시한 주소를 바꾸거나 직접 입력할 수 있다. `action`, `ticket`, `email`을 보내면 202를 받는다. 메일의 일회용 값은 같은 세션의 `POST /api/auth/{provider}/verify/`에 `{"token":"…"}`으로 보낸다. 204 뒤 대기 상태를 다시 조회한다. |
| `signup` | 제안된 `username`을 그대로 쓰거나 변경한다. `action`, `ticket`과 앱이 요구한 [추가 입력](API.md#소셜-가입과-추가-입력)을 보낸다. 201 응답의 `user`와 새 `csrf`를 사용하고 `recovery_key`는 즉시 따로 보관한다. |
| `connect` | 같은 주소를 가진 기존 계정으로 **다시 로그인**한다. 기존에 연결한 다른 제공자도 사용할 수 있다. 직원 MFA 정책도 적용된다. 같은 브라우저에서 원래 제공자의 대기 상태를 다시 읽어 **바뀐 티켓**으로 연결을 승인한다. 204를 받으면 다시 로그인한다. |

**주소 확인과 기존 계정 인증은 별개다.** 같은 이메일만으로 계정을 합치거나 기존 사용자로 로그인시키지 않는다. 기존 계정으로 로그인했어도 연결을 승인하지 않으면 아무것도 추가되지 않는다. 비활성 계정의 주소를 새 사용자가 차지할 수 없다. 신청만 해 둔 로컬 가입에는 계정이 없다. 소셜 가입이 먼저 완료되면 같은 주소의 기존 가입 링크는 폐기되며 미확인 비밀번호를 가져오지 않는다.

- [Google](https://developers.google.com/identity/gsi/web/guides/verify-google-id-token)은 검증한 ID 토큰에서 `email_verified=true`인 Gmail 주소 또는 주소 도메인이 서명된 `hd`와 일치하는 경우만 바로 인정한다. 별칭 등은 메일로 확인한다.
- [Microsoft](https://learn.microsoft.com/en-us/entra/identity-platform/id-token-claims-reference)의 `email`은 제안값이다. `preferred_username`은 메일 주소로 대체 사용하지 않는다.
- [GitHub](https://docs.github.com/en/rest/users/emails#list-email-addresses-for-the-authenticated-user)는 이메일 로그인과 소셜 가입을 모두 켠 앱의 익명 로그인에서만 `user:email` 권한을 요청한다. 인가 요청 전에는 어느 계정이 돌아올지 알 수 없다. 콜백에서 숫자 ID가 이미 연결돼 있으면 `/user/emails` 조회를 생략한다. 처음 본 ID에서만 확인된 기본 주소를 제안하며 조회 권한이 없어도 직접 입력할 수 있다.
- 사용자명 로그인에서는 메일 입력을 강제하지 않고 제공자 주소로 새 복구 주소를 자동 등록하지 않는다. Google이 확인한 주소가 기존 계정과 일치하면 연결을 제안한다. 미확인 주소와 표시 이름은 계정 검색에 쓰지 않는다.
- API용 `verification_url`을 지정하면 소셜 확인 링크에는 `token`과 `provider`가 붙는다. 등록한 제공자만 선택하고 제출한 뒤 주소 표시줄과 방문 기록에서 값을 제거한다. 다른 브라우저나 다른 제공자에서 열었거나 5분을 넘겼다면 원래 브라우저에서 인증을 다시 시작한다. 메일을 다시 요청하면 이전 링크가 무효가 된다.

[기존 계정 연결 원칙](https://pages.nist.gov/800-63-4/sp800-63c.html#account-linking)을 따른다. 사용자에게 기존 수단이 하나도 없으면 먼저 복구하고 새 흐름을 시작한다. 기존 계정의 데이터·조직을 병합하거나, 다른 사람이 소유한 제공자 식별자를 이전하는 경로는 없다.

예를 들어 Google로 가입한 뒤 같은 주소의 Microsoft 계정으로 방문했다면, 브라우저를 유지한 채 주소를 확인한 다음 기존 Google 계정으로 로그인한다. Microsoft 계정의 연결을 **한 번 더 승인**해야 이후 두 방법으로 같은 계정에 접속할 수 있다. [다른 Google 사용자로 로그인한 경우](../crates/nuages/src/auth/social/oidc_tests/returning.rs)에는 그 연결 요청을 이어받지 못한다.

### 로그인 수단과 복구 키

제공자를 하나라도 등록하면 [social_access](../crates/nuages/src/auth/social/access.sql)와 [social_recovery_site](../crates/nuages/src/auth/social/recovery_site.sql)가 추가된다. 기존 앱도 마이그레이션을 만들어 적용한다. 기존 연결과 비밀번호는 유지되고, 배포 직전 시작한 인증은 다시 시작한다. 설정에서 제공자를 제거하거나 클라이언트 ID를 바꾸기 전에 다른 수단으로 로그인할 수 있는지 확인한다.

모든 경로는 브라우저 세션 전용이다. JSON POST는 기존 Origin과 CSRF 검사를 거친다.

| 요청 | 결과 |
| --- | --- |
| `GET /api/auth/methods/` | 현재 계정의 로컬 비밀번호·확인된 주소·복구 키 보유 여부, 본인 확인 상태와 제공자별 연결·해제 가능 여부 |
| `POST /api/auth/{provider}/start/`와 `confirm/`에 `action=reauth` | 연결된 동일한 제공자 계정으로 인증한다. 콜백 후 새 `ticket`으로 확인하면 해당 세션에 한해 5분간 한 번 사용 가능하다. |
| `POST /api/auth/password/set/` | 최근 본인 확인을 마친 사용자가 `password`와 `password_confirm`으로 첫 비밀번호를 등록한다. |
| `POST /api/auth/recovery-key/` | 현재 비밀번호가 있으면 `password`를 보낸다. 비밀번호가 없으면 최근 본인 확인 후 빈 객체를 보낸다. 새 `recovery_key`는 발급한 응답에서만 보인다. |
| `POST /api/auth/recover/` | 복구 키와 새 비밀번호·확인을 `recovery_key`, `password`, `password_confirm`으로 제출한다. 성공하면 다시 로그인한다. 직원 MFA는 그대로다. |

비밀번호가 없으면 연결과 해제에도 동일한 최근 본인 확인이 필요하다. 마지막으로 사용할 수 있는 로그인 수단을 해제하려 하면 `409 last_login_method`를 반환한다. 복구 키와 비활성 제공자는 로그인 수단에 포함하지 않는다. 실패한 요청이 본인 확인이나 키를 소비하지 않도록 변경과 감사를 함께 커밋한다.

[복구 키](../crates/nuages/src/auth/social/access/recovery.rs)는 복구 후 로그인할 때 쓸 사용자명 또는 이메일과 함께 비밀번호 관리자 등 안전한 곳에 보관한다. 서버에는 키 원문을 저장하지 않는다. 공개 출처·계정 테이블·로그인 방식이 같을 때만 키를 사용할 수 있다. `social_recovery_site` 도입 전에 발급한 키는 원래 조건에서 계속 쓸 수 있으나 확인 가능한 범위 정보가 없어 새로 발급할 때까지 보유 표시에서 제외한다. 재발급하면 이전 키가 즉시 폐기된다. 비밀번호 등록·복구, 소셜 연결·해제, 권한 변경 등으로 계정의 인증 버전이 바뀌면 이전 키도 사용할 수 없다. 새 키가 필요하면 다시 발급한다. 복구 후에는 로그인 수단을 점검해 더 이상 신뢰하지 않는 연결을 직접 해제한다.

**로그인할 수 없는 경우**에는 다른 연결로 먼저 로그인해 수단을 변경한다. 대체 연결이 없으면 보관한 키 또는 이미 확인된 주소의 [비밀번호 재설정](#개발용-비밀번호-복구)을 사용한다. 키만으로 자동 로그인하지 않으므로 새 비밀번호와 기존 사용자명 또는 이메일이 필요하다. 연결·비밀번호·키·검증된 메일함을 모두 잃었다면 제공자의 계정 복구 또는 앱 운영자의 별도 본인 확인 절차가 필요하다. 표시 이메일을 알려주는 것만으로 인증을 우회할 수 없다.

### 비밀번호와 시도 제한

새 비밀번호는 기본적으로 유니코드 스칼라 값 15개 이상이어야 한다. 앱에서 `min_password_chars`로 조정한다. 확인값은 저장하지 않고 실패한 폼에는 사용자명만 다시 채운다.

### 비밀번호 저장 정책 전환

가입·첫 비밀번호 설정·변경·재설정에 쓸 방식을 `Accounts::password_profile`로 고른다. 앱에서 지정하지 않으면 7 MiB 구성을 쓴다. HTTP 요청에서 알고리즘이나 비용은 받지 않는다.

| `PasswordProfile` | 저장 방식 | 용도 |
| --- | --- | --- |
| `Argon2id7MiB` | Argon2id v19, 7 MiB(7,168 KiB), 반복 5회, 병렬도 1 | 기본값 |
| `Argon2id19MiB` | Argon2id v19, 19 MiB(19,456 KiB), 반복 2회, 병렬도 1 | P66과 같은 설정 |
| `Pbkdf2Sha256` | PBKDF2-HMAC-SHA256, 60만 회 | PHC 표기 `pbkdf2-sha256`, `i=600000,l=32` |

[저장과 검증](../crates/nuages/src/auth/password/storage.rs)에는 [RustCrypto Argon2](https://docs.rs/argon2/0.5.3/argon2/)와 [ring PBKDF2](https://docs.rs/ring/0.17.14/ring/pbkdf2/)를 쓴다. 새 비밀번호마다 별도 난수 솔트 16바이트와 결과 32바이트를 사용한다. 두 Argon2id 조합은 [OWASP 권장 구성](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html#argon2id)에 포함된다. PBKDF2 선택만으로 인증 규격 준수나 외부 프레임워크의 저장 형식 호환을 보장하지 않는다. [측정에서 쓴 Django 비교 조건](LOAD.md#로그인-해시-선택-실험)인 150만 회나 Django 저장 형식을 읽는 기능은 없다.

세 방식 모두 새 비밀번호에 쓸 설정과 독립적으로 읽는다. 저장값에서 검증기를 고르고 비용·버전·길이를 계산 전에 확인한다. 예를 들어 19 MiB와 반복 5회를 조합하는 것은 허용하지 않는다. 손상된 값은 저장 오류로 처리하며 다른 알고리즘을 차례로 시도하지 않는다. [비밀번호 없는 계정](#로컬-비밀번호가-없는-계정)은 별도 표식으로 구분한다.

```rust
use nuages::prelude::*;

// 모든 실행 파일이 세 방식을 읽을 수 있게 된 뒤 선택한다.
let accounts = Accounts::username()
    .password_profile(PasswordProfile::Argon2id7MiB)
    .rehash_from(PasswordProfile::Argon2id19MiB);
```

`password_profile`만 바꾸면 다른 저장 방식의 계정을 그대로 둔다. P66이 지원하던 더 오래된 Argon2id 설정은 기존대로 19 MiB 구성으로 갱신한다. 위 예에서는 해당 구형 계정까지 포함해 19 MiB 계열을 다음 로그인 성공 시 새 솔트로 7 MiB 구성에 옮긴다. 여러 출처를 옮기려면 `rehash_from`을 반복한다. 같은 방식끼리는 다시 저장하지 않는다.

연산 중에는 DB 연결과 쓰기 잠금을 반납한다. [로그인](../crates/nuages/src/auth/session.rs) 확정 전에 계정·기존 해시·인증 버전과 필요한 MFA를 다시 확인한다. 비밀번호 변경이나 복구가 먼저 끝났다면 이전 값으로 덮어쓰지 않는다. 해시 갱신과 세션 발급은 한 번에 확정한다. 커밋 결과가 불명확하면 자동 재시도하지 않는다. 전환 전에는 복귀할 버전까지 새 형식을 읽을 수 있어야 한다. [배포와 복귀 순서](UPGRADING.md#비밀번호-저장-방식의-전환-계획) · [혼합 계정과 실패 복구 검사](../crates/nuages/src/auth/tests/password_profiles.rs)

### 로그인 실패와 서버 과부하

일반 비밀번호의 [실패 횟수 제한](../crates/nuages/src/auth/attempts.rs)은 **앱이 선택한다**. `Accounts::username()`, `Accounts::email()`과 `Accounts::default()` 모두 설정을 생략할 수 있다. 배포 전에 모든 로그인 경로를 보호할 위치를 정하고 `nuages check --deploy`에서 확인한다. [Board](../examples/board/src/lib.rs)는 로컬 제한을 명시하고 [Agenda](../examples/agenda/src/profile.rs)는 기본 동작을 사용한다.

| 앱 설정 | 로컬 로그인 처리 |
| --- | --- |
| 생략 | 일반 비밀번호 실패를 세지 않고 기존 로그인 횟수도 조회하거나 갱신하지 않는다. `nuages.deploy.login_limit_unset` 배포 경고가 나온다. |
| `login_failure_limit(10, 300)` | 같은 DB를 쓰는 프로세스가 정규화한 식별자별로 첫 실패부터 300초간 실패 10건을 허용한다. 없는 계정·잘못된 비밀번호·인증기나 복구 코드 실패를 포함한다. 성공해도 누적된 실패가 늘거나 지워지지 않는다. 용량 거절과 서버 오류도 실패로 세지 않는다. |
| `external_login_limit()` | 앱이나 앞단 서비스가 직접 호출을 포함한 모든 로그인 경로에서 동등한 보호를 제공한다고 선언한다. 일반 비밀번호 실패를 로컬에서 세지 않는다. `nuages.deploy.login_limit` 경고는 외부 설정 확인을 안내한다. |

로그인 전용 설정을 여러 번 지정하면 마지막 선택을 쓴다. `account_action_limit(횟수, 초)`는 복구 요청·링크 확인·메일·소셜 가입과 연결·직원 인증기 등록 등 계정 작업의 한도를 정한다. 작업마다 별도로 시도를 세며 기본값은 각 300초간 10회다. 로그인 제한을 생략하거나 외부에 위임해도 직원 인증기·복구 코드의 실패를 로컬 계정별로 제한하며 이때 위 계정 작업 한도를 사용한다. IP별 제한은 제공하지 않는다.

예를 들어 `Accounts::username().account_action_limit(3, 300)`은 일반 비밀번호 실패 횟수를 세지 않는다. 로그인 실패도 제한하려면 `.login_failure_limit(5, 300)`을 추가한다. 두 설정은 순서가 바뀌어도 서로 영향을 주지 않는다. 횟수와 초는 양수여야 한다. [Board의 로그인·복구 흐름](../examples/board/tests/flows/accounts.rs) · [기존 설정 이전](UPGRADING.md#로그인-실패-제한과-용량-설정-옮기기)

로컬 제한을 켜면 [동시 실패 검사](../crates/nuages/src/auth/tests/password_profiles/failures.rs)와 같이 기존 창을 만료 시각까지 유지한다. 계산 전에 횟수를 읽고, 잘못된 인증 정보는 DB 잠금 아래 시각과 횟수를 다시 확인해 기록한다. 이미 시작한 계산이 겹칠 수 있으므로 세션 발급 전에도 제한을 재검사한다. 한도를 소진하면 [429](https://www.rfc-editor.org/rfc/rfc6585.html#section-4)와 남은 초를 나타내는 `Retry-After`를 보낸다. [인증 실패 제한 지침](https://pages.nist.gov/800-63-4/sp800-63b.html#throttle)

#### 계산과 대기 용량 고르기

HTTP 요청은 서버 진입 시 정한 수용 범위와 기한을 비밀번호 계산에도 사용한다. 비밀번호 검증 단계에 도착했을 때 새 대기 시간을 부여하지 않는다. 예를 들어 서버 기한이 1초 남은 요청에서 `password_max_wait`를 2초로 명시해도 계산을 시작하기까지 최대 1초만 기다린다. 계산을 시작한 작업은 호출자가 중단돼도 실제 종료까지 작업자를 점유한다.

검증·가입·변경·복구·기존 해시 갱신은 같은 `Auth`와 복제본에서 계산 자리를 공유한다. 외부 서버나 다른 프로세스의 자원까지 합산하지 않는다. HTTP 요청 밖에서 직접 계정 서비스를 호출하면 비밀번호 전용 설정을 생략한 경우 계산 자리를 비동기로 기다리며 별도 시작 기한이 없다. 일괄 작업은 호출자가 제출하는 동시 작업 수와 취소 시점을 관리한다.

| 설정 | 생략한 경우 | 명시할 때 |
| --- | --- | --- |
| `password_workers(n)` | [사용 가능한 병렬도](https://doc.rust-lang.org/std/thread/fn.available_parallelism.html)에서 8개당 한 개를 뺀다. 1~7개에서는 수를 줄이지 않고 조회 실패 시 한 개다. | 동시 계산 수만 고른다. 0은 허용하지 않는다. CPU를 물리적으로 예약하지 않는다. |
| `password_memory_budget_mib(mib)` | CPU 기준으로 정한다. OS나 컨테이너의 가용 메모리를 자동 측정하지 않는다. | 기존 19 MiB 해시까지 고려해 작업자당 19 MiB로 자동 작업자 수를 줄인다. 한 작업도 들어가지 않거나 명시한 작업자 수가 예산을 넘으면 시작 전에 거부한다. |
| `password_queue_capacity(n)` | 비밀번호 전용 추가 대기 한도를 두지 않는다. | 전체 작업자 수에 더해 대기할 수 있는 수다. 0은 계산 자리가 없으면 즉시 거절한다. `password_capacity(workers, queued)`는 두 설정을 함께 지정한다. 각 항목의 마지막 설정을 쓴다. |
| `password_max_wait(duration)` | HTTP에서 서버 기한의 남은 시간을 사용한다. | 비밀번호 연산을 요청한 순간부터 계산 시작까지 0보다 큰 기간을 지정한다. 서버 기한과 이 기한 중 더 이른 쪽을 따른다. Tokio의 작업 스레드 배정 대기도 포함한다. |

아래는 한 서비스에서 명목 메모리를 76 MiB로 정하고 계산 시작 대기를 더 좁히는 예다. 가용 CPU에 따라 최대 4건을 동시에 계산한다.

```rust
let accounts = Accounts::username()
    .password_memory_budget_mib(76)
    .password_queue_capacity(80)
    .password_max_wait(std::time::Duration::from_secs(2));
```

기존 개발판의 비밀번호 전용 추가 대기 1,024개와 시작 기한 5초는 이제 명시해야 적용된다. [이전 측정값](LOAD.md#설정을-하나씩-바꾼-결과)은 해당 기기에서의 비교 결과다. CPU가 많은 호스트에서 작은 컨테이너를 쓰거나 여러 프로세스를 띄우면 프로세스별 메모리 예산을 검토한다. 작업자 10개가 신규 7 MiB 계정을 처리하면 명목 메모리는 70 MiB, 기존 19 MiB 계정이면 최대 190 MiB다. 검증과 갱신은 같은 자리에서 순차 실행한다. 대기 중인 요청과 입력, 할당기 비용, 파일 처리와 DB의 메모리는 따로 고려한다.

별도 설정한 계산·대기 자리가 모두 찼거나 비밀번호 계산을 시작하기 전에 기한을 넘기면 [503](https://www.rfc-editor.org/rfc/rfc9110.html#section-15.6.4)을 반환한다. 계산 전에 취소되면 비밀번호를 작업 스레드에 넘기지 않는다. 이미 제출한 작업은 Tokio가 회수할 때까지 자리를 유지한다. 계정별 인증 실패로 기록하지 않는다.

`Auth::password_snapshot()`의 `queue_capacity`와 `max_wait`는 비밀번호 전용 설정이 있으면 `Some`, 생략하면 `None`이다. [배포 점검](OPERATIONS.md#비밀번호-계산-수용량-확인하기)의 JSON에서도 생략한 전용 설정은 `null`이다. `password_capacity_rejections()`는 비밀번호 계산 단계에서의 대기 한도 거절과 기한 초과를 합한다. 서버 진입 시 거절한 요청은 여기에 포함하지 않는다. [운영 지표](RUNTIME.md)에는 실행·대기 중인 건수, 완료된 작업의 누적 대기·계산 시간, 계산 전 취소도 기록한다. 계정·알고리즘별 정보는 노출하지 않는다.

### 로컬 비밀번호가 없는 계정

비밀번호가 없는 사용자는 기존 계정의 해시 열에 PHC 형식 밖의 전용 표식을 보관한다. 기존 계정에 대한 데이터 변환은 없다. 이 상태에서 비밀번호를 입력하면 존재하지 않는 아이디와 마찬가지로 검증 비용을 들이고 인증을 거절한다. 손상되거나 지원하지 않는 해시는 저장 오류로 남긴다.

복구를 연 앱에서는 **해당 계정에서 이미 확인된 주소**로 보낸 일회용 복구 링크로 첫 비밀번호를 등록할 수 있다. 확인과 저장, 세션·토큰 무효화, 필수 감사를 한 번에 처리한다. 성공해도 자동 로그인하거나 직원의 두 번째 인증을 제거하지 않는다. 직원 다중 인증을 요구하는 앱은 실제로 로컬 로그인이 가능한 계정만 직원으로 승격한다.

### 직원 다중 인증과 복구

앱에서 `nuages/mfa` 기능을 선택한 뒤 [직원용 인증기](../crates/nuages/src/auth/mfa.rs)를 등록한다. `key`는 해당 배포에서 만든 임의의 32바이트 키다. DB·소스·로그와 분리해 보관하고, 동일 사이트의 프로세스는 같은 키와 발급자 이름을 사용한다.

기존 앱에 직원 MFA를 처음 설치하거나 직원 MFA를 쓰는 앱에 이메일 로그인을 처음 추가한다면, 변경 적용 전에 기존 서버의 계정 쓰기를 중단한다. `migrations apply`는 DDL을 실행하기 전에 **활성 직원**이 모두 로컬 비밀번호와 해당 모드에 필요한 로그인 식별자를 갖췄는지 확인한다. 소셜 로그인만 쓰던 직원은 이전 앱에서 첫 비밀번호를 등록한 뒤 같은 이력을 다시 적용한다. [전환 검사](../crates/nuages/src/auth/github/tests/staff_connect.rs)는 실패 뒤 준비와 재시도까지 확인한다.

일반 사용자의 비밀번호 유무로 전환을 막지 않는다. 이미 전환한 앱은 서버 기동 때마다 전 직원을 검사하지 않는다. 각 직원의 인증기를 등록·교체할 때는 해당 계정이 로컬 로그인을 할 수 있는지 다시 확인한다.

```rust
fn accounts(key: [u8; 32]) -> Accounts {
    Accounts::username().staff_mfa("Clinic", key, 900)
}
```

1. `migrations make`와 `plan`으로 `staff_mfa` 모듈을 확인하고 적용한다. 도입 시 이전 서버를 모두 중지한다. 다중 인증 설정이 다른 서버의 세션은 사용할 수 없다. 이 변경만으로 과거 세션 원본을 모두 삭제하지 않으므로 이전 설정으로 복귀하기 전에도 세션을 회수한다.
2. 신뢰하는 운영자가 사용자의 신원을 확인하고 비공개 터미널에서 `nuages manage mfa <username>`을 실행한다. 표시된 `otpauth` URI를 인증 앱에 등록하고 현재 코드를 입력한다. 화면에는 복구 코드 8개가 한 번 표시된다. 터미널 녹화·로그·셸 인자에 넣지 않는다. 운영 코드에서는 `begin_staff_mfa`와 `confirm_staff_mfa`를 같은 인증 서비스에서 호출한다. 등록은 계정 세대와 복구 기한에 묶인다.
3. 직원은 로그인할 때 비밀번호와 인증 앱의 새 6자리 코드를 제출한다. JSON은 `factor`를 사용한다. 예시의 900초는 직원 세션의 재인증 간격이다. 일반 세션의 절대 기한과 비교해 짧은 쪽을 적용하며 갱신으로 연장되지 않는다. 계정의 권한·그룹 변경은 기존 세션을 폐기한다. 이 설정에서 직원 계정은 외부 로그인이나 서비스 토큰으로 대체할 수 없다.
4. 기기를 잃으면 비밀번호와 사용하지 않은 복구 코드 한 개로 로그인한다. 성공하면 다른 세션·초기화 링크와 분실한 인증기를 폐기한다. 운영자가 새 기기 등록을 마치면 기존 복구 코드도 모두 폐기한다. 복구 코드까지 잃으면 별도의 신원 확인 후 운영자 절차를 사용한다. 이메일로 비밀번호를 바꿔도 다중 인증을 해제하지 않는다.

인증 앱은 [RFC 6238](https://www.rfc-editor.org/rfc/rfc6238) 방식으로 30초 간격을 사용한다. 인접 한 구간씩의 시계 차이를 허용하며 [한 번 사용한 구간은 다시 허용하지 않는다](https://pages.nist.gov/800-63-4/sp800-63b.html). 등록 때의 코드도 소비된다. 앱 코드와 복구 코드에는 로그인 시도 제한도 적용한다. 인증기 비밀값은 `ring`의 ChaCha20-Poly1305로 계정과 발급자에 묶어 암호화한다. 복구 코드는 임의의 128비트 값이며 DB에는 검증용 해시만 저장한다. [동시 로그인과 복구](../crates/nuages/tests/storage/staff_mfa.rs) · [감사 실패 시 복구](../crates/nuages/src/auth/tests/staff_mfa.rs) · [OWASP 복구 지침](https://cheatsheetseries.owasp.org/cheatsheets/Multifactor_Authentication_Cheat_Sheet.html)

## 브라우저 세션과 요청

[서버 세션](../crates/nuages/src/auth/session.rs)은 DB에 쿠키 원문 대신 조회·검증용 해시를 저장한다. 유휴 만료 기본값은 30분이고 절대 만료는 12시간이다. `session_lifetime`에 초 단위로 지정한다. HTTPS에서는 `__Host-nuages` 쿠키에 `Secure`, `HttpOnly`, `SameSite=Lax`, `Path=/`를 설정한다. 로컬 HTTP에서는 `nuages`라는 별도 쿠키를 사용한다.

1. HTML 폼이나 `GET /api/session/`으로 세션과 CSRF 값을 받는다. 로그인하면 이전 세션을 소비하고 새 쿠키와 CSRF 값을 발급한다. 잘못된 비밀번호, 없는 계정과 정지된 계정에는 같은 로그인 실패 코드를 반환한다. 없는 계정도 비밀번호 계산을 거친다.
2. [요청 처리기](../crates/nuages/src/web/dispatch.rs)는 설정한 호스트와 포트를 확인한다. 브라우저의 변경 요청에는 등록된 `Origin`과 유효한 세션이 필요하다. 세션 기반 JSON API와 API 업로드는 `X-CSRF-Token`, HTML은 폼의 `csrf`를 확인한다. 가입·로그인·로그아웃·비밀번호 복구도 이 검사를 거친다. 누락되거나 만료된 세션으로 변경을 시도하면 새 익명 세션을 발급하지 않고 거부한다.
3. 로그아웃은 현재 기기의 세션만 종료한다. 계정 정지, 직원 자격·그룹 소속·복구 주소 변경, 비밀번호 재설정이나 `revoke_all`은 해당 계정의 세션과 복구 링크를 폐기한다. 그룹 권한 변경은 그 그룹의 모든 회원에게 적용한다. 권한을 새로 얻은 사람도 다시 로그인해야 한다.

SQLite는 쓰기 예약 후 권한을 다시 읽는다. PostgreSQL과 MySQL에서는 그룹 권한이나 소속을 바꿀 때 그룹부터 잠그고 영향받는 계정의 행을 잠근다. 게시판 쓰기는 트랜잭션에서 계정과 세션을 차례로 잠근 후 최신 권한을 읽는다. 비밀번호를 계산하는 동안 계정 상태나 권한이 바뀌면 로그인 직전 재검사에서 해당 시도를 거부한다. 같은 권한을 다시 부여해도 세션을 폐기하지 않는다.

기본 개발 주소는 `http://127.0.0.1:8000`이다. CLI의 `NUAGES_BIND`는 수신 주소이고 `NUAGES_ORIGIN`은 신뢰할 외부 주소다. HTTP 예외는 `localhost`, `127.0.0.1`, `[::1]`로 제한한다. 프록시를 사용할 때는 HTTPS 종료와 올바른 Host 전달을 별도로 구성한다. 전달 헤더를 자동 신뢰하지 않는다. [다른 출처의 프런트엔드](WEB.md#p10-앱별-화면과-api)에서 쿠키를 쓸 때만 작업별로 CORS를 허용한다. 세션 정보와 요청 권한을 맡길 수 있는 출처에만 허용한다.

## 비회원 양식과 서버 알림

일반 GET 공개, 비회원 브라우저 제출, 인증된 사용자 변경, 외부 서버 알림은 서로 다른 경로다. [미들웨어](WEB.md#요청-상태와-응답-헤더)는 인증을 대신하지 않는다.

| 경로 | 전제와 입력 | 저장과 재전송 |
| --- | --- | --- |
| [Agenda 문의](../examples/agenda/README.md#운영진에게-문의하기) | `FormView::guest()`에는 계정 설정이 필요하다. HTML 폼이나 `GET /api/session/`에서 세션을 발급받고 등록한 출처와 CSRF 값을 제출한다. `Authorization`은 허용하지 않는다. OpenAPI의 `x-guest`와 세션 범위 호출 제한을 확인한다. | `ctx.insert_once`는 유효한 현재 세션과 폼 이름, 경로 인자와 정리한 값으로 중복 여부를 판단한다. 일반 모델에 공개하지 않는 필수 고유 문자열 열을 둔다. 새 세션이나 원래 행 삭제 후의 제출은 별개다. |
| [Shop 배송 알림](../examples/shop/src/delivery.rs) | 호스트, 콘텐츠 유형, 읽기 예산과 단일 증명 헤더를 확인한다. 브라우저의 Origin·쿠키·CSRF·Authorization은 받지 않는다. `x-webhook`은 서버 간 원문 검증 전용 작업이다. | 앱이 제공자의 증명과 유효 시간을 확인한 뒤 DTO로 읽는다. 서비스 계정은 서버 설정으로 고르고 제출자의 요청으로 바꾸지 않는다. 명령을 커밋해야 204다. 앱이 같은 트랜잭션에서 조직·제공자별 이벤트 ID를 고유하게 보관한다. |

비회원 폼의 중복 키는 정리된 입력에서 만든다. 선택 입력의 생략과 빈 값은 같게 처리하며 배열 순서는 보존한다. 이 동작은 하나의 일반 모델 삽입에 한정된다. 감사가 강제된 모델이나 관리자 리소스의 변경 권한을 주지 않는다. 저장 시 세션을 다시 확인하므로 만료되거나 교체된 폼은 새로 연다. 한 사람이 새 세션을 만드는 상황까지 제한하려면 서비스별 추가 정책이 필요하다.

`Webhook::new`의 첫 헤더는 OpenAPI의 인증 수단이고 나머지는 필수 헤더다. 검증 콜백은 `request.header(name)?`과 `request.body()`로 받은 바이트를 사용한다. 공개 API용 세션·토큰과 혼합하지 않는다. 앱은 실제 공급자의 형식과 키 교체 절차를 선택한다. [원문과 시각을 검증하는 공급자 예](https://docs.stripe.com/webhooks) · [Nuages 경계 검사](../crates/nuages/tests/storage/webhook.rs)

## 독립 클라이언트용 API 토큰

스캐너처럼 쿠키를 사용하지 않는 클라이언트에 일부 작업만 허용할 수 있다. [출입 기록 예제](../crates/nuages/tests/storage/tokens.rs)는 같은 URL의 조회와 등록을 각각 `gate.count`와 `gate.scan`으로 구분한다.

1. `Accounts::username().api_tokens("gate.production")` 또는 `Accounts::email().api_tokens("gate.production")`으로 앱별 발급자를 지정한다. 공백 없는 공개 ASCII 식별자를 사용한다. `api_tokens` 모듈이 추가되므로 마이그레이션을 생성하고 적용한다.
2. 허용할 작업마다 `Route::get(…).api_token()`처럼 선언한다. 직접 등록한 JSON 서비스와 본문 없는 DELETE에 사용할 수 있다. 공개 조회, HTML, 파일, 자동 리소스, 계정 관리 경로와 함께 사용할 수 없다. 브라우저용 CORS 허용 목록에도 넣지 않는다.
3. [발급과 폐기](../crates/nuages/src/auth/tokens.rs)는 신뢰하는 관리 코드에서 호출한다. 발급 대상은 활성 계정이고, 허용 목록에는 등록한 작업 이름을 하나 이상 중복 없이 지정한다. 만료 기간은 양의 초 단위다. 발급·폐기 감사와 DB 변경이 함께 커밋된다.

```rust
let auth = app.auth()?;
let operator = auth.find_user("scanner").await?;
let issued = auth.issue_api_token(operator.id, &["gate.count"], 900).await?;
let handle = issued.id().to_owned();
let expires_at = issued.expires_at();
let secret = issued.into_secret();
```

`handle`은 폐기용 식별자이고 `expires_at`은 Unix 초 단위 만료 시각이다. 원문은 `into_secret()`으로 한 번 꺼내 의도한 클라이언트에 안전하게 전달한다. 인증에는 만료 전까지 반복 사용할 수 있다. DB에는 조회·검증용 해시와 계정 키·권한 세대, 사이트와 작업의 식별 해시 및 만료 시각을 저장한다. 원문을 로그·URL·오류나 일반 응답에 넣지 않는다.

- 클라이언트는 HTTPS로 `Authorization: Bearer <원문>`을 보낸다. [요청 처리기](../crates/nuages/src/web/dispatch.rs)는 이 경로에서 `Cookie`, `Origin`, `X-CSRF-Token`을 거부한다. 토큰 기능을 켠 앱의 세션 경로도 `Authorization` 헤더가 섞이면 거부한다. 쿠키 기반 요청의 기존 CSRF 규칙은 유지된다.
- 발급자, 설정한 공개 출처, 계정 테이블과 로그인 방식이 일치해야 한다. 작업 이름과 메서드·경로 패턴·API 버전도 확인한다. GET 권한은 HEAD를 포함한다. 설정을 바꿨다가 같은 값으로 복원하면 아직 유효한 토큰을 다시 쓸 수 있다. 영구 회수는 기존 발급 설정에서 `auth.revoke_api_token(&handle).await?`로 처리한다.
- [명령과 스냅샷](../crates/nuages/src/service.rs)은 DB에서 토큰·만료·계정·권한을 다시 확인한다. 요청 승인 후 시작한 명령도 그 전에 폐기한 토큰을 거부한다. 쓰기 명령과 폐기는 같은 토큰 행에서 순서가 정해진다. 이미 시작된 읽기 스냅샷은 그 시점을 유지한다. 앱은 `cmd.actor()`와 회원 자격, 대상 행의 권한을 별도로 검사한다.
- 브라우저 로그아웃은 해당 세션만 종료한다. 계정 정지, 비밀번호 재설정, `revoke_all`, 직원·그룹·권한이나 확인 주소 변경으로 계정의 인증 세대가 바뀌면 기존 토큰도 무효화된다.

## 개발용 비밀번호 복구

`cargo run -- manage verify <user> <email>`은 **운영자가 주소 소유를 별도로 확인한 뒤** 기존 로컬 계정에 주소를 기록하는 명령이다. 명령 자체가 소유를 확인하거나 메일을 보내지는 않는다. 공개 복구 요청은 선택한 로그인 식별자만 받는다. 계정이 없거나 정지됐거나 확인된 주소가 없어도 정상 요청의 응답은 동일하다. API는 204, HTML은 로그인 화면으로 303을 반환한다.

- `local_mailbox()`를 켠 테스트 앱은 `app.auth()?.take_mail()`로 메시지를 읽고 `mail.url()`로 실제 링크를 확인한다. CLI는 Unix에서 기본적으로 비공개 `.local/mail/`에 메시지를 쓴다. 파일과 링크는 비밀로 취급한다. 이 로컬 메일함은 개발·테스트 전용이며 보존 기간은 운영자가 관리한다. [외부 메일 전송](MAIL.md)을 선택하면 로컬 사본은 남기지 않는다.
- 기본 HTML 앱은 `/auth/password/reset/`에서 요청하고 `/auth/password/confirm/`에서 확인한다. GET은 유효한 링크의 폼을 연다. POST에서만 비밀번호를 바꾼다. DB에는 토큰 해시를 저장하며, 새 요청은 이전 링크를 대체한다. 기본 만료는 15분이고 `reset_lifetime`으로 조정한다. 한 링크를 동시에 제출해도 한 번만 성공한다.
- HTML 화면이 없는 앱은 명시적인 `reset_url`이 없으면 `/api/auth/password/reset/`, `/api/auth/password/confirm/` 경로를 비활성화한다. OpenAPI에서도 두 경로를 뺀다. `verification_url`이 있는 이메일 로그인 앱은 주소 확인용 메일함을 계속 사용한다. 별도 프런트엔드가 있으면 메일함과 함께 `reset_url`에 쿼리·프래그먼트 없는 같은 출처의 절대 경로나 HTTPS 주소를 지정한다. 로컬 개발용 HTTP도 허용한다. 주소 설정만으로 다른 출처에 API 접근 권한이 생기지는 않는다. 실제 활성 여부는 `app.auth()?.config().recovery_enabled()`로 확인한다.

## 작은 앱에서 시작하는 권한
[독립 관리자](ADMIN.md)는 `admin.register::<Book>();`로 시작한다. `App::model`과 일반 ORM에서 해당 모델을 계속 사용할 수 있다. 이때 직접 조회는 직원 정책을 자동으로 적용하지 않으므로 사용자 요청에 응답할 때는 호출자의 권한과 범위를 확인한다. 화면을 등록한다고 직원 자격이나 권한이 부여되지는 않는다.

직원 정책을 JSON 경로와 한 리소스에서 공유하는 경우에는 다음처럼 명시한다. [실행 가능한 도서 예제](../crates/nuages/tests/storage/admin/staff.rs)에서 그룹마다 다른 권한을 부여한다.

```rust
impl Policy for Book {
    const STAFF_PERMISSIONS: bool = true;
}
let books = Resource::<Book>::new()
    .admin(Admin::at("/admin/books/").group("Library").label("Books"))
    .api("/api/books/");
```

- 모델 이름이 `library.Book`이면 `library.Book.view`가 기본 조회 권한이다. 직원 자격과 조회 권한이 있는 계정에 `.add`, `.change`, `.delete`를 따로 줄 수 있다. 이름 있는 사용자 작업은 자동 승인하지 않는다. 기본값은 모든 행에 같은 결정을 적용한다.
- `auth.set_permission("library", &Permission::View.for_model::<Book>(), true).await?`는 그룹에 부여한다. `auth.set_membership(id, "library", true).await?`와 직원 지정은 별도다. 앱에서 `actor.can_model::<Book>(Permission::Change)`로 같은 권한을 사용할 수 있다.
- `admin`만 연결해도 된다. 같은 리소스에 API나 페이지를 열면 같은 모델 규칙을 적용한다. 사용자별 범위나 작업 조건이 필요할 때만 정책 메서드를 직접 구현한다. 메서드를 재정의하면 그 결정을 앱이 맡는다. 기본 권한을 유지할 때는 위의 `can_model`에 조건을 더한다.
- 이 설정은 리소스의 변경 감사와 관리자 이력을 함께 켠다. 추가·수정·삭제와 명시적으로 허용한 작업을 변경과 같은 트랜잭션에서 기록한다. 목록과 상세를 읽기만 해도 감사 레코드를 매번 쓰지는 않는다. 이력 화면에는 현재 볼 수 있는 행과 열만 사용한다. 삭제한 행은 운영자용 `Application::audit_key`에서 이력을 확인한다. 기존 모델에 설정을 추가할 때는 새 감사 모듈의 변경 이력이 필요한지 확인한다.
- 기존 수동 정책은 이 설정을 켜지 않아도 된다. 기본 구현으로 비워 둔 권한은 거부한다. 별도 규칙을 사용하는 앱의 `audit = Required`와 `Admin::history()`는 그대로 유지한다.


- 앱은 공개해도 되는 행을 골라 읽기를 연다. 인증이 필요하면 로그인한 계정으로 제한한다. 쓰기는 필요한 작업만 별도로 허용한다. 직원 여부만으로 편집·삭제를 허용하지 않는다.
- 관리자 진입에는 직원 여부와 모델의 관리 권한, 변경에는 해당 작업 권한을 추가로 적용한다. 앱이 이름을 붙인 권한은 `Actor::can`으로 확인한다. [게시판](../examples/board/src/articles.rs)은 게시 승인만 별도 작업으로 정한다.
- 개인 블로그에 조직, 직원 역할표나 승인 단계를 등록할 이유가 없다. 앱이 선택한 경우에만 행·필드 제한, 조직별 회원 확인과 필수 감사가 추가된다. [Shop](../examples/shop/src/approval.rs)의 승인 기준은 Shop이 소유한다.
- 사용자 입력에 따라 임의의 리소스, 조직 또는 주체를 선택하지 않는다. 앱이 등록한 조회 대상과 서버에서 확인한 현재 계정을 사용한다. 별도 배치에 암묵적인 관리자 권한을 주지 않는다.

### 직원별 권한을 지정하는 방법

`App::admin_site("/admin/")`와 독립 편집기 또는 `STAFF_PERMISSIONS`를 켠 전역 관리 모델이 있으면 관리 홈에서 **직원별 권한**을 사용할 수 있다. 아래 예의 두 사용자 이름은 이미 가입한 활성 계정이다. 앱의 실행 디렉터리에서 신뢰하는 운영자만 실행한다.

```sh
nuages manage staff owner
nuages manage staff editor
nuages manage rights owner --manager on
```

다시 로그인한 `owner`가 `/admin/permissions/`에서 `editor`를 검색한다. 관리자가 볼 모델마다 조회·추가·수정·삭제를 체크하고 저장한다. 조회만 체크하면 읽기 전용이다. 쓰기 작업을 맡길 때는 조회도 함께 체크한다. 저장한 모델에는 성공 문구가 나타난다. 서버 프로세스가 바뀌면 문구가 남지 않을 수 있으므로 현재 체크 상태로 결과를 확인한다. 한 모델의 직접 권한을 모두 끄려면 체크를 해제하고 저장한다. 저장 전에 다른 관리자가 같은 직원의 선택을 바꿨다면 409를 반환한다. 다시 조회해 최신 선택을 확인한다.

**현재 기본 작업**에는 조회한 직원의 개인·그룹 권한과 각 관리 화면의 제한을 함께 반영한다. 체크 상자는 직접 부여한 모델 권한을 편집한다. 예를 들어 읽기 전용 화면에서는 수정 권한이 체크되어 있어도 수정할 수 없다. 같은 모델의 다른 화면이나 업무에서 쓰는 권한을 자동으로 회수하지 않는다. 개별 행이나 맞춤 작업은 실행할 때 추가 조건을 확인한다.

[Agenda 입장 내역](../examples/agenda/src/talks.rs)처럼 연결된 발표 제목을 표시하려면 `agenda.Admission.view`와 `agenda.Talk.view`가 함께 필요하다. 화면에서 부족한 조회 권한을 확인하고 업무에 필요한 경우에만 해당 모델에서 부여한다. 그룹에서 받는 권한도 반영되므로 중복 부여할 필요가 없다.

```sh
nuages manage rights editor library.Book view,add,change
nuages manage rights editor library.Book none
nuages manage rights owner --manager off
```

- 위 명령은 차례로 직접 권한을 설정하고 전부 해제한 뒤 편집 권한을 회수하는 예다. [운영 코드](../crates/nuages/src/auth/accounts/direct.rs)에서는 `auth.set_model_permissions::<Book>(id, &[Permission::View, Permission::Change]).await?`를 사용한다. 같은 선택을 다시 저장하면 세션이나 이력을 바꾸지 않는다.
- `manage staff <user>`는 직원 자격만 부여한다. 개인의 모델 권한은 `manage rights`로 설정한다. 직접 권한과 그룹 권한은 합산한다. 직접 설정을 삭제해도 그룹 권한은 유지되며 화면에 출처가 표시된다.
- `manage staff <user> --group <group> --grant <permission>`은 대상 계정에 직원 자격과 그룹 소속을 부여하고 **지정한 그룹 전체**에 권한을 추가한다. 기존 구성원의 직원 자격은 바꾸지 않는다. 실행 전에 그룹의 현재 구성원과 기존 권한을 확인한다. [이전 명령 전환](UPGRADING.md#직원-자격과-그룹-권한을-구분하는-명령)
- 권한 편집 위임은 별도다. `nuages.manage_permissions`와 직원 자격을 모두 가진 계정만 편집할 수 있다. 이 화면은 다른 직원의 등록된 기본 모델 권한만 변경하며 자신을 편집하거나 새 직원을 승격하거나 권한 편집 자격을 줄 수 없다. 편집 권한은 다른 직원의 접근을 결정할 수 있는 신뢰하는 관리자에게만 부여한다. 해당 모델의 CRUD가 관리자에게 자동 부여되지 않는다.
- 그룹 테이블과 권한 변경 시의 세션 무효화를 재사용한다. `@nuages/staff/`로 시작하는 그룹은 계정별 전용 이름이다. 다른 계정에 공유된 기존 그룹이나 소유자 없는 기존 권한을 개인 권한으로 가져오지 않는다. 이 접두사를 직접 사용한 앱은 전환 전에 이름과 소속을 확인한다. 개인 권한을 실제로 바꾸면 대상 직원은 다시 로그인한다. 그룹 소속이나 다른 모델의 직접 권한에는 영향이 없다.
- 위임한 웹 변경은 운영자·요청·대상·바뀐 권한 이름을 같은 트랜잭션에서 감사한다. 운영자가 `Application::audit("@staff/permissions", target_id)`로 확인한다. 기존 계정 변경 이력도 유지한다. [실제 세션·그룹·권한 회수 시나리오](../crates/nuages/tests/storage/permissions.rs)

### 공용 모델에 호스트의 직원 정책 적용하기

외부 모델에 `impl Policy<Newsroom> for Article`을 두고 기본 CRUD 권한을 선택했다면 마운트한 `Resource::<Article, Newsroom>`과 같은 두 타입을 지정한다. [Board 호스트 시나리오](../examples/board/tests/flows/reuse.rs)는 다른 정책을 잘못 지정한 경우, 조회 전용, 추가 부여와 직접 권한 회수를 함께 확인한다.

```rust
let staff = app.test_staff_for::<Article, Newsroom>("reporter", &[Permission::View]).await?;
app.auth()?.set_model_permissions_for::<Article, Newsroom>(
    staff.id(), &[Permission::View, Permission::Add],
).await?;
```

기본 정책은 이전처럼 `test_staff::<Article>`와 `set_model_permissions::<Article>`로 지정한다. 직접 부여할 때는 해당 모델을 독립 관리자로 등록하거나 직원 권한을 사용하는 정책과 함께 등록한다. 등록되지 않은 타입으로 미리 권한을 부여하던 앱은 해당 모델을 마운트한 뒤 설정한다. 권한을 실제로 변경하면 기존 로그인은 갱신해야 한다. 정책 타입은 권한 이름이나 DB의 그룹 이름을 바꾸지 않는다.

### 모델 이름을 바꾼 뒤 직원 권한 옮기기

기본 직원 권한은 모델의 등록 이름에 연결된다. `desk.Bulletin`을 `desk.Notice`로 바꾸면 같은 행과 같은 화면을 써도 기존 `desk.Bulletin.view`로는 새 모델을 읽을 수 없다. [Supply의 공지 모듈 업그레이드](../examples/supply/tests/restock/grants.rs)처럼 부여 대상을 유지하려면 아래 순서로 전환한다.

1. 이전 앱과 워커, 관리 명령 등 쓰기를 멈추고 복원 가능한 백업을 준비한다. [모델 이름 변경](DATABASES.md#모델과-테이블-이름-변경)을 적용한 뒤 새 앱을 열기 전에 진행한다.
2. 새 앱에서 `nuages migrations rename-grants desk.Bulletin desk.Notice`를 실행한다. 기본 동작은 읽기 전용이다. `migration`은 실제로 적용된 이름 변경 번호다. `direct_grants`와 `group_grants`는 이전 이름으로 직접 또는 그룹에 부여한 권한 수다. 한 사람에게 네 동작을 직접 허용했다면 네 건이다. `destination_grants`는 이미 새 이름으로 부여한 건수다. 결과에 계정이나 그룹 이름은 출력하지 않는다.
3. `conflict`가 참이면 두 이름 모두에 권한이 남았다. 서로 다른 그룹의 조회·변경 권한도 합쳐질 수 있으므로 대상과 소속을 대조해 개별적으로 정리하고 다시 확인한다. 이 상태에서 적용을 요청하면 전체를 거부한다.
4. 이전 대상이 맞으면 `nuages migrations rename-grants desk.Bulletin desk.Notice --apply`를 실행한다. 현재 상태를 다시 검사하고 한 트랜잭션에서 [기존 권한 회수와 새 권한 부여](../crates/nuages/src/auth/accounts/grants.rs)를 기록한다. 계정·직원 자격과 그룹 소속은 유지한다. 해당 계정의 기존 세션과 비밀번호 재설정 링크는 무효화되므로 다시 로그인한다.
5. 실제 변경을 커밋한 호출만 `applied: true`다. 이전 이름에 권한이 없으면 재실행해도 세션이나 감사가 추가로 바뀌지 않는다. 적용 결과를 받기 전에 연결이 끊겼다면 먼저 미리보기로 두 이름의 상태를 확인한다. 이름 변경의 자동 역적용은 지원하지 않는다. 복원 시에는 스키마와 권한이 같은 시점에 맞는지 대조한다.

이전 범위는 정확히 `.view`, `.add`, `.change`, `.delete` 네 이름뿐이다. 앱의 게시 승인 권한이나 대소문자가 다른 이름, 과거 업무·계정 감사, 마이그레이션 이력은 보존한다. 예전 앱이 이 네 이름을 다른 업무 권한에 사용했다면 저장된 문자열만으로 구분할 수 없으므로 이 명령을 쓰지 않고 각각 대조한다.

[현재 앱의 등록과 DB 이력](../crates/nuages/src/data/migration/identity.rs)에 맞는 직접 변경만 처리한다. 새 모델에 독립 편집기 또는 `STAFF_PERMISSIONS`를 사용한 리소스가 필요하다. 여러 변경을 건너뛰거나 방향을 뒤집은 요청, 이름 재사용, 압축 설치로 건너뛴 변경, 소유자가 다르거나 없는 개인 그룹은 거부한다. Rust에서는 [`Project::preview_grant_rename`과 `Project::rename_grants`](../crates/nuages/src/app/grants.rs)를 쓴다. [이전 관리자 이력 확인 방법](UPGRADING.md#모델-이름을-바꾼-뒤-관리자-이력-확인하기)

## 게시판 권한과 감사

[Board 정책](../examples/board/src/articles.rs)은 직원 자격과 `board.publish` 권한을 구분한다. `cargo run -- manage staff <user> --group editors --grant board.publish`는 기존 사용자에게 직원 자격과 `editors` 소속을 부여하고 **그룹 전체**에 게시 권한을 준다. 세 변경은 한 트랜잭션으로 처리한다.

| 작업 | 일반 사용자 | 게시 권한 보유자 |
| --- | --- | --- |
| 글과 현재 대표 이미지 읽기 | 공개 글은 익명도 가능하고 초안은 본인만 가능 | 모든 글과 현재 이미지 |
| 글 작성 | 로그인 필요 | 허용 |
| 수정·삭제, 이미지 교체·해제 | 자기 초안만 | 공개 글 포함 |
| 검토 메모, 초안 승인 | 거부 | 메모 조회·입력 가능, 승인은 초안만 |
| 관리자 화면·작업 | 직원 자격만으로는 거부 | 직원 자격도 필요 |

`board.cards`는 게시된 글의 ID·제목·작성자만 공개하는 읽기 전용 리소스다. 작성자와 편집자에게도 초안은 보이지 않는다. `board.articles`의 승인 주소나 편집 권한이 카드에 따라붙지 않는다. 직접 작성한 [내 글 뷰](../examples/board/src/views.rs)도 등록된 리소스의 조회 범위를 사용한다.

[변경 명령](../crates/nuages/src/resource/command.rs)은 쓰기 트랜잭션 안에서 세션·주체·권한·대상 행과 기대 버전을 다시 읽는다. 범위 밖은 404, 보이는 글의 작업 권한 위반은 403, 권한이 있지만 버전이 오래되면 409다. 금지 필드를 섞은 변경은 전체를 거부한다. 일괄 승인은 항목별 트랜잭션을 사용한다.

글 변경과 필수 감사는 함께 커밋한다. `nuages_audit`에는 요청 ID, 행위자 키, 리소스와 대상 키, 작업명, 변경 필드 이름, 버전과 시각이 남는다. 승인 시 [로컬 알림 대기 기록](../crates/nuages/src/effects.rs)도 함께 저장한다. 계정 생성·권한 변경·비밀번호 재설정은 `nuages_account_audit`에 별도 작업 ID와 대상·작업을 기록한다. 감사 저장 실패는 해당 변경을 롤백한다. `commit_unknown`이면 상태를 확인하기 전에 쓰기를 반복하지 않는다.

### 읽기와 쓰기 권한을 따로 제한하기

[뉴스 편집 예제](../crates/nuages/tests/storage/field_access.rs)는 누구나 볼 수 있는 전면 노출 여부를 편집장만 지정할 수 있게 한다. 기자에게는 생성 시 담당 부서를 정하는 권한을 주지 않는다. 전면 노출이 확정된 기사는 편집장도 부서를 바꿀 수 없다.

```rust
fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
    let mut mask = FieldAccess::schema();
    if !actor.is_some_and(Actor::is_staff) {
        mask.read_only(Self::FEATURED);
        mask.deny_create(Self::DESK);
    }
    mask
}

const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, mask| {
    if row.featured {
        mask.deny_update(Self::DESK);
    }
});
```

`hide`는 조회와 양쪽 입력을 막는다. `read_only`는 입력만 막고 `deny_create`와 `deny_update`는 해당 동작만 막는다. 행 정책은 사용자 정책을 완화할 수 없다. 요청 시점의 폼에는 허용한 입력만 표시한다. 제출 시에는 잠근 행과 최신 계정을 사용해 다시 검사한다. 읽기 전용 값을 다른 값과 섞어 보내도 전체 변경을 거부한다. 행별 권한은 요청마다 다르므로 OpenAPI의 필드 목록만으로 권한을 판단하지 않는다.

[자동 검색과 필터](../crates/nuages/tests/storage/field_access.rs)는 입력에 사용한 열이 해당 행에서 숨겨져 있으면 그 행을 결과에서 제외한다. 예를 들어 상태를 볼 수 없는 기사는 `front=true`와 `front=false` 어느 결과에도 나타나지 않는다. 검색어와 필터가 없으면 원래의 행 범위로 조회하고 공개 필드만 표시한다. 관리자 초안 건수도 표시할 수 있는 상태만 센다.

요청한 검색·필터·정렬 열은 먼저 계정별 공개 범위로 제한한다. 일반·관리 검색은 볼 수 있는 열로만 OR 조건을 만든다. DB가 조직, `scope`, `narrow`와 그 조건을 함께 적용한다.

- 행 규칙이 입력 열을 숨길 수 없으면 [일반 페이지와 동일한 SQL](../crates/nuages/src/resource/read.rs)로 정렬·오프셋·다음 행까지 처리한다. [FIELD_MASKS](WEB.md#검색과-무관한-열만-행마다-숨기기)의 각 함수는 지정한 한 열에만 영향을 준다. 건수·존재 여부와 관리자 초안 건수도 판정에 쓰는 열을 숨길 수 없을 때 SQL에서 계산한다.
- [같은 모델의 불리언을 참조하는 가림](WEB.md#검색-열의-공개-여부를-sql로-판단하기)은 검색의 각 OR 항에 별도로 적용한다. 필터와 요청 정렬에 사용한 열은 모두 보여야 한다. 이 조건을 SQL에서 적용한 뒤 페이지와 건수를 계산한다. 가림 조건을 선언해도 조건 열 자체를 조회하거나 외부 필터로 지정할 권한은 늘어나지 않는다.
- `ROW_ACCESS`가 있거나 검색·필터·요청자가 선택한 정렬에 `hide_if`가 지정된 열을 쓰면 해당 입력에 대해 [후보를 순서대로 판정](../crates/nuages/src/data/query.rs)한다. 숨겨진 값만 검색어에 일치한 행은 건너뛴다. 허용된 행만 페이지와 다음 페이지, 건수에 포함한다. 깊은 페이지에서는 앞 행도 읽을 수 있다. 입력이 없는 일반 목록은 DB가 페이지를 고르고 그 페이지에만 행 규칙을 적용한다.
- 두 규칙을 함께 쓰면 먼저 `ROW_ACCESS`를 적용하고 열별 숨김과 계정 제한을 합친다. 어느 쪽도 다른 제한을 풀 수 없다. 관계를 한 번에 읽어도 [자식의 출력 제한](../crates/nuages/src/resource/report/prefetch.rs)을 유지한다.
- 판정은 해당 조회 안에서만 공유한다. 관계 표시, JSON, HTML, 편집 가능 여부로 나눠 다시 호출하지 않는다. 저장 시에는 잠근 행으로 새로 판단한다. 앱의 고정 정렬과 직접 작성한 서비스의 필터·집계에는 대상 사용자가 볼 수 있는 열을 선택한다.

## 서비스의 읽기와 쓰기
[목록 뷰](API.md#직접-작성한-목록에서-페이지-사용하기)의 명시적 정렬과 필터는 같은 입력 열 규칙을 단건·목록·건수·존재 여부에 적용한다. 공개 카드에 생략한 로컬 경로 조건은 모델의 권한 안에서만 좁힌다. 중첩된 부모의 키를 제한할 때는 같은 읽기 시점에 부모의 범위·키 공개 여부와 자식의 참조 열 가시성을 함께 확인한다.

[운영자 통계](API.md#운영자-명의의-읽기-전용-보고서)는 신뢰하는 로컬 명령에서만 `Application::snapshot_for`를 사용한다. 계정 타입·활성 상태와 공개 키 매핑을 해당 읽기 연결에서 확인한 뒤 그 시점의 권한으로 조회한다. 로컬 쓰기 명령과 백그라운드 작업은 기존 계정 잠금 규칙을 유지한다.

[등록된 조회](API.md#등록한-리소스를-보고서에서-읽기)에서 일반 `Application::transaction`과 `Application::snapshot`에는 로그인 계정이 없다. 요청에서 계정 권한이 필요하면 `Context::snapshot` 또는 `Context::command`로 현재 계정을 다시 확인한 후 조회한다. 관리자만 등록한 리소스에는 관리자 진입 조건과 열 선택을 적용한다. 별도 핸들러만 있는 조회는 그 핸들러 안의 검사를 거칠 수 있도록 독립 조회 대상으로 열지 않는다.

조직별 리소스에서만 `.in_organization(key)`로 후보를 지정하거나 이미 선택한 조직을 사용한다. 해당 리소스가 등록한 회원·역할 판정이 같은 연결에서 실행된다. 임의로 고른 저장 범위는 인증을 대체하지 못한다. 한 트랜잭션에서 다른 조직으로 바꿀 수 없다. [회원과 행별 필드 사례](../crates/nuages/tests/storage/organization_routes.rs)


기본 서비스는 로그인한 주체가 필요하다. [명시적 공개 조회](WEB.md#p6-공개-경로와-입력-선언)는 해당 GET·HEAD에서만 익명 접근을 허용한다. 로그인 세션을 가진 사용자도 방문할 수 있으며, `ctx.command()`는 여전히 활성 계정을 요구한다. [행사 안내](../examples/agenda/src/lib.rs)는 방문자용 읽기 스키마와 승인 조건을 추가해 직원과 비회원에게 같은 공개 결과를 제공한다.

자동 리소스의 수정 감사는 잠근 기존 행과 실제 저장 결과를 대조해 달라진 입력 열 이름만 남긴다. 값 자체를 저장하지 않는다. [버전 충돌·오류·필드 대조](../examples/agenda/tests/agenda.rs)는 일반 폼과 관리자, JSON 경로에서 같은 규칙을 사용한다.

`Context::command()`는 GET과 HEAD 요청에서 읽기 전용 트랜잭션을 연다. 세션이나 API 토큰과 현재 계정 상태, 권한과 만료를 DB에서 다시 확인한다. 조회·집계와 조직 선택은 가능하고, 쓰기·명시적인 행 잠금·성공 감사와 파일 연결은 거부한다. 브라우저의 POST에서는 출처와 CSRF를 먼저 검사한 뒤 현재 주체를 잠그고 업무별 권한을 확인한다. 같은 초에 기존 세션 만료 시각이 이미 목표와 같다면 별도 UPDATE를 보내지 않는다. [세션 코드](../crates/nuages/src/auth/session.rs) · [실제 라우터 검사](../crates/nuages/tests/storage/tag_app.rs)

신뢰하는 CLI가 사용하는 `Application::transaction`과 `Application::command`는 별도 관리 경로다. 사용자 정의 뷰에서 임의의 외부 연결을 열거나 사용자가 보낸 키를 신뢰하는 계정 키로 넘기면 프레임워크의 요청별 검사 범위를 벗어난다.

## 조직과 주문

[Shop의 가입자 확인](../examples/shop/src/catalog.rs)은 `cmd.membership(org, Membership::USER, Membership::ACTIVE).await?`로 세션 주체의 유효한 회원 행을 확인하고 조직을 선택한다. 범위를 선택해도 회원 자격이 부여되지는 않는다. 상품은 활성 회원에게, 주문과 이미지는 해당 구매자에게만 보인다. 구매 시에는 `can_order`도 확인한다. 조직이나 회원 자격과 연결된 행을 읽을 수 없으면 404다.

- [저장 트랜잭션](../crates/nuages/src/data/transaction.rs)은 같은 범위를 조회, 관련 행의 존재, 집계, 쓰기와 삭제에 적용한다. 일반 관리 리소스에 조직 모델을 바로 연결할 수 없다. 명시적으로 주체와 조직을 확인한 서비스에서 처리한다.
- DB도 조직별 고유 키와 복합 외래키로 다른 조직의 행을 참조하지 못하게 한다. 이는 개별 DB 사용자의 행 수준 권한 설정과 구별된다. 직접 SQL을 실행할 수 있는 운영자와 관리 명령은 신뢰 경계 안에 있다.
- HTTP는 URL의 사용자 키로 주체를 바꾸지 않는다. `Context::command`가 쓰기 전에 세션을 다시 확인하고 앱은 조직별 회원 자격을 재확인한다. 로컬 `Application::command`에는 호스트 앱이 신뢰하는 계정 키만 넘긴다. `Application::audit`의 원본 이력을 일반 조회 API로 공개하지 않는다.
- 상품 구매의 권한과 승인 감사 정책은 예제 코드가 결정한다. 저장 전용 모델을 사용한 임의의 사용자 코드에 감사가 자동 적용되지는 않는다. [권한 경계 검사](../examples/shop/tests/commerce/isolation.rs)

[조직별 사용자 검사](../examples/shop/tests/commerce/membership.rs)는 한 사람이 두 조직에 속해 있을 때의 주문·조회·관리 경로를 사용한다. 조직과 계정의 조합에는 고유 제약이 필요하다. 회원 행과 조직 키는 업무마다 새로 확인하며 기존 자격 확인에 실패하면 그 트랜잭션에서 다른 업무를 계속하거나 커밋할 수 없다. 쓰기에서는 회원 행을 잠근다. 저장점 안에서 처음 얻은 자격은 해당 저장점을 취소하면 재사용할 수 없다.

Shop은 `ctx.snapshot()`에서 계정·회원 자격·목록·첨부를 같은 시점에 조회한다. 이미 시작한 읽기 스냅샷의 시점은 유지된다. 새 명령은 철회된 조직에서 이전 세션의 권한을 재사용하지 않는다. 신뢰하는 로컬 초기 설정용 `scope`는 회원 자격 검사 없이 조직 조건만 지정한다.

## 조직별 자동 리소스

[두 지점의 기사 편집 예제](../crates/nuages/tests/storage/organization_routes.rs)는 조직의 UUID와 기사 번호를 별도 경로 인자로 받는다. `Story`와 `Member`는 `#[model(scope = office)]`를 선언하고, 회원은 지점과 계정 조합이 고유하다.

```rust
let stories = Resource::<Story>::new()
    .membership(Story::OFFICE, Member::USER, Member::ACTIVE, |member| {
        Some(if member.manager { "manager" } else { "reader" })
    })
    .api("/api/places/{org}/stories/")
    .pages("/places/{org}/stories/")
    .admin(Admin::at("/review/{org}/stories/"));
```

[조직 선택](../crates/nuages/src/resource/organization.rs)은 URL의 `{org}`를 후보로 사용한다. 활성 계정과 그 지점의 활성 회원을 확인한 뒤 역할을 정한다. 역할 함수가 `None`을 반환하면 접근할 수 없다. `actor.organization::<Office>()`와 `actor.organization_role::<Office>()`는 해당 요청의 정책에서만 사용한다. [행·필드 정책](#읽기와-쓰기-권한을-따로-제한하기)과 관리자 자격은 별도로 적용된다. 역할이 계정 전체 권한으로 저장되지 않는다.

- 앱에 등록한 조직 루트와 회원 모델은 저장 전용이어야 한다. 회원 계정의 Rust 타입은 사이트 계정과 일치해야 한다. 업무 모델의 조직 열은 제출할 수 없다. URL에 잘못된 키 형식이나 확인되지 않은 소속을 보내면 `404`, 로그인이 없으면 `401`이다.
- 읽기는 세션·회원·목록·집계·중첩 관계에 같은 스냅샷을 사용한다. 사용자 지정 목록은 `{org}`와 같은 키 타입을 선언하고 로그인을 요구한다. `ListView::get`과 `objects().page/count`는 그 조회의 연결을 공유한다. 핸들러에서 별도의 `ctx.command()`를 열면 다른 연결이 필요하다.
- 변경은 쓰기 트랜잭션에서 회원 자격을 다시 검사한다. 선택한 조직은 자동 생성과 `WriteView`의 범위 모델에 주입된다. 감사가 필수인 조직 리소스는 `audit_scope` 모듈을 자동으로 포함한다. 기존 앱은 먼저 이력을 생성·검토하고 적용한다.
- 관리자 일괄 결과는 사용자·조직·리소스에 연결하며 개별 변경마다 권한을 다시 확인한다. 이미지 URL과 일반 폼의 복귀 주소에도 조직 키를 유지한다. 새 요청은 이미 열린 폼이나 브라우저 세션만으로 이전 권한을 재사용할 수 없다.

직접 작성한 일반 서비스에서 조직을 선택할 때는 `cmd.membership(...)`을 사용한다. 경로 인자나 다른 리소스가 고른 역할을 그대로 넘겨 권한을 얻을 수 없다.

## P11 계정과 조직별 업무 권한

**현재 경계** · [자동 리소스](../crates/nuages/src/resource/command.rs)는 변경 명령에서 주체와 행을 재확인한다. [Shop](../examples/shop/src/orders.rs)은 회원 자격과 업무별 허용 여부를 앱이 확인하고 `cmd.record`를 호출한다. [기본 감사](../crates/nuages/src/effects.rs)는 리소스와 대상 키를 기준으로 남긴다. 서비스 명령의 조직 구분이 필요하면 `App::audit_scopes()`를 사용한다. 감사가 필수인 조직별 자동 리소스는 이 설정을 자동 활성화한다. 앱에서 수동으로 요청한 감사와 프레임워크가 강제하는 감사를 구분한다.

[조직 감사](../crates/nuages/src/effects/scope.rs)는 기존 감사 원본과 연결된 별도 테이블을 추가한다. 기존 앱은 `migrations make`와 `plan`으로 `audit_scope` 모듈을 확인한 뒤 적용한다. `Command::record`는 같은 트랜잭션에서 확인한 대상과 선택한 조직을 기록한다. API의 요청 본문에서 감사용 조직 값을 받지 않는다.

| `AuditEntry.scope` | 의미 |
| --- | --- |
| `AuditScope::Legacy` | 수집 이전이거나 수집을 사용하지 않아 조직을 알 수 없음 |
| `AuditScope::Unscoped` | 수집을 켠 상태에서 조직을 선택하지 않은 명령 |
| `AuditScope::Organization { table, key }` | 실행 당시 조직 루트 테이블과 정수 또는 UUID 키 |

과거 행을 현재 소속으로 추측해 채우지 않는다. 조직 감사가 실패하면 같은 명령의 업무 변경·감사·알림 대기가 모두 취소된다. [기존 기록과 재시작 검사](../crates/nuages/tests/storage/audit_scope.rs)처럼 조직을 기록하는 일과 사용자의 회원 자격을 확인하는 일은 별도다.

[등록된 데이터 이전](DATABASES.md#과거-모델로-데이터-옮기기)은 운영자가 쓰기를 중지하고 실행하는 앱 코드다. 모델 목록은 접근할 과거 테이블을 지정한다. 일반 사용자나 조직의 조회 범위를 자동으로 적용하지 않으므로 필요한 조직별 대응과 입력 조건을 이전 코드에서 확인한다. 이 경로를 요청 처리용으로 공개하지 않는다. [Books](../examples/books/src/press.rs)는 실제 서비스 요청에서 보이는 도서의 출판사만 읽거나 선택하게 하며 전체 출판사 관리는 도서 담당자에게 맡긴다.

[Shop의 통화별 순위](API.md#통화별로-상위-구매자-조회하기)는 현재 조직의 승인 담당자에게만 구매자 키와 승인된 금액의 통계를 제공한다. 같은 계정이 다른 조직의 조회자일 때는 이 보고서를 볼 수 없다. 개별 주문 승인과 집계 조회는 각각 필요한 권한을 확인한다.

[Shop의 승인 명령](../examples/shop/src/approval.rs)에서는 같은 사람이 한 조직의 승인자이고 다른 조직의 조회자일 수 있다. 업무 역할을 확인한 뒤 조직, 주문, 금액, 통화와 승인 상태가 검토 당시와 같은지 대조한다. 승인자에게 구매자의 사진·영수증을 보여 주지 않으며 자기 주문 승인을 금지한다.

[두 조직의 승인 검사](../examples/shop/tests/commerce/approval.rs)는 회원 자격을 회수한 뒤 기존 세션·폼·대기 중 요청·관리 명령을 다시 확인한다. 한쪽 권한을 회수해도 다른 쪽의 조회는 유지한다. 승인은 이미 커밋한 사실의 발송과 새 업무 요청을 구분한다. 감사가 실패하면 주문 변경과 새 알림이 함께 취소된다.

[이메일 확인](#확인된-이메일로-로그인하기)과 [사이트별 토큰](#독립-클라이언트용-api-토큰)을 사용할 수 있다. 외부 로그인 제공자의 이메일만으로 기존 계정을 자동 연결하는 과정은 없다. [직원 인증](#직원-다중-인증과-복구)을 켜면 승격 이전의 세션으로 관리 권한을 이어서 행사할 수 없다. [UUID 활성화와 로그인 연동 검사](../crates/nuages/src/auth/github/tests/uuid_transition.rs)는 GitHub 연결과 인증기·복구 코드의 귀속, 과거 세션과 대기 중이던 브라우저 승인의 만료를 확인한다.

## 로그와 남은 범위

[CLI의 기본 로그](../crates/nuages/src/commands.rs)는 서버와 관리 명령에서 허용한 `tracing` 이벤트만 출력한다. URL 원문·쿼리·본문·쿠키·CSRF·인증 헤더·계정 정보·그룹명·권한명·DB 오류 원문은 기록하지 않는다. 앱에서 별도 로거를 설치한 경우와 프록시의 접근 로그는 운영자가 따로 점검한다.

- 요청마다 서버가 만든 `X-Request-ID`와 등록 경로명, 상태, 소요 시간을 응답 이벤트 하나에 남긴다. `outcome`은 401·403이면 `denied`, 나머지 오류는 `failed`, 정상 응답은 `ok`다. 관리자 일괄 처리의 리디렉션에 거부나 실패가 있으면 `batch_errors`와 유형별 건수만 남긴다. 앱이 정한 충돌 코드는 `conflict`로 표시한다.
- 로컬 `Application::command`는 시작·회원 확인·종료 실패를 기록한다. 명시적으로 커밋하거나 취소하지 않고 종료하면 `incomplete`다. 저장 여부가 불명확할 때 이 로그만으로 재시도 여부를 결정하지 않는다.
- 권한·소속·계정 상태 변경과 세션 일괄 회수는 커밋을 확인한 뒤 작업명과 계정 감사의 무작위 `operation_id`를 기록한다. 같은 권한 재부여나 롤백은 성공 이벤트를 만들지 않는다. [운영 로그 검사](../crates/nuages/src/operations/log/tests.rs)처럼 실제 변경의 근거는 DB에 함께 저장한 감사 기록이다.

일반 응답에는 `private, no-store`와 `Referrer-Policy: strict-origin`을 적용한다. 명시적으로 등록한 버전별 공개 자산은 쿠키가 없는 성공 응답만 공용 캐시에 저장할 수 있다. [OWASP 로그 제외 항목](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude)

현재 권한 경계는 앱이 등록한 리소스와 명령에 적용된다. 직접 실행한 SQL, 별도 작업자, 외부 저장소에는 자동으로 전파되지 않는다. 전용 서비스 계정, GitHub.com·Google·Microsoft 이외의 로그인 제공자, 인증기와 복구 코드를 모두 분실한 경우의 자동 복구는 제공하지 않는다. 외부 제공자의 실제 설정과 운영자의 본인 확인·복구 절차는 배포 환경에서 확인한다.

관련 검사는 [엔진별 계정 경합](../examples/board/tests/flows/portability/accounts.rs), [계정 API](../examples/board/tests/flows/accounts.rs), [HTML 폼과 관리자](../examples/board/tests/flows/html.rs), [행·필드 정책](../examples/board/tests/flows/policy.rs), [복구·권한 회수](../crates/nuages/src/auth/tests.rs)에서 확인할 수 있다.
