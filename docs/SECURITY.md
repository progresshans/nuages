# Nuages 보안과 접근 권한

Board의 계정 서비스는 SQLite, PostgreSQL 17, MySQL 8.4 InnoDB에 같은 인증·권한 규칙을 적용한다. [연결·마이그레이션](DATABASES.md)과 [검증 범위](ROADMAP.md)는 엔진별로 확인한다. 운영 배포에 대한 보안 감사와 릴리스 검토는 아직 남아 있다.

**민감한 정보는 공개하지 않는다.** 공개 이슈·PR·CI 로그에 실제 비밀번호, 쿠키, 복구 링크, 인증 헤더, 개인 정보, DB 파일이나 취약점 악용에 필요한 세부 정보를 올리지 않는다. 테스트에는 격리한 계정과 데이터를 사용한다. 공개 릴리스의 지원 범위와 취약점 대응 절차는 [배포 검토](DELIVERY.md)에서 정할 후속 항목이다.

## 계정과 식별자

[Board의 설정](../examples/board/src/lib.rs)은 `Accounts::username().signup().password_confirmation().local_mailbox()`다. `Accounts::username()`만 등록하면 공개 가입은 꺼져 있다. 가입 성공 후 별도로 로그인한다. 공개 가입에 직원 자격이나 권한 필드가 섞이면 요청 전체를 거부한다. 가입 응답에는 문자열 `id`와 `username`만 보낸다.

- 기본 계정은 `User`와 `nuages_user`다. 첫 마이그레이션 전에 [계정 타입과 테이블](../crates/nuages/src/auth/model.rs)을 바꾸려면 앱의 `Member`에 `Entity`를 구현하고 `Accounts::username().user_model::<Member>()`를 등록한다. 작성자 관계도 `Ref<Member>`로 선언한다. `Actor::key_for::<Member>()`는 실제 등록한 Rust 타입에만 키를 반환한다.
- 앱에서 바꿀 수 있는 것은 타입과 테이블 이름이다. 양의 정수 키, 사용자명과 인증용 저장 구조는 공통이다. `Entity::COLUMNS`에는 `id`와 `username`만 선언하며 추가 프로필은 별도 관계로 둔다. 테이블 이름은 ASCII 식별자로 검증하고 예약된 이름을 거부한다. 값은 SQL 매개변수로 전달한다.
- 마이그레이션에는 실제 테이블과 외래키가 남는다. 같은 저장 정의를 가리키는 Rust 타입 이름은 이력에 넣지 않는다. 이미 설치한 계정 테이블을 바꾸는 자동 이전은 지원하지 않는다.
- 기본 사용자명은 양끝 공백을 제거한다. 사용자명과 확인한 이메일 주소는 ASCII 대소문자만 무시한다. 예를 들어 `Guest`와 `guest`는 같은 이름이고 `Ä`와 `ä`는 다르다. `identifier`로 정규화 함수를 바꿀 때는 첫 계정 생성 전에 정하고, 반복해도 결과가 같은 함수를 쓴다. 가입·로그인·복구·시도 제한이 같은 규칙을 사용한다.

SQLite는 기존 `NOCASE` 열을 유지한다. [PostgreSQL](../crates/nuages/src/auth/schema_postgres.sql)과 [MySQL](../crates/nuages/src/auth/schema_mysql.sql)에서는 사용자명·이메일의 원문을 보존하고, ASCII 대문자만 소문자로 바꾼 값의 SHA-256 조회 키에 고유 제약을 둔다. 긴 이름을 인덱스 길이에 맞추어 자르지 않는다. 사용자명 조회 시 찾은 원문도 다시 비교한다. 그룹명과 권한명은 대소문자를 구분한다. 직접 SQL로 계정 행을 바꾸면 조회 키와 세션 회수 규칙이 어긋날 수 있으므로 [계정 서비스](../crates/nuages/src/auth/accounts.rs)를 사용한다.

### 비밀번호와 시도 제한

새 비밀번호의 기본 최소 길이는 유니코드 스칼라 값 15개다. `min_password_chars`로 조정한다. 확인값은 저장하지 않고, 실패한 폼에는 사용자명만 다시 채운다. [비밀번호 처리](../crates/nuages/src/auth/password.rs)는 [RustCrypto Argon2](https://docs.rs/argon2/0.5.3/argon2/)로 무작위 솔트(salt)를 사용해 Argon2id v19 해시를 만든다. 기본 비용은 메모리 19 MiB, 반복 2회, 병렬도 1이다. 저장된 PHC 문자열의 알고리즘·형식·비용을 먼저 검사하고 지원하는 이전 설정은 로그인 성공 시 갱신한다. 임의의 외부 해시 가져오기는 지원하지 않는다. [OWASP 비밀번호 저장 지침](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html)

계산 중에는 DB 연결이나 쓰기 잠금을 유지하지 않는다. 기본 `password_capacity(2, 8)`은 같은 인증 서비스와 그 복제본에서 계산 2건, 추가 대기 8건을 허용한다. 포화되면 503을 반환한다. 실제 장비의 비용과 처리량은 배포 전에 측정해야 한다.

`attempt_limit(10, 300)`은 첫 시도부터 300초간 작업별로 10회를 허용한다. 로그인과 복구 요청은 각각 정규화한 사용자명별로, 복구 확정은 형식에 맞는 토큰별로 센다. 같은 DB를 사용하는 프로세스가 횟수를 공유한다. 저장된 횟수와 DB 시각을 쓰기 트랜잭션에서 확인해 동시 요청에도 남은 횟수만 허용한다. 성공한 시도와 없는 계정도 포함한다. 제한을 넘으면 429와 남은 초를 나타내는 `Retry-After`를 보낸다. IP별 제한은 제공하지 않는다.

## 브라우저 세션과 요청

[서버 세션](../crates/nuages/src/auth/session.rs)은 DB에 쿠키 원문 대신 조회·검증용 해시를 저장한다. 유휴 만료 기본값은 30분이고 절대 만료는 12시간이다. `session_lifetime`에 초 단위로 지정한다. HTTPS에서는 `__Host-nuages` 쿠키에 `Secure`, `HttpOnly`, `SameSite=Lax`, `Path=/`를 설정한다. 로컬 HTTP에서는 `nuages`라는 별도 쿠키를 사용한다.

1. HTML 폼이나 `GET /api/session/`으로 세션과 CSRF 값을 받는다. 로그인하면 이전 세션을 소비하고 새 쿠키와 CSRF 값을 발급한다. 잘못된 비밀번호, 없는 계정과 정지된 계정에는 같은 로그인 실패 코드를 반환한다. 없는 계정도 비밀번호 계산을 거친다.
2. [요청 처리기](../crates/nuages/src/web/dispatch.rs)는 설정한 호스트와 포트를 확인한다. 변경 요청에는 등록된 `Origin`과 유효한 세션이 필요하다. JSON API와 API 업로드는 `X-CSRF-Token`, HTML은 폼의 `csrf`를 확인한다. 가입·로그인·로그아웃·비밀번호 복구도 이 검사를 거친다. 누락되거나 만료된 세션으로 변경을 시도하면 새 익명 세션을 발급하지 않고 거부한다.
3. 로그아웃은 현재 기기의 세션만 종료한다. 계정 정지, 직원 자격·그룹 소속·복구 주소 변경, 비밀번호 재설정이나 `revoke_all`은 해당 계정의 세션과 복구 링크를 폐기한다. 그룹 권한 변경은 그 그룹의 모든 회원에게 적용한다. 권한을 새로 얻은 사람도 다시 로그인해야 한다.

SQLite는 쓰기 예약 후 권한을 다시 읽는다. PostgreSQL과 MySQL에서는 그룹 권한이나 소속을 바꿀 때 그룹부터 잠그고 영향받는 계정의 행을 잠근다. 게시판 쓰기는 트랜잭션에서 계정과 세션을 차례로 잠근 후 최신 권한을 읽는다. 비밀번호를 계산하는 동안 계정 상태나 권한이 바뀌면 로그인 직전 재검사에서 해당 시도를 거부한다. 같은 권한을 다시 부여해도 세션을 폐기하지 않는다.

기본 개발 주소는 `http://127.0.0.1:8000`이다. CLI의 `NUAGES_BIND`는 수신 주소이고 `NUAGES_ORIGIN`은 신뢰할 외부 주소다. HTTP 예외는 `localhost`, `127.0.0.1`, `[::1]`로 제한한다. 프록시를 사용할 때는 HTTPS 종료와 올바른 Host 전달을 별도로 구성한다. 전달 헤더를 자동 신뢰하거나 다른 출처의 쿠키 요청을 허용하는 CORS 설정을 만들지 않는다.

## 개발용 비밀번호 복구

`cargo run -- manage verify <user> <email>`은 **운영자가 주소 소유를 별도로 확인한 뒤** 기존 로컬 계정에 주소를 기록하는 명령이다. 명령 자체가 소유를 확인하거나 메일을 보내지는 않는다. 공개 복구 요청은 사용자명만 받는다. 계정이 없거나 정지됐거나 확인된 주소가 없어도 정상 요청의 응답은 동일하다. API는 204, HTML은 로그인 화면으로 303을 반환한다.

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

## 서비스의 읽기와 쓰기

`Context::command()`는 GET과 HEAD 요청에서 읽기 전용 트랜잭션을 연다. 세션과 현재 계정 상태, 권한과 만료를 DB에서 다시 확인한다. 조회·집계와 조직 선택은 가능하고, 쓰기·명시적인 행 잠금·성공 감사와 파일 연결은 거부한다. POST에서는 출처와 CSRF를 먼저 검사한 뒤 현재 주체를 잠그고 업무별 권한을 확인한다. 같은 초에 기존 세션 만료 시각이 이미 목표와 같다면 별도 UPDATE를 보내지 않는다. [세션 코드](../crates/nuages/src/auth/session.rs) · [실제 라우터 검사](../crates/nuages/tests/storage/tag_app.rs)

신뢰하는 CLI가 사용하는 `Application::transaction`과 `Application::command`는 별도 관리 경로다. 사용자 정의 뷰에서 임의의 외부 연결을 열거나 사용자가 보낸 키를 신뢰하는 계정 키로 넘기면 프레임워크의 요청별 검사 범위를 벗어난다.

## 조직과 주문

[Shop의 가입자 확인](../examples/shop/src/catalog.rs)은 요청의 조직 ID로 `cmd.scope(org)`를 선택한 후 세션 주체의 조직 가입 상태를 검사한다. 범위를 선택해도 회원 자격이 부여되지는 않는다. 상품은 활성 회원에게, 주문과 이미지는 해당 구매자에게만 보인다. 구매 시에는 `can_order`도 확인한다. 조직이나 회원 자격과 연결된 행을 읽을 수 없으면 404다.

- [저장 트랜잭션](../crates/nuages/src/data/transaction.rs)은 같은 범위를 조회, 관련 행의 존재, 집계, 쓰기와 삭제에 적용한다. 일반 관리 리소스에 조직 모델을 바로 연결할 수 없다. 명시적으로 주체와 조직을 확인한 서비스에서 처리한다.
- DB도 조직별 고유 키와 복합 외래키로 다른 조직의 행을 참조하지 못하게 한다. 이는 개별 DB 사용자의 행 수준 권한 설정과 구별된다. 직접 SQL을 실행할 수 있는 운영자와 관리 명령은 신뢰 경계 안에 있다.
- HTTP는 URL의 사용자 키로 주체를 바꾸지 않는다. `Context::command`가 쓰기 전에 세션을 다시 확인하고 앱은 조직별 회원 자격을 재확인한다. 로컬 `Application::command`에는 호스트 앱이 신뢰하는 계정 키만 넘긴다. `Application::audit`의 원본 이력을 일반 조회 API로 공개하지 않는다.
- 상품 구매의 권한과 승인 감사 정책은 예제 코드가 결정한다. 저장 전용 모델을 사용한 임의의 사용자 코드에 감사가 자동 적용되지는 않는다. [권한 경계 검사](../examples/shop/tests/commerce/isolation.rs)

## 로그와 남은 범위

서버가 만든 요청 ID를 `X-Request-ID`로 돌려준다. [CLI의 기본 로그](../crates/nuages/src/commands.rs)는 등록 경로 이름, 요청 ID, 상태, 소요 시간과 작업 오류 코드 등 허용한 항목만 기록한다. URL 원문·쿼리·본문·세션·CSRF·인증 헤더·DB 오류 원문을 요청 로그에 넣지 않는다. 별도 로거와 프록시의 접근 로그는 운영자가 따로 점검해야 한다. 응답에는 `private, no-store`와 `Referrer-Policy: strict-origin`을 적용한다. [OWASP 로그 제외 항목](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html#data-to-exclude)

현재 권한 경계는 앱이 등록한 리소스와 명령에 적용된다. 직접 실행한 SQL, 별도 작업자, 외부 저장소에는 자동으로 전파되지 않는다. 서비스 계정, UUID 계정, 외부 인증, 관리자 MFA와 운영 복구 자동화는 후속 범위다.

관련 검사는 [엔진별 계정 경합](../examples/board/tests/flows/portability/accounts.rs), [계정 API](../examples/board/tests/flows/accounts.rs), [HTML 폼과 관리자](../examples/board/tests/flows/html.rs), [행·필드 정책](../examples/board/tests/flows/policy.rs), [복구·권한 회수](../crates/nuages/src/auth/tests.rs)에서 확인할 수 있다.
