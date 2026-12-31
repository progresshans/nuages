# Agenda · 행사 운영과 좌석 예약

[행사 모델과 앱](src/lib.rs) 하나로 직원용 일반 폼, 관리자, JSON API와 방문자용 [공개 안내](src/guide.html)를 만든다. 직원이 [발표 신청을 검토](#발표-신청-검토하기)하고 공연 좌석을 예약하거나 티켓 수령인을 지정한다. [발표 입장 접수](#발표-입장과-행사별-보고서)는 배지로 입장하고 행사별 인원과 매출을 확인하는 JSON API다. [워크숍](#초대받은-워크숍-예약하기)에서는 초대받은 참가자가 직접 좌석을 예약하고 변경한다. 결제는 다루지 않는다.

## 입장 시간의 요청 처리

[앱 설정](src/lib.rs)의 기본 행사와 메일 발송 버전은 같은 요청 한도를 사용한다. 입장 시간에 로그인과 예약이 몰려도 일정표를 읽을 수 있게 이 앱에서 선택한 값이다.

```rust
let app = app
    .accounts(accounts())
    .request_capacity(64, 4096)
    .request_read_reserve(8)
    .request_write_reserve(8)
    .request_wait_timeout(Duration::from_secs(15));
```

- 동시에 처리할 64자리 안에 GET·HEAD를 위해 8자리를 남긴다. 로그인·예약 등 쓰기 요청은 합쳐서 최대 56자리를 쓴다. 읽기 요청은 일반 자리도 사용할 수 있다.
- 쓰기 56자리 중 한 작업이 최대 48자리까지 사용한다. 예를 들어 로그인 API에 요청이 몰려도 좌석 예약 같은 다른 작업에 8자리를 남긴다. 여러 쓰기 작업이 동시에 몰리면 이 자리도 찰 수 있다.
- 대기 4,096건은 행사 시작 직전의 짧은 집중을 받아들이기 위한 앱별 선택이다. 15초는 처리에 들어가기 위해 기다릴 수 있는 시간이다. 실제 배포에서는 서버의 메모리, 다른 요청의 지연과 앞단의 시간 제한을 함께 확인한다.
- [계정 선언](src/profile.rs)은 별도의 일반 로그인 실패 한도를 설정하지 않는다. 공개 서비스를 운영할 때는 [실패 정책](../../docs/SECURITY.md#로그인-실패와-서버-과부하)을 정하고 `nuages check --deploy`로 확인한다.
- [소비 앱 검사](tests/types/portable.rs)는 쓰기 예약을 끄고 두 자리 중 하나를 읽기용으로 둔다. 일반 POST 한 건을 처리 중인 상태에서 로그인이 503으로 거절돼도 JSON과 HTML 일정표를 읽을 수 있는지 확인한다. 자리가 돌아오면 같은 회원의 로그인과 세션 교체까지 확인한다.

## 빈 프로젝트에서 실행하기

저장소 루트에서 시작한다. 이 예제는 로컬 SQLite를 사용한다. 다른 앱의 `DATABASE_URL`과 `NUAGES_ORIGIN`이 설정되어 있다면 이 터미널에서 해제한다. 이미 만든 이력이 있다면 `make`는 같은 파일을 다시 만들지 않는다.

```sh
cd examples/agenda
cargo run --locked -- migrations make
cargo run --locked -- migrations plan
cargo run --locked -- migrations apply
NUAGES_BIND=127.0.0.1:18788 cargo run --locked -- run
```

1. [회원가입](http://127.0.0.1:18788/auth/signup/)에서 개발용 계정 `organizer`를 만든다. 같은 저장소의 새 터미널에서 아래 명령으로 해당 계정에 직원 자격과 편집 권한을 준다. `organizers` 그룹 전체에 이 권한이 부여되므로 격리된 예제 DB에서 실행한다.

   ```sh
   cd examples/agenda
   cargo run --locked -- manage staff organizer --group organizers --grant agenda.manage
   ```

2. [로그인](http://127.0.0.1:18788/auth/login/)한 뒤 [항목 추가](http://127.0.0.1:18788/events/new/)에서 행사명 `Sunset live quartet`, 분야 코드 `jazz`, 장소 `소극장`을 입력한다. 좌석 수·내부 메모는 비우고 승인 여부는 미결정으로 저장한다.
3. 수정 화면에서 제목만 바꾸고 다시 연다. 좌석 수와 메모는 값 없음, 승인 여부는 미결정으로 유지된다. 좌석 수 0과 거절은 각각 값 없음과 구별된다. 빈 메모는 입력란 아래의 선택기로 값 없음 또는 빈 문자열을 지정할 수 있다. [입력 규칙](../../docs/MODELS.md#p6-선택-입력의-저장-의미)
4. [관리자](http://127.0.0.1:18788/admin/events/)에서 승인 여부를 **예**로 변경한다. [분야별 안내](http://127.0.0.1:18788/guide/jazz/)와 [JSON 목록](http://127.0.0.1:18788/api/guide/jazz/)은 로그인 없이도 볼 수 있다. 제목에 소문자 `live`를 남겼다면 [검색](http://127.0.0.1:18788/guide/jazz/?q=live)에도 나온다. 검색은 대소문자를 구분한다.
5. 미결정 또는 아니요로 바꾼 뒤 같은 주소를 다시 연다. 직원이 공개 안내를 보더라도 해당 행사가 표시되지 않는다.

## 내 프로필

로그인한 뒤 상단의 `@사용자이름`을 누르면 [내 프로필](http://127.0.0.1:18788/profile/)로 이동한다. 처음에는 명찰 이름과 자기소개를 등록하고 다음 방문부터는 본인의 기록을 수정한다. 이 값은 계정의 로그인 이름이나 기존 예약 정보를 바꾸지 않는다.

[프로필 모델](src/profile.rs)은 한 사용자당 하나의 프로필을 허용하고 사용자 참조는 현재 계정에서만 채운다. API에서 `/api/profiles/`에 `{"badge_name":"Ari","introduction":"재즈를 좋아합니다"}`를 POST하고 응답의 ID와 버전으로 수정한다. 다른 사용자의 프로필 ID를 알아도 내용을 읽거나 바꿀 수 없다. [계정 표시 설정](../../docs/API.md#로그인한-계정의-표시와-프로필)

가입할 때나 나중에 프로필을 등록·수정할 때 모두 명찰 이름의 앞뒤 공백을 제거한 뒤 1~48자인지 검사한다. 웹 화면과 JSON API에 같은 규칙이 적용된다. 자기소개의 공백은 유지한다. 저장된 값은 읽기만 할 때 바뀌지 않으며 입력 오류가 나면 기존 프로필과 버전이 유지된다.

기존 Agenda를 갱신할 때는 앞 절의 `migrations make`, `migrations plan`, `migrations apply`를 사용해 앱의 `agenda_profile` 테이블을 추가한다. 인증 테이블과 기존 계정은 유지하며 이용자가 처음 프로필을 제출할 때 행을 만든다.

### 회원가입 때 명찰도 받기

기본 실행에서는 사용자 이름과 비밀번호, 비밀번호 확인만 받는다. 새 참가자가 가입할 때 바로 명찰을 만들려면 `examples/agenda`에서 기존 서버를 종료하고 다음처럼 실행한다. 이미 `agenda_profile` 테이블이 있는 DB에 이 옵션을 켜거나 끌 때는 새 마이그레이션이 필요 없다.

```sh
NUAGES_BIND=127.0.0.1:18788 cargo run --locked --features signup-profile -- run
```

[회원가입](http://127.0.0.1:18788/auth/signup/)에 **명찰 이름**과 **자기소개**가 추가된다. `POST /api/auth/signup/`에서도 기존 `username`, `password`, `password_confirm`과 같은 수준에 `"badge_name":"Ari", "introduction":null`을 넣는다. 자기소개는 생략하거나 문자열 또는 `null`을 보낸다. 명찰을 보내지 않던 클라이언트는 이 옵션을 켜기 전에 가입 요청을 갱신한다.

계정과 프로필을 함께 저장한다. 입력 오류가 나면 같은 사용자 이름으로 다시 가입할 수 있다. 이미 가입된 이름은 409로 거절하며 기존 프로필과 권한은 그대로다. 가입 후 별도로 로그인하고 [내 프로필](http://127.0.0.1:18788/profile/)에서 등록한 명찰을 확인한다. 프로필이 없는 기존 계정은 계속 처음 방문할 때 작성할 수 있다. 가입·로그인·세션의 계정 응답에는 명찰과 자기소개가 들어가지 않는다.

[실행 파일](src/main.rs)은 `signup-profile`을 켰을 때만 [가입 설정](src/profile.rs)을 적용한다. Rust에서는 `agenda::app().accounts(agenda::accounts_with_profile())`을 사용한다. API 전용은 `--no-default-features --features sqlite,signup-profile`, 첨부와 메일은 `--features delivery,signup-profile`을 선택한다. [기존 DB 전환 검사](tests/types/profile_signup.rs)에서 기존 프로필과 직원 권한, 새 가입의 입력 오류와 재시도, 다른 사용자의 접근 거부를 확인한다.

## 동시 로그인과 공개 일정 지연 측정

[로컬 비교 검사](tests/types/load/comparison.rs)는 새 임시 SQLite 앱과 합성 계정만 사용한다. 외부 서버로 요청을 보내지 않는다. 일반 CI에서는 실행하지 않으며 다음 명령으로 별도 실행한다.

```sh
NUAGES_TEST_ENGINE=sqlite NUAGES_LOGIN_PROFILE=default NUAGES_LOGIN_WIDTH=2000 NUAGES_LOGIN_MIXED=1 \
  cargo test --locked --release -p agenda --test agenda -- \
  --ignored --exact load::comparison::product_logins --nocapture --test-threads=1
```

- `NUAGES_LOGIN_WIDTH`로 12, 100, 500, 1000, 2000, 3000 중 하나를 선택한다. `default`는 앱의 실제 설정이다. [설정별 비교](../../docs/LOAD.md#현행-빌드에서-로그인-설정-비교하기)의 `capacity`는 명시한 설정을 사용한다. 비용 비교용 `argon7`, `argon19`, `pbkdf2`는 가장 큰 요청 묶음만큼 대기 공간을 확보한다(최소 1,024개).
- `NUAGES_LOGIN_MIXED=1`일 때만 `/api/guide/jazz/`를 추가로 요청한다. 승인 여부와 분야가 다른 행사 24개를 만든 뒤 응답마다 공개 대상 8개만 포함하는지 대조한다. `agenda_login`의 `guide.quiet`은 로그인 전, `guide.mixed`는 로그인 출발과 함께 시작한 5초 구간이다. 두 구간 모두 20 ms 간격으로 250건을 예약한다. 앞선 응답이 늦어져도 후속 요청을 생략하지 않는다.
- 같은 실행 파일에서 `NUAGES_LOGIN_PROFILE=reads_only`는 읽기 예약을 유지하고 쓰기 예약만 0으로 바꾼다. `NUAGES_LOGIN_PROFILE=no_reserve`는 두 예약을 모두 끈다. 두 경우 모두 전체 처리 수와 대기 설정은 유지한다.
- `admission`은 애플리케이션 입구의 처리 수와 거절 사유, 최대 실행·대기 수 표본을 보여 준다. 로그인만 측정할 때도 서버 대기와 `password`의 CPU 작업 대기를 분리한다. `argon7`·`argon19`·`pbkdf2` 비교는 프로필별 완료 시간을 재기 위해 서버와 계산 기한을 함께 300초로 늘린다. 운영 기본값과 별개다.
- `guide.overlap`은 첫 로그인 시작부터 마지막 로그인 완료 전까지 실제로 출발한 조회만 집계한다. 로그인 거절로 이 구간이 짧아지면 표본 수도 줄어든다. 전체 구간의 지연과 겹친 구간의 `n`, `successes`, `errors`, `statuses`를 함께 본다.
- 각 구간의 `latency_us`는 예약 시각부터 응답 완료까지, `success_latency_us`는 그중 성공한 조회만, `router_us`는 실제 출발부터 응답까지, `lag_us`는 출발 지연이다. 모두 마이크로초 단위 p50·p95·p99다. 표본이 없으면 지연을 `null`로 표시한다. 외부 CPU·RSS 측정 표식은 로그인 묶음만 감싸고, DB 대여 수에는 로그인과 `mixed` 조회가 모두 포함된다. 조용한 구간과 사후 세션 검사는 제외한다.

## 앱 명령 확인하기

`examples/agenda`에서 설치한 CLI의 `nuages app --help` 또는 `cargo run --locked -- app --help`로 앱에 등록한 명령을 확인한다. 도움말에는 인자 이름과 명령 설명만 나온다. 실제 작업은 해당 계정과 워크숍을 준비한 뒤 실행한다.

| 도움말 | 실행 조건 |
| --- | --- |
| `nuages app viewer --help` | [일정 모듈](src/lib.rs)이 등록한다. 기존 비직원 계정에 조회 권한을 부여한다. |
| `nuages app invite --help` | [워크숍 모듈](src/workshops.rs)이 등록한다. 워크숍 ID와 기존 사용자 이름으로 초대 코드를 발급한다. |

아래의 실행 파일 직접 호출과 `nuages app`은 같은 핸들러를 쓴다. 초대 코드는 신뢰하는 로컬 터미널에만 한 번 출력한다. [모듈과 관리 명령](../../docs/API.md#모듈과-관리-명령)

## 어떤 경로를 누가 읽는가

| 주소 | 동작 |
| --- | --- |
| `/inquiries/`, `/api/inquiries/` | 로그인 없이 [운영진에게 문의](#운영진에게-문의하기)를 제출한다. 접수 여부만 돌려준다. |
| `/staff/inquiries/`, `/api/staff/inquiries/` | `agenda.manage`를 가진 직원만 접수 내용을 읽는다. |
| `/events/`, `/api/events/` | 방문자는 승인된 항목을 읽는다. 직원 중 `agenda.view` 또는 `agenda.manage` 권한이 있으면 모든 일정과 승인 상태를 읽는다. `agenda.manage`가 있는 직원만 내부 메모를 보고 작성·수정·삭제할 수 있다. |
| `/admin/`, `/admin/presentations/pages/review/` | 일정 조회 직원과 편집자는 [발표 심사](#발표-신청-검토하기)에서 발표, 발표자, 행사명, 심사 상태와 변경 이력을 본다. 신청 추가·수정·심사와 예약·티켓 관리 메뉴는 편집자만 사용할 수 있다. |
| `/admin/events/` | 조회 직원과 편집자가 목록·상세·변경 이력과 미결정 행사 JSON을 본다. 편집자가 행사명 일괄 수정과 한 행사의 발표 신청 편집을 맡는다. |
| `/presentations/`, `/api/presentations/`, `/admin/presentations/` | 같은 직원이 [발표 신청](src/presentations.rs)을 검토한다. 편집자만 신청을 등록하고 심사 대기 중인 발표를 수정·삭제·승인·반려할 수 있다. |
| `/guide/{slug}/`, `/api/guide/{slug}/` | 모든 방문자에게 같은 승인 범위와 조회 스키마를 제공한다. 공개 JSON에는 ID·행사명·장소·좌석 수만 담는다. 선택 검색어 `q`와 양의 페이지 번호 `page`를 받는다. |
| `/performances/`, `/api/performances/`, `/admin/performances/` | 편집자가 행사에 [공연](src/performances.rs)을 등록한다. 행사 ID, 공연일 `2028-02-29`, 현지 입장 시각 `17:50`을 입력하고 선택 시작 일시에는 `2028-02-29T18:30:00+09:00`처럼 오프셋을 붙인다. 응답은 UTC다. `fee_usd`는 티켓당 USD 요금 조정이다. `-1.50`은 1달러 50센트 할인이다. [좌석 배치](../../docs/DATABASES.md#json-문서와-없는-값) 폼에는 `{"row":"A"}`, API에는 `"seating":{"value":{"row":"A"}}`를 사용한다. |
| `/reservations/`, `/api/reservations/`, `/admin/reservations/` | 편집자가 좌석을 예약하고 개별 또는 일괄 확정한다. 확정된 예약은 수정하거나 삭제할 수 없다. |
| `/tickets/`, `/api/tickets/`, `/admin/tickets/` | 편집자는 예약 UUID로 수령인 한 명의 티켓을 등록한다. 연결한 예약을 다른 예약으로 바꿀 수 없다. |
| `/api/events/{event}/talks/`, `/api/talks/{talk}/admissions/`, `/api/events/{event}/report/` | 편집자만 발표를 등록하고 배지를 접수하거나 입장 보고서를 읽는다. |
| `/staff/speakers/`, `/staff/workshops/` | 편집자만 발표자와 워크숍을 관리한다. JSON은 같은 주소 앞에 `/api`를 붙인다. |
| `/workshops/`, `/api/workshops/` | 공개 일정에서 이름 공개에 동의한 발표자만 보여 준다. |
| `/bookings/`, `/api/bookings/` | 초대받은 계정으로 예약한다. 편집자도 본인 예약만 보고 좌석을 변경할 수 있다. |
| `/openapi.json` | 명시적으로 등록한 JSON API의 경로·인증·입출력이다. HTML 안내와 내부 메모가 공개 안내 응답에 포함되지 않는다. |

[공개 안내](src/lib.rs)는 `Program`에서 ID·행사명·장소·좌석 수를 한 번만 선택한다. [공통 선언](../../docs/API.md#리소스와-응답이-열을-공유할-때)을 사용하는 HTML과 JSON 모두 분야별 공개 조건을 적용한다. 빈 좌석 수는 `null`, 큰 정수는 십진 문자열로 전달한다. [공연 관리](src/performances.rs)의 일정과 요금은 관리 목록과 등록 폼에서 같은 순서를 쓴다.

분야 코드는 안내 주소에서 영문자·숫자·하이픈·밑줄을 허용하는 `slug`다. 예제의 저장 열은 일반 문자열이므로 주소에 맞는 코드를 입력한다. 임의의 한글 경로 인자를 받는 방법은 [문자열 경로와 쿼리](../../docs/WEB.md#p6-공개-경로와-입력-선언)를 참고한다.

## 운영진에게 문의하기

문의의 `received_at`은 [생성 시각 필드](../../docs/MODEL_FIELDS.md#생성-시각과-수정-시각)로 채운다. 재전송 시에는 기존 접수 시각이 유지되고 사용자가 제출한 입력으로 시간을 지정할 수 없다.

[공개 일정](http://127.0.0.1:18788/guide/jazz/)의 **운영진에게 문의**를 누르거나 [문의 폼](http://127.0.0.1:18788/inquiries/)을 연다. 회원과 비회원이 같은 폼을 쓴다. 새로 설치하거나 기존 DB를 갱신할 때 위의 `migrations make`, `migrations plan`, `migrations apply`로 `agenda_inquiry` 테이블을 추가한다. 기존 행사와 계정은 유지한다.

제목은 120자, 내용은 2,000자까지 받는다. 답변을 원할 때만 연락처를 160자 이내로 적는다. 앞뒤 공백을 뺀 뒤 제목과 내용이 비어 있으면 해당 입력을 고쳐 제출할 수 있다. 연락처는 작성자가 남긴 텍스트로 표시하며 자동으로 메일을 보내지 않는다. 문의 접수 시각은 [앱 전용 필터](src/inquiries.rs)로 화면에서만 한국 표준시(KST)로 표시한다. JSON과 HTML의 `datetime`은 UTC를 유지한다. 편집자는 [관리 홈](http://127.0.0.1:18788/admin/)의 **문의함**에서 최근 접수한 순서로 20건씩 볼 수 있다. 일정 조회 직원도 문의함에 접근할 수 없다.

JSON에서는 같은 출처의 브라우저가 `GET /api/session/`으로 받은 쿠키와 CSRF 값을 사용한다. 성공하면 처음 제출과 재전송 모두 `200`과 `{"received":true}`를 받는다. 일반 폼은 접수 안내로 이동한다. 두 응답 모두 문의 내용과 연락처를 노출하지 않는다.

```js
const { csrf } = await fetch("/api/session/").then(r => r.json())
const response = await fetch("/api/inquiries/", {
  method: "POST",
  headers: { "Content-Type": "application/json", "X-CSRF-Token": csrf },
  body: JSON.stringify({ subject: "입장 시간", message: "몇 시부터 입장할 수 있나요?" })
})
```

- 같은 세션으로 같은 문의를 다시 보내면 기존 접수를 유지한다. HTML과 JSON을 바꾸거나 필드 순서를 바꿔도 같다. 빈 연락처, 생략, `null`은 같은 의미다. 바뀐 내용이나 새 세션의 문의는 별도로 접수한다.
- Agenda의 기본 세션은 30분 동안 사용하지 않거나 발급 후 12시간이 지나면 만료된다. 로그인으로 세션이 교체되거나 출처·CSRF 확인에 실패하면 기존 제출은 403으로 거절된다. 새 세션에서 보낼 때는 앞선 접수와 중복될 수 있다.
- URL 인코딩한 한글도 담을 수 있도록 요청 본문은 32 KiB까지 받는다. 반복 제출을 줄이기 위해 앱 인스턴스마다 한 세션의 HTML·JSON 제출을 합쳐 60초에 5회로 정했다. 입력 검증에서 거절된 요청도 횟수에 포함된다. 초과 시 429와 `Retry-After`를 받는다. 여러 인스턴스나 새 세션 사이의 한도는 공유하지 않는다.

[문의 처리 코드](src/inquiries.rs)는 저장용 식별자를 클라이언트에게 받지 않는다. [브라우저와 API 검사](tests/types/inquiries.rs)는 동시에 보낸 두 요청, 이전 세션의 재제출, 직원별 접근과 재시작 후 보존을 확인한다.

## 현지 날짜로 공연 찾기

편집자로 로그인하고 시작 일시를 입력한 뒤 [서울의 2028년 2월 29일 공연](http://127.0.0.1:18788/api/performances/day/?day=2028-02-29&time_zone=Asia%2FSeoul)을 연다. `day`에는 조회할 날짜를, `time_zone`에는 IANA 시간대 이름을 넣는다. 이 예시는 UTC로 2월 28일 15시부터 2월 29일 15시 직전까지 시작하는 공연을 시간순으로 보여 준다. 공연표에 적힌 날짜와 달라도 시작 일시를 기준으로 하며, 시작 미정인 공연은 빠진다.

[조회 코드](src/performances.rs)는 두 날짜의 시작을 따로 계산해 시간대가 바뀌는 날에도 같은 공연을 한 번씩만 보여 준다. [뉴욕의 25시간짜리 하루](tests/types/performance_day.rs)에는 시계가 되돌아가면서 두 번 나타나는 새벽 1시 30분이 모두 들어간다. 잘못된 날짜나 시간대에는 400이 돌아온다. 비로그인 요청은 401이며, 로그인해도 공연 조회 권한이 없으면 목록이 비어 있다.

## 발표 신청 검토하기

`translations` 기능을 선택하면 행사와 발표 신청의 영어 필드 이름과 길이 오류 안내를 함께 사용한다. 예를 들어 `cargo run --locked --features translations -- run`으로 실행한 뒤 행사 편집 URL에 `?lang=en`을 붙인다. 두 번째 발표자의 이름이 너무 길면 상단 요약에서 해당 행의 입력 칸으로 바로 이동한다. JSON에서는 `["talks", "1", "speaker"]`로 같은 위치를 확인한다. 오류 코드와 저장 내용, 공개 API 형식은 언어에 따라 바뀌지 않는다. [번역 등록](src/presentations.rs) · [수정 실패와 다시 제출하기](tests/types/event_submissions.rs)

1. 편집자로 [행사 관리](http://127.0.0.1:18788/admin/events/)에 들어간다. **발표 신청**에서 심사 목록으로 바로 이동할 수 있다. 검색어는 행사명과 장소 양쪽에서 찾고 분야·좌석 수·승인 상태 필터를 함께 적용한다. 앞에서 만든 행사의 승인을 미결정으로 두면 [jazz 분야의 미결정 행사](http://127.0.0.1:18788/admin/events/?q=live&track=jazz&approved=null&sort=-title)에서 제목 내림차순으로 찾을 수 있다. [목록 편집](http://127.0.0.1:18788/admin/events/edit-list/)에서 제목을 바꾸고 저장할 행만 체크한다.
2. 기존 행사의 수정 화면에서 행사명과 발표 두 건의 제목·발표자를 입력하고 한 번에 저장한다. [별도 발표 등록](http://127.0.0.1:18788/admin/presentations/add/)에서는 행사명으로 대상을 검색해 선택한다. 저장한 신청은 다른 행사로 옮길 수 없다.
3. 충돌을 확인하려면 행사 수정 화면을 열어 둔 채 다른 창의 [발표 관리](http://127.0.0.1:18788/admin/presentations/)에서 두 번째 발표자의 이름을 고친다. 원래 창에서 행사명과 두 발표를 함께 변경해 저장하면 409가 돌아온다. 행사와 첫 번째 발표는 그대로이고 두 번째 발표는 다른 창에서 저장한 이름이 남는다. 다시 열어 최신 내용을 확인한 뒤 수정한다.
4. [관리 홈](http://127.0.0.1:18788/admin/)에서 **발표 심사**를 연다. [심사 대기](http://127.0.0.1:18788/admin/presentations/pages/review/?status=pending)에서 발표 제목이나 발표자로 검색한 후 **승인** 또는 **반려**한다. **변경 이력**에서 처리자의 공개 계정 ID, UTC 시각, 작업, 바뀐 필드와 요청 ID를 확인할 수 있다. 여러 건을 처리할 때는 **일괄 심사**로 기존 관리 목록을 연다. 일괄 승인은 각 행을 개별 처리하고 성공한 발표에만 알림을 남긴다. 일괄 반려는 선택한 발표 중 하나라도 실패하면 모두 취소한다.
5. 조회 권한을 확인하려면 별도 브라우저에서 새 계정 `reviewer`를 만들고, 운영자 터미널의 `examples/agenda`에서 `cargo run --locked -- viewer reviewer`를 실행한다. 이 명령은 계정별로 새 그룹을 만들어 `agenda.view`와 직원 자격을 준다. 기존 직원이나 이미 행사 권한을 가진 계정에는 적용하지 않는다. 다시 로그인하면 행사와 발표의 이력, [승인 대기 행사 JSON](http://127.0.0.1:18788/admin/events/pages/pending/)을 볼 수 있다. 내려받기는 페이지 단위이고 내부 메모는 빠진다. 직접 수정 주소로 접근하거나 JSON으로 변경을 요청해도 거절된다.

발표 신청은 `pending`에서 `approved` 또는 `rejected`로 한 번만 바뀐다. JSON에서는 `POST /api/presentations/{id}/approve/` 또는 `POST /api/presentations/{id}/reject/`에 `{"version":1}`처럼 최신 버전을 보낸다. [공통 검사](tests/types/presentations.rs)에서 충돌·권한·감사와 알림을 확인한다. 심사 결과가 공개 일정이나 [배지 입장 접수](#발표-입장과-행사별-보고서)를 자동으로 변경하지 않는다.

### 기본 목록에서 심사 전용 화면으로 확장하기

[발표 리소스](src/presentations.rs)의 `admin_list_page_for`는 기존 발표 관리 목록을 유지하면서 [심사 화면](src/review.html)을 추가한다. 화면은 같은 검색 조건, 정렬, 페이지 이동과 필드 권한을 사용한다. `row.record`에서 공개된 값과 행사 이름을 읽고 `row.links.history`와 `row.links.edit`가 있는 행에만 해당 링크를 표시한다. 각 심사 버튼은 `row.actions`에 있는 주소로 CSRF와 현재 버전을 보낸다. 심사를 마친 신청은 행사 수정 폼에서도 빠진다.

편집자는 **행사를 골라 신청 추가**에서 `urls.pickers.event`가 가리키는 기존 행사 선택기를 연다. 심사 화면에서 [영어](http://127.0.0.1:18788/admin/presentations/pages/review/?lang=en)로 바꾸면 제목과 상태, 심사 버튼과 기본 조작 문구가 바뀐다. 모델에 직접 붙인 검색 조건의 한국어 필드 레이블은 유지한다. API 전용 실행에서는 관리 홈과 심사 화면을 제공하지 않는다.

새 발표 신청은 승인 대기 중이거나 승인된 행사에만 받는다. 편집자가 행사를 고른 뒤 다른 요청에서 반려했다면 제출 시 422를 반환한다. 일반 폼과 관리 폼은 제목과 발표자 입력을 남기고 사용할 수 없는 선택은 지운다. 조회 담당자는 기존 신청과 허가된 이력만 확인한다. 반려된 행사라도 이미 받은 발표의 연결은 유지한다.

이 조건은 [발표 리소스](src/presentations.rs)에 `relation_for`로 한 번 선언한다. [HTML 기능을 끈 API](tests/agenda.rs)와 [행사 안의 자식 편집](tests/types/presentations.rs)에도 적용된다. 한 요청에서 행사 반려와 발표 추가를 시도하면 두 변경과 감사 기록이 모두 취소된다. 직원 계정의 [프로필](src/profile.rs)은 로그인한 사용자만 편집할 수 있고 행사 권한을 부여하지 않는다.

### 행사와 발표 신청을 함께 저장하기

[행사 등록](http://127.0.0.1:18788/events/new/)과 수정 화면에서도 관리자와 같은 발표 신청 폼을 사용한다. [행사 리소스](src/lib.rs)에 발표 신청의 생성·수정·삭제를 선언하고 새 신청 자리 두 개를 표시한다. 빈 자리는 저장되지 않는다. 편집자는 심사 대기 중인 신청만 수정하거나 삭제할 수 있다. [별도 신청 화면과 API](src/presentations.rs)에도 같은 규칙을 적용한다.

편집자로 로그인한 클라이언트는 같은 출처에서 `GET /api/session/`으로 받은 `csrf`를 `X-CSRF-Token` 헤더에 넣는다. `POST /api/events/`에는 행사 필드와 `talks` 배열을 함께 보낸다. 새 신청에는 제목과 발표자만 쓴다. 아래는 기존 행사의 장소를 바꾸면서 신청 하나를 취소하고, 다른 신청의 발표자를 고치고, 신청 하나를 추가하는 `PATCH /api/events/{id}/` 예시다. 행사와 발표 신청의 ID·버전은 각각 `/api/events/`와 `/api/presentations/`에서 확인한다.

```json
{
  "version": 1,
  "room": "B",
  "talks": [
    {"id": "7", "version": 1, "delete": true},
    {"id": "8", "version": 2, "speaker": "Kim"},
    {"title": "Studio finale", "speaker": "Han"}
  ]
}
```

배열에서 빠진 신청은 유지된다. 신청에 `event`나 `status`를 보내지 않는다. 서버가 행사와 연결하고 심사 결과는 승인·반려 동작으로만 바꾼다. 여기서 `talks`는 심사할 신청이며 [입장 접수용 발표](#발표-입장과-행사별-보고서)와 별개다.

두 번째 신청의 발표자 이름이 80자를 넘으면 JSON의 오류 경로는 `["talks", "1", "speaker"]`이고 폼에서는 같은 행을 고쳐 다시 저장할 수 있다. 다른 행사의 신청 키는 404, 오래된 버전은 409다. [일반 폼과 JSON의 저장 검사](tests/types/event_submissions.rs)는 실패 시 행사와 모든 신청, 감사 이력이 그대로인지 확인한다. 저장에 성공하면 같은 요청에서 바뀐 기록은 요청 ID를 공유한다.

## 좌석 하나를 예약하고 확인하기

1. [공연 등록](http://127.0.0.1:18788/performances/new/)에 앞에서 만든 행사 ID, 공연일 `2027-01-02`와 현지 입장 시각 `15:00`을 입력한다. 저장한 공연의 상세 주소에서 숫자 ID를 확인한다.
2. [예약 등록](http://127.0.0.1:18788/reservations/new/)에서 그 공연 ID, 좌석 `B-17`, 수령일 `2027-01-02`, 수령 시각 `14:45`, 수령 창구 `동문 B`, 예약 일시 `2027-01-01T21:05:15.000001+09:00`, USD 금액 `42.50`과 요청 사항 `{"aisle":true}`를 입력한다. 같은 공연의 같은 좌석은 중복 예약할 수 없다.
3. 저장된 예약의 UUID를 [티켓 등록](http://127.0.0.1:18788/tickets/new/)에 넣고 수령인을 지정한다. [관리자 예약 목록](http://127.0.0.1:18788/admin/reservations/)에서 예약을 선택해 확정한다. 연결된 티켓이 있으면 예약만 삭제할 수 없다.
4. 개별 API에서는 `POST /api/reservations/{id}/confirm/`에 현재 버전(예: `{"version":1}`)을 보낸다. 확정과 감사·알림 기록은 함께 커밋된다. 서버가 실행 중이면 로컬 작업자가 대기 중인 알림을 처리한다. `cargo run --locked -- jobs`로 남은 알림을 직접 처리할 수도 있다. 이미 처리했다면 이 명령의 처리 건수는 0이다. 기본 실행에서는 로컬 알림만 남긴다. [첨부와 확정 메일](#첨부와-확정-메일)은 별도로 켠다.

### 기존 예약에 수령 창구 추가하기

[예약의 `pickup_desk`](src/reservations.rs)는 행사 장소와 같은 100자 이내의 선택 항목이다. `agenda.manage` 권한이 있는 직원이 확정 전까지 일반 폼, 관리자나 `PATCH /api/reservations/{id}/`에서 `{"pickup_desk":"동문 B","version":1}`처럼 현재 버전과 함께 수정한다. 창구를 지울 때는 `null`을 보낸다. 방문자와 일정 조회 직원에게는 예약이 공개되지 않는다.

기존 DB를 갱신할 때는 사용 중인 기능을 그대로 켜고 서버와 워커를 중지한 뒤 `migrations make`, `migrations plan`, `migrations apply`를 실행한다. `delivery`를 쓰는 앱은 아래의 실행 예를 따른다. 기존 예약은 창구가 NULL로 표시되고 예약 UUID와 버전은 그대로다. 기존 API 클라이언트는 이 입력을 생략할 수 있다.

[공통 시나리오](tests/types/reservations.rs)는 권한이 없는 직원과 방문자, 중복 요청과 잘못된 UUID, 버전 충돌, 확정 후 재시작과 알림을 확인한다. 세 DB의 저장 경계를 바꿀 때만 저장소 루트에서 `./db verify sqlite pg mysql --types`를 실행한다.

## 첨부와 확정 메일

[전달 예제](src/delivery.rs)는 **예약을 확정한 편집자 본인**에게 업무용 사본을 보낸다. 예약 등록자와 확정 담당자는 달라도 된다. 발송 직전에 해당 계정이 활성 상태이고 직원이며 `agenda.manage`를 보유하는지, 현재 인증한 주소가 있는지 확인한다. 티켓 수령인 이름이나 예약 요청 사항은 주소로 사용하지 않는다.

기본 예제를 중지한 뒤 `examples/agenda`에서 다음 명령을 실행한다. 기존 이력에는 파일과 작업 테이블이 추가된다. 적용 후에는 이 프로젝트의 관리 명령과 서버·워커에 모두 `--features delivery` 또는 이를 포함하는 `--features smtp`를 사용한다. 아래 `manage verify`는 앞에서 만든 격리된 개발 계정에 테스트 주소를 지정한다. 운영 계정에는 소유를 직접 확인한 주소만 등록한다.

```sh
cargo run --locked --features delivery -- migrations make
cargo run --locked --features delivery -- migrations plan
cargo run --locked --features delivery -- migrations apply
cargo run --locked --features delivery -- manage verify organizer organizer@example.test
NUAGES_BIND=127.0.0.1:18788 cargo run --locked --features delivery -- run
```

다시 로그인하고 행사 또는 확정 전 예약의 상세 화면에서 파일을 올린다. API 전용 서버는 `--no-default-features --features sqlite,delivery`를 선택한다. JSON API에서 파일 목록은 `GET /api/events/{id}/files/`와 `GET /api/reservations/{id}/files/`로 읽는다. 업로드는 같은 주소로 세션·Origin·CSRF와 최신 `version`을 포함한 `multipart/form-data` POST를 보낸다. 여러 파일은 필드 이름을 반복한다. 같은 필드의 파일을 한꺼번에 교체하고 생략한 필드의 기존 자료는 유지한다.

| 대상과 필드 | 권한과 전달 범위 | 예제의 파일 수와 각 파일 크기 |
| --- | --- | --- |
| 행사 `poster` | 편집자가 올린 포스터는 행사 승인 후 방문자에게 공개된다. 승인을 철회하면 이전 주소로도 방문자가 읽을 수 없다. | 1개, 512 KiB |
| 행사 `applications` | 같은 요청에 신청서를 올려도 편집자만 볼 수 있다. 조회 직원과 방문자의 목록에서는 빠진다. | 4개, 256 KiB |
| 예약 `instructions` | 확정 전 편집자가 올리는 수령 안내다. 비어 있지 않은 UTF-8 `.txt` 파일만 허용하고 확정 메일에 첨부한다. | 3개, 64 KiB |
| 예약 `records` | 내부 기록은 편집자만 읽고 메일에서 제외한다. | 2개, 256 KiB |

위 수치는 이 예제의 요청·메일 크기를 관리하기 위한 설정이다. 수신 중 보관할 원본 버퍼는 한 요청에 64 KiB로 정하고 이를 넘기는 문서는 임시 파일로 받는다. 확정 안내는 `validate_reader`로 줄마다 UTF-8과 제어 문자를 확인한다. 메일을 만들 때는 안내문만 전체 바이트로 읽는다. [큰 포스터와 버전 변경 검증](tests/delivery.rs)은 편집자용 `attachment_stream_for`와 HTTP 파일 응답을 함께 사용한다. [앱의 첨부 선언](src/delivery.rs)에서 바꿀 수 있다. 크기 초과는 413, 개수 초과는 422, 수령 안내 형식 오류는 415, 이전 버전으로 교체하면 409가 돌아온다. 실패하면 기존 자료를 유지한다.

파일 저장 후 새 버전으로 예약을 확정한다. 확정·감사·로컬 알림·메일 작업이 함께 커밋된다. 워커는 확정 당시의 예약 버전과 첨부 권한을 다시 검사하고 수령 안내만 보낸다. 권한이나 인증 주소가 없으면 발송을 중단한다. `cargo run --locked --features delivery -- tasks list`에서 상태를 확인한다. [외부 모니터](../../docs/OPERATIONS.md#작업-적체를-외부에서-확인하기)에서는 같은 실행 파일의 `tasks backlog`로 지연과 미확정 건수를 확인한다. 미확정 전송은 작업 ID를 공급자 기록과 대조한 뒤 [운영자 복구 절차](../../docs/TASKS.md#운영자-복구)를 따른다.

수령 창구를 지정하면 확인 메일에 창구 이름을 한 줄로 표시한다. 창구가 없거나 공백뿐이면 그 줄을 생략한다. 작업은 예약 키와 확정 버전을 참조하므로 기존 `agenda.confirmation` 버전 1을 사용한다. 이전에 대기하던 건을 다시 등록하지 않는다. [앱 이전 검사](tests/delivery/upgrade.rs)는 이전 예약 모델로 확정한 뒤 새 모델을 적용해 원래 작업 ID로 안내문 두 개를 전달하고, 재기동 후 중복 발송이 없는지 확인한다. 이 검사는 같은 프레임워크에서 앱의 열을 추가하는 경우를 다룬다.

### 메일 내용 확인

`delivery`의 기본 메일함은 프로세스 메모리에만 있다. 앱 코드는 `Mailer::local()`을 복제해 `agenda::app_with_mailer(mailer.clone())`에 넘기고 원래 핸들에서 `mailer.take()`로 읽는다. CLI에서 본문과 첨부를 확인하려면 외부 중계가 꺼진 로컬 SMTP 수신 서버를 준비하고 위 서버를 중지한다. 아래 예시의 `1025`는 실제 수신 포트로 바꾼다. 같은 DB를 처리하는 모든 서버와 워커에서 같은 전달 설정을 사용한다.

```sh
AGENDA_LOCAL_SMTP_PORT=1025 NUAGES_BIND=127.0.0.1:18788 cargo run --locked --features smtp -- run
```

이 예제는 명시한 포트의 `127.0.0.1`에만 인증 없이 연결한다. 포트를 생략하면 메모리 메일함을 사용한다. 다른 전송 방식은 앱 코드에서 직접 설정한 `nuages::mail::Mailer`를 전달한다.

[검사](tests/delivery.rs)는 임시 SQLite에서 두 직원의 역할, 공개·비공개 파일, 작업 등록 실패에 따른 롤백, 재시작과 중복 처리, 권한 회수, 전송 응답 유실을 확인한다. 두 번째 명령만 별도의 격리된 로컬 SMTP 수신 서버를 사용한다.

```sh
cargo test --locked --features delivery --test delivery
NUAGES_TEST_SMTP_PORT=1025 cargo test --locked --features smtp --test delivery isolated_smtp_confirmation -- --ignored --exact --nocapture
```

## 발표 입장과 행사별 보고서

[발표 등록과 입장](src/talks.rs)은 등록 폼에서 `Form::for_model::<Talk>().fields(...)`로 열을 한 번에 선택하고, 입장 폼에서는 `Input::for_create`로 배지만 선택한다. 발표명·트랙·배지의 길이, 정원 범위와 금액의 정밀도를 폼과 OpenAPI에서 공유한다. `Talk.capacity`의 `u32` 타입과 `min = 1` 선언에서 JSON 정수 입력과 1~4,294,967,295 범위를 가져온다. 예를 들어 `"price_usd":"8"`은 허용하고 응답에는 `"8.00"`으로 돌려준다. 정원 `2`는 허용하고 `"2"`는 거부한다. [명찰 가입](src/profile.rs)과 [운영진 문의](src/inquiries.rs)에서도 같은 [모델 폼](../../docs/MODEL_FORMS.md)을 사용한다.

행사·잔여 좌석·실제 입장료는 서버가 정한다. 배지는 입력 전용이다. 요청 구조를 검사한 뒤에도 담당자 권한과 잔여 좌석, 입장 중복 여부를 같은 업무 명령에서 확인한다. [실제 요청과 명세 비교](tests/types/talks.rs)에서 잘못된 값의 경로와 정상 응답을 검증한다.

### 기존 발표의 정원과 잔여 좌석 이전하기

기존 설치의 `agenda_talk.capacity`와 `remaining`은 64비트 정수로 저장된다. [모델을 `u32`로 전환](../../docs/MODEL_FIELDS.md#정수의-범위와-저장-열)해도 SQLite의 INTEGER와 서버 DB의 BIGINT를 그대로 사용한다. 기존 행의 상한을 보장하도록 두 개의 CHECK가 추가된다. 발표 등록 요청과 보고서의 정원·잔여 좌석은 계속 JSON 정수다.

1. 이전 DB와 이력을 백업하고 기존 서버와 작업자의 쓰기를 중지한다. 이전 앱의 폼은 이미 정원을 제한했지만 일괄 가져오기 등 다른 경로에서 저장한 값도 확인한다.
2. 기존 앱과 같은 기능을 선택해 `migrations make --dry-run`으로 `agenda.Talk`의 두 CHECK 추가를 확인한다. `migrations make`로 이력을 생성한다. 다른 모듈이나 테이블·열을 추가하는 변경은 다음 이력으로 분리한다.
3. `migrations plan`으로 기존 값을 검사한 뒤 `migrations apply`를 실행한다. 범위를 벗어난 행이 있으면 해당 키의 실제 정원과 입장 기록을 대조한다. 확인한 값으로 정원과 잔여 좌석을 함께 바로잡고 같은 이력으로 다시 계획하고 적용한다. 숫자를 임의로 잘라내거나 과거 입장료를 현재 가격으로 다시 계산하지 않는다.
4. 새 서버에서 행사별 보고서와 기존 배지의 영수증을 대조한다. [이전·실패 복구 검사](tests/types/talk_upgrade.rs)는 잘못된 수량으로 계획과 적용이 중단돼도 발표와 입장 내역이 그대로인지 확인한다. 자료를 수정하고 같은 이력을 적용한 뒤 같은 배지로 요청해도 잔여 좌석이 줄거나 새 입장이 생기지 않는지 검사한다.

### 등록과 입장 요청

[발표와 입장](src/talks.rs)은 공연의 좌석 번호 예약과 독립적이다. 앞에서 만든 행사의 ID를 사용한다. `agenda.manage` 권한이 있는 직원으로 로그인하고 `GET /api/session/`에서 받은 `csrf`를 같은 출처의 POST에 `X-CSRF-Token`으로 보낸다. 모든 요청은 같은 로그인 쿠키를 사용한다.

| 요청 | 본문 또는 결과 |
| --- | --- |
| `POST /api/events/{event}/talks/` | `{"title":"Opening","track":"main","price_usd":"19.99","capacity":2}`를 보내고 응답의 `id`를 다음 요청의 발표 ID로 쓴다. |
| `POST /api/talks/{talk}/admissions/` | `{"badge":"desk-27"}`을 보내면 201과 입장 영수증이 돌아온다. 서버가 행사와 실제 단가를 결정한다. |
| `GET /api/events/{event}/report/?page=1` | `attendees`는 고유 배지 수, `admissions`는 입장 건수, `total_usd`는 입장 당시 단가의 합계다. `highest`는 최고가 발표, `items`는 트랙별 가격 순위와 잔여석이다. |

같은 발표에 같은 배지를 다시 접수하면 매진 후에도 200으로 기존 영수증을 반환한다. 남은 한 자리에 다른 배지가 동시에 들어오면 한 건만 201로 성공하고 다른 한 건은 409 `sold_out`이 된다. 성공한 요청의 좌석 차감, 입장, 감사와 알림 대기는 함께 커밋된다.

보고서는 권한과 수치를 [한 시점에서 조회](../../docs/DATABASES.md#p9-트랜잭션과-취소)한다. 발표가 없으면 404다. 20개씩 보여 주며 같은 가격이면 같은 순위로 묶고 다음 가격은 바로 다음 순위다. 최고가 동점은 ID가 가장 작은 발표를 선택한다. 페이지별 요청 사이에는 새 입장이 반영될 수 있다.

[두 접수대 테스트](tests/types/talks.rs)에서 같은 배지로 각각 19.99달러인 두 발표에 입장하고, 다른 배지로 0.02달러인 발표에 입장하면 2명·3건·40.00달러다. 다른 행사와 실패·재시도분은 합계에 포함되지 않는다.

### 입장 내역 대조용 화면

HTML을 사용하는 앱은 `agenda::app().admin(agenda::admission_desk)`로 [조회 전용 화면](src/talks.rs)을 추가할 수 있다. 기존 발표·입장 테이블과 감사 저장소를 그대로 사용한다. 모든 행사의 입장 내역을 대조하는 직원에게만 별도 그룹으로 `agenda.Admission.view`와 `agenda.Talk.view`를 함께 부여한다. 기존 접수대의 `agenda.manage`만으로는 입장 관리 화면을 볼 수 없다. 반대로 위 두 조회 권한만 받은 계정은 행사 보고서를 열거나 입장을 처리할 수 없다.

`/admin/admissions/`에서는 영수증 ID, 실제 결제액, 연결된 발표 제목을 확인한다. 제목의 일부를 찾으려면 `?q=pen`, 제목이 일치하는 입장만 고르려면 `?talk=Opening`, 제목순으로 정렬하려면 `?sort=talk`을 사용한다. 배지는 목록·상세·이력과 검색에서 제외한다. 수정 화면은 제공하지 않는다. [입장 내역 검증](tests/types/talks.rs)은 양쪽 조회 권한이 있어야 직접 입력한 주소에서도 결과를 볼 수 있는지 확인한다.

### 접수대에서 다음 발표 찾기

많은 발표를 차례로 훑을 때는 매번 매출과 순위를 계산할 필요가 없다. [발표 목록](src/talks.rs)은 `GET /api/events/{event}/talks/`에서 가격이 높은 순서대로 발표 ID, 제목, 가격, 트랙, 정원과 잔여석을 20개씩 돌려준다. 가격이 같으면 ID가 작은 발표가 먼저 나온다. 선택한 ID로 위의 입장 API를 호출한다. 잔여석은 조회 시점의 수치여서 실제 입장 시 매진될 수 있다.

서버를 시작할 때 비밀 관리 도구에서 **별도의 32바이트 키를 64자리 16진수**로 인코딩해 `AGENDA_CURSOR_KEY` 환경 변수로 주입한다. 여러 서버가 같은 키를 공유해야 한다. 키를 생략하면 이 GET과 해당 OpenAPI 항목만 등록되지 않는다. 잘못된 형식은 기동 시 오류다. 기존 발표 등록 및 `/report/?page=2`는 키 없이도 쓸 수 있다. Rust 앱은 `agenda::app().route(agenda::talk_directory(key))`로 [CursorKey](../../docs/MODELS.md#커서로-다음-페이지-읽기)를 넘긴다.

편집자로 로그인한 브라우저에서 `1`을 실제 행사 ID로 바꾸고 다음처럼 호출한다. `track`은 한 트랙을 고른다. `admitted=false`는 아직 입장 기록이 없는 발표, `admitted=true`는 한 명 이상 입장한 발표를 고른다. 조건을 생략하면 해당 행사의 전체 발표를 보여 준다. 같은 발표에서 여러 배지를 접수해도 목록에는 한 번만 나타난다. 다음 화면은 서버가 준 상대 주소 `next`를 그대로 연다. 마지막에는 `null`이 온다.

```js
async function talks(url) {
  const response = await fetch(url)
  if (!response.ok) throw new Error(`HTTP ${response.status}`)
  return response.json()
}
const first = await talks("/api/events/1/talks/?track=main&admitted=false")
console.table(first.items)
if (first.next) console.table((await talks(first.next)).items)
```

요청마다 현재 세션과 직원의 `agenda.manage`를 다시 확인한다. 링크에는 가격과 ID가 보인다. 행사·트랙·입장 조건을 바꾸거나 서버 키나 조회 열 구성이 달라지면 기존 `after`는 400이므로 첫 요청부터 다시 시작한다. 각 화면은 독립된 시점에 조회한다. 앞쪽에 새 발표가 들어와도 다음 화면은 직전 가격과 ID를 지나서 시작한다. 페이지 사이에 입장 기록이나 가격이 바뀌면 조회 대상과 순서도 달라질 수 있다.

발표별 입장 여부는 [상관 서브쿼리](../../crates/nuages/src/data/query/subqueries.rs)로 같은 행사와 발표의 영수증이 있는지 확인한다. [커서 조회](../../crates/nuages/src/data/query/cursor.rs)는 목록에 쓸 여섯 열만 선택하고 최대 21행을 읽어 다음 화면 유무를 판정한다. DB가 내부에서 검사하는 행 수는 실행 계획에 따라 달라진다. [공통 시나리오](tests/types/talks.rs)는 세 화면에서 동점 순서, 필터 유지, 중간 등록과 권한 변경을 확인하고 앱의 DB 연결 획득 횟수가 첫 화면과 같은지 비교한다.

## 초대받은 워크숍 예약하기

1. 위의 마이그레이션을 적용하고 `organizer`로 로그인한다. [발표자 등록](http://127.0.0.1:18788/staff/speakers/new/)에서 이름과 비공개 프로필을 입력한다. 이름 공개 동의를 체크하고, 등록된 발표자 ID로 [워크숍 등록](http://127.0.0.1:18788/staff/workshops/new/)에서 이름과 진행일을 저장한다. [워크숍 안내](http://127.0.0.1:18788/workshops/)는 곧바로 공개된다.
2. [공개 JSON](http://127.0.0.1:18788/api/workshops/)에서 `speaker`는 `{"name":"…"}`이며 `summary`는 워크숍과 발표자 이름을 합친다. 편집자에게도 공개 화면에는 프로필이 나오지 않는다. 동의를 해제하면 `speaker`는 `null`이 되고 `summary`는 생략된다. [공개 범위와 계산 필드](src/workshops.rs)
3. 다른 브라우저에서 `participant`로 가입한다. 신뢰하는 운영자가 `examples/agenda`의 로컬 터미널에서 `cargo run --locked -- invite 1 participant`를 실행한다. `1`은 실제 워크숍 ID로 바꾼다. 한 번 출력되는 코드는 해당 참가자에게만 전달하고 공유 로그에 남기지 않는다. DB에는 코드의 SHA-256 해시와 워크숍·계정·사용 여부만 저장한다.
4. 참가자가 로그인하고 [좌석 예약](http://127.0.0.1:18788/bookings/new/)에 워크숍 ID, 명찰 이름, 양의 좌석 번호, 초대 코드를 입력한다. 한 워크숍에서 계정당 한 자리만 예약할 수 있다. [내 예약](http://127.0.0.1:18788/bookings/)의 수정 화면에서 좌석과 변경 사유를 입력한다.

JSON은 로그인 쿠키, `Origin`, `X-CSRF-Token`과 함께 `POST /api/bookings/`에 `{"workshop":"1","name":"Ari","seat":"2","invite":"…"}`를 보낸다. `PATCH /api/bookings/{id}/`에는 `{"seat":"3","reason":"통로 쪽","version":1}`처럼 현재 버전과 새 좌석·사유를 보낸다. 계정은 세션에서 정한다. 등록 이후 워크숍·명찰 이름은 고정된다.

[등록과 변경](src/workshops/bookings.rs)은 같은 권한·버전·감사 규칙을 거친다. 유효하지 않거나 사용한 초대 코드는 422다. 두 사람이 각자 받은 초대 코드로 같은 좌석을 동시에 예약하면 한 명만 성공한다. HTTP 409 `duplicate`를 받은 참가자는 원래 초대 코드로 다른 빈 좌석을 선택할 수 있다. 좌석을 동시에 옮겨 충돌한 경우에도 이전 좌석과 버전이 유지되고 비공개 변경 사유는 저장되지 않는다. HTTP 409 `stale_version`이면 먼저 본인 예약을 새로 읽고 변경할 좌석을 다시 확인한다.

[워크숍 검사](tests/types/workshops.rs)는 같은 초대 코드의 중복 제출과 서로 다른 두 참가자의 동시 등록·좌석 변경을 따로 확인한다. 성공한 예약과 변경의 감사 기록을 실제 사용자·요청 ID와 대조하고, 등록 알림은 예약마다 한 번만 발송되는지 확인한다. 세 엔진에서 확인하려면 저장소 루트에서 `./db verify sqlite pg mysql --types`를 실행한다.

## API 전용 앱

저장한 SQLite 데이터와 이력은 그대로 두고 기본 서버를 중지한 뒤 `examples/agenda`에서 실행한다. HTML·관리 화면은 등록되지 않는다. 기본 서버와 API 전용 서버 모두 Node.js가 필요 없다.

```sh
NUAGES_BIND=127.0.0.1:18788 cargo run --locked --no-default-features --features sqlite -- run
```

[사용자 흐름 검사](tests/agenda.rs)는 임시 SQLite 파일과 실제 앱 라우터를 사용한다. 기본 화면은 `cargo test --locked -p agenda --test agenda`, API 전용 구성은 `cargo test --locked -p agenda --no-default-features --features sqlite --test agenda`로 확인한다.


### 관리자가 보는 회차 일정

공연을 관리할 수 있는 직원은 `/admin/performances/pages/schedule/`에서 현재 권한으로 볼 수 있는 회차 한 페이지를 `schedule.json`으로 내려받는다. `?page=2`로 다음 페이지를 요청할 수 있다. [일정 선언](src/performances.rs)의 공연일, 현지 입장 시간, 확정된 시작 시각과 달러 요금 조정만 사용한다. 좌석 배치와 내부 키는 내려받기에 넣지 않는다. 등록 화면의 행사 선택은 이와 별도다.


### PostgreSQL에서 대관할 장소 찾기

PostgreSQL 앱을 조립할 때 `agenda::venues::register(agenda::app())`를 사용하고 기존 앱처럼 마이그레이션을 생성하고 적용한다. 선택 모듈은 기본 SQLite·MySQL 앱의 테이블을 변경하지 않는다.

`agenda.manage`를 가진 직원이 `/api/venues/`나 HTML 관리자에서 장소를 등록한다. 아래 장소는 2월 한 달 동안 피아노를 쓸 수 있고 2명부터 5명까지 수용한다.

```json
{
  "name": "Studio",
  "amenities": ["piano", "screen"],
  "open_days": ["2028-02-01", "2028-03-01"],
  "group_size": [2, 6]
}
```

`GET /api/venues/available/?day=2028-02-29&people=5&amenity=piano`로 검색한다. 일정 조회 권한과 쓰기 권한은 구분한다. [장소 모듈](src/venues.rs) · [폼·JSON·검색 검사](tests/types/venues.rs) · [표현과 연산자](../../docs/MODEL_FIELDS.md#postgresql-전용-배열과-구간)
