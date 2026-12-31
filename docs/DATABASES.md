# Nuages 데이터베이스와 마이그레이션

**SQLite, PostgreSQL, MySQL InnoDB 중 한 DB를 선택한다.** [기본 Board](../examples/board/src/lib.rs)는 SQLite 파일 `.local/nuages.sqlite3`로 시작한다. `migrations/`의 논리 이력을 모델과 함께 관리한다. 서버 연결 문자열이나 데이터 파일을 이력에 넣지 않는다. [설치와 변경](#5-마이그레이션) · [Tag 저장 예시](MODELS.md)

Apple Silicon Mac에서 SQLite와 [격리된 PostgreSQL 17·MySQL 8.4](LOCAL_DEVELOPMENT.md)로 동일한 [Board와 Tag](../examples/board/tests/flows/portability/mod.rs)를 실행했다. 이 결과는 해당 환경과 시나리오에 한정한다. 새 DB에 이력을 재생하면 구조가 만들어진다. 다른 엔진에 있는 기존 데이터를 자동으로 복제하지 않는다.

[기존 DB에서 모델과 읽기 연결 만들기](EXISTING_DATABASES.md) · [검증한 첫 이력 등록](EXISTING_DATABASES.md#기존-구조를-첫-이력으로-등록하기) · [분기와 병합](#이력-분기와-순서를-보존하는-병합) · [압축 설치](#빈-db에-압축-이력-적용하기)

## 1. 연결과 기능 선택

[`Project::start()`](../crates/nuages/src/app/runtime.rs)는 기존 DB와 이력을 점검한 뒤 앱을 시작한다. DB가 없거나 적용할 변경이 남아 있으면 중단한다. 파일 연결은 WAL, 외래키 검사와 잠금 대기 5초를 사용한다. 연결 풀의 기본 상한은 4개이며 `App::connections(n)`으로 바꾼다. 앱을 직접 실행한 경우 `app.close().await`로 풀을 닫는다.

[DB 선택](../crates/nuages/src/db/connection.rs)은 앱 단위다. `App::database_url`, 또는 `Database::from_url`을 거쳐 `App::database`에 전달한다. CLI의 `DATABASE_URL`은 명시된 경우 앱 설정보다 우선한다. `Project::database_path()`는 SQLite에서 파일 경로, 서버에서 `None`을 돌려준다. SQLx 연결 옵션과 풀은 앱 내부에서 관리한다.

- SQLite URL은 `sqlite:///absolute/path`와 선택적인 `?mode=rwc` 형태다. 파일을 만드는 단계는 `migrations apply`다.
- PostgreSQL은 `postgresql://` 또는 `postgres://`에 사용자·호스트·DB를 지정한다. 필요하면 `sslmode=verify-full&sslrootcert=...`을 붙인다.
- MySQL은 `mysql://`에 사용자·호스트·DB와 필요에 따라 `ssl-mode=VERIFY_IDENTITY&ssl-ca=...`를 지정한다. 문법은 `ANSI_QUOTES`, 트랜잭션은 InnoDB·READ COMMITTED, 문자 집합은 utf8mb4로 맞춘다.
- 서버는 신뢰 검증을 강제하고 연결마다 실제 TLS 세션인지 확인한다. 평문·검증 완화·중복 설정과 지원하지 않는 옵션은 거부한다. 서버의 기본 트랜잭션 격리 수준은 두 드라이버 모두 READ COMMITTED다. [읽기 전용 스냅샷](#p9-트랜잭션과-취소)은 해당 트랜잭션에만 다른 격리 수준을 적용한다. 서버 풀 대기 한도는 10초다.

| 사용 방식 | 목표 | 구현 경계 |
| --- | --- | --- |
| 개발용 기본 설치 | 별도 서버 없이 SQLite로 시작 | 새 프로젝트 생성 시 로컬 개발 설정에만 SQLite를 명시한다. |
| 단일 DB 배포 | 사용하는 드라이버와 필요한 기능만 빌드 | 선택하지 않은 DB의 네이티브 의존성을 강제하지 않는다. |
| 범용 배포 | 포함된 드라이버 중 시작 시 설정으로 하나 선택 | DB 종류와 주소가 맞지 않거나 드라이버가 빠졌으면 명확한 오류로 시작을 중단한다. |
| 여러 DB 동시 사용 | 현재 미지원. 실제 수요에 따라 결정 | 요청 도중 암묵적 전환 금지. DB 간 FK·JOIN·분산 커밋을 자동 제공하지 않는다. |

`sqlite`, `postgres`, `mysql` Cargo 기능으로 SQLx 드라이버를 선택한다. 앱에서 저장 전용 모델은 `Application::transaction`, 이력 적용은 `Project::migration_command`로 실행한다. SQLx 연결을 받는 실행 메서드는 크레이트 내부에 둔다. 웹에서 사용하는 모델은 [공통 쓰기 명령](../crates/nuages/src/resource/command.rs)으로 권한과 감사를 처리한다. 여러 드라이버를 빌드한 경우 내부 실행기에서 사용할 풀과 연결을 선택한다. 어댑터가 한 전역 타입 별칭을 서로 다르게 정의하면 기능 조합이 깨진다. 공통 인터페이스는 풀별로 구현하고 필요하면 시작 시 enum으로 선택한다. [Cargo의 기능 결합](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification)

앱은 논리적 연결 이름과 필요한 트랜잭션 수준을 전달한다. 설정에는 드라이버, 주소, TLS와 인증서, 풀 대기, 최대 연결, 연결 수명, 세션 초기화, 질의 시간 제한을 분리한다. 운영 설정이 누락되거나 연결이 실패하면 임의의 로컬 파일로 대체하지 않는다. 로그와 진단에서 URL 내부 비밀번호를 제거한다.

`App`이 풀의 시작과 종료를 맡는다. 서버형 DB의 원격 운영 연결은 TLS 기능을 빌드에 포함하고 신뢰 루트와 서버 주소를 확인한다. SQLx 기준으로 PostgreSQL은 `VerifyFull`, MySQL은 `VerifyIdentity`에 해당한다. 기능이나 신뢰 설정이 없을 때 평문으로 낮추지 않는다. 개발용 로컬 파일·소켓은 별도 설정으로 구분한다. [SQLx TLS](https://docs.rs/sqlx/0.9.1/sqlx/) · [PostgreSQL](https://www.postgresql.org/docs/16/libpq-ssl.html) · [MySQL](https://dev.mysql.com/doc/refman/9.7/en/using-encrypted-connections.html)

연결 경로를 도입하거나 인증 설정을 바꿀 때는 신규 앱 계정의 첫 연결을 포함한다. 성공 이후 재연결만 보면 인증 캐시가 설정 차이를 가릴 수 있다. 잘못된 인증서·주소 거부, 교체 뒤 복구는 운영 연결을 보장하기 전에 확인한다. [이전 실험의 범위](RESEARCH.md)

**한 연결의 수명**은 대여 → 세션 상태 확인 → 실행 → 결과 소비·취소 처리 → 원복 확인 → 반환 또는 폐기다. 연결에 붙인 사용자·조직·세션 설정이 다음 요청으로 넘어가지 않게 한다. 확인되지 않은 세션 상태를 성능을 위해 재사용하지 않는다. 풀 대기, 실제 실행과 스트림 소비의 제한 시간을 구분한다. 인메모리 SQLite는 연결 소멸로 상태가 달라질 수 있다. 재시작과 복구는 파일 DB에서도 본다. [SQLx 풀 취소](https://docs.rs/sqlx-core/0.9.1/sqlx_core/pool/struct.Pool.html)

## 2. 실행기와 DB 능력

현재 [쿼리 구현](../crates/nuages/src/data/query.rs)은 모델에서 식별자를 가져와 인용하고 값을 바인딩한다. SQLite·PostgreSQL에서는 `RETURNING`, MySQL에서는 같은 트랜잭션과 연결의 INSERT 결과 키 및 재조회로 저장한 행을 회수한다. 변경으로 기존 조회 범위를 벗어났다면 응답 직전 다시 허용 범위를 적용한다. [마이그레이션](../crates/nuages/src/data/migration/mod.rs)은 SQLite 3.38 이상과 연결의 외래키 검사 설정을 확인한다. `STRICT` 테이블은 3.37에서 도입됐고, 이력·계정·감사 시각에 쓰는 `unixepoch()`는 [3.38에서 추가됐다](https://www.sqlite.org/releaselog/3_38_0.html).

| 책임 | 입력 | 출력 |
| --- | --- | --- |
| 공통 계획 | 모델·타입·범위가 있는 쿼리 | 검증된 조건·투영·정렬·관계·연산 |
| 방언 컴파일러 | 계획과 서버 능력 | SQL, 순서가 있는 매개변수, 기대 결과 열과 변환 |
| 실행기 | 연결·트랜잭션·기한·컴파일 결과 | 행·변경 결과·공통 오류 |
| 스키마 편집기 | 버전이 있는 변경 작업과 현재 DB 상태 | 실행 단계·조건·잠금 영향·복구 방법 |

능력은 엔진 이름만으로 판정하지 않는다. 서버 버전, 저장 엔진, 문자셋·정렬, 확장과 연결 설정을 함께 본다. 상태는 **직접 지원**, **의미를 유지하는 대체 구현**, **지원 불가**로 나눈다. 대체 구현이 여러 쿼리를 쓰면 동시성·원자성·순서의 동일성을 입증해야 한다. 완전한 지원이 불가능하면 실행 전에 명시적 오류를 반환한다. 기능이 없다고 조건이나 제약을 생략하지 않는다.

| 사항 | PostgreSQL | MySQL InnoDB | SQLite |
| --- | --- | --- | --- |
| 자동 키 | identity, RETURNING | AUTO_INCREMENT와 단건 실행 결과의 생성 키 | 기본 정수 키는 INTEGER PRIMARY KEY AUTOINCREMENT. 지원되는 RETURNING 또는 같은 연결의 키 회수 |
| 쓰기 충돌 | 필요한 대상 행 잠금과 버전 조건 | 행·인덱스 잠금 영향 확인, 버전 조건 | 쓰기 예약이 필요한 경로에서 BEGIN IMMEDIATE, 버전 조건 |
| 세션 기본값 | 선택한 격리 수준과 시간대 확인 | READ COMMITTED를 공통 서버 기본 후보로 명시하고 실제 적용 확인. 기본값 차이를 문서화 | 외래키 검사·잠금 대기·등록 함수는 연결마다 설정. 파일 상태와 WAL은 별도 설정 |
| 문자열 길이 | 문자 길이 함수 | CHAR_LENGTH. LENGTH는 바이트 길이 | 텍스트 길이 함수. NUL과 멀티바이트의 엔진 차이 검사 |
| FK | 명시적 FK와 삭제 규칙 | 테이블 수준 FOREIGN KEY 사용 후 카탈로그 확인 | 연결별 FK 검사 활성화와 재작성 후 검증 |
| DDL | 트랜잭션 가능 연산과 외부 수행 연산을 구분 | 단계별 암묵적 커밋을 전제로 복구 계획 수립 | 지정한 열 변경은 트랜잭션에서 테이블을 재작성하고 검증 |

MySQL 8.4는 컬럼에 붙인 `REFERENCES`를 무시할 수 있고, 9.7은 해당 제약을 생성한다. 따라서 문장이 성공했다는 사실 대신 카탈로그와 실제 잘못된 참조의 거부를 본다. [MySQL 8.4](https://dev.mysql.com/doc/refman/8.4/en/ansi-diff-foreign-keys.html) · [MySQL 9.7](https://dev.mysql.com/doc/refman/9.7/en/ansi-diff-foreign-keys.html) · [SQLite 트랜잭션](https://sqlite.org/lang_transaction.html)

### 객체와 키의 수명

공개 URL, 외부 참조, 권한, 감사에 쓰인 키는 다른 객체에 재발급하지 않는다. 번호에 빈 구간은 허용한다. 연속적인 업무 번호가 필요하면 별도 필드와 정책으로 관리한다. 버전은 **같은 객체**에 대한 동시 수정을 막는 장치다. 삭제한 객체의 번호를 새 객체가 받아 같은 소유자·초기 버전까지 일치하면 버전 조건만으로 보호할 수 없다.

- SQLite 기본 정수 키는 `AUTOINCREMENT`의 추가 비용을 수용한다. 테이블을 다시 만들 때는 남은 행의 최대 ID보다 과거 최대 발급 번호가 더 클 수 있다. 행이 하나도 남지 않은 경우도 포함해 발급 이력과 실제 다음 키를 확인한다. [SQLite 발급 규칙](https://sqlite.org/autoinc.html)
- 명시적인 키 가져오기, 백업 복원과 DB 전환에서는 시퀀스·다음 발급값과 과거 외부 참조를 대조한다. 첫 신규 INSERT와 이전 요청을 함께 점검한다. 이전 참조가 유효한데 발급 이력을 복원할 수 없으면 영구 외부 ID 또는 생성 세대를 구분하는 방법을 선택한 뒤 전환한다.
- PostgreSQL이나 MySQL에서 자동 키를 받는 방식이 다르더라도 약속하는 객체 수명은 같다. 기존 DB를 직접 조작하는 사용자의 임의 초기화까지 프레임워크가 자동으로 보장하지 않는다.

## 3. 이식 가능한 값의 계약

기본 [저장 타입](../crates/nuages/src/data/types.rs)은 양의 64비트 정수 키와 참조, 문자열, 불리언, 일반 정수 `i64`, 버전과 일반 필드의 NULL을 다룬다. `i64`는 JSON에서 부호가 있는 십진 문자열로 전달한다. [더 좁은 정수](MODEL_FIELDS.md#정수의-범위와-저장-열)와 유한한 `f64`는 JSON 숫자다. `Binary`는 소문자 16진 문자열이다. 정수 키는 JSON에서 십진 문자열이고 `Revision`은 1부터 `2^53 - 1`까지의 정수다. 문자열은 NUL을 허용하지 않으며 `max_len`은 유니코드 스칼라 값의 개수다. 날짜·시각, 고정 소수점, JSON 문서도 저장한다. UUID 키와 참조는 하이픈이 있는 소문자 문자열이다.

| 값 | 기본 의미 | 구현 검토 |
| --- | --- | --- |
| 키 | 양의 정수 기본, UUID 선택. ID는 JSON 문자열 | 키를 범용 정수로 변환해 서로 다른 모델에 넣지 않는다. [JSON 숫자의 상호 운용 범위](https://www.rfc-editor.org/rfc/rfc8259.html#section-6)를 고려한다. |
| 버전 | 선택 기능. 게시판은 생성 시 1, 성공한 변경마다 1 증가 | 범위 초과를 진단한다. JSON 숫자의 안전 범위를 넘는 버전을 지원하기 전에는 문자열 또는 불투명 토큰의 전환을 정한다. |
| 시각·날짜 | 절대 시각은 UTC, 표시 시간대는 요청 문맥. 날짜와 지역 시각은 별도 타입 | 지원 정밀도, 일광 절약의 모호한 시각과 존재하지 않는 시각, 서버 기본값을 확인한다. |
| 금액 | 통화·소수 자릿수·반올림을 선언한다. JSON은 정밀도 보존 문자열 | PostgreSQL numeric·MySQL decimal·SQLite 정수 최소 단위 같은 저장 방법이 같은 범위와 값을 보장할 때만 공통 지원한다. |
| 문자열 | 원문 보존. 문자 길이와 바이트 상한은 별도 계약 | 글자 수는 기본적으로 Unicode scalar 단위. grapheme 기반 UI 제한은 명시적 확장이다. NUL을 저장할 수 없는 공통 텍스트 경로는 사전에 진단한다. |
| 빈 값 | 누락·NULL·JSON null·빈 문자열·서버 기본값은 각각 다른 상태 | 읽기와 쓰기에서 누락 정보를 임의로 없애지 않는다. |
| 정렬 | 순서가 필요한 API는 NULL 위치와 유일한 보조 키를 명시 | 기본 페이지는 NULL을 뒤에 두고 동률은 기본 키로 결정한다. 미지원 문법은 CASE 등 의미가 같은 SQL로 보완한다. |
| JSON | 공통 문서 읽기·쓰기와 [경로별 조건과 변경](MODELS.md#json-경로와-부분-수정)을 제공한다. | 숫자 표현을 보존한 전체 문서와 DB가 추출하는 값의 지원 범위는 [별도로 확인](#json-문서와-없는-값)한다. |
| 고유성 | 이름이 있는 제약과 명시적인 동등성 기준 사용 | NULL 고유성·대소문자·조직별 복합 키를 확인한다. DB의 기본 collation에 계정 식별 의미를 맡기지 않는다. |

저장 직전 값이 누락됐을 때 앱 기본값과 DB 기본값 중 누가 채우는지 선언한다. 시간은 DB 왕복 정밀도, 금액은 통화·반올림 시점과 곱셈·합계의 최대 범위를 확인한다. 최소 단위 정수로 저장하더라도 계산 도중 근삿값으로 바꾸지 않는다.

### P7 타입별 왕복과 호환

아래 표는 타입별 목표다. [정수 키](../crates/nuages/src/data/types.rs)는 양의 `i64`를 담고 [모델 필드](../crates/nuages/src/data/mod.rs)는 정해진 종류를 갖는다. JSON 요청을 받는 것과 JSON 문서를 열 하나에 저장하는 것은 별개다.

| 값 | 모델에서 결정할 의미 | 저장하고 다시 읽을 때 확인할 일 |
| --- | --- | --- |
| UUID 키와 참조 | 모델마다 키 종류와 발급 주체를 선택하고 외부 표기를 일관되게 정한다. | 같은 키가 FK, 동적 경로, OpenAPI, 감사·첨부·작업에서 손실 없이 이어진다. 정수 ID를 임의로 바꾸지 않는다. |
| 일시·날짜·현지 시각 | 실제 순간은 UTC로 비교한다. 현지 일정은 날짜·시각과 필요한 시간대 식별자를 별도로 보존한다. | 지원하는 소수 초 정밀도, 시간대 변환, 모호하거나 없는 현지 시각의 처리, 날짜 전용 값의 보존을 확인한다. |
| Decimal과 금액 | 정밀도·소수 자릿수·반올림 시점과 통화를 지정한다. 외부 표현은 십진 문자열이다. | 근삿값을 거치지 않고 입력·곱셈·합계·비교를 수행한다. 세 엔진에서 보장할 수 없는 범위는 진단한다. [Shop](../examples/shop/src/orders.rs)의 최소 단위 정수와 기존 영수증은 유지한다. |
| JSON 문서 | 열의 누락, SQL NULL, JSON null과 빈 문서를 구분한다. | 중첩 키 중복과 숫자 정밀도, 다시 읽었을 때의 값과 오류를 확인한다. 경로 연산·인덱스는 지원하는 DB에서만 노출한다. |

한 타입을 추가할 때 Rust 필드·설명자와 새 이력 형식의 해석을 먼저 합의한다. 드라이버별 바인딩·읽기·DDL과 폼·API 변환은 같은 예시 값을 사용해 병렬 개발한다. 새 타입을 선택하지 않은 모델의 과거 이력과 지문은 유지한다. 모델 키 변경은 관계·세션·감사·파일의 이전 계획이 준비된 경우에만 수행한다.

#### UUID 키와 기존 정수 앱

[예약과 티켓](../examples/agenda/src/reservations.rs)에서 `Reservation.id`는 `UuidKey<Self>`, `Ticket.reservation`은 `UuidRef<Reservation>`, `Reservation.performance`는 `Ref<Performance>`다. 기본 키와 참조 열에는 동일한 키를 기록한다. DB마다 형식과 비교 조건을 명시한 문자열 열을 사용한다. 예를 들어 `2434186b-d468-47a6-b9cd-ef162a918a98`은 모델, URL, JSON, 폼과 로그에서 같은 값이다. 하이픈 없는 형식·대문자·다른 종류의 키는 받지 않는다.

[키 구현](../crates/nuages/src/data/identity.rs)은 새 UUID를 OS 난수로 발급한다. 호출자가 저장할 모델의 ID를 직접 덮어쓰는 요청은 받지 않는다. 기존 정수 키의 생성과 참조는 유지된다. 정수 키와 UUID 키는 모델마다 선택한다. 기존 기본 키를 일괄 변환하지 않는다. 계정은 기본으로 정수 키를 쓰며 [공개 계정 키를 UUID로 전환](#공개-계정-키를-uuid로-전환하기)할 수 있다.

정수 앱의 감사·알림·첨부 테이블은 그대로 둔다. UUID 모델과 해당 기능을 함께 쓰는 앱에는 [매핑 테이블](../crates/nuages/src/effects/target.rs)을 추가한다. UUID 대상에만 양의 일련번호를 발급하고 기존 효과 테이블에는 그 번호의 음수를 기록한다. 기존 양수 키와 구별되고 UUID를 잘라내지 않는다. 업무 테이블 자체에는 UUID가 저장된다. 매핑을 같은 쓰기 트랜잭션에서 등록하고, 삭제 후에도 감사와 알림 복원을 위해 보관한다. 백업과 복구에 `nuages_uuid_target`을 포함한다. UUID를 비밀이나 접근 권한으로 취급하지 않는다.

일반 조회와 리소스에는 타입이 지정된 키를 넘긴다. 정책을 적용한 운영 도구에서는 `app.audit_key("agenda.reservations", reservation.id).await?`로 원래 키를 사용한다. 기존 `audit(resource, id)`는 양의 정수만 받는다. UUID 기본 키 테이블도 새 설치, 일반 선택 열 추가, [명시적 일반 열 변경](../crates/nuages/src/data/migration/uuid_tests/edits.rs), 인덱스와 모델 단위 고유 제약의 변경·역적용을 지원한다. 기존 행이나 참조의 키는 교체하지 않는다.

#### 복합 기본 키와 데이터 보존

[`primary_key(warehouse, bin)`](MODELS.md#여러-열을-기본-키로-쓰는-저장-모델)은 SQLite·PostgreSQL·MySQL에서 같은 순서의 `PRIMARY KEY (warehouse, bin)` 제약을 만든다. 별도 `id`를 발급하지 않는다. 기존 단일 키 모델의 이력에는 새 기본 키 목록을 쓰지 않으므로 이미 적용한 파일과 지문을 유지한다. `constraint_plan`과 `verified_constraints`의 `primary_columns`는 열 이름을 물리 키 순서대로 제공한다. 실제 설치 상태는 후자에서 확인한다.

기본 키는 서로 다른 필수 열 두 개 이상으로 구성한다. 키는 값이 자동으로 바뀌지 않는 타입을 선택하고 MySQL의 문자열 키에는 전체 길이가 InnoDB 색인에 맞는 `max_len`을 지정한다. [변경 검사](../crates/nuages/tests/storage/query_flow/composite.rs)는 기존 행에 선택 열을 추가하고 재시작한 뒤 같은 키가 여전히 같은 행을 가리키는지 확인한다. 키 구성·순서나 키 열 정의를 바꾸는 작업은 일반 열 추가로 추정하지 않는다. 새 테이블에 복사하고 대조한 다음 호출자를 이전한다.

키 구성 열의 [설명 또는 보조 인덱스 위치](MODEL_FIELDS.md)는 키 정의와 분리해서 비교한다. 예를 들어 `warehouse` 열에 단일 인덱스를 추가할 때 `db_tablespace`를 정하고 이후 위치를 바꿀 수 있다. 엔진별 지원 조건을 따르며, 주석이나 위치를 바꿀 때 열의 길이 또는 키 순서까지 변경하면 이력 생성을 거절한다. [기존 선반을 유지하는 검사](../crates/nuages/src/data/migration/metadata.rs)

복합 기본 키가 있는 모델에서 일반 모델을 가리키는 참조를 둘 수 있다. 반대로 하나의 `Ref<T>`나 `UuidRef<T>`로 복합 기본 키를 가리킬 수 없다. 기존 단일 `ObjectId`를 입력받는 이력 행 처리, 기준점 등록, 중단 후 이어 쓰는 데이터 이전과 삭제 영향 추적에는 이 모델을 사용하지 않는다.

#### 날짜와 시각

[공연 시간표](../examples/agenda/src/performances.rs)의 `day: Date`는 0001-01-01부터 9999-12-31까지의 날짜다. `doors_at: LocalTime`은 시간대가 없는 시각이다. `17:50`, `17:50:00`과 소수 초를 1~6자리로 입력할 수 있다. `starts_at: Option<UtcDateTime>`에는 초와 UTC 오프셋이 필요하다. `2028-02-29T18:30:00.123456+09:00`을 저장하면 `2028-02-29T09:30:00.123456Z`로 읽힌다. 윤초, 7자리 이상 소수 초와 범위를 벗어난 날짜는 거부한다. 잘못된 값은 폼과 JSON에서 해당 필드 오류로 돌려준다.

`UtcDateTime::from_local(day, time, "America/New_York")?`는 [Jiff와 함께 고정한 IANA 규칙](../crates/nuages/src/data/calendar.rs)을 사용한다. 존재하지 않는 시각은 `nonexistent_local_time`, 두 번 나타나는 시각은 `ambiguous_local_time` 오류다. 이런 경우 호출자가 오프셋을 명시한 순간을 제공해야 한다. 반대로 `instant.to_local("Asia/Seoul")?`은 현지 날짜와 시각을 돌려준다. 원래 지역과 현지 일정이 중요한 앱은 시간대 이름도 보관한다.

세 엔진에서 날짜는 1970-01-01 기준 일수, 현지 시각은 자정 기준 마이크로초, 순간은 UTC 1970-01-01 기준 마이크로초로 저장한다. 정수 범위 제약과 같은 디코더를 사용한다. DB 세션 시간대에 의존하지 않는다. 시간대 규칙이 바뀌면 앱이 의존성과 내장 규칙을 갱신해야 한다.

#### 고정 소수점과 통화

[WideDecimal](MODEL_FIELDS.md#38자리까지의-고정소수점)은 38자리까지 필요할 때 쓰는 별도 타입이다. 기존 정수 저장 열은 그대로 둔다. 서버에서 직접 읽을 금액은 [네이티브 저장](NATIVE_STORAGE.md)과 [기존 DECIMAL 열 연결](EXISTING_DATABASES.md#서버-db의-네이티브-열-읽기)을 구분한다. 아래 계산·반올림과 SQL 합계는 기존 `Decimal`의 동작이다.

MySQL의 일반 `WideDecimal` 열은 순서가 보존되는 고정 폭 숫자 문자열을 사용한다. [중단된 열 이름 변경](../crates/nuages/src/data/migration/server/mysql.rs)을 재개할 때는 저장 타입과 범위 제약을 확인한다. `CHECK_CLAUSE`의 따옴표 표기는 DB에서 확인한 두 표현을 대조한다. MySQL의 네이티브 `DECIMAL`은 타입 자체가 자릿수를 정하므로 이 문자열용 제약을 요구하지 않는다.

[Decimal<P, S>](../crates/nuages/src/data/decimal.rs)는 전체 P자리 가운데 소수 S자리를 저장한다. 세 엔진에서 부호 있는 64비트 정수에 모든 값을 정확히 담으려면 전체 18자리까지 가능하다. 19자리 일부만 지원하면 같은 선언에서 값에 따라 정수 범위를 벗어난다. `1 ≤ P ≤ 18`과 `0 ≤ S ≤ P`를 벗어난 모델은 이력 생성 전에 진단한다. 통화와 단위는 앱이 정한다. Agenda의 `fee_usd: Option<Decimal<18, 2>>`는 티켓 한 장의 USD 추가 요금 또는 할인이다. [Shop](../examples/shop/src/orders.rs)은 기존 정수 단위를 유지한다.

폼과 JSON은 `"12.3"`을 받아 `"12.30"`으로 돌려준다. 부호 없는 0, 음수와 양수를 지원하며 부동 소수점 입력, 지수 표기, 앞자리 0, `-0`, 초과 소수 자리는 거부한다. `from_scaled(1230)`의 단위는 위 예에서 센트다. 크기순 정렬과 동등 조건은 저장 정수에 적용된다.

`checked_mul_int`는 수량을 곱한다. `checked_mul`은 정밀도 손실이 있으면 실패한다. 반올림할 때만 `checked_mul_rounded(rate, Rounding::HalfEven)` 또는 `HalfAwayFromZero`를 직접 선택한다. `checked_sum`은 같은 단위의 값을 앱에서 128비트 정수로 합산한 뒤 결과 범위를 검사한다. 여러 통화를 합치려면 앱이 먼저 환산해야 한다. DB에서 그룹별로 합산할 때는 [그룹 집계](MODELS.md#그룹-집계)를 사용한다.

#### JSON 문서와 없는 값

[JsonDocument](../crates/nuages/src/data/document.rs)는 객체·배열·문자열·숫자·불리언·`null`을 저장한다. `text.parse::<JsonDocument>()?`는 이스케이프를 풀고 중첩된 객체까지 중복 이름을 거부한다. `from_value`는 이미 파싱한 값을 받는다. 이전 도구가 제거한 중복과 반올림한 숫자는 복구할 수 없다. `as_value`와 `into_value`로 값을 꺼낸다. 숫자를 `f64`로 바꾸지 않고 보존한다. 공백·키 순서·지수 표기의 원문까지 보존하지는 않는다.

필수 `JsonDocument` 필드는 JSON 값을 그대로 받는다. JSON `null`도 문서다. [Agenda의 좌석 배치](../examples/agenda/src/performances.rs)처럼 `Option<JsonDocument>`인 필드에서는 다음 형식을 쓴다. 요청·응답의 모양이 같다.

| PATCH 본문 일부 | 폼 입력 | 저장되는 값 |
| --- | --- | --- |
| 필드 생략 | 해당 입력 생략 | 기존 값 유지 |
| `"seating":null` | 빈 입력 | SQL NULL |
| `"seating":{"value":null}` | `null` | JSON null |
| `"seating":{"value":{}}` | `{}` | 빈 객체 |
| `"seating":{"value":{"row":"A"}}` | `{"row":"A"}` | 한 개의 키를 담은 객체 |

임의 문서 자체가 `{"value":...}`여도 안쪽 문서는 변하지 않는다. [공통 디코더](../crates/nuages/src/input.rs)는 기존 serde_json 재귀 한계에 맞춰 한 입력에 최대 127단계의 배열·객체를 받는다. HTTP 요청은 바깥 객체도 센다. 일반 서비스가 예약된 serde_json 내부 키를 데이터로 써야 할 때는 `ctx.input_document()?`를 사용한다. `ctx.input::<T>()`는 역직렬화 중 객체가 다른 값으로 바뀌는 것을 막기 위해 `$serde_json::private::Number`와 `$serde_json::private::RawValue` 키가 들어간 입력을 거부한다.

세 엔진에서 검증된 텍스트를 기록하며, 기본 JSON 타입이 원래 숫자를 변환하는 일을 피한다. 프레임워크는 쓰기와 DB에서 읽을 때 문서를 검사한다. 외부 SQL이 직접 쓴 잘못된 JSON은 읽을 때 저장 오류다. `is_null()`은 SQL NULL만 선택한다. [경로 조회](MODELS.md#json-경로와-부분-수정)는 같은 문서 안에서 값의 종류, 문자열, 불리언과 정수를 꺼내 조건·결과로 쓴다. 문서 전체의 동등 비교·정렬·그룹화, 고유 제약과 JSON 전용 인덱스는 지원하지 않는다.

- SQL 경로의 이름과 인덱스는 바인딩한다. 따옴표(`"`), 역슬래시와 제어 문자를 포함한 키는 SQL 경로에서 명시적으로 거부한다. 마침표와 `*`는 키의 일부로 처리한다. PostgreSQL의 배열 인덱스는 양의 방향으로 `i32::MAX`까지 허용한다. [엔진별 구현](../crates/nuages/src/data/query/change/json_path.rs)
- [PostgreSQL이 SQL 텍스트로 표현하지 못하는 NUL](https://www.postgresql.org/docs/current/datatype-json.html)이 포함된 문자열을 `text()`로 읽으면 세 엔진 모두 SQL NULL을 반환한다. 문서의 다른 키와 리터럴 역슬래시 문자열은 읽을 수 있다. 추출 문자열은 일반 텍스트 열처럼 이진 순서를 사용한다. [MySQL](https://dev.mysql.com/doc/refman/8.4/en/json.html)의 네이티브 JSON 파서 범위를 넘는 숫자·중첩은 SQL 조회가 실패할 수 있다. DB 파서가 표현할 수 없는 값은 읽어 온 `JsonDocument`에 `get_path`나 `patch`를 적용한다.
- [부분 수정](../crates/nuages/src/data/document/edit.rs)은 한 행을 잠그고 그 문서를 읽어 원하는 위치를 바꾼다. DB의 JSON 재직렬화로 다른 값이 달라지는 일을 피한다. `patch_json`은 전체 문서를 전송하므로 대량 경로 수정이나 서버 내부에서 일부 바이트만 쓰는 API로 간주하지 않는다.

### PostgreSQL 배열과 구간

[`PgArray`와 `PgRange`](MODEL_FIELDS.md#postgresql-전용-배열과-구간)는 선언한 PostgreSQL 타입을 마이그레이션 이력에 남긴다. 별도로 `#[column(native)]`를 적을 필요가 없다. SQLite·MySQL에서는 지원되지 않는 구성을 앱 조립 단계에서 거절한다. 과거에 해당 열이 있다가 사라진 이력도 다른 엔진에서 그대로 적용할 수 없다.

- 배열은 시작 첨자가 1인 1차원 배열과 빈 배열을 지원한다. 개별 원소의 NULL과 문자열 내부 NUL은 허용하지 않는다. 구간은 PostgreSQL에서 표준화하는 이산 구간이다. 날짜는 기존 `Date`가 표현할 수 있는 범위에 둔다. [배열](https://www.postgresql.org/docs/17/arrays.html) · [구간](https://www.postgresql.org/docs/17/rangetypes.html)
- [SQL 경계](../crates/nuages/src/data/postgres.rs)는 값 매개변수 하나를 SQLx로 보내고 PostgreSQL에서 실제 열 타입으로 변환한다. 배열 입력 순서를 유지하며 검색 연산자의 왼쪽에는 원래 열을 둔다. [배열 연산자](https://www.postgresql.org/docs/17/functions-array.html) · [구간 연산자](https://www.postgresql.org/docs/17/functions-range.html)
- 일반 키와 같은 조회·저장, 상수 대입, 동등 비교, 포함과 겹침 조건을 제공한다. 컬렉션을 직접 변경하는 행 계산식, 커서 정렬 열, 자동 목록 필터는 지원하지 않는다. 요청에서 받은 검색값은 [Agenda](../examples/agenda/src/venues.rs)처럼 허용할 타입과 조건을 명시한 뷰에 연결한다.
- [기본 검사와 서버 검사](../crates/nuages/tests/storage/query_flow/pg_collections.rs)는 엔진 거절과 실제 PostgreSQL에서의 구버전 행 보존, NULL·빈 값·날짜 끝점, 관계와 열 선택, 기존 테이블 초안과 읽기를 구분한다. 실제 데이터 검사는 `./db verify pg --queries --types`에서 실행한다.

### 검색과 문자열 확장

`Tag.name`은 입력 문자열을 보존하고 대소문자·악센트·후행 공백을 구별한다. SQLite에서 `COLLATE BINARY`를 지정해 고유성 제약과 동등 비교에 같은 기준을 쓴다. 계정 로그인 키와 사용자가 보는 정렬은 용도별로 선택한다. 엔진 기본값에 의존할 때의 차이는 [비교 결과](RESEARCH.md)를 참고한다.

`contains`는 SQLite `instr`, PostgreSQL `strpos`, MySQL 바이너리 비교로 대소문자를 구별해 부분 문자열을 찾는다. PostgreSQL의 문자열 비교는 `C`, MySQL의 비교는 `utf8mb4_0900_bin`을 사용한다. MySQL의 단일 고유 텍스트 열은 3,072바이트 인덱스에 전체 키를 저장할 수 있도록 `max_len`을 최대 768자로 지정해야 한다. 길이를 알 수 없거나 초과하면 DDL 계획에서 진단한다. `%`와 `_`도 문자 그대로 검색한다. `icontains`는 세 DB에서 ASCII A–Z만 소문자와 같게 비교하며 나머지 문자는 그대로 비교한다. `CAFé`와 `café`가 일치하고 `CAFÉ`와 `café`는 구별된다. SQLite 내장 lower, PostgreSQL C 정렬 규칙과 MySQL 바이너리 치환을 사용한다. 기본 DB 검색과 여러 DB에서 동일한 결과가 필요한 검색을 구분해 공개한다. 후자는 정규화 방식·Unicode 버전·대소문자 처리·악센트 보존·인덱스를 명시한 비교 키를 사용할 수 있다. 검색 키는 원문을 덮어쓰지 않는다. 알고리즘을 바꿀 때 중복 충돌 검사, 키 재생성과 이전 버전 호환을 계획한다. [Unicode 정규화](https://www.unicode.org/reports/tr15/) · [검증한 검색 차이](RESEARCH.md)

반복이나 채움처럼 작은 입력에서 큰 결과가 나오는 함수는 필요한 산술 오버플로·할당 전 검사를 유지한다. UTF-8 전체에 임의의 1 MiB 상한을 부여하지 않는다. 엔진이 지원하지 않는 함수는 연결별 등록 또는 동등한 SQL 구현을 평가한다. 중간 결과 상한을 약속한다면 DB·쿼리 문맥·행·중간 결과 중 적용 범위를 명시한다. 정책 결정은 [기본값 원칙](DECISIONS.md)을 따른다.

## 4. 저장과 실패

[저장 전용 모델](../crates/nuages/tests/storage/tag_app.rs)의 `app.transaction().await?`는 연결 한 개에서 트랜잭션을 연다. SQLite는 `BEGIN IMMEDIATE`로 쓰기를 예약한다. 서버 DB의 게시글 변경은 권한 검사 전에 대상 행을 `FOR UPDATE`로 잠근다. 조회·수정·삭제를 같은 트랜잭션에 묶고 모두 성공하면 `tx.commit().await?`를 호출한다. `tx.rollback().await?`로 명시적으로 되돌릴 수 있고, 커밋 전에 `?`로 함수를 빠져나가 트랜잭션이 해제돼도 롤백된다. 커밋 결과가 불명확하면 `Error::CommitUnknown`을 반환하며 변경을 자동 재실행하지 않는다.

[게시판 변경 명령](../crates/nuages/src/resource/command.rs)은 쓰기 예약 후 현재 계정과 행 범위, 권한, 기대 버전을 확인한다. 글 변경과 필수 감사, 선택한 알림의 전달 대기 기록까지 함께 커밋한다. [Shop](../examples/shop/src/orders.rs)은 명시적 명령에서 재고·주문·감사를 묶는다.

### P9 트랜잭션과 취소

[여러 조회를 같은 시점으로 고정하기](../crates/nuages/tests/storage/snapshot.rs)는 `let mut cmd = ctx.snapshot().await?;`로 시작한다. 명령은 동일한 연결에서 세션과 권한을 다시 읽는다. 이 명령으로 잔여석을 읽은 뒤 다른 요청이 입장을 확정해도 같은 명령의 입장 인원 집계는 처음 기준과 일치한다. `cmd.commit().await?` 또는 `cmd.rollback().await?`로 읽기를 마치고 이후 요청은 새 시점을 사용한다.

- 로컬 저장 서비스는 `app.snapshot().await?`로 읽기 전용 트랜잭션을 얻는다. 두 API 모두 `snapshot_with(&deadline)`으로 기한을 지정할 수 있다. 쓰기, 행 잠금, 감사, 첨부와 커밋 후 콜백 등록을 허용하지 않는다. 조직 선택과 업무 권한 확인은 그대로 필요하다.
- PostgreSQL과 MySQL은 이 트랜잭션에만 읽기 전용 REPEATABLE READ를 사용한다. SQLite는 WAL의 읽기 시점을 고정한다. 일반 서버 명령의 READ COMMITTED는 유지한다. 요청 도중 철회된 권한은 새 시점에서 확인하므로 스냅샷을 오래 열어 두거나 여러 요청에 걸쳐 공유하지 않는다. 파일·외부 서비스·다음 페이지 요청은 같은 시점에 포함되지 않는다.

[중첩 저장점](../crates/nuages/src/data/transaction/savepoint.rs)은 `Transaction`과 인증된 `Command`에서 같은 연결과 권한·조직 범위를 유지한다. 하위 작업이 `Ok`를 반환하면 저장점을 해제한다. `Err`이면 저장점까지 복원하고 하위 변경, 감사, 발송 대기 이벤트, 등록한 콜백과 첨부를 함께 취소한다. [저장점과 알림 검사](../crates/nuages/tests/storage/nested.rs)

```rust
let result = cmd.savepoint(async |inner| {
    inner.record(seat.id, "reserved", &["code"], 1, true).await?;
    inner.after_commit(move || invalidate_cache())?;
    Ok(())
}).await;
match result {
    Ok(()) => {}
    Err(Error::Duplicate) => { /* 이 예약만 취소하고 기존 작업을 계속한다. */ }
    Err(error) => return Err(error),
}
cmd.commit().await?;
```

`after_commit`은 최상위 쓰기 커밋을 확인하고 연결을 반납한 뒤 등록 순서대로 동기 실행한다. 외부 롤백이나 커밋 결과 불명에는 실행하지 않는다. 짧은 로컬 작업에 적합하다. 프로세스 종료 후에도 처리해야 하는 작업은 트랜잭션에서 발송 대기 이벤트로 남긴다. 콜백이 패닉으로 종료해도 unwind 빌드에서는 뒤의 콜백을 계속한다.

명시적인 오류 반환과 저장점 실행 도중의 취소는 다르다. 복구가 끝나기 전에 future가 사라지거나 복구가 실패하면 최상위 커밋을 거부한다. 호출자는 `rollback().await`로 정리를 기다릴 수 있다. 저장점에서 처음 지정한 조직도 같은 트랜잭션에서 바꿀 수 없다.

[문장 실패 후 트랜잭션 상태](../crates/nuages/tests/storage/nested.rs)를 확인한다. PostgreSQL에서 저장점 밖의 중복 오류를 처리해도 그 트랜잭션은 커밋할 수 없다. MySQL에서 교착 상태 때문에 전체가 롤백됐거나 SQLite에서 [자동 롤백](../crates/nuages/src/db/connection/deadline_tests.rs)이 발생하면 후속 쓰기가 자동 커밋되지 않게 차단한다. 이 경우 `commit`은 `Error::Storage`를 반환하고 성공 콜백을 실행하지 않는다.

DB가 문장 하나만 거부한 경우와 구분한다. 일반적인 고유 제약 오류는 SQLite·MySQL에서 해당 문장만 실패할 수 있다. 애플리케이션에서 처리할 수 있는 오류 때문에 앞선 변경까지 잃지 않으려면 작업을 `savepoint`로 감싸고 오류를 밖으로 돌려준다. 전체가 이미 롤백된 경우에는 저장점도 복구할 수 없다.

한 업무의 최상위 명령이 트랜잭션을 소유한다. 단건 CRUD는 필요할 때 직접 트랜잭션을 열 수 있다. 주문·항목·재고처럼 기존 트랜잭션에 참여하면 그 연결에서 실행하고 하위 명령은 독립 커밋하지 않는다. 여러 모델을 다룬다는 이유로 분산 트랜잭션까지 제공하지 않는다. [주문 예시](API.md)

```text
기한이 있는 트랜잭션 시작
 → 대상과 필수 범위를 같은 연결에서 조회
 → 최신 권한·상태·기대 버전 확인
 → 허용한 열만 변경하고 영향 행 수 확인
 → 해당 업무에서 요구하는 감사와 발행 대기 이벤트 저장
 → COMMIT 결과 확인
 → 응답, 필요하면 커밋 후 처리
```

- 생성에서는 단건 결과의 키를 확인한다. MySQL의 단건 생성 ID로 대량 INSERT의 각 키를 순서대로 추정하지 않는다. 업서트의 충돌 대상·반환 순서·갱신 여부가 불명확하면 해당 기능을 제한한다.
- 수정·삭제는 키와 필수 범위, 버전을 사용하는 모델의 기대 버전을 조건으로 확인하거나 같은 트랜잭션의 잠금으로 보호한다. 조건부 변경이 0건이면 [권한과 충돌 순서](SECURITY.md)를 적용한다. 입력에 포함된 권한·조직 ID를 신뢰하지 않는다. 재고는 수량 조건을 포함한 변경이나 잠금으로 마지막 수량의 중복 배정을 막는다.
- 기한·취소는 쿼리와 결과 스트림 수명까지 전파한다. 처리가 끝났는지 알 수 없는 연결은 격리 또는 폐기한다. 롤백 자체의 실패도 진단에 남긴다.
- 외부 API가 보는 오류는 중복, 참조·검사 제약 위반, 버전 충돌, 잠금·기한, 연결 실패, 커밋 불명, 지원 불가를 구분한다. 드라이버 오류 메시지를 외부 계약으로 쓰지 않는다.
- 직렬화 충돌·교착으로 전체 롤백이 확인되고 외부 부작용을 통제한 경우에만 명령 전체를 제한적으로 재시도한다. 중간 SQL 한 줄이나 이미 커밋한 변경을 응답 실패로 다시 보내지 않는다. [PostgreSQL 재시도](https://www.postgresql.org/docs/16/mvcc-serialization-failure-handling.html)

#### 서비스의 기한과 결과 스트리밍

[Deadline](../crates/nuages/src/deadline.rs)은 호출자가 선택한다. `Deadline::after(duration)?`은 지금부터의 시간, `at(instant)`는 절대 단조 시각, `cancellable()`은 명시적 취소만 사용한다. 클론 하나에서 `cancel()`하면 같은 예산을 공유하는 작업을 중단한다. 기존 호출의 시간 제한은 바뀌지 않는다.

```rust
let deadline = Deadline::after(std::time::Duration::from_secs(2))?;
let mut cmd = ctx.command_with(&deadline).await?;
let mut total = 0_u64;
cmd.stream(&visible, |_row| {
    total += 1;
    std::future::ready(Ok(()))
}).await?;
cmd.commit().await?;
```

- `app.transaction_with(&deadline)`, `app.command_with(user, &deadline)`와 `ctx.command_with(&deadline)`은 풀 대기와 시작, 사용자 재확인, 쿼리, 결과 수신과 커밋에 같은 남은 시간을 사용한다. 호출 전 본문 수신이나 사용자가 별도로 실행한 작업에 자동으로 적용되지는 않는다.
- 기한이 지정된 저장점은 내부 비동기 작업을 기다리는 중에도 중단될 수 있다. 이때 전체 트랜잭션을 폐기하고 콜백도 실행하지 않는다. 이미 관측한 `Cancelled` 또는 `Timeout`은 조직 선택이나 빈 묶음, 콜백 등록처럼 SQL을 실행하지 않는 [후속 호출](../crates/nuages/tests/storage/deadlines.rs)에서도 유지한다. 저장점 밖에서 시작한 별도의 작업이나 외부 시스템의 부작용까지 되돌리지는 않는다.
- `stream`은 정렬과 조직 조건을 적용해 한 행을 디코딩하고 콜백이 돌려준 future의 완료를 기다린다. 소비자에게 넘긴 행 수를 반환한다. CPU만 사용하는 긴 작업은 `deadline.check()?`로 중단을 확인하고 실행 기회를 양보해야 한다. 콜백의 외부 부작용은 DB 롤백으로 취소되지 않는다.
- [HTTP와 실제 쿼리](../crates/nuages/tests/storage/deadlines.rs)에서 시간 만료는 `request_timeout`, 명시적 취소는 `request_cancelled`로 구분한다. 둘 다 408이다. 완료되지 않은 스트림과 취소된 드라이버 연산의 연결을 폐기한다. SQLite의 기한 있는 트랜잭션은 진행 콜백도 사용한다. PostgreSQL·MySQL의 연결 종료는 서버 계산의 즉각 중단까지 보장하지 않는다.
- 커밋을 보내기 전에 중단하면 성공 콜백을 버린다. 이미 전송한 커밋을 기다리다 중단한 경우 `CommitUnknown`으로 처리하며 자동 재시도하지 않는다. [풀 대기·드롭·커밋 검사](../crates/nuages/src/db/connection/deadline_tests.rs)

### 행 잠금과 재시도

[저장 전용 수량 모델](MODELS.md#고유-키로-생성과-갱신-구분하기)을 사용하는 예다. 수량을 차감할 때는 잠금을 기다린 뒤 현재 값으로 판단한다. 잠긴 재고를 제외하면 재고 부족을 잘못 판단할 수 있다.

```rust
async fn reserve(app: &Application, id: Key<Bin>) -> Result<i64> {
    let deadline = Deadline::after(std::time::Duration::from_secs(3))?;
    let policy = TransactionRetry::max_retries(2).deadline(&deadline);
    app.retry_transaction(policy, async move |tx| {
        let bins = Bin::query();
        let bin = tx.lock(&bins, id).await?;
        if bin.units < 1 {
            return Err(Error::Conflict("insufficient_stock"));
        }
        let saved = tx.update(&bins, id, None, vec![Bin::UNITS.set(bin.units - 1)]).await?;
        Ok(saved.units)
    }).await
}
```

[`lock_rows`](../crates/nuages/src/data/transaction.rs)는 조회 조건과 정렬을 유지하고 지정한 행 수까지만 요청한다. 페이지 확인용 추가 행을 요청하지 않는다. 예를 들어 `tx.lock_rows(&tasks, 5, LockMode::SkipLocked).await?`는 다른 작업자가 잠근 행을 건너뛴다. 각 행에 작업 중 표시를 남기고 커밋해야 잠금을 놓은 뒤에도 다른 작업자가 같은 대상을 다시 가져가지 않는다.

| 잠금 | PostgreSQL·MySQL | SQLite |
| --- | --- | --- |
| `Wait`, `lock`, `lock_many` | 충돌한 잠금이 풀리거나 기한이 끝날 때까지 기다릴 수 있다. | 쓰기 트랜잭션을 시작할 때 `BEGIN IMMEDIATE`로 쓰기를 예약한다. |
| `NoWait` | 행 잠금이 충돌하면 `Error::LockBusy`를 반환한다. 같은 트랜잭션을 계속 쓸 때는 미리 저장점으로 감싼다. | `Error::UnsupportedLock` |
| `SkipLocked` | 지금 잠글 수 있는 행만 반환한다. 작업 큐처럼 일부가 빠져도 되는 조회에 사용한다. | `Error::UnsupportedLock` |

연결 풀 대기, 테이블 잠금, 정렬과 인덱스 탐색은 별개다. DB가 실제로 잠그는 레코드 수는 실행 계획에 따라 달라질 수 있다. 읽기 전용 트랜잭션은 잠금을 요청할 수 없다. [PostgreSQL 잠금](https://www.postgresql.org/docs/17/sql-select.html#SQL-FOR-UPDATE-SHARE) · [MySQL 잠금](https://dev.mysql.com/doc/refman/8.4/en/innodb-locking-reads.html) · [세 연결의 경합 검사](../crates/nuages/tests/storage/nested/locks.rs)

[`TransactionRetry::max_retries(2)`](../crates/nuages/src/service/retry.rs)는 첫 실행 후 최대 두 번을 더 허용한다. 예제의 횟수와 기한은 앱에서 고른다. `delay(duration)`을 주면 이전 연결을 놓고 지정한 시간만큼 기다린다. `deadline(&limit)`은 연결 획득, 모든 시도와 대기, 최종 커밋에 같은 시간과 취소 신호를 적용한다.

- 작업 함수 안에서 현재 트랜잭션의 PostgreSQL `40P01`·`40001` 또는 MySQL `1213`을 확인하고 해당 오류를 반환해야 한다. 전체 롤백까지 성공한 경우에만 새 트랜잭션에서 처음부터 반복한다. 중첩 저장점에서 발생한 교착도 같은 기준이다. [PostgreSQL 직렬화 오류](https://www.postgresql.org/docs/17/mvcc-serialization-failure-handling.html) · [InnoDB 롤백 범위](https://dev.mysql.com/doc/refman/8.4/en/innodb-error-handling.html)
- 성공하면 프레임워크가 커밋한다. 실패한 시도의 `after_commit` 콜백은 버린다. 네트워크 호출과 파일 저장처럼 롤백할 수 없는 부작용을 함수 안에 두지 않는다. 다른 서비스가 받아야 할 일은 같은 트랜잭션에 이벤트로 남긴다.
- 모델 메서드로 작성한 서비스는 `retry_atomic(policy, async move || place_order(&input).await)`처럼 시도마다 새로 실행할 함수를 전달한다. [실제 주문](../examples/shop/src/routes/checkout.rs)은 계정·조직·구매 권한을 매번 다시 확인하고 재고를 잠근다. 현재 앱에서 새 트랜잭션으로 시작하므로 이미 열린 트랜잭션 안에서는 재시도를 시작할 수 없다. 읽기 전용 요청도 거절한다.
- 명령을 직접 받는 기존 함수는 요청에서 `ctx.retry_command(policy, async move |cmd| { ... })`, 운영 도구에서 `app.retry_command(user, policy, ...)`를 쓴다. 로컬의 `app.retry_transaction`은 인증 없이 저장 트랜잭션을 빌려 준다. 빌린 동안에는 해당 명령이나 트랜잭션으로만 조회한다. 별도 연결을 얻거나 모델 이름으로 같은 연결을 동시에 빌릴 수 없다.
- SQLite 쓰기 대기, 풀 획득 실패, 일반 잠금 충돌, 앱에서 직접 반환한 `Unavailable`, 재고 부족과 버전 충돌은 자동 재시도하지 않는다. 취소, 시간 초과와 커밋 오류도 그대로 반환한다. [교착 재현과 재시도 검사](../crates/nuages/tests/storage/nested/retry.rs)

### 결과 불명과 외부 부작용

COMMIT 요청 후 연결을 잃으면 `commit_unknown`과 추적 가능한 작업 ID를 제공한다. 취소됐다는 사실만으로 롤백을 단정하지 않는다. 주문이나 초대 소모처럼 중복 비용이 큰 작업에서는 조직·주체·작업별 재전송 키와 입력의 동등성, 처리 중 상태, 결과 보존 기간을 정한다. 같은 키와 다른 입력은 거부하고, 같은 입력은 권한을 다시 확인한 뒤 기존 결과를 조회한다. 일반 CRUD에 일괄 적용하지 않는다. [요청 식별자 사례](https://aws.amazon.com/builders-library/making-retries-safe-with-idempotent-APIs/)

손실을 허용할 수 없는 메일·큐 전달은 업무 데이터와 같은 DB의 outbox에 기록한다. 커밋 뒤 전달하고 중복 수신을 견딜 이벤트 ID와 실패 대사 경로를 둔다. 단순 캐시 무효화 등은 커밋 후 처리로 충분한지 판단한다. 외부 전송 실패를 DB 롤백처럼 보고하지 않는다. [아웃박스](https://docs.aws.amazon.com/prescriptive-guidance/latest/cloud-design-patterns/transactional-outbox.html)

[첫 게시판](ROADMAP.md)의 알림 기능을 켜면 승인·글 버전·성공 감사와 한 건의 전달 대기 이벤트가 같은 트랜잭션에 속한다. 이벤트는 작업의 안정적인 식별자로 중복을 구별한다. 커밋 전에 워커가 읽거나 메일을 발송하지 않는다. [파일 교체](FILES.md)에서 실제 객체 저장은 DB 밖에서 수행하고 연결 확정·정리 예약만 트랜잭션에 참여한다.

## 5. 마이그레이션

### 저장 계산 열을 추가할 때

[`#[column(generated = price * quantity)]`](MODEL_FIELDS.md#db가-계산하는-저장-열)는 식의 연산 종류와 물리 열 이름을 이력에 보존한다. 실행할 SQL 문자열을 입력받지 않는다. 기존 모델에 계산 열만 추가할 때는 값을 직접 채우는 `--fill` 없이 일반 `migrations make`를 사용한다. 같은 단계에 원본 열을 추가해야 한다면 먼저 원본을 선언한다. 원본의 자료형을 바꾸거나 이름을 옮기려면 그 열을 사용하는 계산 열의 이전을 먼저 계획한다. 계산식을 바꾸는 기존 열을 일반 열로 덮어쓰지 않는다.

- PostgreSQL과 MySQL은 `GENERATED ALWAYS AS (...) STORED`를 사용한다. 기존 행을 계산하므로 `migrations plan`에서 범위 검사와 테이블 재작성 가능성을 확인한다. 구버전 쓰기와의 동시 운영을 자동으로 허용하지 않는다. [PostgreSQL](https://www.postgresql.org/docs/17/ddl-generated-columns.html) · [MySQL](https://dev.mysql.com/doc/refman/8.4/en/create-table-generated-columns.html)
- [SQLite](https://www.sqlite.org/gencol.html)는 저장 계산 열을 `ALTER TABLE ADD COLUMN`으로 추가할 수 없다. 한 테이블에 여러 계산 열을 추가해도 한 트랜잭션에서 한 번만 재구성한다. 기존 일반 열과 키를 복사하고 계산 열은 DB에 맡긴다. 나중에 다른 제약을 변경해 같은 테이블을 다시 만들 때도 같은 규칙을 적용한다.
- 적용 전에 기존 행의 연산 결과가 정수 범위와 선언한 제약을 만족하는지 확인한다. 실패 시 기존 데이터를 대조하고 원본 값을 바로잡은 뒤 같은 이력으로 재시도한다. SQLite는 산술 오버플로로 실수로 변한 결과도 거절한다. [중단·재시도와 과거 모델 검증](../crates/nuages/tests/storage/resource_reads/generated.rs) · [이전 서식의 Shop 주문](../examples/shop/tests/commerce/upgrade.rs)

### 같은 이력으로 세 DB 설치하기

프로젝트 루트에서 `nuages check`로 앱 선언을 확인한다. SQLite, PostgreSQL, MySQL에서 같은 `migrations/` 디렉터리를 사용한다. DB마다 적용 상태가 따로 있으므로 각 대상에서 계획을 확인하고 적용한다. 앱을 직접 실행할 때는 `cargo run -- migrations plan`처럼 같은 인자를 넘긴다.

| 명령 | 현재 동작 |
| --- | --- |
| `nuages migrations check` | 현재 앱의 저장 선언과 로컬 이력 파일의 일치를 확인한다. DB에 접속하지 않고 파일을 만들거나 고치지 않는다. |
| `nuages migrations make --dry-run --review [--json]` | [자동 변경과 결정할 사항](#자동-변경과-결정할-사항)을 함께 검토한다. 파일과 DB를 변경하지 않는다. |
| `nuages migrations make --dry-run` | 새 파일에 기록할 변경을 JSON으로 보여 준다. DB에 접속하거나 이력 파일을 쓰지 않는다. |
| `nuages migrations make` | DB에 접속하지 않고 마지막 파일과 현재 저장 정의를 비교한다. 변경이 있으면 `migrations/000001.json`부터 순서대로 새 파일을 만든다. |
| `nuages migrations make --rename <앱.모델> <이전> <이후>` | 기존 제약을 유지할 열의 이름 변경을 명시한다. 여러 열에 반복할 수 있다. `--dry-run`과 함께 쓰면 파일을 만들지 않는다. |
| `nuages migrations make --rename-model <이전.모델> <새.모델>` | [모델 또는 테이블 이름 변경](#모델과-테이블-이름-변경) 한 건을 명시한다. 등록 이름이 같으면 두 번 쓴다. |
| `nuages migrations make --widen <앱.모델> <필드>` | 일반 문자열 열의 길이 상한을 늘리거나 없애는 변경을 명시한다. |
| `nuages migrations make --foreign-key <앱.모델> <실제 열>` | 기존 열의 외래키를 추가·교체·해제한다. 한 번에 한 관계를 지정한다. `--dry-run`으로 교체 전후 대상 테이블을 확인한다. |
| `nuages migrations make --drop-column <앱.모델> <기존 필드>` | [열 제거](#열과-테이블을-명시적으로-제거하기)를 기록한다. 삭제할 필드의 이전 Rust 이름을 쓴다. |
| `nuages migrations make --drop-table <이전.모델>` | 기존 이력의 모델 이름으로 [테이블 제거](#열과-테이블을-명시적으로-제거하기)를 기록한다. |
| `nuages migrations make --data <이름> <버전>` | [등록된 데이터 이전](#과거-모델로-데이터-옮기기) 한 건을 별도 파일로 기록한다. `--dry-run`은 함수를 실행하지 않는다. |
| `nuages migrations merge <다른-이력-디렉터리> [--write]` | [독립 추가 변경](#분기한-추가-이력-병합)을 미리 본다. `--write`를 붙이면 현재 이력 뒤에 누락분을 기록한다. |
| `nuages migrations plan` | 선택한 DB에 남은 SQL, 잠금과 복구 조건을 보여 준다. MySQL에서 중단된 단계의 완료를 확인하면 해당 SQL을 제외한다. |
| `nuages migrations apply` | 같은 DB의 동시 적용을 직렬화하고, 이력과 실제 구조를 확인한 뒤 남은 작업을 적용한다. 모두 적용된 상태에서 다시 실행하면 적용 건수는 0이다. |
| `nuages migrations plan [--reverse] --target N` | 요청한 방향과 [마지막으로 유지할 번호](#목표-버전까지-적용하거나-되돌리기)를 확인한다. |
| `nuages migrations apply --target N` 또는 `revert --target N` | N번까지 적용하거나 N번 이후의 가역 변경을 최신순으로 되돌린다. |
| `nuages migrations status` | 파일별 번호와 `applied`, `pending` 또는 MySQL의 `applying`·`reverting` 상태, SHA-256 지문을 출력한다. 이력이나 실제 구조가 다르면 오류로 중단한다. |
| `nuages migrations plan --reverse` | 마지막으로 적용한 파일 하나의 역연산과 중복 가능성을 검토한다. 역연산이 없으면 중단한다. |
| `nuages migrations revert` | 마지막으로 적용한 가역 파일 하나를 되돌리고 이전 구조를 확인한다. 파일은 보존하고 DB에서는 다시 `pending`으로 표시한다. |

SQLite 파일이 없을 때 `plan`과 `status`는 메모리 SQLite로 빈 상태를 확인한다. 최초 파일 DB는 `apply`로 준비한다. 서버 DB는 접속할 DB와 DDL 권한이 있는 계정이 필요하다. 서버 시작이나 요청 처리 중에는 마이그레이션을 자동 적용하지 않는다. 중요한 데이터가 있으면 적용 전에 복원 가능한 백업을 준비한다. 역적용은 [가역으로 기록한 인덱스·고유 제약·검사식 변경](#p8-기존-테이블-변경)과 역방향 함수를 등록한 데이터 이전, 테이블 변경이 없는 앱 이력 병합에서 명시적으로 실행한다.

### 열 설명과 인덱스 위치의 변경

[열 설명과 인덱스 위치](MODEL_FIELDS.md#열-설명과-인덱스-위치)는 저장 정의에 포함한다. 옵션이 없던 기존 파일과 생성 SQL은 유지한다. 기존 열 속성만 바꾼 경우 변경 미리보기는 `column_metadata`로 구분한다. 인덱스 추가·제거는 기존 키 변경 이력으로 처리한다. 설명 변경과 가역적인 키 변경을 동시에 요청하면 별도 이력으로 기록한다.

- PostgreSQL은 [열 설명](https://www.postgresql.org/docs/17/sql-comment.html)과 [인덱스 위치](https://www.postgresql.org/docs/17/sql-createindex.html)를 DDL 트랜잭션 안에 적용한다. 설치된 이력에 지정된 값만 카탈로그와 대조한다. 인덱스 위치 이동 전에 대상 테이블스페이스 사용 권한과 운영 중 잠금 비용을 확인한다.
- MySQL의 [열 설명](https://dev.mysql.com/doc/refman/8.4/en/create-table.html)은 1,024자 이하다. `nuages:`로 시작하는 표식과 [SQL 모드에 따라 해석이 달라지는 역슬래시](https://dev.mysql.com/doc/refman/8.4/en/string-literals.html)는 거절한다. 테이블의 복구 표식은 열 주석과 별도로 유지된다. 기존 열 설명 변경·삭제나 복구 표식이 필요한 열의 ADD·MODIFY에는 해당 선언을 쓸 수 없다. 기존 데이터의 이력이 이미 있는 경우에는 설명을 `help`나 모델 문서에 둘 수도 있다. 설치된 복구 표식을 수동으로 지우지 않는다.
- MySQL에서 테이블 생성이나 열 추가가 커밋되고 이력을 쓰기 전에 연결이 끊겨도, 복구 시 해당 단계가 선언한 열 설명과 저장 계산식을 [DB의 실제 열 정의](https://dev.mysql.com/doc/refman/8.4/en/information-schema-columns-table.html)와 대조한다. 설명이나 계산식, 저장 방식이 다르면 진행을 멈춘다. 기록된 정의를 복원하고 같은 이력으로 다시 적용한다. [중단 후 변경 감지와 기존 행 보존 검사](../crates/nuages/src/data/migration/server/tests/created.rs)
- SQLite에서 해당 속성만 바뀌면 데이터와 기존 테이블을 그대로 두고 변경 이력만 기록한다. `nuages check`의 `nuages.model.storage_metadata`에서 현재 엔진이 적용하지 않는 설정을 확인한다.

[이력과 기존 행 확인](../crates/nuages/src/data/migration/metadata.rs) · [서버 DB에서 실제 열 읽기](../crates/nuages/tests/storage/query_flow/automatic.rs)

### 앱별 의존성과 기존 이력 이어 쓰기

작은 앱은 기존 `migrations make`를 그대로 사용한다. 여러 앱이 각자 변경을 기록하려면 `--app`과 `--name`을 지정한다. `library.Book`의 소유자는 `library`이고 점 없는 모델은 `app`, 계정·작업 큐 같은 프레임워크 모듈은 `nuages`에 속한다. 앱과 변경 이름은 영문자·숫자·밑줄로 짓는다. 이름 앞의 숫자는 읽기 위한 관례다. 실제 순서는 의존성으로 정한다.

기존 설치에서는 먼저 `migrations check`와 `migrations status`로 원래 이력과 설치 상태를 확인한다. 그 상태의 번호 파일과 압축 명세를 보존한 채 첫 앱 변경을 만든다. 빈 프로젝트에서도 같은 방법을 쓸 수 있다. 다음 예시는 계정 모듈, 책, 예약을 처음 등록하며 예약은 책을 참조하고 계정 초기화도 필요하다.

```sh
nuages migrations make --app nuages --name 0001_accounts
nuages migrations make --app library --name 0001_books
nuages migrations make --app orders --name 0001_reservations --depends nuages.0001_accounts --dry-run
nuages migrations make --app orders --name 0001_reservations --depends nuages.0001_accounts
nuages migrations graph
nuages migrations graph --target orders.0001_reservations
nuages migrations graph --reverse --target library.0001_books
nuages migrations check
nuages migrations plan
nuages migrations apply
```

- 새 파일은 `migrations/apps/<앱>/<이름>.json`에 둔다. 번호 이력의 마지막 지문과 부모별 지문, 바뀐 모델·모듈의 이전 및 이후 상태, 연산을 기록한다. 다른 앱의 미기록 변경은 포함하지 않는다. 이 파일과 이전 원본을 모두 커밋한다.
- 같은 앱의 직전 변경, 외래키의 테이블 생성, 데이터 이전의 입력 모델과 `DataMigration::requires`가 지정한 선행 작업을 자동 연결한다. 추가 순서는 `--depends`를 반복한다. 등록된 앱 모듈의 초기화 순서와 DB의 변경 순서는 따로 관리한다. 상호 참조로 함께 생성할 수 없는 두 앱은 먼저 테이블을 기록하고 뒤에 참조를 추가한다.
- `graph`는 DB 연결 없이 번호 이력 끝점과 앱별 마지막 변경, 변경 요약을 보여 준다. `--target`은 지정한 작업까지 필요한 선행 작업을 보여 주고 `--reverse --target`은 해당 작업에 의존하는 후속 작업부터 그 작업까지 나열한다. 실제 설치 여부와 가역성은 DB 계획에서 다시 확인한다.
- 두 브랜치가 같은 앱의 서로 다른 모델을 편집했다면 양쪽 파일과 모델을 합친 뒤 `nuages migrations make --app library --name 0004_join --join --dry-run`으로 검토한다. `--dry-run`을 빼면 독립적인 마지막 작업들을 잇는 파일을 만든다. 병합 자체는 테이블을 바꾸지 않으며 적용 기록만 되돌릴 수 있다. 같은 모델에 대한 순서 없는 변경, 부모 누락·순환, 변경된 지문은 중단 사유다. 이미 적용한 파일을 고치거나 적용 기록을 수동 편집하지 않는다.
- 앱마다 번호를 다시 부여하지 않는다. 각 DB의 `nuages_migrations`에 이미 있는 파일 지문 순서를 검증하고 미설치 작업만 뒤에 붙인다. 새 설치는 의존성을 만족하는 작업 중 앱·이름 순으로 고른다. DB마다 같은 파일의 설치 번호가 달라질 수 있다. MySQL의 중단된 작업도 원래 지문을 유지하고 실제 DDL과 대조한다.
- 앱 이력을 시작하면 번호 파일 추가와 번호 기반 병합, 앱 구간의 번호 목표를 지원하지 않는다. [앱별 분기와 병합](#앱별-변경을-분기하고-병합하기)을 사용한다. 앱 구간은 이름으로 [압축 범위를 선택](#빈-db에-압축-이력-적용하기)한다. 구버전 병행은 [기준 이력을 지정](#앱별-이력을-기준으로-이전-앱-검토하기)한다. 기존 번호 구간의 목표와 압축 명세는 유지한다. 기존의 명시적 열 변경이나 `--data`는 해당 앱의 `make` 옵션과 함께 사용한다. 여러 앱이 소유한 저장 정의를 한 파일에서 바꾸지 않는다.

코드에서는 같은 변경을 [앱 마이그레이션 API](../crates/nuages/src/data/migration/graph/mod.rs)로 기록한다.

```rust
let files = project.migrations();
let change = AppMigration::new("orders", "0001_reservations")
    .depends_on("nuages", "0001_accounts");
let preview = files.preview_app(&change)?;
let path = files.make_app(&change)?;
let graph = files.graph()?;
let steps = graph.plan("orders", "0001_reservations", false)?;
```

### 앱별 변경을 분기하고 병합하기

[Books의 저자·대출 분기](../examples/books/tests/library/branches.rs)는 같은 서지 목록에서 시작한다. 대출 쪽은 별도의 빈 디렉터리를 상위 경로로 준비한다. 다음 명령은 `library.catalog`와 그 선행 파일, 기존 번호 파일을 복사한다. 독립적인 `board.articles`는 포함되지 않는다.

```sh
nuages migrations branch ../loans/migrations --at library.catalog
```

- `--at`을 생략하면 모든 파일을, 여러 앱 이름을 쉼표로 나열하면 각 이름부터 필요한 원본을 합쳐 복사한다. 원본 전체가 포함된 압축 명세만 복사한다. 새 디렉터리에는 앱 코드와 DB를 복사하지 않는다.
- 원래 디렉터리에서 저자 모델을 추가하고 `nuages migrations make --app library --name authors`를 실행한다. 다른 디렉터리에서는 대출 모델을 추가해 `nuages migrations make --app library --name loans`를 실행한다.
- 두 기능을 모두 등록한 앱으로 돌아와 아래 순서로 진행한다. 첫 명령의 JSON에서 가져올 파일과 지문, `squashes`와 `joins`를 검토한 후 해당 보고서의 `fingerprint`를 `REVIEWED`에 넣는다.

```sh
nuages migrations merge ../loans/migrations --apps
nuages migrations merge ../loans/migrations --apps --write --reviewed "$REVIEWED"
nuages migrations make --app library --name joined --join --dry-run
nuages migrations make --app library --name joined --join
nuages migrations check
nuages migrations plan --target library.joined
nuages migrations apply --target library.joined
```

양쪽 번호 이력 전체가 동일해야 한다. 같은 이름의 앱 파일 또는 같은 번호의 압축 명세가 서로 다르거나 두 모델 정의가 충돌하면 쓰기 전에 중단한다. 합친 모델과 콜백을 등록한 다음 원본을 확인한다. 양쪽 DB에 이미 들어 있는 서로 다른 업무 데이터를 이 명령으로 합칠 수는 없다.

`--apps`는 원본 파일의 바이트와 의존 관계를 유지한다. 복사 중 일부 파일만 기록됐다면 미리보기를 다시 실행해 남은 파일을 검토한다. 같은 앱에서 두 갈래가 이어지는 경우 보고서의 `joins`에 표시된 앱마다 별도 병합 파일을 작성한다. [Supply의 Desk Kit 설치](../examples/supply/tests/restock/movements.rs)처럼 서로 다른 앱을 가져와 마지막 변경이 앱별로 하나씩이면 이 단계는 생략한다.

```rust
let point = "library.catalog".parse::<MigrationId>()?;
files.branch_at(&destination, point)?;
// 두 분기에서 독립적인 파일을 기록하고 합친 모델을 등록한 뒤
let review = files.review_app_merge(&destination)?;
// 검토한 결과와 같은 입력에 한해 파일을 복사한다.
files.merge_apps_reviewed(&destination, &review.fingerprint)?;
```

### 앱별 이력을 기준으로 이전 앱 검토하기

[Books 서가](../examples/books/tests/library/rollout.rs)에서 서가 번호 파일 뒤에 `staff.desk`와 독립 변경 `catalog.cases`를 설치했다. 새 앱에서 책장 위치를 선택 열로 추가한다. 두 앱의 기존 위치를 모두 지정해야 추가된 열만 검토할 수 있다.

```sh
nuages migrations rollout --from staff.desk,catalog.cases --impact
nuages migrations status
```

```rust
use nuages::data::MigrationPoint;
let source = "staff.desk,catalog.cases".parse::<MigrationPoint>()?;
let plan = project.rollout_impact(source.clone())?;
```

- 번호는 처음부터 이어지는 번호 파일까지만 지정한다. 앱 이름은 해당 변경과 모든 선행 작업, 번호 파일 전체를 가리킨다. 서로 독립적인 변경은 쉼표로 나열한다. 명령의 입력 순서나 DB마다 다른 설치 순번에 의존하지 않는다. Rust에서도 같은 위치를 `migrations().rollout_from`과 `start_during_expansion`에 쓴다.
- `from_apps`는 입력한 앱별 기준점이다. 이후 단계의 `app_migration`은 이름으로 대조한다. `from`, `through`와 보고서의 단계 번호는 이 계획에서의 논리 위치다. 실제 적용한 작업 집합을 `status`로 별도 확인한다. `--impact`는 DB 연결 없이 해당 엔진의 DDL과 위험을 검토한다.
- 앱 이력이 있으면 `through_checksum`은 출발 경계와 전체 파일의 지문을 묶는다. 독립 변경을 추가하면 마지막 파일이 같아도 새 검토가 필요하다. 번호 파일만 있는 프로젝트에서 기존 마지막 파일 지문을 사용하는 방식은 유지한다.
- 이전 모델로 HTTP를 병행하려면 [선택 열 추가 절차](RECOVERY.md#선택-열-추가-중-이전-앱-재기동)를 따른다. `allows_old_http`가 참인 계획을 검토하고 새 이력을 끝까지 적용한 후, **같은 앱 이력 기능을 지원하는 이전 모델 실행 파일**에 새 이력을 모두 제공하여 `nuages run --expanded-from staff.desk,catalog.cases --through "$TIP"`으로 시작한다. `TIP`은 해당 계획의 `through_checksum`이다. 이전 선언이 출발 스키마와 일치하고, 전체 DB와 설치 이력이 끝 상태와 일치해야 한다. 자동 작업자는 켜지지 않는다. 데이터 이전, 필수 열 변경이나 작업자 호환성을 이 옵션으로 넘기지 않는다.

### 실제 설치와 중단 위치 확인하기

`nuages migrations status`와 `nuages migrations status --json`은 지정한 DB의 이력과 실제 스키마를 대조한다. [Rust에서 확인](../crates/nuages/src/data/migration/status.rs)할 때도 같은 검사와 보고서를 사용한다. 이력 지문이나 실제 스키마가 일치하지 않으면 검사를 중단한다. 상태 조회로 작업을 재개하거나 이력 파일을 고치지 않는다.

```rust
use nuages::data::MigrationState;
let status = project.migration_status().await?;
for item in status.entries {
    if let Some(retry) = item.recovery {
        println!("{} / {}", retry.plan, retry.resume);
    } else if item.state == MigrationState::Pending {
        println!("{} {:?}", item.id, item.app);
    }
}
```

- `entries`는 현재 설치의 순서다. 앱 파일은 `app`의 `app`과 `name`을 사용한다. 아직 적용하지 않은 행의 `id`는 이번 계획의 위치라서 다음에 다른 앱을 먼저 설치하면 달라질 수 있다. `undo_of`는 역연산이 가리키는 기존 위치다.
- `squashed_through`는 압축 명세가 대체한 원본 개수이고 `squashed_apps`는 그중 앱 변경의 목록이다. 별도 행이 없더라도 첫 기록이 `applied`이면 이 변경들은 선행 조건을 충족한다. 계정 키 전환을 사용하는 앱은 `identity`도 확인한다.
- MySQL 작업이 중단됐다면 `recovery`의 `recorded`는 기록된 단계 수, `observed`는 실제 DB에서 확인한 단계 수, `steps`는 이 작업의 전체 DDL 단계 수다. `observed`가 마지막 단계여도 완료 기록이 필요할 수 있다. 쓰기를 중지하고 원래 파일과 백업을 확인한 뒤 `plan` 명령으로 내용을 검토하고 `resume` 명령으로 **중단된 변경만** 마무리한다. 예를 들어 `migrations plan --unapply reports.unique`와 `migrations revert --unapply reports.unique` 순서다. 이후에 원래 요청했던 대상의 계획을 다시 확인한다. 다른 앱의 미적용 파일까지 모두 실행하는 결정을 상태 조회에 맡기지 않는다.
- SQLite와 PostgreSQL의 트랜잭션이 취소됐다면 해당 요청에 대한 진행 행이 남지 않는다. 원인이 해결된 뒤 같은 대상을 다시 계획한다. [Books CLI의 상태 대조와 선택 복귀](../examples/books/tests/library/branches.rs) · [압축과 역연산 중단 후 재개](../crates/nuages/src/data/migration/graph/tests/installation.rs)

### 설치한 앱의 일부만 적용하거나 되돌리기

`migrations graph`는 파일로 만든 계획이다. 실제 DB에서는 설치한 작업을 건너뛰고 지정한 변경에 필요한 작업만 실행한다. 주문 인덱스(`orders.index`)에 주문 데이터 이전(`orders.adjust`)이 이어지고 배송 제약(`shipping.guard`)이 두 작업을 필요로 한다고 하자. 이때 별개로 추가한 보고서 제약(`reports.unique`)은 주문을 되돌릴 때 그대로 남는다.

```sh
nuages migrations plan --target shipping.guard
nuages migrations apply --target shipping.guard
nuages migrations apply --target reports.unique
nuages migrations plan --unapply orders.index
nuages migrations revert --unapply orders.index
nuages migrations status
```

- `--target shipping.guard`는 배송 제약을 **포함해서 설치**한다. `--unapply orders.index`는 배송 제약, 주문 데이터 이전, 주문 인덱스 순으로 **지정한 변경까지 취소**한다. 취소할 작업 중 하나라도 역연산이 없으면 시작 전에 거부한다. 아직 설치하지 않은 작업은 취소 대상에서 제외한다.
- 코드에서는 `project.migration_app("apply", "shipping", "guard").await?`와 `project.migration_app("revert", "orders", "index").await?`를 사용한다. 계획 조회에는 각각 `"plan"`, `"plan-reverse"`를 전달한다.
- UUID 계정 준비나 활성화를 설정한 경우 [실제 설치 기록](../crates/nuages/tests/storage/account_identity.rs)과 대상 작업을 합쳐 모든 앱이 최신 상태에 도달하는지 확인한다. 앞의 예에서 보고서 제약만 남았다면 `plan --target reports.unique`에 계정 전환이 표시되고, `apply --target reports.unique`가 스키마 커밋 후 별도 트랜잭션에서 전환을 실행한다. 다른 앱에 미설치 작업이 남아 있으면 계정을 변경하지 않는다. 전환 도중 중단되면 `status`에서 UUID 상태를 확인하고 같은 대상의 `apply`를 다시 실행한다.
- [적용 기록](../crates/nuages/src/data/migration/graph/journal.rs)에 원본 위치와 파일 지문을 연결한 역연산을 별도 행으로 추가한다. 기존 파일, 기존 기록의 위치와 지문, 후속 보고서의 데이터와 제약은 보존한다. `status`에서 취소된 원래 행은 `unapplied`, 역연산은 `applied … unapply`, 다시 설치할 작업은 `pending`으로 보인다. 같은 취소를 반복해도 역연산을 두 번 실행하지 않는다.
- 취소 후 원래 상태로 가려면 해당 변경을 `apply --target`으로 다시 적용한다. 역연산 기록 자체는 일반 `revert`로 삭제할 수 없다. 전체 최신 상태로 돌아갈 때는 `migrations plan`, `migrations apply`, `check --database` 순서로 검토한다. 필요한 다른 앱이 미설치 상태면 최신 앱의 시작 검사가 실패한다.
- 쓰기와 워커를 멈추고 복원 가능한 백업을 확인한다. SQLite와 PostgreSQL은 적용 묶음을 한 트랜잭션에서 실행한다. MySQL은 완료한 단계를 유지하고 중단된 DDL의 실제 결과를 확인한다. 중간 실패 시 `status`와 같은 방향의 계획을 확인한 뒤 원인만 해결하고 **원래 명령을 다시 실행**한다. 다른 앱을 먼저 적용해 중단된 작업을 건너뛸 수 없다.
- SQLite는 쓰기 잠금을 얻은 뒤 앱 이름과 실제 설치 순서를 대조한다. 테이블을 다시 만드는 경우 외래키 검사 설정을 바꾸기 위해 잠금을 잠시 해제한다. 그사이에 설치 이력이 늘거나 줄면 [이전 계획을 중단한다](../crates/nuages/src/data/migration/sqlite/serialization.rs). `migrations status`와 원래 대상의 계획을 다시 확인한 뒤 같은 이름으로 재시도한다. 예전 설치 번호를 맞추려고 다른 앱의 작업을 다시 실행하지 않는다.

[세 DB 공통 검증](../crates/nuages/src/data/migration/graph/tests/installation.rs)은 기존 주문·배송·보고서 행과 모든 기존 이력 행을 대조한다. 잘못된 배송 데이터와 DB 작업 중단, 수정 후 재개, 역연산 중 독립적인 보고서 제약 유지와 재적용을 확인하는 경로는 `./db verify sqlite pg mysql --migrations=graph`다.

### 목표 버전까지 적용하거나 되돌리기

`--target N`에서 N은 **작업을 마쳤을 때 적용된 마지막 파일 번호**다. 이력 파일의 형식 버전이나 남은 작업 수와 구분한다. 예를 들어 `000004.json`까지 설치한 DB를 `000002.json` 시점으로 되돌리려면 4번과 3번에 모두 역연산이 있어야 한다.

```sh
nuages migrations status
nuages migrations plan --reverse --target 2
nuages migrations revert --target 2
nuages migrations status
nuages migrations plan --target 4
nuages migrations apply --target 4
```

- 앞으로 갈 때는 `plan`과 `apply`, 뒤로 갈 때는 `plan --reverse`와 `revert`를 사용한다. 현재 번호를 다시 지정하면 작업은 0건이다. 방향이 반대이거나 마지막 파일보다 큰 번호면 거부한다. 0은 적용 파일이 없는 상태다. 초기 설치 파일은 되돌릴 수 없으므로 0을 지정해도 기존 DB를 지우지 않는다.
- 앱에서는 `project.migration_to("plan-reverse", 2).await?`와 `project.migration_to("revert", 2).await?`처럼 호출한다. 목표를 생략하면 `apply`는 최신까지, `revert`는 마지막 한 파일만 처리한다. 중간 버전에서는 최신 앱의 시작 검사가 실패한다. 그 시점의 앱과 일치하는 이력 묶음만 사용하거나 최신까지 적용한다.
- [계획](../crates/nuages/src/data/migration/target.rs)은 보존한 전체 이력과 실제 설치 상태를 확인한다. 역방향은 범위 안에 비가역 파일이 하나라도 있으면 첫 변경 전에 중단한다. 현재 데이터로 가능한 검사는 첫 단계에서 수행하며, 이후 단계는 앞 단계가 만든 상태를 사용한다. `plan`이 성공해도 이후 값 검사가 실패할 수 있다.
- SQLite와 PostgreSQL은 선택한 범위를 한 트랜잭션에서 실행한다. MySQL의 DDL은 앞 단계가 이미 반영됐을 수 있다. `applying`이나 `reverting`이 남으면 [같은 방향으로 재개](#되돌리기와-재개)한다. 중단된 단계를 제외하는 목표는 거부한다. [세 DB의 버전 이동 검사](../crates/nuages/src/data/migration/target_tests.rs)

### 한 행을 삭제하기 전에 참조 확인하기

신뢰하는 운영자가 프로젝트 루트에서 `nuages preview-delete <app.Model> <id>`를 실행한다. 설치된 마이그레이션과 제약을 확인한 뒤 읽기 전용 스냅샷에서 해당 행을 참조하는 외래키를 따라간다. [Books의 출판사 확인](../examples/books/tests/library.rs)은 다음 명령으로 검사한다.

```sh
nuages preview-delete library.Publisher 1
```

`library.Publisher`는 앱이 관리하는 모델의 전체 이름이다. 키는 해당 모델에 맞는 양의 정수나 하이픈을 넣은 소문자 UUID로 적는다. 모르는 모델, 일치하지 않는 키 타입, 없는 행, 미적용 이력이나 실제 구조의 차이가 있으면 실패한다. 대상의 ID나 행 내용은 보고서에 포함하지 않는다. Books에서 도서 한 권이 출판사를 참조하면 다음과 같은 결과가 나온다.

```json
{
  "model": "library.Publisher",
  "scope": "managed_model_foreign_keys",
  "preview_only": true,
  "authorization_checked": false,
  "cascade_rows": 0,
  "references": [
    {
      "parent": "library.Publisher",
      "child": "library.Book",
      "column": "press_id",
      "on_delete": "Restrict",
      "direct_rows": 1,
      "via_cascade_rows": 0
    }
  ]
}
```

- `direct_rows`는 대상 행을 직접 참조한 행 수다. `via_cascade_rows`는 다른 행에서 시작하는 연쇄 삭제를 따라가며 같은 외래키로 확인한 행 수다. 조직 범위를 공유하는 복합 참조에는 `scope_columns`에 자식·부모의 범위 열을 함께 표시한다.
- `Restrict`는 삭제를 제한할 수 있는 참조다. `SetNull`은 참조를 해제하는 규칙이다. 두 경우 모두 해당 참조에서 더 내려가지 않는다. `Cascade`에서만 다음 행을 추적한다. `cascade_rows`는 시작 행을 제외하고 경로가 겹치거나 순환하는 행을 한 번씩 센다. 한 행이 여러 참조에 걸릴 수 있으므로 외래키별 수를 더하면 중복될 수 있다.
- [판정 범위](../crates/nuages/src/data/migration/deletion.rs)는 관리 모델에 선언된 외래키다. 별도 SQL 모듈, 외부 테이블, 트리거, 파일, 앱의 후속 동작까지 대신 계산하지 않는다. 대규모 연쇄에서는 도달한 키 수에 비례해 메모리를 사용한다.
- 이 명령은 DB에 접근할 수 있는 운영자용이다. 사용자별 접근 범위는 판정하지 않으므로 HTTP에서 호출하거나 사용자에게 직접 노출하지 않는다. 조회 후 데이터가 달라질 수 있고, 참조가 0건이어도 실제 삭제가 거절될 수 있다. 삭제는 기존 앱의 권한·버전·감사 절차를 거쳐야 한다. 쓰기를 수행하는 옵션은 없다.

[세 엔진의 참조와 순환 검사](../crates/nuages/src/data/migration/foreign_tests/preview.rs)와 [조직별 UUID 참조](../crates/nuages/src/data/migration/foreign_tests/scoped.rs)는 `./db verify sqlite pg mysql --migrations=foreign`에서 실행한다.

### 열과 테이블을 명시적으로 제거하기

**실행 전 쓰기 프로세스를 멈추고 복원할 수 있는 백업을 확보한다.** 모델에서 필드를 없앤 것만으로 삭제 파일을 만들지 않는다. 예를 들어 Books에서 기존 출판사 원문을 없애려면 먼저 [중간 버전에서 참조를 연결하고 대사](../examples/books/README.md#대사와-원문-열-제거)한다. 다음 명령은 원문 열을 뺀 버전에서 이력을 작성하는 예다.

```sh
nuages migrations make --dry-run --drop-column library.Book publisher
nuages migrations make --drop-column library.Book publisher
nuages migrations plan
```

| 원하는 변경 | 사용할 작업 |
| --- | --- |
| 참조 대상만 없애고 키 값 보존 | 저장할 일반 열을 선언하고 `--foreign-key`로 [외래키 해제](#기존-정수-열에-외래키-연결하기) |
| 기존 열과 그 값 제거 | `Upgrade::drop_column::<Book>("publisher")` 또는 `--drop-column library.Book publisher`. 참조 필드는 `_id`를 붙이기 전의 Rust 이름 사용 |
| 모델 테이블과 모든 행 제거 | `Upgrade::drop_table("library.OldImport")` 또는 `--drop-table library.OldImport`. 기존 이력의 모델 이름 사용 |
| 고유 제약·인덱스·검사식 교체 | 기존 열을 보존하고 선언을 수정해 [제약 변경을 별도 파일로 기록](#p8-기존-테이블-변경) |

[제거 연산](../crates/nuages/src/data/migration/removal.rs)은 파일 하나에 대상 하나만 허용한다. 기본 키, 조직 기준과 버전 열은 제거할 수 없다. 열을 사용하는 모델 단위 제약이나 인덱스, 삭제할 테이블을 참조하는 다른 모델과 연결된 파일 소유권을 먼저 정리한다. CLI의 미리보기, 모델 변경과 이력이 같은 대상을 가리키는지 확인한다. 삭제한 값을 되돌리려면 백업이 필요하다. [엔진별 중단과 복원](RECOVERY.md#p24-쓰기-충돌과-스키마-변경-복구)

### 선언과 이력의 차이만 확인하기

`nuages check`는 앱 구성을 검사한다. 예를 들어 기존 모델에 선택 열을 추가해도 선언 자체가 올바르면 성공한다. `nuages migrations check`는 같은 앱의 모듈과 모델을 마지막 이력과 비교한다. [진단 경로](../crates/nuages/src/data/migration/preflight.rs)는 `make`와 같은 저장 비교와 적용 전의 파일 검사를 사용한다. Rust에서는 `project.migrations().check_history()?`로 호출한다.

- **일치**하면 종료 코드는 0이다. 저장 선언과 이력이 모두 비어 있는 앱도 해당한다.
- **누락**이 있으면 0이 아닌 코드와 함께 기록하지 않은 모델·모듈·열 등의 이름을 표시한다. 이력 디렉터리가 없어도 새로 만들지 않는다. 선언과 선택 기능을 확인한 뒤 `migrations make`로 파일을 만들고 검토한다. 자동 추론할 수 없는 변경은 명시적 이전이 필요한 이유를 확인한다.
- **이력 오류**도 0이 아닌 코드로 중단한다. 파일 번호, 부모 체크섬이나 재현한 연산이 맞지 않으면 배포한 이력을 먼저 복구한다. 손상된 파일을 건너뛰거나 자동 수정하지 않는다.

[Board의 명령 검사](../examples/board/tests/flows/contract.rs)처럼 DB가 없는 환경에서도 실행할 수 있다. 마지막 파일의 원본 바이트가 실제 배포본과 같은지, DB에 어느 단계까지 적용됐는지, 설치된 테이블이 선언과 일치하는지는 파일만으로 확인할 수 없다. 그 확인에는 대상 DB에서 `migrations status`와 `migrations plan`을 사용한다.

### 기록 전에 변경 내용 미리 보기

등록한 저장 선언과 로컬 파일의 차이를 검토할 때 `nuages migrations make --dry-run`을 쓴다. [일반 생성과 같은 비교 및 검사](../crates/nuages/src/data/migration/mod.rs)를 거쳐 다음 이력의 번호 `id`, 파일 형식 `version`, 역적용 지원 여부 `reversible`과 변경 목록 `changes`를 출력한다. 예를 들어 기존 책에 출판사 열을 하나 추가한 경우 다음과 같이 표시된다.

```json
{
  "id": 2,
  "version": 2,
  "reversible": false,
  "changes": [
    {"op": "add_column", "model": "library.Book", "column": "publisher"}
  ]
}
```

- 변경이 없으면 `null`을 출력한다. 두 경우 모두 성공이다. 기록하지 않은 변경을 실패로 처리하려면 `migrations check`를 사용한다. 손상된 이력이나 명시적 결정이 필요한 변경은 미리 보기와 생성 양쪽에서 오류로 알린다.
- Rust에서는 `project.migrations().preview()?`로 `Option<nuages::data::MigrationPreview>`를 받는다. 명시적 변경은 `preview_with(&edits)?`로 확인한 뒤 같은 변경을 `make_with(&edits)?`에 넘긴다. [구조화한 변경](../crates/nuages/src/data/migration/preflight.rs)은 모듈 SQL, 기본값과 기존 행에 채울 값을 출력하지 않는다. 생성하는 이력에는 복원에 필요한 값이 기록된다.
- 미리 보기는 DB와 이력 디렉터리가 없어도 가능하다. 이력 번호를 예약하지 않으며 실제 생성 시 파일을 다시 읽는다. 생성된 파일을 검토한 다음 DB별 SQL과 적용 상태는 대상 DB에서 `migrations plan`과 `migrations status`로 확인한다.

### 자동 변경과 결정할 사항

`make --dry-run`이 이름 변경이나 필수 열 추가에서 멈추면 `--review`로 먼저 후보를 살핀다. [검토 API](../crates/nuages/src/data/migration/draft.rs)는 이력의 마지막 저장 상태와 현재 선언만 비교한다. 기존 행을 읽거나 변환 함수를 호출하지 않는다.

```sh
nuages migrations make --dry-run --review
nuages migrations make --dry-run --review --json
```

| JSON 항목 | 해석 |
| --- | --- |
| `automatic` | 자동 감지한 변경이다. `blocker`가 없으면 일반 미리보기의 변경 목록과 같다. |
| `decisions` | 이름 변경 후보, 문자열 길이 확대, 과거 행에 채울 값 또는 직접 검토할 변경이다. |
| `blocker` | 현재 선언으로 자동 생성할 수 없는 첫 이유다. `null`이면 별도 결정이 없다. 변경이 없으면 두 목록도 비어 있다. |

검토를 마치면 결정할 항목이 있어도 명령은 성공한다. 손상된 이력, 잘못된 선언이나 없는 선행 앱은 오류로 중단한다. `blocker`가 있으면 `automatic`에 표시된 변경도 별도 단계로 나눠야 할 수 있다. 배포 전 일치 여부는 계속 `migrations check`로 확인한다.

- **이름 변경**. 사라진 열과 새 열의 저장 규칙과 키 구성이 호환되면 `rename_column` 후보로 표시한다. 참조 열은 `_id`를 붙이기 전의 필드명을 쓴다. `rename_model`은 등록 이름, 물리 테이블과 참조를 함께 비교한다. 여러 쌍이 맞으면 모두 표시한다. 한 쌍만 맞더라도 기존 데이터의 의미를 확인한 뒤 [열](#일반-열-이름-변경) 또는 [모델](#모델과-테이블-이름-변경) 변경을 직접 지정한다. 삭제는 추론하지 않는다.
- **기존 이름 재사용**. 테이블을 유지하면서 모델 이름과 열 구성을 함께 바꾸면 새 모델을 `manual`로 표시한다. 기존 테이블을 보존하고 모델 이름과 열 변경을 나눠 검토한다. 테이블이나 열의 대소문자만 바꾸려면 다른 중간 이름을 거친다.
- **길이 확대**. 예를 들어 `notes.Note.subject`의 `max_len`을 80에서 160으로 늘렸다면 `nuages migrations make --dry-run --widen notes.Note subject`로 검토한다. `to: null`은 상한 제거다. 인덱스·고유 제약이 걸린 열이나 길이 축소에는 이 지시를 사용할 수 없다. 이전 앱을 모두 교체한 뒤에 긴 값을 쓰기 시작한다.
- **필수 열**. `fill`은 `kind`에 `text`, `integer`, `boolean`을 표시하고 해당하는 길이 상한이나 정수 하한을 보여 준다. `has_default`는 이후 삽입의 기본값 유무다. [기존 행의 값](#기존-행을-명령에서-채우기)은 업무 규칙에 따라 지정한다. 행마다 다르면 [과거 모델을 사용한 데이터 이전](#과거-모델로-데이터-옮기기)을 검토한다.
- **인덱스와 고유 키**. 다른 열의 변경이 자동 생성을 막더라도 새 열이나 변경된 열에 추가할 키를 함께 표시한다. 새 열을 먼저 기록하고 그 열의 키는 별도 파일에서 추가한다. 이름 변경에 따라 함께 이동하는 기존 키는 삭제와 추가로 표시하지 않는다.
- **직접 검토**. `manual`은 한 번의 변경을 안전하게 제안하기 어려운 경우다. 원래 열과 단위, 참조를 보존하고 변경을 나눠 검토한다. `manual_module`은 기존 모듈을 제거했거나 지원하는 버전 전환 없이 정의를 바꾼 경우다. 모듈 SQL과 삽입 기본값의 내용은 표시하지 않는다.

Rust에서는 `project.migrations().review_draft()?`로 `nuages::data::MigrationDraft`를 받는다. 예를 들어 기존 제목의 길이를 늘리고 새 필수 열에 넣을 과거 상태를 확인한 뒤 다음처럼 검토한다. 예시의 `legacy_state`는 앱이 정한 값이다.

```rust
let edits = [
    Upgrade::widen::<Note>("subject"),
    Upgrade::fill::<Note>("state", legacy_state),
];
let preview = project.migrations().preview_with(&edits)?;
```

[Shop의 수량 이전](../examples/shop/tests/commerce/main.rs)은 `MigrationDecision::Fill`과 `FillKind::Integer`를 확인한 뒤 이전 주문의 규칙에 따라 값을 지정한다. [SQLite 검사](../crates/nuages/src/data/migration/draft/tests.rs)는 이름 변경 전후의 키와 값, 이전 이력 바이트, 이후 삽입에 쓰이는 기본값을 대조한다.

앱별 이력은 `nuages migrations make --dry-run --review --app library --name longer_titles` 또는 `files.review_app_draft(&AppMigration::new("library", "longer_titles"))?`로 선택한 앱만 검토한다. 필요한 `--depends`도 함께 지정한다. 검토할 때는 명시적 변경 옵션, `--data`, `--join`을 섞지 않는다. 결정한 후 `--review`와 `--json`을 빼고 선택한 옵션과 `--dry-run`으로 전체 변경을 다시 검사한다. 실제 이력을 기록한 다음 대상 DB의 잠금·복구 계획은 `migrations plan`으로 따로 확인한다.

### 모델과 테이블 이름 변경

Rust 구조체만 바꾸고 `#[model(name = "...", table = "...")]`의 두 값이 그대로면 저장 변경은 없다. 등록 이름이나 테이블이 달라지면 새 선언과 참조를 먼저 맞춘다. 예를 들어 등록 이름을 `stock.Item`에서 `stock.Product`로 바꾸고 테이블도 `id_item`에서 `id_product`로 바꿀 때 다음 순서를 사용한다.

```sh
nuages migrations make --dry-run --rename-model stock.Item stock.Product
nuages migrations make --rename-model stock.Item stock.Product
nuages migrations check
nuages migrations plan
```

- 미리 보기에서 `from`, `to`, `from_table`, `to_table`을 검토한다. 테이블만 바꾸면 `--rename-model stock.Product stock.Product`처럼 현재 이름을 두 번 쓴다. Rust의 `Upgrade::rename_model::<Product>("stock.Item")`도 같은 `preview_with`와 `make_with` 경로를 쓴다.
- [저장 상태 비교](../crates/nuages/src/data/migration/identity.rs)는 이전 정의에서 모델 한 건과 이를 가리키는 외래키 대상만 바꿔 현재 선언과 대조한다. 자기 참조와 조직별 복합키를 포함한다. 열과 제약 등 다른 변경은 별도 파일로 작성한다. 대소문자만 다른 테이블로 옮기려면 중간 이름을 사용한다.
- v6 파일은 이전 파일을 그대로 둔다. 등록 이름만 바꾸면 DDL 없이 적용 기록을 남긴다. 테이블 이동 시 SQLite는 참조를 갱신하고 이름이 들어간 고유 제약·검사식이 있으면 테이블을 재작성한다. PostgreSQL은 같은 트랜잭션에서 제약과 인덱스 이름까지 바꾼다. [서버 실행 계획](../crates/nuages/src/data/migration/server/plan/identity.rs)
- 이전 작성자와 워커를 멈추고 복원 가능한 백업을 확보한 뒤 `migrations apply`를 실행한다. MySQL 8.4.13의 검증 사례에서 테이블 이동과 CHECK 교체를 한 ALTER에 담으면 참조 중인 부모 삭제가 허용됐다. 두 동작을 분리하고 진행 중에는 외래키의 실제 대상과 다음 발급 번호도 확인한다. 중단 후 `status`와 `plan`으로 확인하고 같은 이력의 `apply`로 재개한다. 불일치가 남으면 쓰기를 열기 전에 원인을 확인하고 복원한다. v6은 자동 역적용과 분기 간 자동 병합을 지원하지 않는다. [MySQL 재개 검사](../crates/nuages/src/data/migration/server/mysql/identity.rs)
- 내장 대표 이미지와 첨부파일은 물리 테이블 이름을 소유자로 저장한다. 기존 소유 연결과 적용 완료를 함께 기록하며 파일 본문과 저장 키는 유지한다. 목적지 이름에 소유 데이터가 남아 있으면 먼저 대조한다. [세 DB의 기존 행·제약·파일 연결과 중단 복구](../crates/nuages/src/data/migration/identity_tests.rs)는 `./db verify sqlite pg mysql --migrations=identity`로 확인한다.
- 모델 등록 이름을 바꿔도 `migrations apply`는 권한을 변경하지 않는다. 기본 직원 권한을 쓴다면 앱을 다시 열기 전에 `nuages migrations rename-grants stock.Item stock.Product`로 [직접·그룹 권한의 이전 범위](SECURITY.md#모델-이름을-바꾼-뒤-직원-권한-옮기기)를 확인한다. 검토한 뒤 같은 명령에 `--apply`를 추가한다. 스키마와 권한은 별도 트랜잭션이므로 중간에 중단되면 이력과 두 이름의 권한을 다시 확인한다. 물리 테이블만 바뀌면 이 단계가 필요 없다.
- 업무 권한, 기존 감사와 이벤트는 그대로 남는다. 리소스 이름은 필요한 경우 명시적으로 유지한다. 이전 이름을 담은 대기 작업을 정리하고 캐시와 외부 SQL의 참조도 점검한다. 특히 예전 이름을 다른 용도로 다시 쓰기 전에 남은 권한·이력의 의미를 확인한다.

### 기존 행을 명령에서 채우기

새 저장 열에 이미 존재하는 행이 사용할 값을 명시한다. 예를 들어 메모 앱에 `#[column(default = 42)] pub rank: i64`를 추가하고 기존 행만 다른 값으로 채우려면 다음처럼 실행한다.

```sh
nuages migrations make --dry-run --fill notes.Note rank -6
nuages migrations make --fill notes.Note rank -6
nuages migrations check
nuages migrations plan
nuages migrations apply
```

`--fill`은 등록한 모델, 저장 필드명과 JSON 리터럴 하나를 받는다. 문자열은 셸에서 `'"legacy"'`처럼 JSON 따옴표를 남긴다. 불리언이나 부호 있는 64비트 정수도 쓸 수 있다. 필드의 제약과 현재 변경에 맞지 않으면 이력을 쓰기 전에 거절한다. 여러 필드는 `--fill`을 각각 지정한다. [기존 Upgrade 계획기](../crates/nuages/src/data/migration/upgrade.rs)를 사용한다.

이 예에서 이전 행은 -6이고 이후 새 행의 기본값은 42다. 미리보기에서 값을 생략해도 실제 이력에는 보관되므로 자격 증명이나 개인 데이터를 넣지 않는다. 행마다 다른 계산이나 대량 복사·재개에는 별도 데이터 이전 절차를 사용한다.

### 일반 열 이름 변경

예를 들어 [Agenda의 기존 행사 목록을 옮기는 사례](../examples/agenda/tests/types/rename.rs)에서 장소 `hall`을 `room`으로, 선택 불리언 `visible`을 `approved`로 바꾼다. 새 모델을 선언하고 변경 전 필드와 변경 후 필드를 순서대로 지정한다. 공개 JSON 이름만 바꾸는 경우에는 저장 열을 변경하지 않고 [필드 별칭](MODELS.md#오버라이드와-추가-값)을 사용한다.

```sh
nuages migrations make --dry-run --rename agenda.Event hall room --rename agenda.Event visible approved
nuages migrations make --rename agenda.Event hall room --rename agenda.Event visible approved
nuages migrations check
nuages migrations plan
```

- 등록한 모델의 전체 이름을 사용한다. 여러 열을 바꿀 때는 해당 변경을 한 호출에 모은다. Rust에서 `Upgrade::rename::<Event>("visible", "approved")`를 배열에 넣고 `preview_with`와 `make_with`를 사용해도 같은 v3 변경을 기록한다. 이미 기록한 변경은 다시 지정하지 않는다.
- 문자·정수·불리언·날짜·현지 시각·UTC 일시·고정 소수점·JSON 문서와 관계 열을 지원한다. 타입, 정밀도, 기본값, 길이와 NULL 허용 등 저장 규칙을 유지한다. 이전 열은 새 선언에서 없어야 하며 새 이름은 기존 열과 대소문자만 달라서는 안 된다.
- 단일 고유 열과 `unique(...)`·`index(...)`의 구성 열은 모델 선언에서도 이름을 바꾼다. 한 키에 여러 열이 있으면 구성과 순서를 그대로 유지한다. 고유성 추가·제거, 구성 열 순서 변경, 모델 검사식 변경은 별도 파일로 기록한다. [Supply의 품번 이전](../examples/supply/README.md#기존-상품의-고유-품번-옮기기)은 저장 열 `code`를 `sku`로 바꾸면서 기존 공개 응답을 유지한다.
- 예를 들어 `Upgrade::rename::<Item>("location", "rack")`은 같은 대상을 참조하는 관계 열 `location_id`를 `rack_id`로 바꾼다. [변경을 작성할 때](../crates/nuages/src/data/migration/upgrade.rs) 모델 필드명을 저장 열 이름으로 해석하고 이력을 재생할 때는 기록된 열 이름을 사용한다. 정수·UUID 참조, 삭제 규칙과 조직별 복합 외래키의 범위가 같아야 한다. 기본 키, 조직 기준 열 자체, 버전 열과 모델 `check(...)`의 피연산자는 이 연산에서 제외한다.
- 적용 전에 이전 앱과 워커를 중지하고 복원 가능한 백업을 준비한다. v3 이름 변경은 자동 역적용할 수 없다. SQLite는 테이블을 재작성한 후 참조를 확인한다. [서버용 SQL](../crates/nuages/src/data/migration/server/plan/rename.rs)은 PostgreSQL에서 열과 관련된 명시적 제약·인덱스 이름을 한 트랜잭션에서 갱신한다. MySQL은 열 하나와 해당 검사식·인덱스 이름을 한 번의 `ALTER TABLE`로 갱신한다. InnoDB가 유지한 외래키 이름은 이력에서 추적한다.
- 중단 시 `migrations status`와 `migrations plan`으로 확인하고 같은 이력에서 `apply`를 재시도한다. [MySQL 복구](../crates/nuages/src/data/migration/server/mysql/rename.rs)는 중단된 단계의 열·키 구성·참조 규칙과 다음 번호를 대조한다. [세 엔진의 기존 데이터와 제약 검사](../crates/nuages/src/data/migration/upgrade_tests/rename/constrained.rs)는 `./db verify sqlite pg mysql --migrations=columns`로 실행한다.

### 자동 감지 범위

- [저장 상태 비교](../crates/nuages/src/data/migration/schema.rs)는 모델·모듈 생성, 기본값 및 고유성 제약이 없는 NULL 허용 열 추가, 기존 모델의 `index(...)`, `unique(...)`, `check(...)`, 지원 엔진에서 `unique_if(...)` 추가·제거를 지원한다. 필수 열 추가, 이름 변경, [문자열 길이·소수 정밀도·NULL 허용 변경](#p22-기존-열의-범위와-값-변환)은 명시적으로 기록한다. 열 삭제와 기존 타입 변경은 자동으로 추론하지 않는다. 열의 선언 순서, 레이블과 공개 필드 목록만 바꾸면 새 파일이 생기지 않는다.
- [Tag 예제](../crates/nuages/src/data/tests.rs)에서 `slug: Option<String>`을 추가하면 기존 키와 이름은 유지되고 새 값은 NULL이다. [서버 DB 검사](../crates/nuages/src/data/migration/server/tests.rs)는 같은 이력의 동시 적용, 중단 후 재개, 기존 행과 키 발급 이력, 참조·고유성 제약 및 재시작을 다룬다.
- [게시판](../examples/board/src/lib.rs)의 계정·세션·권한·감사·글과 선택한 이미지·알림 모듈은 한 이력에 들어간다. 여러 리소스에서 같은 모델을 사용해도 테이블은 한 번 만든다. 새 모듈을 추가할 수 있다. 이미 기록된 SQL을 임의로 변경하거나 제거할 수 없다. [작업 모듈](#작업-모듈의-저장-버전)은 검토한 버전 전환만 지원한다. 계정 테이블 이름도 첫 설치 전에 정한다.
- [서버 SQL 생성기](../crates/nuages/src/data/migration/server/plan.rs)는 참조 대상 테이블을 만든 뒤 모델의 외래키를 별도 제약으로 추가한다. PostgreSQL의 모델 문자열은 `COLLATE "C"`, MySQL은 `utf8mb4_0900_bin`을 사용한다. [정렬과 후행 공백](https://dev.mysql.com/doc/refman/8.4/en/charset-unicode-sets.html)

### 선언한 제약과 설치된 제약 확인하기

[Books](../examples/books/README.md)처럼 기존 자료를 유지하는 앱은 변경 전에 선언을 검토하고 적용 후 같은 항목을 대조한다. 두 명령 모두 JSON을 출력한다.

```sh
nuages migrations constraints
nuages migrations constraints --verify
```

- `Project::constraint_plan()`은 설정된 엔진과 모델에서 [제약 목록](../crates/nuages/src/data/migration/constraints.rs)을 만든다. DB에 접속하거나 마이그레이션 파일을 생성하지 않는다. `verified: false`는 설치 여부를 조사하지 않았다는 뜻이다.
- `Project::verified_constraints().await`는 기존 DB를 열어 키의 열 순서·전체 인덱스 여부·유일성을 대조하고, 앱 시작에 쓰는 이력과 스키마 검사를 통과해야 `verified: true`로 반환한다. 필수 파일, 적용 단계, 저장된 카탈로그 지문과 현재 구조가 일치해야 한다. 누락된 인덱스나 유일 키는 테이블과 열을 알려준다. 승인되지 않은 DB 쓰기나 DDL을 실행하지 않는다. 기존 SQLite 파일이 없으면 새로 만들지 않고 실패한다.
- 목록은 앱 모델의 물리 테이블과 열, 필수 값, 최대 길이·최솟값, 단일·복합 고유 키, 인덱스, 참조 열과 삭제 규칙, 이름 있는 검사식을 다룬다. 조직 참조는 양쪽의 조직 열을 포함한다. 모듈의 내부 테이블과 모든 타입 검사를 목록에 풀어 쓰지 않는다. 동시 DDL이 진행 중이면 확인을 마치고 다시 검사한다. 앱에서 실행하는 사용자 검증기의 정확성이나 과거 데이터 전체를 인증하지 않는다.
- `model_supports_partial_index`는 모델에서 아래 제한된 조건을 표현할 수 있음을 뜻한다. `engine_supports_partial_index`는 [SQLite](https://www.sqlite.org/partialindex.html)와 [PostgreSQL](https://www.postgresql.org/docs/17/indexes-partial.html)에서 참이다. [MySQL의 일반 인덱스 구문](https://dev.mysql.com/doc/refman/8.4/en/create-index.html)에는 부분 인덱스의 `WHERE`가 없어 해당 엔진의 계획 생성과 적용은 DDL을 실행하기 전에 `unique_if`가 있는 테이블을 알려주며 실패한다.

### 조건에 맞는 행의 고유 키

[Books의 선택형 수령 예약](../examples/books/src/holds.rs)은 취소 시각이 없는 예약만 한 권당 하나로 제한한다. 취소한 예약은 여러 개 남을 수 있다. 아래처럼 조건을 마지막에 적는다.

```rust
#[derive(Model)]
#[model(name = "library.Hold", table = "library_hold",
        index(book), unique_if(book, released_at.is_null()))]
struct Hold {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    book: Ref<Book>,
    released_at: Option<UtcDateTime>,
}
```

- `unique_if(branch, code, active)`는 `active`가 참인 행끼리 지점과 코드 조합을 비교한다. `!active`는 거짓인 행만 고른다. 불리언 값 자체가 NULL이면 두 조건 모두 충족하지 않는다. 선택 가능한 스칼라 열의 `is_null()`과 `is_not_null()`도 사용할 수 있다. 여러 조건을 엮거나 SQL 문자열을 넘기는 문법은 지원하지 않는다.
- 조건에 맞는 행이라도 키의 구성 열에 NULL이 있으면 일반 고유 인덱스처럼 서로 충돌하지 않는다. 모든 행에 대한 고유성, 관계 대상의 유일성, `get_or_create`가 요구하는 전체 키는 별도로 선언한다.
- 모델을 바꾼 뒤 `migrations make --dry-run`으로 기존 테이블의 `alter_conditional_unique`를 확인한다. `migrations constraints`의 `conditional_unique`에는 이름과 물리 열, 조건이 나온다. 이름은 [테이블·열 순서·조건](../crates/nuages/src/data/migration/keys/conditional.rs)에서 결정한다. 일반 인덱스와 예전 이력에 조건 메타데이터를 추가하지 않는다.
- 새로 설치하거나 이전 인덱스로 되돌릴 때는 해당 조건 안에서만 중복을 검사한다. 충돌 시 키의 실제 내용 대신 영향받은 행 ID를 보고한다. 업무 담당자가 중복을 해결한 뒤 같은 이력을 다시 적용한다. 조건이나 키에 쓰는 열을 바꾸거나 삭제하려면 먼저 해당 인덱스를 별도 이력에서 제거한다.
- `migrations constraints --verify`는 인덱스 이름과 열 외에도 SQLite의 저장된 DDL과 PostgreSQL의 인덱스 정의를 포함한 카탈로그 지문을 대조한다. 이름과 열을 유지한 채 조건만 바꿔도 실패해야 한다. 외부 읽기 매핑에는 이 지문이 없어 조건부 인덱스를 검증했다고 간주하지 않는다. [실제 중복·재시도·역적용·조건 변경 검사](../crates/nuages/src/data/migration/key_tests/conditional.rs)는 필요한 엔진을 골라 `./db verify sqlite pg mysql --migrations=keys`로 실행한다.

예를 들어 취소한 예약을 제외하고 좌석이 유일해야 한다면, 활성 좌석을 별도 테이블에서 고유 키로 관리하고 취소와 해제를 같은 트랜잭션으로 처리할 수 있다. 기존 테이블 구조를 유지해야 한다면 대상 DB에서 보장되는 제약과 데이터 이전을 따로 설계한다. 앱의 사전 중복 검사만으로 동시 쓰기를 막을 수 있다고 간주하지 않는다.

**이력이 갈라졌을 때.** 적용한 순서가 다르거나 파일 내용이 바뀌었거나 서버용 DDL이 달라진 경우를 구분한다. 체크섬 차이는 저장된 값과 로컬 값의 앞 12자리로 어느 배포본을 찾아야 할지 안내한다. 비교에는 전체 체크섬을 사용한다. 형식이 잘못된 이력 값은 출력하지 않는다. 그 DB에 배포했던 코드와 이력을 복원하고 [그 이력을 기준으로 다른 분기를 병합](#이력-분기와-순서를-보존하는-병합)한다. 적용 이력이나 기존 파일을 새 값으로 덮어쓰지 않는다.

### 조직별 복합 제약

[상품 모델](../examples/shop/src/models.rs)의 `scope = organization`, `unique(organization, code)`, `index(organization, category)`에는 Rust 필드명을 순서대로 적는다. 마이그레이션은 참조 필드를 실제 저장 열로 해석하고 세 DB에서 다음 규칙을 적용한다.

- `UNIQUE(organization_id, code)`로 같은 조직 안의 코드 중복을 막는다. 다른 조직은 같은 코드를 쓸 수 있다. `(organization_id, category_id)`에는 선언한 순서대로 인덱스를 만든다.
- 조직별 모델마다 `UNIQUE(organization_id, id)`를 자동으로 만든다. 상품의 `(organization_id, category_id)`는 분류의 `(organization_id, id)`를 참조한다. 분류를 지정하지 않으면 `category_id`만 NULL이고, 지정했다면 다른 조직의 분류를 연결할 수 없다. 양쪽 모델의 조직 필드명이 달라도 같은 조직 테이블을 참조해야 한다.
- 조직 기준 필드는 별도의 조직 모델을 가리키는 필수 참조다. 조직별 모델에서 범위 없는 대상으로 연결할 수 있는 경우는 이 조직 참조와 등록한 계정 참조다. 범위 없는 모델에서 조직별 모델을 직접 참조할 수 없다. 조직별 모델의 참조는 `on_delete = Restrict`를 사용한다.
- `i64`는 SQLite의 `INTEGER`, 서버 DB의 부호 있는 `BIGINT`에 저장한다. 예를 들어 `#[column(min = 0)]`은 재고나 최소 통화 단위 금액에 음수를 저장하지 못하도록 DB에 `CHECK`를 만든다.

MySQL의 일반·고유 인덱스에 들어가는 문자열에는 `max_len`이 필요하다. utf8mb4 문자는 최대 4바이트, BIGINT와 정수 참조는 8바이트, UUID 참조는 36자 기준이다. [키의 전체 길이 검사](../crates/nuages/src/data/migration/server/plan.rs)는 네이티브 DECIMAL의 정수·소수 자릿수와 일반 `WideDecimal<P, S>`의 P+1자도 구분한다. 키 하나가 3,072바이트 또는 16열을 넘으면 적용 전에 중단한다. 예를 들어 정수 조직 키와 상품 코드를 함께 쓰면 코드의 최대 길이는 766자다. 접두사만 비교하는 인덱스로 바꾸지 않는다. 페이지 크기와 행 형식에 따라 실제 DB 한도가 더 작을 수 있다. [InnoDB 제한](https://dev.mysql.com/doc/refman/8.4/en/innodb-limits.html)

조직 기준, 조직별 참조에 필요한 `UNIQUE(organization_id, id)`와 복합 외래키는 테이블을 만들 때 설치한다. 기존 테이블의 조직 기준·정수 하한 변경이나 복합 외래키 열 추가에는 별도 전환이 필요하다. [세 DB의 공통 검사](../crates/nuages/src/data/migration/composite.rs)는 직접 SQL로 조직 간 연결, 코드 중복, 하한 위반의 거부와 인덱스 열 순서를 확인한다.

### 공개 계정 키를 UUID로 전환하기

[계정 설정](../crates/nuages/src/auth/identity.rs)에서 로그인과 권한 관리에 쓰는 내부 계정마다 하나의 공개 UUID를 발급할 수 있다. 정지된 계정도 포함한다. 공개 테이블의 기본 키는 UUIDv4이며 `principal_id`는 기존 정수 계정을 참조하는 고유 외래키다. 업무 테이블의 `UuidRef<Person>`에는 UUID 자체가 들어간다. 사용자명은 표시용으로 함께 저장하고 원본과 대조한다. 사용자명으로 계정을 연결하지 않는다.

```rust
use nuages::prelude::*;

struct Person;
impl Entity for Person {
    const TABLE: &'static str = "public_person";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
    const KEY_KIND: Kind = Kind::UuidKey;
}

let accounts = Accounts::username().uuid_identity::<Person>();
```

[새 앱](../crates/nuages/tests/storage/account_identity.rs)은 처음부터 이 설정과 `#[column(from_actor, on_delete = Restrict)] author: UuidRef<Person>`을 사용한다. 회원 모델의 계정 열도 `UuidRef<Person>`이다. `actor.public_id()`와 `actor.uuid_key_for::<Person>()`으로 공개 키를 읽고, 신뢰하는 로컬 작업에서는 `app.command_uuid(key).await?`를 사용한다. `Actor.id`는 계정 관리용 내부 정수다. 응답·관계·감사 조회에는 공개 키를 쓴다. 원래 감사 행의 행위자 번호는 유지한다.

**[이전 앱 전환](../crates/nuages/tests/storage/account_identity/transition.rs)은 두 배포로 나눈다.** 기존 로그인 설정과 `user_model::<Login>()`을 사용했다면 두 단계 모두 그대로 유지한다. 각 대상 DB에서 먼저 복원 가능한 백업과 이전 앱·이력 묶음을 확보한다.

1. 기존 `Ref<Login>`과 정책을 유지한 채 계정 설정에 `.prepare_uuid_identity::<Person>()`을 붙인다. `nuages migrations make`로 `uuid_identity` 모듈을 기록한다. 구 프로세스의 쓰기를 멈추고 `plan`, `apply`, `status`에서 준비 완료를 확인한다. 기존 계정은 300개씩 읽고 묶어서 저장하며 준비 전체가 한 트랜잭션이다. 준비된 앱은 정수 키로 계속 동작하며 이때 생성되는 계정도 가입과 같은 트랜잭션에서 UUID를 받는다.
2. 준비된 DB와 이력의 백업을 갱신하고 쓰기와 작업자를 중지한다. 설정을 `.uuid_identity::<Person>()`으로 바꾸고 계정을 참조하는 모든 열과 정책을 UUID 타입으로 바꾼다. 다음과 같이 새 프로젝트의 이력을 **한 번** 작성한다. 필드명은 Rust 이름이다.

```rust
project.migrations().make_with(&[
    Upgrade::account_uuid::<Draft>("author"),
    Upgrade::account_uuid::<Access>("user"),
    Upgrade::account_uuid::<Mention>("person"),
])?;
```

3. v3 전환 파일을 검토하고 `nuages migrations plan`, `nuages migrations apply`, `nuages migrations status` 순으로 적용한다. 공개 UUID와 기존 회원·작성자·감사 내역을 대조한다. **첫 활성화는 모든 계정의 인증 세대를 높이고 기존 세션·복구 링크·이메일 확인 요청·API 토큰을 폐기한다.** 다시 로그인하고 필요한 토큰을 재발급한다. 완료한 상태에서 다시 적용해도 자격 증명을 반복 폐기하지 않는다.

[전환 대상](../crates/nuages/src/data/migration/account.rs)은 같은 열 이름과 NULL 허용 여부를 유지하는 `Restrict` 계정 참조다. 기존 인덱스와 조직별 복합 고유 키를 보존한다. 조직 기준 열 변경, 참조 열의 검사식, 이름·타입·제약의 다른 변경은 함께 처리하지 않는다. 빈 DB에서는 전체 이력을 순서대로 재생한다. 다른 개발 분기와 병합할 때는 이 전환을 하나의 추가 작업으로 합칠 수 없으므로 v3 파일을 보존하고 독립 변경을 뒤에 기록한다. 일반 테이블의 기본 키 교체와 로그인용 정수 테이블 교체는 지원하지 않는다.

**중단과 복귀** · SQLite는 새 테이블에 복사한 값을 검증하고 PostgreSQL은 잠근 테이블의 변경을 한 트랜잭션에 적용한다. [MySQL](../crates/nuages/src/data/migration/server/mysql/account.rs)은 원래 정수 키를 임시 열에 보존하고 UUID를 대조한 뒤 새 외래키를 설치하며 임시 열을 제거한다. 변환 중에는 이전 앱을 실행하지 않는다. 스키마 적용과 [활성화 상태](../crates/nuages/src/auth/identity.rs)는 커밋 시점이 다르다. `status`에서 적용 단계와 UUID 상태를 모두 확인하고, 일시 중단이라면 같은 소스와 이력으로 `apply`를 다시 실행한다. 준비를 건너뛰었거나 매핑이 다르면 UUID를 다시 발급하지 말고 [검증된 백업](OPERATIONS.md#백업과-복원)에서 기존 연결을 복원한다. 이 전환은 `revert` 대상이 아니다. 복귀할 때는 같은 시점의 DB·첨부·앱·이력을 함께 복원하고 복원된 자격 증명의 회수 상태를 다시 확인한다.

### 기존 주문의 열 이름 변경과 통화 채우기

과거 주문이 모두 원화였음을 확인한 앱에서 `Purchase.old_reference`를 `reference`로 바꾸고, `#[column(max_len = 3)] currency: String`을 추가하는 예다. 모델의 등록 이름과 테이블 이름은 유지한다. 변경한 모델을 등록한 프로젝트에서 이력을 **만들 때 한 번** 다음 코드를 실행한다.

```rust
use nuages::prelude::Upgrade;

project.migrations().make_with(&[
    Upgrade::rename::<Purchase>("old_reference", "reference"),
    Upgrade::fill::<Purchase>("currency", "KRW"),
])?;
```

- [일반 열 이름 변경](#일반-열-이름-변경)의 `rename`은 변경 전후의 Rust 필드명을 사용한다. 주문의 통화를 채우는 연산은 아래처럼 별도로 지정한다.
- `Upgrade::widen::<Event>("title")`로 문자열의 `max_len`을 늘리거나 제거한다. 이전 앱이 40자까지만 받는 동안은 긴 값 쓰기를 시작하지 않는다. 상한을 낮출 때는 [기존 값의 길이 검사](#p22-기존-열의-범위와-값-변환)를 먼저 거친다.
- `Upgrade::fill_bool::<Event>("verified", true)`는 새 필수 불리언에 기존 행만 `true`로 채운다. `#[column(default = false)]`를 별도로 붙이면 이후 생략한 행은 `false`다. 기본값이 없으면 새 행을 넣을 때 값을 지정해야 한다.
- `fill`은 새 필수 문자열 열에 기존 행이 사용할 값을 지정한다. 길이 제한을 확인하고 NUL 문자를 거부한다. 값은 이력 파일과 `plan`에 표시되므로 비밀을 넣지 않는다. DB에 기본값이 남지 않아 새 주문마다 통화를 명시해야 한다. 여러 통화가 섞인 기존 주문은 행마다 근거에 따라 통화를 구별하는 별도 전환이 필요하다.
- 같은 테이블의 다른 변경은 별도 파일로 나눈다. 생성한 파일을 검토해 모델 변경과 함께 저장한다. 이후 빈 DB 설치와 기존 DB 업그레이드에서는 같은 파일로 `plan`, `apply`, `status`를 사용한다. 앱을 시작할 때 `make_with`를 반복 호출하지 않는다.

**적용 전에는 쓰기를 중지하고 백업과 임시 공간을 확보한다.** 기존 행의 키·관계와 감사 참조를 유지하고 과거에 발급한 키가 삭제된 경우에도 다음 번호가 뒤로 가지 않도록 한다. [주문·상세 행 업그레이드 검사](../crates/nuages/src/data/migration/upgrade_tests.rs)

- SQLite 3.38 이상에서는 [테이블 재작성 절차](https://www.sqlite.org/lang_altertable.html#making_other_kinds_of_table_schema_changes)를 따른다. 전용 연결에서만 외래키 동작을 잠시 끄고, 새 테이블로 복사한 행 수와 전체 값을 원본과 대조한다. 과거 키 발급 이력인 `sqlite_sequence`를 보존한 뒤 테이블을 교체하고 관리 인덱스를 다시 만든다. 커밋 전 `foreign_key_check`를 실행하고 연결의 외래키 설정을 복원한다. [외래키 동작](https://www.sqlite.org/foreignkeys.html#fk_schemacommands) 사용자가 별도로 설치한 뷰·트리거의 재작성은 지원하지 않는다.
- PostgreSQL은 [열과 제약 이름 변경](https://www.postgresql.org/docs/17/sql-altertable.html), NULL 허용 열 추가, 값 채우기와 대사, 필수·길이 제약 적용을 한 트랜잭션에서 수행한다.
- MySQL은 [열과 CHECK 변경](https://dev.mysql.com/doc/refman/8.4/en/alter-table.html)을 같은 DDL로 처리한다. 먼저 NULL 허용 열을 추가하고 비어 있는 행만 채운다. 지정한 값과 다른 행이 남으면 중단한다. 암묵적 커밋 후 재개할 때 열의 타입·NULL 허용·기본값과 실제 검사식도 대조한다. 전체 값이 일치하면 필수·길이 제약을 설치한다. 기존 열을 바꿀 때는 [다음 발급 번호](https://dev.mysql.com/doc/refman/8.4/en/innodb-auto-increment-handling.html)를 유지한다. DDL 완료와 이력 갱신 사이에 중단되면 실제 구조, 다음 발급 번호와 값 채우기 결과를 재검사한다.

### 파일과 적용 기록

[번호 이력 파일](../crates/nuages/src/data/migration/mod.rs)은 번호, 선행 번호와 지문, 변경 전후의 저장 상태, 순서가 있는 변경 연산과 역방향 지원 여부를 담는다. 새 테이블·모듈과 선택 열 추가는 v2, 이름·값·단위·길이·정밀도·NULL 허용·기본값·참조의 명시적 변경은 v3, 기존 모델의 인덱스·고유 제약 변경은 v4, 모델 검사식 변경은 v5, 모델·테이블 이름 변경은 v6, 등록한 사용자 정의 데이터 이전과 내장 열 변환은 v7, 명시적 열·테이블 삭제는 v8로 기록한다. [P0의 v1 파일](../crates/nuages/src/data/migration/tests.rs)은 당시 SQLite SQL까지 검증해 읽고 원본 지문을 유지한다. 모든 형식에서 저장 상태와 명시한 지시로 변경을 다시 계산한다. 조직 기준·복합 키·인덱스·정수 하한은 사용하는 모델의 스냅샷에만 포함한다. 이 속성이 없는 기존 이력은 같은 SQL로 재생한다. 서버용 SQL은 모델 정의와 [등록된 모듈의 DB별 정의](../crates/nuages/src/db/ddl.rs)에서 생성한다. 파일에 저장한 임의 SQL을 다른 방언으로 치환해 실행하지 않는다.

각 DB의 `nuages_migrations`에는 번호·파일 지문·상태·완료한 단계 수·적용 시각을 기록한다. 서버 DB에서는 대상별 실행 SQL과 실제 카탈로그의 지문도 보관한다. 이력 검사에는 열·기본값·인덱스·제약 등 저장 동작을 바꾸는 정의를 포함한다. 행 수나 현재 시퀀스 값은 기록 지문에 포함하지 않는다.

적용된 파일의 지문이 다르면 버전 관리에서 원본을 복원한다. 같은 선행 상태에서 여러 사람이 변경했을 때도 이미 적용한 파일은 보존한다. 미적용 변경은 선언을 합친 뒤 순서와 의존성을 다시 확인한다. 같은 번호의 파일을 자동으로 덮어쓰지 않는다.

### 과거 모델로 데이터 옮기기

모델 두 개에 걸친 계산이나 앱에 고유한 변환은 [`DataMigration`](../crates/nuages/src/data/migration/data_step.rs)으로 등록한다. 출발 열과 대상 테이블이 함께 존재하는 시점에 저장 정의 파일을 먼저 만든다. 기존 복사·채우기처럼 선언만으로 실행할 수 있는 변경은 그 연산을 그대로 사용한다.

```rust
use nuages::prelude::*;

async fn copy_rates(mut db: Historical<'_>) -> Result<()> {
    let mut after = None;
    loop {
        let lines = db.page("billing.Line", after, 100).await?;
        if lines.is_empty() { break; }
        for line in lines {
            after = Some(line.id());
            let product = line.reference("item_id")?.ok_or(Error::Storage)?;
            let item = db.get("billing.Item", product).await?;
            let rate = item.integer("price")?.ok_or(Error::Storage)?;
            let units = line.integer("quantity")?.ok_or(Error::Storage)?;
            let amount = rate.checked_mul(units).ok_or(Error::Constraint)?;
            db.update("billing.Line", line.id(), &[("total", HistoricalValue::Integer(amount))]).await?;
        }
    }
    Ok(())
}

fn register(app: App) -> App {
    app.data_migration(DataMigration::new(
        "billing.copy_rates", 1, &["billing.Line", "billing.Item"],
        |db| Box::pin(copy_rates(db)),
    ))
}
```

이 예는 기존 가격이 고정돼 있고 `total`은 아직 사용하지 않는다는 전제에서 실행한다. 이미 쓰는 데이터는 원본과 대상의 일치 조건부터 확인한다. [계산과 역변환 예제](../crates/nuages/src/data/migration/data_step_tests.rs)는 다른 작성자가 결과를 바꿨다면 역적용을 거부한다.

```sh
nuages migrations make
nuages migrations make --dry-run --data billing.copy_rates 1
nuages migrations make --data billing.copy_rates 1
nuages migrations check
nuages migrations plan
```

- 등록만으로 파일을 만들거나 데이터를 바꾸지 않는다. Rust에서는 `migrations.preview_data("billing.copy_rates", 1)?`와 `make_data`를 쓴다. 같은 이름·버전이 이미 기록됐다면 새 파일을 만들지 않는다. 분기한 이력에 이 변환이 있으면 자동으로 섞지 않는다.
- 이름은 영문자·숫자·마침표·밑줄·하이픈으로 구성하며 하이픈으로 시작하지 않는다. 양의 정수 버전과 접근할 모델 목록을 지정한다. `source(include_str!("copy_rates_v1.rs"))`를 추가하면 해당 소스의 지문만 기록해 이후 변경을 검사한다. 외부 헬퍼나 의존성까지 추적하지 않으므로 각 버전의 코드는 별도로 보존한다. 버전이나 접근 모델, 지문, 역방향 지원이 이력과 다르면 실행 전에 거부한다.
- [`Historical`](../crates/nuages/src/data/migration/historical.rs)은 이력 시점의 등록 이름과 물리 열 이름을 사용한다. `field`로 타입과 제약을, `related_model`로 참조 대상을 확인한다. `page`는 키 순서로 읽는다. `find`는 일치하는 행이 없으면 `None`, 중복이면 오류다. `insert`는 정수 또는 UUID 키를 발급하고 `update`는 지정한 행의 열만 바꾼다. 기본 키·버전 카운터는 재지정할 수 없다.
- 운영자가 실행하는 신뢰된 코드다. 요청 권한, 조직 필터, 모델 저장 훅과 일반 CRUD 감사가 적용되지 않는다. 조직별 입력 조건은 이전 코드에서 직접 확인한다. 계정 같은 모듈 테이블은 이 경로로 열지 않는다. 외부 발송이나 다른 DB 쓰기를 섞지 말고 실패를 호출자에게 반환한다.
- 백업 후 관련 작성자와 워커를 멈추고 `migrations apply`를 실행한다. 한 데이터 파일의 변경과 완료 기록은 같은 트랜잭션에서 확정한다. 실패하면 입력을 복구하고 `status`와 `plan`을 확인한 다음 같은 이력으로 재시도한다. MySQL에서 앞서 완료한 DDL은 남는다. `page` 크기는 읽는 행 수만 나누며 별도 커밋 지점이 아니다. 장기 온라인 복사에는 [구간별 이전](#온라인-구간별-복사와-대사)을 검토한다.
- SQLite에서 같은 트랜잭션에 테이블 재작성이 포함되면 [임시 트리거](../crates/nuages/src/data/migration/sqlite/references.rs)가 데이터 이전 중 모델의 외래키와 조직별 참조를 검사한다. 잘못된 삽입·수정은 해당 문장에서 취소돼 함수가 오류를 처리한 뒤에도 원래 행이 유지된다. 함수의 실행이 끝나면 트리거를 제거하고 커밋 전 전체 참조도 확인한다.
- 역방향 함수가 있으면 `.reverse(|db| Box::pin(restore(db)))`로 같은 버전에 등록한다. 기본값은 역적용 불가다. 마지막 파일의 복원 조건을 확인한 다음 `migrations plan --reverse`, `migrations revert`를 사용한다. 역방향 함수가 실패하면 적용 상태도 유지한다. 빈 설치에서도 모든 파일이 재생되므로 예전 등록과 빈 입력 처리를 유지한다.

### P22 기존 열의 범위와 값 변환

**기존 값을 그대로 둘 수 있으면** [`Upgrade`](../crates/nuages/src/data/migration/upgrade.rs)로 새 저장 규칙을 기록한다. **값의 표현이나 단위가 달라지면** 같은 모델에 새 열을 두고 변환 결과를 대조한다. 두 경우 모두 적용 전 백업을 준비하고 관련 쓰기와 워커를 중지한다. 파일 형식은 v3·v7을 유지하지만 새 연산을 모르는 이전 실행 파일은 이 이력을 읽을 수 없다.

#### 기존 열의 규칙 변경

모델 선언을 바꾸고 `preview_with`로 대상 열과 변경 종류를 확인한 뒤 `make_with`로 v3 파일을 만든다. 예를 들어 `Offer`의 `label`을 두 글자로 제한하고 `cost`를 `Decimal<6, 2>`에서 `Decimal<5, 2>`로 바꾸며 `starts`를 필수 `UtcDateTime`으로 지정한다.

```rust
let changes = [
    Upgrade::narrow::<Offer>("label"),
    Upgrade::precision::<Offer>("cost"),
    Upgrade::nullability::<Offer>("starts"),
];
let migrations = project.migrations();
if let Some(preview) = migrations.preview_with(&changes)? {
    println!("{preview:#?}");
}
// 검토한 변경을 기록한다.
migrations.make_with(&changes)?;
```

| 연산 | 적용 조건과 기존 값 |
| --- | --- |
| `narrow` · `widen` | 일반 문자열의 상한을 새로 두거나 낮출 때 `narrow`, 늘리거나 없앨 때 `widen`을 쓴다. 후행 공백까지 문자 수로 센다. `"가🪐 "`는 세 글자다. 긴 문자열을 잘라 저장하지 않는다. |
| `precision` | `Decimal<P, S>`의 전체 자릿수 `P`만 바꾼다. `1 ≤ P ≤ 18`, `0 ≤ S ≤ P`이고 소수 자릿수 `S`는 유지한다. 위 비용의 허용 범위는 `-999.99`부터 `999.99`까지다. |
| `nullability` | `String`, `i64`, `bool`, `Decimal`, `Date`, `LocalTime`, `UtcDateTime`에 `Option`을 추가하거나 제거한다. 필수 전환 전에 [기존 NULL을 채우고 대사한다](#구간-복사-후-필수-열로-전환하기). |
| `literal_default` · `bool_default` | [정수·문자열](#일반-정수와-문자열의-기본값)과 [불리언](#기존-열의-최소값과-기본값)의 삽입 기본값을 각각 변경한다. 이후 삽입할 때 열을 생략한 경우에만 적용한다. 기존 NULL도 그대로 둔다. |

한 열에는 한 파일당 한 가지 변경을 지정한다. 기존 기본값이 새 길이나 하한에 맞지 않으면 기본값부터 별도 이력으로 조정한다. 기본 키, 참조, 조직 기준 열과 버전 열은 대상에서 제외한다. 관련 인덱스·고유 제약·모델 검사식은 별도 단계에서 처리한다. [축소와 재확대 사례](../crates/nuages/src/data/migration/units/tests/size.rs)

#### 원본 열을 남겨 두고 변환하기

`sales.Quote`에 `raw_price: Option<Decimal<6, 3>>`가 있을 때 `price: Option<Decimal<5, 2>>`를 추가한다. 대상은 같은 과거 모델의 **별도 NULL 허용 열**이어야 하며 단일·복합 고유 제약이나 모델 검사식에 참여할 수 없다. 두 열이 있는 앱에 [내장 변환](../crates/nuages/src/data/migration/historical/convert.rs)을 등록한다.

```rust
let app = app.data_migration(DataMigration::convert(
    "sales.quote_price", 1, "sales.Quote", "raw_price", "price",
));
```

1. `nuages migrations make`로 새 열의 이력을 기록한다. 변환 전에 실제 값을 따로 검사하려면 이 시점의 배포본으로 `migrations plan`, `migrations apply`를 실행해 열부터 준비한다.
2. `nuages migrations make --dry-run --data sales.quote_price 1`로 출발·대상 열을 확인하고 `nuages migrations make --data sales.quote_price 1`로 v7 파일 하나를 만든다. `1`은 등록한 작업의 양의 정수 버전이다. 이미 기록된 이름·버전의 열이나 구현 종류를 바꾸지 않는다. 새 설치를 위해 기존 등록도 유지한다.
3. 대상 DB에서 `nuages migrations status`, `nuages migrations plan`을 확인한다. **첫 미적용 파일**이 내장 변환일 때만 그 파일의 기존 행을 읽어 검사한다. 앞에 열 추가나 다른 작업이 남아 있으면 뒤에 나열된 변환의 데이터 검사까지 끝났다고 볼 수 없다. `--dry-run`은 DB를 읽지 않는다.
4. `nuages migrations apply`는 남은 파일을 순서대로 적용한다. 행마다 변환 결과를 다시 계산해 대상이 SQL NULL일 때만 채운다. 원본 NULL은 NULL로 유지하고 이미 같은 값은 건너뛴다. 다른 값이 있으면 덮어쓰지 않고 중단한다. 원본과 결과를 대조하고 읽기·쓰기 경로를 전환한다. 값을 필수로 바꾸려면 누락분을 처리한 후 별도 `nullability` 이력을 만든다.

| 원본 | 허용하는 대상과 조건 |
| --- | --- |
| `String` | `String`, `i64`, `Decimal`, `Date`, `LocalTime`, `UtcDateTime`. 정수 문자열은 `-7`처럼 표준 표기를 사용한다. `+1`, `01`, 앞뒤 공백은 거부한다. 소수와 시각은 [모델 입력 규칙](#p7-타입별-왕복과-호환)을 따른다. |
| `i64`, `Decimal` | `String`, `i64`, `Decimal`. 숫자값을 보존한다. 위 소수 열의 `12.340`은 `12.34`로 변환하고 `12.341`은 거부한다. 정수 `125`를 `125.00`으로 옮긴다. 센트 단위의 정수를 `1.25`로 해석할 때는 [`from_units`](#정수를-금액과-날짜로-해석하기)를 검토한다. |
| `Date`, `UtcDateTime` | `String`, `Date`, `UtcDateTime`. 날짜는 UTC 자정에 대응한다. 자정 이외의 순간을 날짜로 줄일 수 없다. 문자열로 옮기는 순간은 UTC로 표기한다. |
| `LocalTime` | `String`, `LocalTime`. 날짜나 시간대를 추정하지 않는다. |

대상 길이·하한·정밀도 위반과 반올림이 필요한 값은 오류다. 변환은 원본 열을 삭제하거나 후속 쓰기를 동기화하지 않는다. 조직별 환산, 여러 모델을 읽는 계산 등은 [사용자 정의 이전](#과거-모델로-데이터-옮기기)에서 처리한다. [변환 실패와 재시도](RECOVERY.md#p22-범위-검사와-값-변환-복구)

### 작업 모듈의 저장 버전

`tasks`는 저장 모듈의 식별자다. 새 설치의 `after.modules.tasks`는 `{"version":2}`다. 이 숫자는 마이그레이션 파일의 형식 버전 및 처리 함수의 `TaskKey` 버전과 독립적이다. 다른 모듈과 기존 작업 이력의 SQL 문자열은 그대로 읽는다. [저장 정의](../crates/nuages/src/data/migration/modules.rs)에서 모르는 식별자와 버전의 조합은 거부한다.

- **기존 앱**에서는 원본 작업 SQL이 [첫 정의](../crates/nuages/src/tasks/schema.sql)와 일치할 때만 `upgrade_module`이 v1 → v2를 추가한다. `nuages_task`의 `(created_at, id)`와 `(status, created_at, id)` 인덱스만 만든다. 작업·시도·세대·전달 상태·예약 일정·요청 ID는 바꾸지 않는다. 이미 적용한 파일과 해당 DB용 DDL 지문은 다시 만들지 않는다.
- **신규 설치**에서는 테이블과 두 인덱스를 함께 만든다. 이전 파일을 순서대로 재생한 DB와 같은 객체가 설치된다. 처리 함수를 등록하지 않은 앱에서는 작업 저장소를 새로 만들지 않는다.
- **다른 변경과의 순서** · 기존 테이블에 선택 열을 추가하는 변경은 함께 기록할 수 있다. 기존 모델의 인덱스·고유 제약이나 CHECK도 바꾼다면 먼저 기존 모델 선언 그대로 새 프레임워크에서 작업 모듈 전환 이력을 만든다. 그다음 모델 변경을 별도 파일로 기록한다. 적용한 모듈 이력을 유지한 채 모델 인덱스만 역적용할 수 있다. [분리 예](../crates/nuages/src/data/migration/key_tests.rs)
- **중단 시**에는 원래 이력과 같은 앱으로 `migrations status`와 `migrations plan`을 확인한다. SQLite·PostgreSQL은 미커밋 변경을 롤백한 후, MySQL은 완료된 DDL을 검증한 후 같은 `apply`로 재개한다. 이름이 같은 인덱스를 수동으로 만들어 완료를 추정하지 않는다. [교차 DB 검사](../crates/nuages/src/data/migration/module_tests.rs)는 `./db verify sqlite pg mysql --migrations=modules`로 실행한다.
- **복귀 경계**는 첫 DDL 전에 확보한 DB·파일·기존 이력 세트다. 이전 실행 파일에는 이전 이력만 제공한다. 새 이력 형식과 추가 인덱스는 구버전의 시작 검사를 통과하지 않는다. 기존 워커를 비우고 쓰기를 멈춰 전환한다. DDL의 잠금 시간을 고려한다. 이 전환은 `revert`나 두 버전의 무중단 동시 실행을 보장하지 않는다. 모듈 전환이 들어간 분기 이력은 합쳐 쓰지 않고 적용한 순서를 보존한다.

### 중단과 재개

PostgreSQL 17에서 `pg_dump`로 기존 미디어 테이블을 복원하면 배열 전체에 붙은 `varchar[]` → `text[]` 변환이 각 원소에 붙은 표기로 바뀔 수 있다. [카탈로그 비교](../crates/nuages/src/data/migration/server/postgres.rs)는 Nuages가 만든 `status`, `role`, `mime` 세 제약의 동등한 표기만 원래 지문으로 비교한다. 허용값 추가·제약 삭제는 [복원 회귀 검사](../crates/nuages/src/data/migration/server/tests.rs)에서 계속 거부한다. 복원 실패 시 저장된 지문을 직접 덮어쓰지 않는다. [백업 복원 절차](OPERATIONS.md#백업과-복원)

| DB | 동시 실행과 중단 처리 |
| --- | --- |
| [SQLite](../crates/nuages/src/data/migration/sqlite.rs) | `BEGIN IMMEDIATE`로 쓰기를 예약한다. DDL과 이력 기록을 같은 트랜잭션 안에서 처리하며 실행 또는 최종 검사 실패 시 함께 롤백한다. |
| [PostgreSQL](../crates/nuages/src/data/migration/server/postgres.rs) | [트랜잭션 수준 자문 잠금](https://www.postgresql.org/docs/17/functions-admin.html#FUNCTIONS-ADVISORY-LOCKS)을 사용한다. DDL과 적용 이력을 함께 커밋하고 중단된 트랜잭션의 변경은 다음 적용 시 다시 실행한다. |
| [MySQL InnoDB](../crates/nuages/src/data/migration/server/mysql.rs) | [세션 잠금](https://dev.mysql.com/doc/refman/8.4/en/locking-functions.html)을 유지한 채 DDL 전에 `applying`을 기록한다. DDL이 [암묵적으로 커밋](https://dev.mysql.com/doc/refman/8.4/en/atomic-ddl.html)되므로 각 단계가 만든 객체에 표식을 남기고 완료 단계와 카탈로그 지문을 갱신한다. |

중단되거나 커밋 결과가 불명확하면 먼저 `status`와 `plan`을 실행한다. MySQL의 `recorded`는 DB 이력에 남은 단계 수이고 `observed`는 실제 구조에서 완료를 확인한 단계 수다. 이전 상태와 같으면 남은 SQL을 실행한다. 다음 한 단계의 표식과 나머지 구조가 맞으면 `apply`가 누락된 기록을 보완하고 이어서 진행한다. 두 상태에 맞지 않으면 자동 처리를 멈추고 백업·카탈로그·적용 이력을 대조한다.

### P8 기존 테이블 변경

#### 기존 행사에 인덱스와 고유 제약 추가하기

정수 또는 UUID 키를 쓰는 기존 행사 모델에 `#[model(index(seats), unique(room, title))]`을 추가하고 `nuages migrations make`를 실행한다. 모델의 기존 이름과 테이블 선언은 유지한다. 같은 방식으로 선언을 빼면 제거 이력이 생긴다. [v4 변경](../crates/nuages/src/data/migration/keys.rs)은 한 파일에 여러 테이블의 키 변경을 담을 수 있다. 테이블·열 추가와 명시적 값 채우기는 별도 파일로 나눈다. 일반 정수·문자열·불리언·날짜·시각·고정 소수점의 [열 단위 고유 제약](../crates/nuages/src/data/migration/key_tests/column.rs)은 `#[column(unique)]`를 추가하거나 제거하면 된다. 같은 열에 모델 단위 고유 제약을 중복 선언하거나 두 표기를 한 단계에서 교환할 수 없다. 기본 키, 외래키, 버전, JSON 열의 단일 열 전환과 조직 범위 자체의 변경은 지원하지 않는다.

1. 백업을 준비하고 `nuages migrations plan`으로 SQL을 검토한다. 다음 적용 파일에 포함된 새 고유 제약은 DB에서 중복을 미리 확인한다. 아직 만들지 않은 테이블 등 후속 파일의 검사는 해당 변경을 실행할 때 수행한다.
2. 장소와 제목이 같은 행사 두 건이 있다면 진단에 나온 테이블·열과 두 행의 ID로 원본과 예약을 확인한다. 어느 행을 수정할지는 업무 규칙에 따라 정한다. 중복 데이터나 예약을 자동 삭제하지 않는다. 고유 키 중 하나가 NULL인 행은 서로 충돌하지 않는다.
3. 중복을 정리한 뒤 계획을 다시 확인한다. 구버전 앱에서도 충돌할 값을 쓰지 않도록 준비하고 적용하는 동안 쓰기를 중지한다. `nuages migrations apply` 후 `status`와 실제 저장 동작을 확인한다. 인덱스를 제거할 때는 관련 조회의 비용을 먼저 확인한다.

SQLite는 일반 인덱스만 바뀌면 해당 인덱스만 수정한다. 테이블에 선언된 고유 제약이 바뀌면 위의 테이블 재작성 절차를 사용한다. PostgreSQL은 쓰기 잠금을 획득한 뒤 중복 검사와 변경을 같은 트랜잭션에서 처리한다. MySQL은 테이블마다 한 번의 `ALTER TABLE`을 사용한다. 문자열을 처음 인덱싱할 때 전체 길이가 들어가는 `VARCHAR`로 전환하고 마지막 인덱스를 제거하면 `LONGTEXT`로 복귀한다. 이 과정에서 테이블을 다시 만들 수 있으므로 임시 공간이 필요하다. 외래키를 지지하는 인덱스는 유지한다.

PostgreSQL은 긴 이름의 같은 앞부분을 자르면 서로 다른 열에 순서에 따라 다른 접미사를 붙일 수 있다. 열 단위 고유 제약을 처음 제거하는 이력에서 `nuages_migration_constraints` 테이블을 만들고 원래 이름을 함께 저장한다. 역적용은 저장한 이름으로 정확히 복구하고 이 테이블을 만든 이력까지 되돌릴 때 같이 제거한다. 이 테이블도 마이그레이션 이력과 함께 백업한다.

[UUID 예약과 티켓 검사](../crates/nuages/src/data/migration/key_tests/uuid.rs)에서도 충돌한 두 행의 원래 키를 보고한다. SQLite의 테이블 재작성과 MySQL의 인덱스 변경은 UUID 기본 키의 일련번호를 조회하거나 만들지 않는다. 참조하는 행과 UUID는 정방향과 역방향 모두 그대로 남는다.

#### 모델 검사식

[모델의 CHECK 선언](../crates/nuages-derive/src/check.rs)은 이름이 있는 DB 제약으로 적용된다. 예를 들어 잔여 좌석은 0 이상이고 정원 이하여야 한다. 판매 종료 후에는 좌석 수가 미정이거나 0이어야 한다.

```rust
#[derive(Model)]
#[model(
    name = "booking.Stock", table = "booking_stock",
    check(remaining >= 0 && remaining <= capacity),
    check(!closed || remaining.is_null() || remaining == 0)
)]
struct Stock {
    id: Key<Self>,
    capacity: i64,
    remaining: Option<i64>,
    closed: bool,
}
```

- 일반 정수·문자열·날짜·시각 및 동일 정밀도와 스케일의 소수 열을 같은 종류끼리 비교한다. 정수와 불리언 상수, 불리언 동등성, `&&`·`||`·`!`, 선택 열의 `is_null()`·`is_not_null()`을 지원한다. 원시 SQL, 모델을 건너는 참조와 임의 함수는 받지 않는다.
- SQL CHECK는 식이 거짓일 때 거부한다. NULL 때문에 미정인 경우도 금지하려면 `is_not_null()`을 함께 쓴다. 위반 행은 임의로 수정하지 않는다.
- 새 테이블에는 생성 시 설치한다. 기존 테이블에서는 `make`가 검사식만을 담는 v5 이력을 만든다. 열 변경·인덱스 변경과 분리한다. [검사식 회귀](../crates/nuages/src/data/migration/checks/tests.rs)는 정수·UUID 테이블에서 최초 적용과 역적용 전 위반 진단, 수정 후 재개, 삭제 후 재설치를 다룬다. MySQL은 이름과 검사식, 활성화까지 확인한다. 검사식이 참조하는 열을 바꾸려면 해당 검사식부터 별도 이력으로 분리한다.

#### 되돌리기와 재개

- `nuages migrations plan --reverse`로 이전 정의를 검토하고 `nuages migrations revert`로 마지막 적용 건 하나를 되돌린다. 앱에서 호출할 때는 `project.migration_command("plan-reverse")`와 `project.migration_command("revert")`를 사용한다. 기존 고유 제약을 복원할 때도 중복 검사를 거친다. 되돌린 뒤 현 버전 앱은 미적용 이력이 있어 시작하지 않는다. 이전 앱과 그 시점의 파일 묶음으로 복귀하거나 현재 이력을 다시 적용한다.
- MySQL의 v4·v5 작업은 진행 중인 테이블의 변경 대상과 나머지 구조를 구분해 검증한다. 인덱스·문자열 타입이 해당 단계의 변경 전후 어느 쪽에도 맞지 않거나 다른 구조가 달라지면 중단한다. `status`에서 `applying`이면 `apply`, `reverting`이면 `revert`로 같은 방향을 재개한다. 완료된 뒤 목표 없이 `revert`를 다시 실행하면 더 이전 파일이 대상이므로 매번 상태를 확인한다.
- [행사와 예약 검사](../crates/nuages/src/data/migration/key_tests.rs)는 중복 정리, 역적용 시 중복 거부, 기존 예약과 이후 키 발급, 빈 테이블의 적용을 다룬다. [서버 검사](../crates/nuages/src/data/migration/server/tests.rs)는 정방향과 역방향의 중단을 재현한다. 기존 v1~v3 파일에는 검증된 역연산이 없어 `revert`를 거부한다.

#### 기존 열의 최소값과 기본값

[기존 행 검사](../crates/nuages/src/data/migration/check_tests.rs)와 같이 모델의 `#[column(min = 1)]`이나 `#[column(default = false)]`를 추가·수정·제거하고 변경한 열을 명시한다.

```rust
project.migrations().make_with(&[
    Upgrade::minimum::<Event>("seats"),
    Upgrade::bool_default::<Event>("listed"),
])?;
```

키·참조·인덱스 밖의 일반 `i64`와 `bool` 열에서 각각 지원한다. 숫자 하한을 강화하면 첫 DDL 전에 기존 위반 값을 찾는다. 위반이 있으면 업무 기준으로 정리하고 같은 파일을 재적용한다. 기존 값을 임의로 바꾸지 않는다. 불리언 기본값은 이후 삽입에서 해당 열을 생략한 경우에만 적용된다. 과거의 NULL과 참·거짓은 모두 유지한다.

MySQL은 같은 음수 하한을 `-(3)` 또는 `-3`으로 표시한다. 생성한 이름·대상·숫자·식이 같은 경우만 동등하게 처리한다. 다른 테이블에서 이어지는 가역 변경도 고려해 역적용 기준의 전체 카탈로그에서 이 표기를 통일한다. [연속 역적용](../crates/nuages/src/data/migration/checks/tests/chain.rs) 시 이전 지문과 일치하는지 확인한 뒤 확인한 현재 지문 저장과 마지막 진행 기록 삭제를 함께 커밋한다. 기존 파일과 생성 SQL의 지문은 바꾸지 않는다.

새 InnoDB 테이블의 `AUTO_INCREMENT` 값은 테이블을 처음 열기 전까지 비어 있을 수 있다. 이 경우에만 최대 한 행을 읽고 같은 세션에서 다시 확인한다. 실제 다음 번호를 확인할 수 없으면 중단한다. 빈 테이블에 1을 대입하거나 삭제된 행을 무시한 `MAX(id) + 1`을 쓰지 않는다.

이전 MySQL 이력에서 두 표기가 섞인 경우에는 보존된 후속 변경 파일과 해당 테이블의 마지막 변경이 뒷받침하는 표기만 추가로 대조한다. 원래 파일을 보관하고 다른 인덱스, 제약이나 테이블 정보가 달라 불일치할 때는 실제 변경 원인을 먼저 확인한다.

#### 일반 정수와 문자열의 기본값

새 레코드의 기본값과 기존 행에 넣을 값은 용도가 다르다. 예를 들어 새 필수 열 `#[column(min = 0, default = 42)] seats: i64`는 이전 예약의 좌석 수를 설명할 수 없다. 이전 값이 모두 10이라고 확인했다면 추가할 때 `Upgrade::fill_integer::<Event>("seats", 10)`을 지정한다. 이후 새 삽입에서 열을 생략하면 42다. 문자열의 기존 행 채우기는 `Upgrade::fill`을 쓴다.

기존 일반 열에 `#[column(default = "draft")]`를 추가하거나 다른 문자열 또는 정수 기본값으로 바꾸거나 제거할 때는 다음처럼 열을 명시한다.

```rust
project.migrations().make_with(&[
    Upgrade::literal_default::<Event>("state"),
    Upgrade::literal_default::<Event>("seats"),
])?;
```

[세 엔진에서 같은 이력 적용](../crates/nuages/src/data/migration/default_tests.rs)은 기존 NULL과 입력값을 그대로 두고 이후의 생략에만 새 값을 적용한다. 같은 열의 하한·길이·이름 변경은 다른 단계로 나눈다. 선언값은 열의 타입과 하한·최대 길이를 만족해야 한다. 임의 SQL 식, 함수와 NUL 문자는 받지 않는다. 선언은 코드와 이력에 남으므로 비밀을 넣지 않는다.

#### 행마다 다른 정수 값을 복사하기

기존 `amount: i64`를 보존하면서 `amount_text: String`을 추가한 앱에서 한 번 실행한다.

```rust
project.migrations().make_with(&[
    Upgrade::copy::<Purchase>("amount", "amount_text"),
])?;
```

- [복사 규칙](../crates/nuages/src/data/migration/upgrade.rs)은 정수 또는 UUID 기본 키 테이블의 필수 일반 정수를 읽는다. 원본의 일반 인덱스는 유지할 수 있다. 대상은 새 필수 일반 열이다. 정수로 복사할 때는 원본보다 좁은 범위를 지정할 수 없다. 문자열은 부호를 포함한 `i64::MIN`까지 담도록 `max_len`을 생략하거나 20 이상으로 지정한다.
- 이력 파일에 고정한 규칙을 사용한다. SQLite는 새 테이블을 만들고 변환한 값을 대조하며, PostgreSQL은 열 추가부터 대사와 제약까지 같은 트랜잭션에서 실행한다. MySQL은 아직 채워지지 않은 대상만 복사한다. 다른 값이 있으면 덮어쓰지 않고 해당 행의 키를 알린다. 모든 대상의 일치를 잠금 상태에서 확인한 뒤 완료를 기록한다. [기존 행과 관계 검사](../crates/nuages/src/data/migration/upgrade_tests/copy.rs)
- 이 작업은 한 번의 전환이다. 새 열에 기본값이나 동기화 트리거가 생기지 않는다. 쓰기를 잠시 멈추고 복사한 다음, 두 열을 모두 쓰는 앱으로 전환한다. 구버전이 필수 열 없이 삽입하면 실패한다. 작업 중단 시 `status`로 위치를 확인하고 불일치 원인을 정리한 뒤 같은 `apply`로 재개한다. 원본 삭제나 손실이 있는 형식 변환은 자동으로 하지 않는다.

**구버전과 신버전이 함께 동작해야 하는 서비스**는 먼저 별도 이력으로 선택 열을 추가하고 양쪽 값을 함께 쓰는 버전을 배포한다. 구버전 쓰기가 사라진 뒤 누락분을 채우고 대조한다. 그 뒤 읽기를 전환하고 [필수 제약](#구간-복사-후-필수-열로-전환하기)을 별도 이력으로 적용한다. 이전 열은 자동으로 삭제하지 않는다.

#### 온라인 구간별 복사와 대사

[Backfill](../crates/nuages/src/data/migration/backfill.rs)은 등록된 모델의 기존 필수 일반 정수 열을 같은 행의 선택 정수 또는 십진 문자열 열에 복사한다. 새 필수 열을 한 번에 추가하는 `Upgrade::copy`와 용도가 다르다. 정수와 UUID 키 모두 지원한다. 정수 범위 축소, 길이 20 미만의 문자열 대상, 키·참조·고유 열과 선택 원본은 받지 않는다.

1. 별도 이력으로 선택 열을 설치한다. 기존 읽기는 원본을 사용하고 새 쓰기는 두 열을 함께 저장하도록 앱을 배포한다. 아직 두 열을 함께 쓰지 않는 구버전 요청은 전환 전에 종료한다.
2. 아래 `plan`으로 설치할 이력의 끝 지문, 모델, 필드와 변환 규칙에 묶인 계획을 얻는다. 이 명령만 DB 연결 없이 실행된다. `status`·`step`·`resume`은 실제 설치 이력과 구조를 확인한다.
3. 위치를 직접 관리하면 `step`을, [이름을 붙여 자동으로 저장](#체크포인트로-구간-복사-재개하기)하면 `resume`을 쓴다. 한 번에 지정한 수 이하의 행을 기본 키 순으로 읽고 NULL인 대상만 채운다. `step`을 쓸 때는 성공한 결과의 `next`와 계획 지문을 함께 저장한다. 다음 호출의 `--after`는 직전 키를 제외한다. 중단됐거나 커밋 결과가 불명확하면 `status`로 확인하고 마지막으로 확인한 위치부터 재시도한다. 위치를 잃어도 처음부터 다시 순회할 수 있다.
4. `next`가 null이어도 전환 전에 `status`에서 `complete`를 확인한다. 마지막 구간이 꽉 차면 한 번 더 호출해야 종료를 확인할 수 있다. 지나간 키보다 작은 UUID로 뒤늦게 추가한 행도 전체 대사에 포함된다. 처리 중인 구간에서 불일치를 찾으면 그 구간을 롤백하고 행 키를 알려 준다. 전체 대사에서 나중에 발견한 불일치는 이미 커밋된 구간에 영향을 주지 않는다. 원인을 확인하고 일치시키기 전에는 읽기를 바꾸지 않는다.
5. 최종 대사가 끝나면 읽기를 전환한다. 복귀 가능 기간에는 원본 열과 이중 쓰기를 유지한다. 필수 제약 적용이나 이전 열 정리는 별도 단계다.

```sh
nuages migrations backfill plan online.Price amount decimal_text
nuages migrations backfill status online.Price amount decimal_text
nuages migrations backfill step online.Price amount decimal_text --plan "$PLAN" --limit 500
nuages migrations backfill step online.Price amount decimal_text --plan "$PLAN" --limit 500 --after "$NEXT"
```

`PLAN`은 계획의 `plan`, `NEXT`는 직전 단계의 `next` 값이다. 500은 운영자가 선택한 예시다. 크기가 큰 구간은 DB 매개변수 한도에 맞춰 여러 문장으로 나뉘며 한 트랜잭션에서 처리한다. SQLite는 구간별 단일 쓰기 잠금을 사용한다. PostgreSQL은 스키마 변경과 겹치지 않도록 마이그레이션 잠금을 공유한다. MySQL은 전용 세션에서 스키마 잠금을 획득한 뒤 구간을 시작하고 그 연결을 폐기한다. 서비스의 일반 쓰기는 같은 행의 잠금 때문에 대기할 수 있다.

**운영 전용 작업**이다. 모든 조직을 대상으로 실행하며 HTTP 권한, 버전 증가, 감사와 알림을 호출하지 않는다. 리소스·감사 모델에서는 앱의 읽기·입력 스키마에 드러나지 않는 대상만 허용한다. 자체 권한·화면도 복사 중인 대상에 의존하지 않도록 한다. 앱 코드에서는 `Backfill::copy::<Price>("amount", "decimal_text")`로 선언해 `project.backfill`, `backfill_step`, `backfill_status`를 사용한다. [구간 중단·동시 처리·값 손실 방지 검사](../crates/nuages/src/data/migration/backfill/tests.rs)

#### 체크포인트로 구간 복사 재개하기

[`resume`](../crates/nuages/src/data/migration/backfill/checkpoint.rs)은 한 번 호출할 때 최대 한 구간을 처리한다. 같은 작업을 이어 갈 때는 계획 지문(`PLAN`)과 체크포인트 이름(`price-text`)을 각각 유지한다. `--after`는 `step`에서만 받는다. `--sum`과 `--product`도 같은 방식으로 재개할 수 있다.

```sh
nuages migrations backfill resume online.Price amount decimal_text \
  --plan "$PLAN" --checkpoint price-text --limit 500
nuages migrations backfill status online.Price amount decimal_text
```

```rust
let plan = project.backfill(&Backfill::copy::<Price>("amount", "decimal_text"))?;
let batch = project.backfill_resume(&plan, "price-text", 500).await?;
let ready = batch.is_complete();
```

- `BackfillResume`의 `pass`는 1부터 시작하는 순회 번호다. `batch.step.scanned`와 `batch.step.filled`는 이번에 확인한 행과 실제로 채운 행 수다. CLI는 `pass`, `scanned`, `filled`, `next`, `complete`를 출력한다. 한 구간을 끝냈더라도 전체 대사 전에는 `complete`가 거짓이다.
- 순회가 끝나면 `batch.progress`에 전체 대사 결과(`BackfillProgress`)가 들어간다. 중간에도 `project.backfill_progress(&plan).await?` 또는 `status`로 같은 정보를 얻는다. 한 번의 전체 조회에서 `total`을 일치한 행(`matched`), 대상이 NULL인 행(`pending`), 값이 다른 행(`mismatched`)으로 나눈다. 앱이 미리 채운 값도 원본에서 계산한 값과 같으면 `matched`에 포함된다. `first_mismatch`는 처음 어긋난 기본 키다.
- 순회 종료 후 다시 호출하면 현재 데이터를 재확인한다. 누락만 있으면 다음 순회를 처음부터 시작해 앞쪽에 늦게 들어온 UUID도 찾는다. 충돌이 있으면 기존 값을 보존하고 운영자가 대조할 키를 반환한다. 누락과 충돌이 모두 없으면 새 구간을 쓰지 않는다.

체크포인트 이름은 영문자나 숫자로 시작하고 이후에는 영문자·숫자와 `_`·`-`·`.`을 허용한다. 신뢰할 수 있는 영속 디렉터리 `.local/backfills/`에 이름별로 `.json`과 `.lock`을 둔다. 같은 파일시스템에서 같은 이름이 사용 중이면 대기하지 않고 실패한다. 별도 호스트의 독립된 디렉터리까지 조율하지는 않는다. 구간을 커밋한 뒤 임시 파일로 위치를 저장하고 원자적으로 교체한다. [중단 후 복구 절차](RECOVERY.md#p23-구간-복사-중단과-재개)

파일에는 형식 버전, 계획 지문, [DB 위치 지문](../crates/nuages/src/db/connection.rs), 순회 번호와 다음 호출의 기준 키가 들어간다. SQLite는 실제 파일 경로를, 서버는 엔진·호스트·포트와 URL에서 해석한 DB 이름을 사용한다. PostgreSQL에서는 URL에 포트가 없을 때 `PGPORT`를 반영하고 별도 TCP 주소인 `PGHOSTADDR`도 구분한다. 자격 증명과 인증서 경로는 저장하지 않는다. 계획이나 위치가 바뀌면 새로 검토하고 다른 이름을 사용한다. **같은 위치에 복원한 다른 DB**는 위치 지문만으로 구분할 수 없으므로 복원 후에는 대상과 데이터를 다시 확인한다.

#### 두 열로 금액 계산하기

[계산식 예제](../crates/nuages/src/data/migration/backfill/tests/expressions.rs)는 필수 정수 두 개에서 선택 정수 하나를 채운다. 통화의 최소 단위와 수량의 의미는 앱이 결정한다. 고객이 결제한 단가와 수량을 함께 기록한 주문이라면 원본을 그대로 두고 다음과 같이 처리할 수 있다.

```sh
nuages migrations backfill plan online.Line --product unit_price quantity total
nuages migrations backfill step online.Line --product unit_price quantity total --plan "$PLAN" --limit 500
nuages migrations backfill status online.Line --product unit_price quantity total
```

합계는 `--sum opening_balance change_by balance`처럼 지정한다. 앱에서는 `Backfill::product::<Line>("unit_price", "quantity", "total")` 또는 `Backfill::sum`을 쓴다. 두 입력은 서로 다른 일반 정수 열이어야 한다. 곱과 합은 입력 순서와 대상 하한을 포함하는 v2 계획이다. 기존 단일 열 복사는 v1으로 유지한다.

정수 범위를 벗어나거나 대상 하한보다 작으면 원래 행의 키를 알린다. 전체 구간의 변경을 롤백하므로 값을 바로잡고 같은 지점부터 재개한다. DB 계산을 부동 소수점으로 반올림하지 않는다. 영구적인 계산 열이나 임의의 SQL을 등록하는 기능은 제공하지 않는다.

#### 구간 복사 후 필수 열로 전환하기

[같은 행사 데이터로 전환하는 예](../crates/nuages/src/data/migration/backfill/tests/cutover.rs)에서는 `decimal_text: Option<String>`의 누락분을 채운 다음 `decimal_text: String`으로 바꾼다. `max_len` 등 다른 규칙은 그대로 둔다.

```rust
project.migrations().make_with(&[
    Upgrade::nullability::<Price>("decimal_text"),
])?;
```

- 구간 복사는 **선택 열이 있는 버전**의 전체 이력을 기준으로 실행한다. 필수 전환 파일은 다음 버전에 준비한다. 웹·워커·관리 명령 모두 이중 쓰기로 바꾸고 구버전 쓰기를 종료한다. 쓰기를 잠깐 멈춘 상태에서 기존 버전으로 최종 `backfill status`를 확인한다. `complete`가 참이면 새 버전의 `migrations plan`과 `migrations apply`로 필수 제약을 설치한다. 새 제약이 적용된 뒤에는 대상을 생략하는 구버전으로 돌아갈 수 없다.
- 기존 행의 NULL은 기본값이 있어도 자동 채우지 않는다. 오류에 표시된 정수 또는 UUID 키부터 수정하고 재시도한다. MySQL에서 중간까지 적용됐다면 `status`를 확인하고 해당 단계의 데이터부터 정리한다. 이전 이력에 묶인 구간 계획을 강제로 재사용하지 않는다.
- [일반 값 열의 NULL 허용 변경](#기존-열의-규칙-변경)은 기존 하한·길이·기본값을 유지한다. 직접 관련된 인덱스·고유 제약·모델 검사식이 있으면 전환을 분리한다. 키·참조·버전 열은 대상에서 제외한다.
- 다시 NULL을 허용할 때도 모델을 바꾸고 같은 작업으로 새 전방 이력을 만든다. 이 v3 이력은 자동 역적용할 수 없다. 앱과 DB의 호환성을 먼저 확인한다.

#### 정수를 금액과 날짜로 해석하기

[단위 전환](../crates/nuages/src/data/migration/units.rs)은 이미 올바른 단위로 저장된 일반 정수에 타입과 범위 제약을 부여한다. **원래 정수값과 NULL을 유지한다.** 예를 들어 센트로 저장한 `amount: i64`를 `amount: Decimal<5, 2>`로 바꾼 뒤 아래처럼 이력을 만든다.

```rust
project.migrations().make_with(&[
    Upgrade::from_units::<Slot>("amount"),
    Upgrade::from_units::<Slot>("day_no"),
])?;
```

| 새 타입 | 원래 정수의 단위 | 입력 예 | 변경 후 앱에서 읽는 값 |
| --- | --- | --- | --- |
| `Decimal<5, 2>` | 최소 단위 0.01 | -99999 | `-999.99` |
| `Date` | 1970-01-01 이후 일수 | -1 | `1969-12-31` |
| `LocalTime` | 자정 이후 마이크로초 | 86399999999 | `23:59:59.999999` |
| `UtcDateTime` | Unix 기준 시각 이후 마이크로초 | -1 | `1969-12-31T23:59:59.999999Z` |

`plan`에서 원래 단위와 대상 범위를 대조한다. 범위를 벗어난 행이 있으면 키로 해당 행을 찾아 수정한 뒤 같은 파일로 다시 시도한다. 초 단위를 마이크로초로 바꾸거나 반올림하지 않는다. 단위가 다르면 먼저 다른 열을 준비하고 별도 계산과 대사를 거친다. 적용 시점에 호환되지 않는 쓰기는 중지한다.

같은 열의 키·인덱스·기본값·별도 하한·모델 검사식과 NULL 허용 여부 변경을 함께 처리할 수 없다. 다시 정수로 읽으려면 `i64` 모델을 선언하고 `Upgrade::to_units::<Raw>("amount")`로 새 이력을 만든다. [양방향 전환과 중단 복구](../crates/nuages/src/data/migration/units/tests.rs)에서 이전 파일과 기존 행의 원시값을 대조한다.

#### 기존 정수 열에 외래키 연결하기

기존 `venue_id: Option<i64>`를 `#[column(on_delete = Restrict)] venue: Option<Ref<Venue>>`로 바꾸면 실제 열 이름은 `venue_id`로 유지된다. 두 모델을 모두 등록한 뒤 아래처럼 **실제 열 이름**을 지정해 이력 파일을 만든다.

```rust
project.migrations().make_with(&[
    Upgrade::foreign_key::<Event>("venue_id"),
])?;
```

두 테이블 모두 기존 모델이어야 한다. 참조를 보관하는 쪽의 기본 키는 정수와 UUID가 가능하다. 정수 열에서 연결할 대상의 기본 키는 정수여야 한다. 양쪽의 NULL 허용 조건을 유지한다. 하한, 기본값이나 고유 제약이 이미 있는 열과 자동 삭제는 지원하지 않는다. 필수 정수와 필수 참조도 같은 방식이다. 파일 하나에 한 관계만 기록한다.

두 모델에 원래 같은 조직 기준이 설정돼 있다면 조직 키를 포함한 복합 외래키를 생성한다. 예를 들어 행사에서 `agency`, 장소에서 `owner`가 같은 회사 모델을 가리키면 `(agency_id, venue_id)`가 `(owner_id, id)`를 참조한다. 조직은 정수 또는 UUID 키가 가능하다. 대상 ID가 존재해도 다른 회사의 장소라면 사전 검사에서 해당 행사 키를 알려 준다. 적용 후에는 DB도 같은 조건을 강제한다.

기존 인덱스는 해당 열과 무관하거나 정확히 `(조직, 참조)` 순서로 선언한 경우만 보존한다. 예를 들어 `index(agency, venue_id)`를 `index(agency, venue)`로 바꿔 실제 열을 유지한다. 조직의 기준을 바꾸거나 전역 모델과 조직 모델 사이의 관계를 추론하지 않는다. [조직 간 참조와 제약 해제 검사](../crates/nuages/src/data/migration/foreign_tests/scoped.rs)

MySQL에서 외래키를 제거해도 명시적으로 남긴 인덱스는 최초 생성 시의 주석을 유지한다. 이후 그 인덱스를 제거하거나 역적용할 때는 [기존 단계](../crates/nuages/src/data/migration/server/mysql_keys.rs)를 따라 생성 당시의 주석을 확인한다. 이름을 바꾼 인덱스도 같은 방식으로 처리한다.

음수 하한이 있는 테이블의 초기 인덱스에는 MySQL의 제약 재표기를 구별하는 지문이 추가될 수 있다. 이 인덱스를 제거하는 `ALTER TABLE`은 [복원에 필요한 지문](../crates/nuages/src/data/migration/server/mysql_keys/guards.rs)을 이력 번호와 함께 테이블 주석에 보관한다. 역적용할 때 같은 단계의 항목만 사용해 인덱스와 테이블 주석을 함께 복원한다. 보관 결과가 엔진의 테이블 주석 한도를 넘거나 내용이 이력과 맞지 않으면 변경을 중단한다.

계획에서 고아 행 확인 쿼리를 검토한다. 참조 대상이 없거나 키가 양수가 아닌 경우 오류가 가리키는 행을 수정하고 이력을 다시 적용한다. PostgreSQL은 관련 테이블을 잠그고, SQLite는 테이블을 재작성한다. MySQL은 한 ALTER에서 참조와 보조 인덱스를 처리하고 중단 후 대상 테이블·열과 삭제 정책까지 확인한다. 저장된 값, 연결과 다음 발급 번호를 [같은 시나리오](../crates/nuages/src/data/migration/foreign_tests.rs)로 검증한다.

관계를 제거할 때는 모델에 `venue_id: Option<i64>`를 복원하고 같은 호출로 새 전방 이력을 만든다. 데이터는 남지만 이후 대상 삭제를 DB가 막지 않는다. 관계 추가 시 폼과 API의 필드 이름은 `venue`로 달라지므로 이전 이름을 사용하는 클라이언트의 전환 순서를 먼저 정한다.

#### 외래키 대상 교체

`example.Event`의 `venue: Ref<Venue>`를 `venue: Ref<Hall>`로 바꾸고 기존 `venue_id` 값과 인덱스를 유지할 수 있다. 두 부모 모델을 먼저 등록해 별도 이력으로 적용하고 새 테이블에 같은 키의 행을 준비한다. 키가 같아도 업무상 같은 장소인지 앱에서 먼저 확인한다. 프레임워크는 값이나 키를 변환하지 않는다.

```sh
nuages migrations make --dry-run --foreign-key example.Event venue_id
nuages migrations make --foreign-key example.Event venue_id
nuages migrations plan
nuages migrations apply
nuages migrations status
```

[`--dry-run`](../crates/nuages/src/data/migration/preflight.rs)은 선언과 이력으로부터 다음과 같은 변경을 보여 준다. `from`과 `to`는 실제 테이블 이름이다. `--foreign-key`는 위의 정수 열 연결과 해제에도 같은 방식으로 사용한다.

```json
{"op":"retarget_foreign_key","model":"example.Event","column":"venue_id","from":"old_venue","to":"new_hall"}
```

Rust에서는 `migrations.preview_with(&[Upgrade::foreign_key::<Event>("venue_id")])?`로 검토하고 `make_with`로 기록한다. 기존 v3 이력 형식으로 한 파일에 한 관계만 바꾼다. 두 대상이 모두 정수 키이거나 모두 UUID 키여야 한다. `Restrict`, NULL 허용 여부, 인덱스·고유 제약과 조직 기준을 유지한다. 두 대상과 자식이 모두 전역 모델이거나 같은 조직 모델을 참조해야 한다. 조직 열 자체는 교체할 수 없다.

`plan`과 `apply`는 기존 값 중 NULL을 제외한 모든 키에 대해 [새 부모와 소속 조직](../crates/nuages/src/data/migration/foreign.rs)을 확인한다. 누락이나 조직 불일치가 있으면 기존 제약을 유지하고 중단한다. 오류에 나온 자식 행과 부모 데이터를 맞춘 뒤 같은 파일로 다시 시도한다.

- SQLite는 같은 트랜잭션에서 테이블을 다시 만들고 기존 행·키·역참조를 확인한다. PostgreSQL은 잠금 아래 한 `ALTER TABLE`로 교체한다.
- MySQL은 외래키 검사를 켠 상태에서 [추가에 필요한 COPY](https://dev.mysql.com/doc/refman/8.4/en/innodb-online-ddl-operations.html)와 [한 문장에 추가·제거를 함께 쓰는 제약](https://dev.mysql.com/doc/refman/8.4/en/alter-table.html)을 고려해 먼저 새 제약을 추가한 뒤 기존 제약을 제거한다. 인덱스는 유지한다. 두 제약이 잠시 함께 적용되므로 관련 쓰기를 멈춘다. 중단 시 `status`로 진행 지점을 확인하고 같은 이력으로 `apply`를 다시 실행한다. [각 단계의 복구 검사](../crates/nuages/src/data/migration/server/mysql/foreign.rs)는 대상 테이블과 열 순서, 부모 키, 삭제 규칙, 나머지 카탈로그와 다음 발급 번호를 확인한다.

MySQL에서 외래키 열 이름을 바꾼 뒤 예전 열 이름을 다시 써도 먼저 만든 외래키는 유지된다. 기존 제약 이름이 남아 있는 경우에만 새 관계에 별도 이름을 부여한다. [이름 재사용 이후 추가·해제·재연결 검사](../crates/nuages/src/data/migration/foreign_tests/reuse.rs)

이 작업은 `revert`를 지원하지 않는다. 기존 대상으로 되돌리려면 현재 값을 모두 수용할 수 있는지 확인한 뒤 반대 방향의 새 변경을 기록하거나 검증한 백업을 복원한다. [정수 키와 중단 복구 검사](../crates/nuages/src/data/migration/foreign_tests.rs) · [다른 조직과 UUID 참조 검사](../crates/nuages/src/data/migration/foreign_tests/scoped.rs)

### 앱 간 데이터 이전 순서

새로운 데이터 변환이 다른 모듈의 작업 결과를 사용한다면 [`DataMigration::requires`](../crates/nuages/src/data/migration/data_step.rs)로 선행 작업의 이름과 정확한 버전을 지정한다. 예를 들어 `reconcile.requires("library.split_publishers", 1)`은 원문을 관계로 연결한 후에만 대사 파일을 작성할 수 있게 한다. [Books의 실제 등록](../examples/books/src/lib.rs)을 참고한다.

두 작업을 앱에 등록하는 순서는 자유롭다. 등록 시 누락된 선행 작업, 버전 불일치와 순환 참조를 검사한다. 문제가 있으면 중단한다. `make --data`와 미리보기, 기존 이력 재생에서는 선행 파일의 존재와 순서도 확인한다. 업무 코드는 버전과 함께 보존한다. 의존성 검사는 기존 v7 파일을 수정하거나 선행 작업을 암묵적으로 실행하지 않는다. 설치 함수 자체의 의존성은 [`AppModule::requires`](ARCHITECTURE.md#p25-기존-db와-앱-의존성)를 사용한다.

### 이력 분기와 순서를 보존하는 병합

아래는 번호 파일만 있는 프로젝트의 예시다. 앱 파일을 사용 중이면 [앱별 병합](#앱별-변경을-분기하고-병합하기)을 선택한다.

[Books](../examples/books/README.md#기존-db-유지와-이력-병합)에서 출판사 전환까지 같은 이력을 공유한 두 사람이 저자와 대출을 나눠 개발하는 경우를 보자. 분기하려는 디렉터리의 상위 경로는 준비돼 있어야 한다. 기존 이력과 다른 경로를 골라 새 디렉터리를 생성한다.

```sh
nuages migrations branch ../lending/migrations --at 5
```

`--at`을 생략하면 현재 마지막 파일까지 복사한다. 이미 존재하는 디렉터리나 원본 이력 내부는 대상이 될 수 없다. 선택한 번호까지의 바이트와 지문, 그 범위에서 유효한 압축 명세만 복사한다. DB와 앱 소스는 별도로 준비한다. 상대 분기에서 대출 선언으로 `migrations make`를 실행하고 로컬 분기에서는 저자 선언을 먼저 적용한다.

양쪽 기능을 모두 선언한 앱에서 상대 이력을 검토한다. **이미 배포한 파일과 DB를 로컬 기준으로 유지한다.** 같은 번호의 원격 파일로 덮어쓰지 않는다.

```sh
nuages migrations merge ../lending/migrations --ordered
nuages migrations merge ../lending/migrations --ordered --write
nuages migrations check
nuages migrations plan
nuages migrations apply
```

- [순서 병합](../crates/nuages/src/data/migration/merge/ordered.rs)은 동일한 파일 지문으로 공통 지점을 찾고 독립적인 모델·열 추가와 고유 키·인덱스·CHECK 변경을 상대 이력 순서로 검사한다. 각 단계마다 로컬 끝 번호와 선행 지문을 다시 계산한다. 이미 반영된 변경은 건너뛴다. 마지막 저장 정의와 앱이 일치해야 한다.
- 미리보기와 쓰기 양쪽에서 전체 계획을 검사한다. 같은 열에 다른 정의를 추가하거나 상충하는 규칙을 적용하면 새 파일을 쓰기 전에 중단한다. 여러 파일을 한 번에 게시하는 파일시스템 트랜잭션은 없다. 기록 도중 중단하면 남은 파일과 최초 두 분기를 보존하고 미리보기부터 다시 진행한다. [중간 파일부터 재개하는 검사](../crates/nuages/src/data/migration/merge/tests/ordered.rs)
- SQL 모듈 추가나 업그레이드, 이름·값 변환, 사용자 데이터 이전, 삭제는 독립적인 모델 변경과 같은 방식으로 옮기지 않는다. 원래 적용 순서를 확인하고 필요한 변경을 별도 이력에 기록한다. 상대 분기에만 있는 압축 명세가 있으면 병합한 파일 기준으로 다시 검토한다.
- [Rust API](../crates/nuages/src/data/migration/merge/ordered.rs)는 `files.branch_to(destination, Some(5))?`, `files.preview_ordered_merge(source)?`, `files.merge_ordered_from(source)?`다. 단순한 추가 변경을 한 파일로 합치려면 다음 절의 기본 명령을 사용한다.

#### 두 이력의 부모와 검토한 결과 고정하기

아래 명령은 현재 앱을 두 변경이 모두 반영된 선언으로 빌드한 뒤 실행한다. 실제로 설치한 쪽을 로컬에 두고 다른 디렉터리를 입력한다. `migrations status`에서 확인한 운영 DB의 적용 지문과 파일을 먼저 대조한다.

```sh
nuages migrations merge ../loans/migrations --ordered --json
IFS= read -r FINGERPRINT
nuages migrations merge ../loans/migrations --ordered --write --reviewed "$FINGERPRINT"
```

- `review_merge`는 파일만 읽는다. `common`은 마지막 공통 파일이고 `local`과 `incoming`은 그 뒤에 각자 쌓인 이력이다. 같은 번호여도 지문이 다르면 다른 변경이다. 각 노드는 부모의 번호와 지문, 현재 지문, 변경 종류와 [전환 단계](RECOVERY.md#선택-열-추가-중-이전-앱-재기동)를 보여 준다. `append`는 로컬 뒤에 실제로 쓸 순서다. 선언에서 SQL이나 채울 값을 복사하지 않는다.
- 충돌 시 CLI는 `conflict`와 양쪽 이력을 보여 주고 실패한다. 이때 검토 지문은 없다. 공통 조상이 없거나 원본이 깨졌다면 정상적인 비교를 만들 수 없어 오류를 반환한다. 임의의 두 운영 DB를 하나로 변경하지 않는다.
- `merge_reviewed`는 다시 읽은 두 끝의 지문과 작성할 각 파일의 바이트를 확인한다. 어느 한쪽이 바뀌면 파일을 쓰기 전에 거절한다. 같은 경로를 동시에 편집하지 않는다. 일부 파일 생성 뒤 중단됐다면 현재 상태를 다시 검토해 남은 단계만 기록한다. 검토 지문은 작업 승인이나 동시 편집 잠금이 아니다. 파일을 기록한 뒤에는 여전히 DB별 `plan`과 `apply`가 필요하다.

#### 분기한 추가 이력 병합

같은 `000001.json`에서 갈라져 이쪽은 `note`, 다른 쪽은 `slug` 열을 각각 `000002.json`에 추가했다고 가정한다. **이미 적용한 파일은 로컬 이력에 남긴다.** 상대 분기의 미적용 파일은 그 분기의 전체 `migrations/`와 함께 별도 경로에 둔다. 최종 모델에는 두 열을 모두 선언한다.

```sh
nuages migrations merge ../other/migrations
nuages migrations merge ../other/migrations --write
nuages migrations plan
```

첫 명령은 공통 조상, 각 끝 파일의 번호와 지문, 다음 파일의 작업 순서를 보여 준다. 둘째 명령은 양쪽 이력과 현재 모델을 다시 검사하고 `000003.json`에 빠진 변경만 쓴다. 같은 작업을 반복해도 추가할 내용이 없으면 파일이 생기지 않는다. 모델·모듈·열의 정의가 다르거나 두 이력의 합과 앱이 일치하지 않으면 작업을 멈춘다. 양쪽 기존 파일을 바꾸지 않는다. [Rust API](../crates/nuages/src/data/migration/merge.rs)는 `project.migrations().preview_merge(path)?`와 `merge_from(path)?`다.

이 명령은 파일만 읽으므로 운영 DB에 어느 쪽이 적용됐는지 판정하지 않는다. 대상 DB별로 기존 버전의 `migrations status`부터 확인한다. 두 분기를 서로 다른 운영 DB에 이미 적용했다면 한쪽 이력으로 다른 쪽을 덮어쓸 수 없다. 공통 조상 이후 양쪽이 모두 v1·v2 추가 작업이면 함께 처리한다. 여러 파일을 합칠 때 테이블보다 먼저 인덱스 모듈을 실행하는 등 모듈 순서가 뒤집히면 병합을 중단한다. 그때는 의존 대상과 그 다음 작업을 별도 이력으로 유지한다. [데이터와 원본 보존 검사](../crates/nuages/src/data/migration/merge/tests.rs)

#### 분기한 제약 변경 병합

외부 분기가 공통 조상 이후 **키 변경 v4 한 파일 또는 모델 검사식 변경 v5 한 파일**이면 같은 `merge` 명령으로 [독립적인 제약을 병합](../crates/nuages/src/data/migration/merge/reversible.rs)할 수 있다. 예를 들어 로컬에서 `room`에 인덱스를 추가하고 외부에서 `remaining <= capacity` 검사를 추가했다면 두 규칙을 선언한 모델로 미리 본다. 미적용 규칙만 새 파일에 기록한다. 그 파일을 적용하고 되돌리면 로컬의 인덱스와 기존 행이 남는다.

- 같은 방향으로 바꾼 동일한 선언은 중복 기록하지 않는다. 열의 `unique`와 모델 단위 `unique(field)`는 생성·복원 방식이 달라 별개로 취급한다.
- 같은 열에 서로 다른 규칙을 적용하거나 로컬에서 여러 단계에 걸쳐 같은 열의 제약을 교체했으면 충돌한 열과 파일을 확인한다. 적용된 순서를 유지하고 합의한 최종 규칙을 별도 이력으로 작성한다.
- 기본 명령은 여러 단계의 제약 변경을 한 파일에 합치지 않는다. 독립 변경이면 [`--ordered`](#이력-분기와-순서를-보존하는-병합)로 나눠 적용한다. 로컬의 새 SQL 모듈, 어느 쪽이든 v3 변환, v6 이름 변경, v7 데이터 이전 또는 v8 삭제가 있으면 값과 참조 의존성을 확인해 수동으로 순서를 정한다. [충돌·기존 데이터·역적용 검사](../crates/nuages/src/data/migration/merge/tests/constraints.rs)

### 빈 DB에 압축 이력 적용하기

이력이 길어지면 빈 설치에서 앞선 단계를 하나씩 실행하는 대신 최종 테이블과 제약을 직접 생성할 수 있다. 예를 들어 [Books](../examples/books/README.md#일곱-단계를-한-번에-설치하기)의 앞 7개 파일을 검토한다.

```sh
nuages migrations squash 7
nuages migrations squash 7 --write
```

첫 명령은 [압축 명세](../crates/nuages/src/data/migration/squash.rs)를 미리 보여 준다. 둘째 명령은 `migrations/squash/000007.json`을 만든다. **원본 파일·변환 콜백과 압축 명세를 함께 보존한다.** 원본 파일을 지워 배포 크기를 줄이는 기능은 제공하지 않는다. 저장된 SQL을 신뢰하지 않고 각 원본 파일의 지문, 등록한 작업과 끝 시점의 모델 상태를 대조한다.

앱별 이력이 있으면 [Books의 설치 예시](../examples/books/tests/library.rs)처럼 필요한 변경 이름을 지정한다.

```sh
nuages migrations squash library.catalog
nuages migrations squash library.catalog --write
```

- 이 예에서 계정 모듈 `nuages.services`와 `library.catalog`가 첫 기록 하나에 들어간다. 따로 설치할 수 있는 `board.articles`는 원래 순서에서 먼저 나와도 압축 대상에서 빠진다. 함께 압축하려면 검토할 때부터 `library.catalog,board.articles`를 지정한다. 기존 번호 이력이 있으면 그 전체가 앱 파일보다 앞에 포함된다.
- 앱 이름과 의존 순서, 원본 지문, 생략할 콜백과 생성할 스키마를 형식 2 명세에 기록한다. 번호만 지정한 형식 1 명세도 그대로 사용한다. 예전 실행 파일이 형식 2를 읽을 수 없다면 먼저 실행 파일을 갱신한다.
- 파일명의 번호는 포함한 원본 개수다. DB에 적용된 특정 앱의 번호로 범위를 고르지 않는다. 같은 개수의 명세를 덮어쓸 수 없다. 이미 적용한 명세라면 원본과 함께 반드시 보관한다. 앱 이름을 지정하는 Rust 호출은 `files.squash("library.catalog".parse::<MigrationId>()?)?`다.
- 압축 이후 변경은 이름으로 적용하고 가역 변경은 `--unapply`로 취소할 수 있다. 압축에 포함된 변경을 취소하려 하면 후속 작업을 취소하기 전에 중단한다. MySQL에서 첫 기록 도중 중단됐으면 원래 명세를 유지한 채 `status` 확인 후 `migrations apply`로 이어 간다. [세 DB의 검증 경로](../crates/nuages/src/data/migration/graph/tests/installation.rs)는 `./db verify sqlite pg mysql --migrations=graph`다.

빈 DB를 준비하고 위와 동일한 이력 묶음과 실행 파일에서 다음을 사용한다.

```sh
nuages migrations plan --squashed
nuages migrations apply --squashed
nuages migrations status
```

| 설치 상태 | 적용 방식 |
| --- | --- |
| 비어 있는 DB | 기본은 원래 이력이다. `--squashed`를 선택하면 가장 많은 원본을 포함한 명세로 직접 생성하고 남은 파일을 의존 순서대로 실행한다. |
| 이미 1번부터 실행한 DB | 부분 적용도 기존 방식으로 이어 간다. `--squashed`로 바꾸려는 요청은 거부한다. |
| 압축 방식으로 시작한 DB | 첫 기록의 번호와 지문으로 선택한 명세를 식별한다. 이후 일반 `apply`와 시작 검사도 같은 기준을 유지한다. 더 최신 명세가 생겨도 설치 기준을 바꾸지 않는다. |

- `files.preview_squash(7)?`와 `files.squash(7)?`는 파일 검토와 작성에, `project.migration_squashed("plan").await?`와 `project.migration_squashed("apply").await?`는 DB에 적용할 때 사용한다.
- 기존 행을 변환하기만 하는 콜백은 앱 개발자가 확인한 후에만 `skip_on_empty()`로 표시한다. 초기 데이터 생성, 다른 테이블을 채우는 부작용이나 외부 작업을 건너뛰지 않는다. 생략할 수 없는 단계가 있으면 그 앞에서 압축 범위를 끝낸다. 기존 설치에서는 이 표시와 무관하게 원래 작업을 실행한다.
- 압축 설치는 여러 SQL을 실행할 수 있다. **적용 이력의 첫 기록이 7번 한 건**이라는 의미다. 8번부터의 가역 변경은 되돌릴 수 있지만 압축한 7번의 경계를 넘어갈 수 없다. [중단과 복구](RECOVERY.md#p25-기존-db와-이력-복구)

#### 남은 전환 범위

[기존 제약](RESEARCH.md#p5-범용성-검토) 중 아래 작업은 후속 범위다.

| 추가할 동작 | 계획에서 확인할 위험 | 완료 판단 |
| --- | --- | --- |
| 반올림을 수반하는 단위 환산·기본 키 교체 | 정밀도, 원본과 참조·업무 번호 손실 | 원래 값과 변환 결과를 대사하는 명시적 계획이 필요하다. |
| 장기 온라인 데이터 이전 | 외부 데이터·업무 규칙과 동시 쓰기 | 한 트랜잭션을 넘는 사용자 정의 작업에는 중단 위치와 대사 기준이 필요하다. |
| 두 DB에 별도로 적용된 분기 | 공통 지문 이후 서로 다른 데이터와 외부 작업 | 이력 파일 병합만으로 복구할 수 없다. 별도 DB와 데이터 대사, [백업과 복귀 시점](OPERATIONS.md#백업과-복원)을 정한다. |

데이터를 잃을 수 있는 열 삭제·축소·키 교체는 자동 추론하지 않는다. 계획에는 엔진별 SQL, 테이블 재작성·잠금, 호환 배포 구간, 검증과 취소·복구 방법을 표시한다. SQLite 외부 뷰·트리거를 보존할 수 없으면 작업 전에 거부한다. PostgreSQL의 트랜잭션 밖 연산과 MySQL의 암묵적 커밋은 재개 단위를 구분한다.

운영 중 필드 변경은 열 추가 → 호환 가능한 앱 배포 → 값 채우기와 대사 → 제약 적용 → 후속 정리로 나눈다. 단계별로 중단·재개 가능성을 확인하고 빈 설치와 실제 업그레이드에서 최종 구조와 후속 삽입을 대조한다. 기존 행에 근거 없는 기본값을 자동 주입하지 않는다.

## 6. 드라이버 교체 기준

첫 배포 후보는 세 DB 모두 SQLx를 쓴다. [P34 후속 측정](ORM_PERFORMANCE.md#p34-이후-드라이버와-왕복-비교)에서 같은 SQL의 처리량보다 왕복 횟수와 MySQL 계획의 영향이 큰 경로를 확인했다. 실제 부하에서 목표를 못 맞추면 풀 획득·실행·수신과 변환·잠금·앱 CPU를 구분한다. 지원해야 하는 필수 기능을 제공하지 못하는 경우에는 배포 전이라도 해당 경로를 비교한다.

비교할 때는 드라이버별로 연결 예산, 인증서·호스트 검증, 격리 수준, 시간대, 대소문자와 정렬, [갱신 행 수](https://docs.rs/sqlx/latest/sqlx/mysql/struct.MySqlConnectOptions.html#method.found_rows), 준비 문장과 [풀 반환 시 세션 재설정](https://docs.rs/mysql_async/latest/mysql_async/struct.PoolOpts.html#method.with_reset_connection)을 맞춘다. 같은 값 저장, 위반 제약의 식별, 기한과 취소, 저장점 복원, 커밋 결과 불명과 동일한 업무 감사도 대조한다. 결과가 불확실한 쓰기를 자동 재실행하지 않는다. 대량 적재는 기존 [PostgreSQL COPY](https://docs.rs/sqlx/latest/sqlx/postgres/struct.PgConnection.html#method.copy_in_raw)의 적합성도 먼저 확인한다.

PostgreSQL은 독립 조회의 왕복과 풀 대기가 실제 병목이면 tokio-postgres를 비교한다. 트랜잭션 중인 연결을 독립 요청과 공유하지 않는다. MySQL은 mysql_async와 비교할 때 세션 초기화·명령 캐시·TLS·취소 보장을 맞춘다. SQLite는 목록 변환, 사용자 함수, 메모리 비용이 중요한 경우 rusqlite 전용 워커를 비교한다. [실험별 수치와 제한](RESEARCH.md)을 먼저 읽는다.

새 드라이버의 기능이 기존 사용자 계약을 충족하고 실제 앱 부하에서 이득이 반복될 때만 채택한다. 다른 DB로 저장 데이터를 옮기는 작업은 드라이버 교체와 따로 계획한다. 이전에는 타입 범위, 키 시퀀스, 정렬·유일성, 파일·인덱스, 데이터 대사와 복귀 시점도 필요하다.
