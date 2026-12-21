# Nuages 보안과 접근 권한

Board의 계정 서비스는 SQLite, PostgreSQL 17, MySQL 8.4 InnoDB에 같은 인증·권한 규칙을 적용한다. [연결·마이그레이션](DATABASES.md)과 [검증 범위](ROADMAP.md)는 엔진별로 확인한다. [P5 배포 검토](RELEASE.md)는 개발판의 범위를 기록했다. 실제 운영 배포에 대한 보안 감사와 정식 발행 결정은 남아 있다.

**민감한 정보는 공개하지 않는다.** 공개 이슈·PR·CI 로그에 실제 비밀번호, 쿠키, 복구 링크, 인증 헤더, 개인 정보, DB 파일이나 취약점 악용에 필요한 세부 정보를 올리지 않는다. 테스트에는 격리한 계정과 데이터를 사용한다. 공개 릴리스의 지원 범위와 취약점 대응 절차는 [제보 안내](../SECURITY.md)와 [발행 전 결정](RELEASE.md#발행하기-전에-남은-결정)에서 다룬다.

## 계정과 식별자

[Board의 설정](../examples/board/src/lib.rs)은 `Accounts::username().signup().password_confirmation().local_mailbox()`다. `Accounts::username()`만 등록하면 공개 가입은 꺼져 있다. 가입 성공 후 별도로 로그인한다. 공개 가입에 직원 자격이나 권한 필드가 섞이면 요청 전체를 거부한다. 가입 응답에는 문자열 `id`와 `username`만 보낸다.

- 기본 계정은 `User`와 `nuages_user`다. 첫 마이그레이션 전에 [계정 타입과 테이블](../crates/nuages/src/auth/model.rs)을 바꾸려면 앱의 `Member`에 `Entity`를 구현하고 `Accounts::username().user_model::<Member>()`를 등록한다. 작성자 관계도 `Ref<Member>`로 선언한다. `Actor::key_for::<Member>()`는 실제 등록한 Rust 타입에만 키를 반환한다.
- `user_model`은 내부 계정 타입과 테이블 이름을 바꾼다. 인증 저장소에는 공통으로 양의 정수 키와 사용자명이 남는다. 앱에 공개할 키는 [UUID로 선택](#uuid-계정-식별자)할 수 있다. `Entity::COLUMNS`에는 `id`와 `username`만 선언하며 추가 프로필은 별도 관계로 둔다. 테이블 이름은 ASCII 식별자로 검증하고 예약된 이름을 거부한다. 값은 SQL 매개변수로 전달한다.
- `App::project`는 `#[column(from_actor)]`와 `editor(fields(username))` 같은 계정 조회에 등록된 Rust 타입을 확인한다. `type Editor = Member`는 쓸 수 있다. 같은 테이블과 열을 선언해도 별도의 `struct Editor`는 다른 계정 타입이므로 등록 단계에서 거부한다. 이 검사는 일반 외래키에 적용하지 않는다.
- 기본 사용자명은 양끝 공백을 제거한다. 사용자명과 확인한 이메일 주소는 ASCII 대소문자만 무시한다. 예를 들어 `Guest`와 `guest`는 같은 이름이고 `Ä`와 `ä`는 다르다. `identifier`로 정규화 함수를 바꿀 때는 첫 계정 생성 전에 정하고, 반복해도 결과가 같은 함수를 쓴다. 가입·로그인·복구·시도 제한이 같은 규칙을 사용한다.

SQLite는 기존 `NOCASE` 열을 유지한다. [PostgreSQL](../crates/nuages/src/auth/schema_postgres.sql)과 [MySQL](../crates/nuages/src/auth/schema_mysql.sql)에서는 사용자명·이메일의 원문을 보존하고, ASCII 대문자만 소문자로 바꾼 값의 SHA-256 조회 키에 고유 제약을 둔다. 긴 이름을 인덱스 길이에 맞추어 자르지 않는다. 사용자명 조회 시 찾은 원문도 다시 비교한다. 그룹명과 권한명은 대소문자를 구분한다. 직접 SQL로 계정 행을 바꾸면 조회 키와 세션 회수 규칙이 어긋날 수 있으므로 [계정 서비스](../crates/nuages/src/auth/accounts.rs)를 사용한다.

### UUID 계정 식별자

로그인 자격 증명을 저장하는 내부 계정과 앱이 참조하는 계정 키를 분리할 수 있다. [사용 예제](../crates/nuages/tests/storage/account_identity.rs)의 `Person`은 별도 테이블, `KEY_KIND = Kind::UuidKey`와 공개 열 `id`, `username`을 선언하는 `Entity`다. 처음부터 UUID를 쓰면 `Accounts::username().uuid_identity::<Person>()`을 선택하고 작성자를 `UuidRef<Person>`으로 선언한다.

- UUID는 계정 식별자 테이블의 실제 기본 키다. 내부 로그인 번호와의 대응은 고유 외래키로 유지한다. `actor.uuid_key_for::<Person>()`은 이 앱이 선택한 Rust 타입에만 키를 돌려준다. `app.command_uuid(key)`는 신뢰하는 로컬 작업의 주체를 다시 확인한다.
- 응답·계정 관계·조직 회원 자격과 공개 감사 행위자는 UUID를 쓴다. 직접 작성한 핸들러는 `actor.public_id()`를 사용한다. `actor.id`는 내부 인증 관리용 정수이며 사용자에게 직접 전달하지 않는다.
- 준비 단계인 `prepare_uuid_identity`는 기존 정수 참조를 유지하면서 사용자별 UUID를 한 번씩 배정한다. 활성화 전 기존 외래키 전환이 필요하다. 최초 활성화가 세션·복구 링크·API 토큰과 대기 중인 외부 로그인 요청을 폐기한다. [인증기](#직원-다중-인증과-복구)와 이미 연결한 GitHub 계정은 내부 계정을 기준으로 유지한다.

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

[개발용 메일함](#개발용-비밀번호-복구)을 사용한 HTML 예다. 메모리 메일함에서 `is_verification()`으로 주소 확인용 메일을 구별한다. 실제 외부 전송은 제공하지 않는다. 웹 페이지가 없는 앱에서 확인 메일을 발급하려면 프런트엔드가 토큰을 받을 `verification_url`을 지정한다. 비밀번호 복구는 `reset_url`로 별도 설정한다.

| JSON 요청 | 입력과 결과 |
| --- | --- |
| `POST /api/auth/signup/` | `username`, `email`, `password`와 설정한 경우 `password_confirm`을 받는다. 사용 가능한 주소로 확인을 요청한다. 처리 결과는 202이며 이 단계에서 계정이나 로그인 세션을 발급하지 않는다. |
| `POST /api/auth/email/confirm/` | 메일의 `token`과 비밀번호를 제출한다. 성공하면 204다. 가입 확인 후 별도로 로그인한다. |
| `POST /api/auth/login/` | `email`과 `password`를 사용한다. 사용자명으로 대체하지 않는다. |
| `POST /api/auth/email/change/` | 로그인한 사용자가 새 `email`과 현재 `password`를 보낸다. 새 주소를 확인하기 전에는 기존 주소가 유지된다. 확인 후 기존 세션과 복구 링크를 회수한다. |

[주소 확인](../crates/nuages/src/auth/email.rs)은 ASCII 이메일에서 앞뒤 공백을 제거하고 대소문자를 구별하지 않는다. 새 가입자의 표시 이름에는 `@`를 허용하지 않는다. 입력을 정규화한 뒤 기존 고유 제약을 사용한다. 계정 정보를 합치지 않는다. 토큰은 한 번만 사용하며 같은 주소의 가입 재요청 또는 같은 계정의 변경 재요청으로 대체된다. 확인 전 계정 추가나 주소 변경에 사용되는 정보와 토큰의 해시, 만료 시각은 별도 테이블에 둔다. 발급된 링크는 로그에 남기지 않는다.

[기존 사용자명 앱 전환](../crates/nuages/tests/storage/login.rs)에서는 사용자명·권한·정수 키가 보존된다.

1. `verified_email`이 없거나 새 형식으로 로그인할 수 없는 계정은 소유자를 확인한 뒤 `nuages manage verify`로 주소를 등록한다. 이메일을 표시 이름으로 사용하던 앱은 기존 공개 범위를 점검한다.
2. 새 설정으로 `nuages migrations make`를 실행하고 `nuages migrations plan`에서 `email_login` 모듈의 `nuages_email_proof` 테이블 추가를 확인한다. 기존 프로세스를 종료하고 백업한 뒤 `nuages migrations apply`, `nuages migrations status`를 거쳐 새 서버에서 로그인과 복구를 확인한다.
3. 새 모드에서는 이전 모드의 세션과 복구 링크를 받지 않는다. 전환만으로 기존 자격 증명이 모두 삭제되지는 않는다. 영구 회수가 필요한 계정에 `Auth::revoke_all`을 적용하고 백업을 복원할 때도 회수 상태를 확인한다.

### Google로 로그인하기

`nuages/google`을 선택하고 `Accounts::username().google(client_id, client_secret)`을 등록한다. 웹 앱의 리디렉션 주소는 설정한 출처에 `/auth/google/callback/`을 붙인다. `migrations make`, `plan`에서 `oidc_login` 모듈을 검토하고 적용한다. `/auth/google/`에서 연결을 시작하고 아래의 GitHub 예처럼 기존 계정의 비밀번호와 본인 확인을 거친다. API 경로에는 `github` 대신 `google`을 쓰고, 고정된 복귀 경로는 `google_return_path`로 설정한다.

[표준 Google OIDC](https://developers.google.com/identity/openid-connect/openid-connect)의 HTTPS 발급자와 서명된 사용자 식별자를 함께 사용한다. [코드 교환](../crates/nuages/src/auth/social/oidc.rs)에서 매 요청의 nonce와 ID 토큰을 확인한다. 이메일은 확인 화면에만 쓰고 자동 가입이나 자동 연결에 쓰지 않는다. `openid`, `profile`, `email` 이외의 권한을 요청하지 않는다.

### Microsoft로 로그인하기

`nuages/microsoft`와 `Accounts::username().microsoft(client_id, client_secret)`을 선택하고 콜백으로 설정한 출처의 `/auth/microsoft/callback/`을 등록한다. 일반 로그인은 공개 클라우드의 v2.0 `common`을 사용하며 계정 종류는 Entra 앱 등록에 따른다. 앱이 한 디렉터리만 허용해야 한다면 `.microsoft_tenant(tenant_guid)`를 붙인다. [테넌트와 키 발급자](../crates/nuages/src/auth/social/oidc/microsoft.rs)를 함께 확인한다. 테넌트 설정을 바꾸면 기존 연결은 새 설정에서 자동으로 사용되지 않는다.

데이터베이스는 Google과 같은 `oidc_login` 모듈을 사용한다. 로그인·연결·해제에는 `/auth/microsoft/`와 `/api/auth/microsoft/` 경로 및 `microsoft_return_path`를 사용한다. 두 제공자의 계정은 같은 이름과 이메일, 사용자 식별자를 사용하더라도 병합하지 않는다.

### GitHub로 로그인하기

기존 로컬 계정에 GitHub.com 로그인을 선택적으로 연결할 수 있다. `github` 기능을 켜고 `Accounts::username().github(client_id, client_secret)` 또는 `Accounts::email().github(client_id, client_secret)`을 등록한다. 클라이언트 비밀값은 서버 설정에서 읽는다. GitHub OAuth 앱의 콜백 URL은 `App::origin`에 `/auth/github/callback/`을 붙인 정확한 주소다. `migrations make`와 `plan`에서 `github_login` 모듈 추가를 확인한 뒤 적용한다.

로그인 전용 OAuth 앱을 등록한다. Nuages가 추가 권한을 요청하지 않아도 다른 용도와 공유한 앱에는 종전에 허용한 권한이 포함될 수 있다. [GitHub 인가 코드 흐름](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps)

- **처음 연결할 때** 로컬 계정으로 로그인하고 `/auth/github/`에서 연결을 시작한다. GitHub가 확인한 계정을 화면에서 확인하고 현재 로컬 비밀번호를 제출한다. [인증된 사용자](https://docs.github.com/en/rest/users/users#get-the-authenticated-user)의 숫자 ID로만 연결하며, 표시 이름이나 이메일이 같아도 계정을 만들거나 합치지 않는다.
- **다음 로그인부터** 로그인 화면에서 GitHub를 선택한다. 인증 후 같은 브라우저에서 확인해야 새 세션을 발급한다. 직원 MFA가 켜진 직원은 로컬 비밀번호와 추가 인증으로만 로그인한다.
- **연결 해제**는 로그인한 사용자가 같은 설정 화면에서 현재 비밀번호로 확인한다. 연결과 해제 모두 기존 세션·복구 링크·API 토큰을 무효화한다. GitHub 측의 앱 승인 취소는 별도로 관리한다. 연결은 출처·클라이언트 ID·계정 테이블·로그인 방식별로 구분한다. 설정을 바꾸기만 하면 이전 연결은 남으므로, 영구 해제하려면 전환 전에 해제한다.

API 전용 앱도 브라우저 세션과 [일반 POST 보호](#브라우저-세션과-요청)를 사용한다. 아래 경로는 `/api/auth/github/` 기준이다.

1. `POST start/`에 `{"action":"login"}` 또는 `{"action":"link"}`를 보낸 뒤 `authorization_url`로 이동한다. 로그인은 익명 세션에서, 연결은 로그인한 세션에서 시작한다.
2. 콜백이 끝나면 `GET pending/` 또는 `.github_return_path("/client/continue/")`로 지정한 같은 출처의 화면으로 이동한다. 거절 시 `?denied=1`을 표시하고 다시 시작한다. 성공 시 `GET pending/`에서 `login`을 사용자에게 보여 주고 `action`과 `ticket`을 확인에 사용한다.
3. 사용자가 확인하면 `POST confirm/`에 `action`, `ticket`을 보내며 연결 시 `password`를 추가한다. 로그인은 200과 새 세션 정보를, 연결은 204를 반환한다. `POST unlink/`는 `password`를 받아 해제하고 204를 반환한다.

[공통 로그인 처리](../crates/nuages/src/auth/social/mod.rs)는 인증 제공자별로 같은 브라우저 세션에서 마지막으로 시작한 요청 한 건만 5분간 허용한다. [OAuth 클라이언트](https://docs.rs/oauth2/5.0.0/oauth2/)의 S256 PKCE를 사용한다. DB에 상태값의 해시와 임시 검증값을 보관하고 코드 교환 전에 검증값을 한 번만 소진한다. 접근 토큰은 프로필 조회에만 사용하고 보관하지 않는다. 콜백의 코드와 상태값이 프록시 로그에 남지 않게 쿼리를 제외한다. [로컬 제공자 검사](../crates/nuages/src/auth/github/tests.rs)는 실제 GitHub 계정이나 운영 콜백 등록 상태를 검증하지 않는다.

[GitHub 어댑터](../crates/nuages/src/auth/github/provider.rs)는 제공자가 발급자(`iss`)를 보내면 `https://github.com/login/oauth`인지 대조한다. GitHub는 [사용자용 ID 토큰을 발급하지 않으므로](https://docs.github.com/en/apps/github-authentication-discovery-endpoints) 매번 `/user`로 계정을 확인한다. 기존 `github_login` 이력과 숫자 ID 연결은 유지한다.

[제공자 통신](../crates/nuages/src/auth/social/transport.rs) 실패나 서버 장애는 `503 unavailable`로 응답한다. 원격 응답과 연결 오류 원문은 노출하지 않는다. 토큰과 프로필 요청은 자격 증명을 포함하므로 리디렉션을 따라가거나 코드를 자동 재전송하지 않는다. 제공자 응답을 기다리는 시간을 각 8초로 두고 예상 응답보다 지나치게 큰 문서를 전부 읽지 않도록 각 64 KiB까지만 처리한다. 인증을 다시 하려면 시작 단계부터 진행한다.

### 비밀번호와 시도 제한

새 비밀번호의 기본 최소 길이는 유니코드 스칼라 값 15개다. `min_password_chars`로 조정한다. 확인값은 저장하지 않고, 실패한 폼에는 사용자명만 다시 채운다. [비밀번호 처리](../crates/nuages/src/auth/password.rs)는 [RustCrypto Argon2](https://docs.rs/argon2/0.5.3/argon2/)로 무작위 솔트(salt)를 사용해 Argon2id v19 해시를 만든다. 기본 비용은 메모리 19 MiB, 반복 2회, 병렬도 1이다. 저장된 PHC 문자열의 알고리즘·형식·비용을 먼저 검사하고 지원하는 이전 설정은 로그인 성공 시 갱신한다. 임의의 외부 해시 가져오기는 지원하지 않는다. [OWASP 비밀번호 저장 지침](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html)

계산 중에는 DB 연결이나 쓰기 잠금을 유지하지 않는다. 기본 `password_capacity(2, 8)`은 같은 인증 서비스와 그 복제본에서 계산 2건, 추가 대기 8건을 허용한다. 포화되면 503을 반환한다. 실제 장비의 비용과 처리량은 배포 전에 측정해야 한다.

`attempt_limit(10, 300)`은 첫 시도부터 300초간 작업별로 10회를 허용한다. 로그인과 복구 요청은 각각 정규화한 로그인 식별자별로, 복구 확정은 형식에 맞는 토큰별로 센다. 같은 DB를 사용하는 프로세스가 횟수를 공유한다. 저장된 횟수와 DB 시각을 쓰기 트랜잭션에서 확인해 동시 요청에도 남은 횟수만 허용한다. 성공한 시도와 없는 계정도 포함한다. 제한을 넘으면 429와 남은 초를 나타내는 `Retry-After`를 보낸다. IP별 제한은 제공하지 않는다.

### 직원 다중 인증과 복구

앱에서 `nuages/mfa` 기능을 선택한 뒤 [직원용 인증기](../crates/nuages/src/auth/mfa.rs)를 등록한다. `key`는 해당 배포에서 만든 임의의 32바이트 키다. DB·소스·로그와 분리해 보관하고, 동일 사이트의 프로세스는 같은 키와 발급자 이름을 사용한다.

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

- `local_mailbox()`를 켠 테스트 앱은 `app.auth()?.take_mail()`로 메시지를 읽고 `mail.url()`로 실제 링크를 확인한다. CLI는 Unix에서 기본적으로 비공개 `.local/mail/`에 메시지를 쓴다. 파일과 링크는 비밀로 취급한다. 메일함은 개발·테스트 전용이며 외부 메일 공급자와 자동 보존 기간 관리는 없다.
- 기본 HTML 앱은 `/auth/password/reset/`에서 요청하고 `/auth/password/confirm/`에서 확인한다. GET은 유효한 링크의 폼을 연다. POST에서만 비밀번호를 바꾼다. DB에는 토큰 해시를 저장하며, 새 요청은 이전 링크를 대체한다. 기본 만료는 15분이고 `reset_lifetime`으로 조정한다. 한 링크를 동시에 제출해도 한 번만 성공한다.
- HTML 화면이 없는 앱은 명시적인 `reset_url`이 없으면 메일함과 `/api/auth/password/reset/`, `/api/auth/password/confirm/` 경로를 비활성화한다. OpenAPI에서도 두 경로를 뺀다. 별도 프런트엔드가 있으면 메일함과 함께 `reset_url`에 쿼리·프래그먼트 없는 같은 출처의 절대 경로나 HTTPS 주소를 지정한다. 로컬 개발용 HTTP도 허용한다. 주소 설정만으로 다른 출처에 API 접근 권한이 생기지는 않는다. 실제 활성 여부는 `app.auth()?.config().recovery_enabled()`로 확인한다.

## 게시판 권한과 감사

[Board 정책](../examples/board/src/articles.rs)은 직원 자격과 `board.publish` 권한을 구분한다. `cargo run -- manage staff <user> board.publish`는 기존 사용자에게 직원 자격과 `editors` 소속을 부여하고 **그룹 전체**에 게시 권한을 준다. 세 변경은 한 트랜잭션으로 처리한다.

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

fn restrict(&self, _: Option<&Actor>, mask: &mut FieldAccess<Self>) {
    if self.featured {
        mask.deny_update(Self::DESK);
    }
}
```

`hide`는 조회와 양쪽 입력을 막는다. `read_only`는 입력만 막고 `deny_create`와 `deny_update`는 해당 동작만 막는다. 행 정책은 사용자 정책을 완화할 수 없다. 요청 시점의 폼에는 허용한 입력만 표시한다. 제출 시에는 잠근 행과 최신 계정을 사용해 다시 검사한다. 읽기 전용 값을 다른 값과 섞어 보내도 전체 변경을 거부한다. 행별 권한은 요청마다 다르므로 OpenAPI의 필드 목록만으로 권한을 판단하지 않는다.

[자동 검색과 필터](../crates/nuages/tests/storage/field_access.rs)는 입력에 사용한 열이 해당 행에서 숨겨져 있으면 그 행을 결과에서 제외한다. 예를 들어 상태를 볼 수 없는 기사는 `front=true`와 `front=false` 어느 결과에도 나타나지 않는다. 검색어와 필터가 없으면 원래의 행 범위로 조회하고 공개 필드만 표시한다. 관리자 초안 건수도 표시할 수 있는 상태만 센다.

DB가 먼저 조직·업무 범위와 검색 조건을 적용한다. Rust의 `Policy::restrict`는 개별 행을 확인해야 하므로 [결과를 순서대로 읽어](../crates/nuages/src/data/query.rs) 허용된 행만 페이지 위치와 다음 페이지 판단에 사용한다. 깊은 검색 페이지와 관리자 초안 집계는 더 많은 후보 행을 읽을 수 있다. 일반 목록은 기존 DB 페이지 처리를 유지한다. 고정 정렬 열과 직접 작성한 서비스의 필터·집계는 앱이 대상 사용자에게 공개할 수 있는 값으로 선택한다.

## 서비스의 읽기와 쓰기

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
