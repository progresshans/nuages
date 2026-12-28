# Nuages 기동·관측·복구

[Board](../examples/board/src)와 [Shop](../examples/shop/README.md)에 적용한 운영 절차다. 두 앱은 프로세스 안의 HTTP 서버, SQLx 풀과 로컬 작업 실행기를 사용한다. 첨부와 개발용 복구 메일은 앱의 파일 시스템에 둔다. 서버 DB를 사용해도 로컬 파일까지 자동으로 공유되지는 않는다.

[독립 앱 실행과 복구 사례](RECOVERY.md#p66-앱별-변경과-기존-서비스-복구) · [발송 영수증 대조](RECOVERY.md#p34-agenda-후보-전환과-복원) · [비밀번호 처리 한도와 DB 부하](LOAD.md#로그인-해시-선택-실험) · [비밀번호 전환 계획](UPGRADING.md#비밀번호-저장-방식의-전환-계획)

## 시작과 설정

1. 실행할 앱의 코드, 잠금 파일과 `migrations/` 이력을 같은 버전으로 준비한다. `nuages check`로 선언을 확인한다. 이 검사는 DB 접속을 확인하지 않는다.
2. [신뢰할 연결](DATABASES.md#1-연결과-기능-선택)과 공개 출처를 지정한다. 서버 DB를 선택했다면 해당 드라이버를 포함하고 `DATABASE_URL`을 서비스의 비밀 설정으로 전달한다. 로컬 SQLite로 실행할 때는 다른 프로젝트의 URL을 상속하지 않게 한다.
3. 앱 디렉터리에서 `nuages migrations status`와 `nuages migrations plan`으로 대상 DB와 작업 순서, 잠금 가능성과 재개 상태를 확인한다. 변경할 DB의 복원 가능한 백업을 준비한다. `nuages migrations apply` 후 상태를 다시 본다. 서버를 켜는 것만으로 미적용 이력이 자동 실행되지는 않는다.
4. 로컬에서는 `NUAGES_BIND=127.0.0.1:0 nuages run`으로 빈 포트를 고를 수 있다. 배포 시에는 같은 기능으로 만든 앱의 실행 파일을 앱 디렉터리에서 `run` 인자와 함께 시작한다. 배포본에서 Cargo를 실행할 필요는 없다.

### 앱 선언과 배포 설정 검사

`nuages check`는 실행할 앱에서 선언을 평가한다. DB 연결과 서버 시작, 백그라운드 작업 없이 검사한다. 설치한 실행 파일로는 `./agenda check`와 같이 같은 인자를 사용한다. [CLI 인자](../crates/nuages-cli/README.md#검사-결과-읽기) · [검사 코드](../crates/nuages/src/commands/checks.rs)

| 명령 | 확인할 내용 |
|---|---|
| `nuages check` | 독립적인 등록 실패, 설정, 경로·작업 ID 충돌, 앱과 모듈이 추가한 문제. `NUAGES_ORIGIN`은 반영하고 `DATABASE_URL`과 `NUAGES_BIND`는 읽지 않는다. |
| `nuages check --deploy` | 수신 주소 형식과 적용할 공개 출처를 확인한다. 루프백 HTTP, 로컬 계정 메일, 종료 기한 미설정은 점검할 경고다. 리스너를 열거나 메일을 전송하지 않는다. |
| `nuages migrations check` | 저장 선언과 로컬 이력 파일을 대조한다. 설치한 DB는 검사하지 않는다. |
| `nuages check --database` | 앱과 로컬 이력, 선택한 엔진의 지원 범위를 먼저 확인한다. `DATABASE_URL`이 있으면 그 대상, 없으면 앱에 설정한 DB에서 관리 이력과 모델의 키·인덱스를 확인한다. 미적용 이력이나 잘못된 설치는 오류다. 파일 생성·이력 등록·DDL 적용은 하지 않는다. 서버 DB에서 검사를 위한 연결과 잠금은 사용할 수 있다. |

두 선택을 함께 쓰면 선언과 배포 설정에 오류가 없을 때만 DB에 연결한다. 경고는 작업을 중단하지 않는다. 예를 들어 배포 환경에서 `nuages check --deploy --database --format json`을 실행하면 표준 출력에 JSON 한 건을 쓴다. 오류가 있으면 종료 코드도 실패다. 빌드 실패나 앱이 명령 처리 전에 종료한 경우 결과 문서가 없을 수 있으므로 종료 코드와 문서를 함께 본다.

- `version`은 보고서 형식, `nuages`는 프레임워크 버전, `binary`는 실행 파일의 이름이다. 같은 이름의 다른 빌드를 구분하려면 배포한 커밋, 실행 파일의 체크섬, DB를 가리키는 비공개 운영 식별자를 별도로 기록한다. 연결 주소·검색값·키 원문을 기록하지 않는다.
- `ok`는 오류가 없음을, `deploy`는 배포 검사를 요청했음을 나타낸다. `database`는 `not_requested`, `skipped`, `passed`, `failed` 중 하나다. 검사를 시도한 경우 `engine`은 선택한 `sqlite`, `postgres` 또는 `mysql`이다. DB 연결 전에도 엔진을 알 수 있다. `passed`일 때만 설치 검증이 끝났다.
- `issues`의 각 항목은 `code`, `severity`, `message`, `hint`를 제공한다. 식별 가능한 등록은 `subject`와 `location`에 이름, 파일명과 줄을 담는다. 충돌한 다른 등록은 `related`에서 찾는다. 자동화는 메시지 번역이나 문구 대신 코드와 심각도를 읽는다.
- 독립적인 오류를 모으되 일부 등록에 실패한 모듈의 후속 검사와 종속된 템플릿·저장 정의 검사는 중단될 수 있다. 알려진 문제를 고치고 다시 검사한다. `nuages.project.inconsistent`가 남으면 개발 환경에서 `App::project`의 상세 오류를 확인한다. 검사 결과는 공개 HTTP 응답에 넣지 않는다.

앱이나 외부 모듈도 선언을 평가하는 곳에서 문제를 추가한다. 다음 코드는 특정 모듈의 선택 기능이 꺼진 경우에만 배포 경고를 추가한다.

```rust
use nuages::prelude::*;

fn reports(app: App, enabled: bool) -> App {
    if enabled {
        return app;
    }
    app.add_check(Check::warning(
        "reports.disabled",
        "Daily reports are disabled.",
        "Confirm the deployment's reporting schedule.",
    ).deploy_only())
}

let site = App::new("Store").module("reports", |app| reports(app, false));
```

`Check::error`는 앱 구성과 시작도 막는다. `deploy_only`를 붙인 검사는 `check --deploy`에서만 효력을 갖는다. 코드에는 모듈별 이름을 쓰고 `nuages.`는 프레임워크에 남겨 둔다. 설명과 조치에는 로그에 공개해도 되는 고정 문구만 쓴다. [Agenda](../examples/agenda/src/main.rs)는 목록용 설정이 잘못되면 기동을 거부하고, 생략하면 해당 경로만 끄고 배포 점검에서 경고한다.

Rust에서 선언 문제는 `app.diagnostics(root)`로 조회한다. 앱을 소비하므로 그 뒤 실제로 실행할 때는 같은 등록 함수로 다시 구성한다. 유효한 프로젝트는 `project.check_database().await?`로 DB만 별도 검사할 수 있다. 이 호출은 앱의 DB 설정을 사용하며 자체적으로 환경 변수를 읽지 않는다. [오류 합산과 위치 검사](../crates/nuages/tests/storage/routes/diagnostics.rs) · [DB 파일 보존과 명령 예제](../examples/agenda/tests/agenda.rs)

### 모델에 리소스를 추가하기 전에

`nuages schema access`는 앱을 조립한 뒤 모델 이름별로 가능한 접근 경로를 JSON으로 출력한다. 서버나 DB를 열지 않는다. 기능과 설정을 맞춘 두 버전에서 결과를 비교하면 기존 관리 명령과 보고서를 어디로 옮길지 판단할 수 있다. 운영자 전용이며 HTTP 응답과 OpenAPI에는 포함하지 않는다.

- `direct`는 직접 저장 모델 등록 여부다. 조직 범위나 읽기 전용 트랜잭션 같은 기존 규칙은 그대로 적용한다.
- `mounted`, `audit_required`, `staff_permissions`는 각각 모델 정책, 필수 감사, 직원 CRUD 사용 여부다. 필수 감사를 켜거나 조회 전용 리소스를 하나 붙여도 기존 직접 조회는 거절될 수 있다.
- `reports`에는 [등록된 조회](API.md#등록한-리소스를-보고서에서-읽기)의 이름만 정렬해 표시한다. Board에서는 `board.articles`와 `board.cards`가 나온다. 페이지 내부의 하위 모델과 전용 뷰에 별도 보고서 권한이 생기지 않는다. 실제 호출에서는 주체와 조직, 현재 행과 열의 권한을 다시 검사한다.
- `nuages check --format json`의 `nuages.model.restrict_delete`는 보호된 자식에서 자동 삭제·참조 해제가 요청된 필드를 가리킨다. 관계를 Restrict로 전환하고 별도 업무 명령에서 관련 행의 권한과 감사를 거친다. 기존 DB라면 변경 이력을 먼저 검토한다.

### DB 검사 실패 시 조치

주소 형식 등 선언 오류가 있으면 `database`는 `skipped`다. 먼저 `nuages.database.url` 등 해당 오류를 해결한다. 검사를 시작한 뒤 실패하면 `database`는 `failed`, 오류 `code`는 `nuages.database.verify`다. JSON의 선택 항목 `detail`과 터미널에서 코드 옆에 표시하는 값으로 다음 조치를 고른다. 이전 버전에서 이 항목이 없거나 모르는 값이 나와도 실패로 처리한다.

| `detail` | 확인한 범위와 다음 조치 |
|---|---|
| `migration_files` | 연결 전에 로컬 이력과 앱 선언을 대조하지 못했다. `nuages migrations check`로 확인하고 배포본의 원래 파일을 복구한다. 미기록 변경은 `nuages migrations make --dry-run`으로 검토한다. |
| `unsupported_constraints` | 선택한 엔진이 선언한 조건부 고유 인덱스를 지원하지 않는다. `nuages migrations constraints`로 선언과 지원 범위를 비교한 후 엔진 선택이나 제약 설계를 검토한다. |
| `database_unavailable` | DB를 열지 못했거나 잠금·시간 제한 등으로 접근할 수 없었다. SQLite 파일 위치와 접근 권한 또는 서버 주소·TLS 신뢰 설정·접근 권한을 확인하고 잠금 상태를 살핀다. |
| `installed_schema` | 연결 후 설치 상태가 검증을 통과하지 못했다. `nuages migrations status`와 `nuages migrations constraints --verify`로 [관리 이력과 실제 제약](../crates/nuages/src/data/migration/constraints.rs)을 대조한다. 변경 전에는 `nuages migrations plan`을 검토하고 백업을 확인한다. |
| `inspection_incomplete` | 검사 실패의 원인을 더 좁힐 수 없다. 실행 환경의 자원과 카탈로그 읽기 권한을 확인한 뒤 검사를 다시 시도한다. |

진단은 실패한 단계와 오류 종류로 분류한다. 드라이버 메시지, 연결 주소와 이력 파일 내용은 출력하지 않는다. 검사 실패만으로 마이그레이션 적용이나 이력 수정을 자동 실행하지 않는다.

### 신뢰하는 프록시

기본 HTTP 리스너 앞에서 TLS를 종료한다면 앱이 보는 공개 출처를 `NUAGES_ORIGIN=https://shop.example`처럼 등록한다. 백엔드는 사설 주소에서 수신하고, 프록시는 외부에서 들어온 헤더를 검토한 뒤 공개 Host를 정확히 전달한다. 기본 포트가 아닌 경우에는 포트까지 일치해야 한다. Nuages가 `X-Forwarded-Host`를 신뢰해 Host 검사를 통과시키지 않는다. HTTPS에서는 `__Host-nuages` 쿠키를 사용한다. 변경 요청은 브라우저가 보낸 원래 Origin을 전달한다.

네트워크 경계에서 연결 수, 느린 헤더와 본문, 유휴 연결 및 상위 요청의 제한 시간을 조정한다. 본문을 읽는 시간과 크기는 [앱 요청 설정](WEB.md#본문-한도와-파일)에서도 조정할 수 있다. 사용자 정의 핸들러와 외부 호출에는 그 작업에 맞는 취소와 시간 제한이 필요하다.

### 비밀값과 인증서 교체

- DB 연결 문자열, 키, 복구 링크, 서버와 프록시 로그, 백업은 저장소 밖에서 접근자를 제한한다. 애플리케이션 DB 계정에는 실제 작업에 필요한 권한만 준다. 테스트용 `./db`의 초기 관리자 계정을 앱에서 사용하지 않는다.
- 연결 문자열이나 인증서를 교체할 때는 변경 후 새 물리 연결의 성공부터 확인한다. 새 인증기관을 먼저 신뢰하도록 준비한 뒤 서버 인증서와 키를 교체하고 프로세스 또는 풀을 새로 시작한다. 새 연결과 기존 데이터 접근이 확인되면 이전 신뢰 루트를 제거한다. Nuages가 인증서 파일 변경을 감지해 기존 연결을 교체하지는 않는다.
- 문제가 생기면 마지막으로 확인한 서버 인증서와 신뢰 설정을 함께 되돌린다. 인증서 검증을 완화하는 임시 연결은 사용하지 않는다.
- 예제의 `manage verify`는 개발용 복구 주소를 설정하는 관리자 명령이다. 외부 메일을 통한 주소 증명이나 운영자 본인 확인 절차를 별도로 마련해야 한다.

## 상태 확인과 경보

[Shop](../examples/shop/src/lib.rs)은 `.health_checks("/ops/", Duration::from_secs(2))`를 선택한다. 경로와 제한 시간은 앱이 정하고, 선언하지 않은 앱에는 이 경로가 없다. 두 확인 모두 GET과 HEAD를 제공하고, 세션·쿠키를 발급하지 않는다. 내부 프록시나 모니터링 구간에서만 접근하도록 구성한다.

| 경로 | 검사 | 해석 |
| --- | --- | --- |
| `/ops/live/` | HTTP 요청 처리 | 204면 요청 처리가 가능하다. DB 장애만으로 프로세스를 재시작하지 않는다. |
| `/ops/ready/` | 연결 대여와 `SELECT 1` | 204면 DB를 사용할 수 있다. 풀 대기·조회 실패·기한 초과·종료 중에는 503으로 처리한다. |
| 사용자 업무 | 실제 사용 경로의 오류 지표 | 위 두 확인으로 저장소·이미지 처리·메일 전달·개별 쓰기 권한까지 보장할 수 없다. |

[요청 지표](../crates/nuages/src/operations.rs)는 프로세스의 앱 인스턴스마다 분리된다. 인스턴스를 서버로 이동하기 전에 `let metrics = app.metrics();`로 핸들을 얻고 운영 코드에서 `metrics.snapshot()`을 읽는다. 공개 메트릭 URL은 만들지 않는다.

- `in_flight`는 처리 중인 요청 수, `responses`·`client_errors`·`server_errors`는 완료한 응답과 4xx·5xx 누계다. `interrupted`는 응답을 만들기 전 종료된 처리의 누계다. `elapsed_us`는 네트워크 전송을 제외한 완료 요청 처리 시간의 합계다. 상태 확인도 포함한다. 동시 관측은 근삿값이며 재시작하면 초기화된다.
- [DB 연결·작업 적체·메일·파일 정리](RUNTIME.md)는 각각 `metrics.database_snapshot()`, `app.tasks().backlog().await?`, `mailer.snapshot()`, `metrics.cleanup_snapshot()`으로 구분한다. `app.auth()?.password_capacity_rejections()`로 비밀번호 처리 한도의 영향을 확인한다. 수집기가 작업 적체를 조회하는 주기는 앱의 DB 비용과 필요한 대응 시간에 맞춘다.
- 경보는 배포 환경의 정상 범위와 서비스 목표에 맞춘다. 준비 상태 실패와 생존 확인 성공이 함께 나타나면 풀 포화와 DB 연결부터 확인한다. 5xx 비율과 처리 중 요청이 함께 증가하면 느린 질의·잠금·작업 대기부터 확인한다. 중단 수나 오래된 대기 이벤트가 계속 늘면 종료 시간, 전달 실패와 재시도 시점을 확인한다.
- 기본 요청 로그는 식별자·등록한 경로 이름·상태·소요 시간을 쓴다. 응답의 `X-Request-ID`로 감사 기록을 대조한다. 원문 URL과 인증 헤더를 별도로 수집하지 않는다. 중앙 수집기·경보 발송과 보존 기간은 배포자가 정한다. [권한·로그](SECURITY.md)

### 작업 적체를 외부에서 확인하기

작업을 등록한 앱의 실행 디렉터리에서 `nuages tasks backlog`를 호출한다. 배포한 실행 파일은 `tasks backlog`를 인자로 받는다. 예를 들어 [Agenda](../examples/agenda/README.md)의 `delivery` 구성을 사용하면 `cargo run --quiet --locked --features delivery -- tasks backlog`로 확인할 수 있다. 앱 시작 검사를 통과하면 [기존 적체 조회](../crates/nuages/src/tasks/queue.rs) 한 번의 결과를 JSON 한 줄로 출력한다. 작업을 실행하거나 새로 선점하지 않는다. 작업 등록 누락과 DB 접속 실패는 명령 실패로 전달한다.

- `queued`에는 미래 예약도 포함된다. 실행 시각이 지난 건수 `due`와 가장 오래 기다린 시간 `oldest_due_secs`를 함께 본다. 대기가 없으면 경과 시간은 `null`이다.
- `running` 중 선점이 만료된 수가 `expired`다. `stopped`는 중단 경위와 재처리 가능 여부를 확인하고 `unknown`은 외부 전달 결과를 대조한다. 명령이 성공해도 주의할 작업이 남을 수 있다.
- 같은 DB의 모든 버전을 포함하므로 여러 인스턴스의 수를 합산하지 않는다. 새로 띄운 CLI에는 서버 인스턴스의 요청·풀·정리 작업 누계가 없다. 이 수치는 해당 프로세스의 `Metrics` 핸들로 수집한다.

다음은 외부 모니터가 실행 파일을 직접 호출하는 예다. 앱 디렉터리에서 `AGENDA_BIN`에 `delivery`를 포함한 실행 파일의 절대 경로를, `MAX_DUE_SECONDS`에 서비스가 허용하는 대기 초를 설정한다. 수집 기한 10초는 이 예제에서 선택한 값이다. 정상은 0, 대조가 필요한 경우는 1, 관측 실패는 2로 종료한다.

```sh
python3 - "$AGENDA_BIN" "$MAX_DUE_SECONDS" <<'PY'
import json, subprocess, sys

try:
    allowed = int(sys.argv[2])
    if allowed < 0:
        raise ValueError()
    result = subprocess.run([sys.argv[1], "tasks", "backlog"], check=True,
                            timeout=10, capture_output=True, text=True)
    queue = json.loads(result.stdout)
    age = queue["oldest_due_secs"]
    delayed = queue["due"] > 0 and age > allowed
    review = delayed or queue["expired"] > 0 or queue["unknown"] > 0
except (OSError, subprocess.SubprocessError, KeyError, TypeError, ValueError):
    sys.exit(2)
sys.exit(int(review))
PY
```

이 예제는 수집과 판정만 수행한다. 경보 통지와 반복 횟수는 외부 모니터에서 정한다. 경보를 받으면 [작업 목록과 이력](TASKS.md#운영자-복구)을 확인한다. 목록이나 전달 요청 원문을 경보에 첨부하지 않는다.

## 종료와 재가동

트래픽을 먼저 다른 정상 인스턴스로 넘기고 SIGTERM 또는 Ctrl+C를 보낸다. [서버](../crates/nuages/src/app/runtime.rs)는 종료 중 상태를 표시하고 새 연결 수락을 멈춘다. 진행 중인 HTTP 요청·알림·등록 작업과 계정 발송을 마치고 풀을 닫는다. 독립 워커에도 종료 신호를 보낸다. 강제 종료 유예 시간은 가장 오래 걸리는 정상 업무와 DB 제한 시간을 고려한다. 기본값은 완료를 기다린다. `App::shutdown_timeout`을 지정하면 [공통 종료 기한과 미확정 업무 처리](RUNTIME.md#종료-시간과-중단된-업무)가 적용된다. 프로세스 관리자는 시간 초과 오류를 정상 종료와 구분한다.

다시 시작한 뒤 준비 상태와 `migrations status`, 받아야 할 작업을 확인한다. `nuages jobs`는 지금 전달 가능한 로컬 알림을 처리한다. `nuages cleanup`은 만료되었거나 정리 대기 중인 미참조 파일을 재검사한다. 커밋 결과가 불명확하면 먼저 행·버전·감사와 이벤트를 확인한다. [주문 재전송](API.md#7-주문과-재고를-함께-저장할-때)은 원래 멱등키와 같은 내용으로 수행한다.

### 복구할 때 먼저 확인할 기록

| 작업 | 무엇을 먼저 볼까 | 복구할 때 하지 말아야 할 일 |
| --- | --- | --- |
| 로컬 알림 | 같은 업무의 이벤트 키, 알림 행과 미처리 outbox를 대조한다. `jobs`가 로컬 알림을 처리한다. | 알림 생성을 위해 예약 확정 같은 원래 업무를 다시 실행하지 않는다. |
| [DB 작업](TASKS.md#운영자-복구) | `tasks backlog`, `tasks list`와 `tasks history`로 ID·세대·상태·선점 만료를 확인한다. 입력 버전을 처리할 수 있는 워커를 준비한다. | `running`을 기한 전에 다시 선점하거나 복원본의 `queued`를 바로 실행하지 않는다. |
| 외부 전달 불명 | 작업 ID로 수신처의 접수 내역을 먼저 확인한다. 근거가 있을 때만 해당 세대의 `resolve`를 실행한다. 미전달 판정과 재시도 요청은 별개다. | 응답 유실을 미전달로 간주하거나 `unknown`을 자동으로 재발행하지 않는다. |
| 계정 확인·복구 링크 | 권한·세션 및 토큰을 복구 시점과 대조하고 사용자가 지원된 화면에서 새 링크를 요청한다. | 주소나 링크 원문을 작업 로그나 복원 기록에 남기지 않는다. |

[Agenda 전환 연습](RECOVERY.md#p18-agenda-실행-파일-교체와-복귀)에서 복원 시점에는 대기였지만 이후 실제 전달된 건과 응답을 받지 못한 건을 각각 다룬다.

### 파일과 메일 작업 대조

- `nuages tasks worker`와 HTTP 서버는 같은 작업을 선점할 수 있다. [상태와 이력](TASKS.md#운영자-복구)에서 작업 ID와 요청 ID를 확인한다. 재시도할 시각이 된 항목은 `nuages tasks run`으로 처리할 수 있다. 외부 전송이 `unknown`이면 공급자 기록을 대조할 때까지 재발송하지 않는다. 복구 후에도 이미 확정된 업무를 반복하지 않는다.
- [가입·복구 링크](MAIL.md#가입주소-변경복구에-연결하기)는 영속 작업과 별도로 전달한다. 운영자 로그에 링크·주소·첨부 내용을 넣지 않는다. 전송에 실패했거나 프로세스 종료로 놓쳤다면 새 링크를 요청한다.
- 파일 전송이 끝났는지 알 수 없는 경우 늦게 생성될 수 있는 객체의 정리 기록이 남는다. `cleanup`에서 소유권을 대조하고, 확인할 수 없는 객체는 별도로 조사한다. [첨부 복구](FILES.md#용량과-공급자-선택)

## 백업과 복원

쓰기와 작업 전달을 중지하고 DB·애플리케이션 버전·변경 이력·미디어를 같은 시점에 보관한다. DB와 파일 저장소가 하나의 물리적 스냅샷을 함께 만들지는 않는다. 백업은 암호화하고 해당 서비스의 복구 담당자만 접근하도록 한다.

일반 첨부는 로컬의 `.local/files/store-id`를 포함한 `.local/files/` 전체 또는 연결한 S3 버킷의 객체와 메타데이터를 함께 보존한다. 테스트 복원본이 운영 버킷에서 파일을 정리하거나 실제 수신자에게 발송하지 않도록 격리한다. 워커와 HTTP 서버를 시작하기 전에 복구 시점 이후의 외부 전달 내역을 대조한다. [공유 캐시](CACHE.md)는 배포 이름을 바꾸거나 해당 앱의 캐시만 비운다.

| 엔진 | 백업 기준 | 새 대상에 복원할 때 |
| --- | --- | --- |
| SQLite | [Online Backup API](https://www.sqlite.org/backup.html) 또는 이에 준하는 일관된 복사 | WAL이 활성인 DB의 주 파일만 복사하지 않는다. `PRAGMA integrity_check`와 `PRAGMA foreign_key_check` 결과를 확인한다. |
| PostgreSQL | [pg_dump](https://www.postgresql.org/docs/17/app-pgdump.html)와 실제 서비스에 필요한 역할·권한 정책 | 별도 빈 DB에서 복원하고 소유자, 시퀀스와 제약을 대조한다. 시험용 덤프는 `--no-owner --no-privileges`를 사용해 다른 시험 계정으로 복원했다. |
| MySQL | InnoDB와 [mysqldump](https://dev.mysql.com/doc/refman/8.4/en/mysqldump.html)의 `--single-transaction --hex-blob` | 백업 중 DDL을 중지하고 새 DB에서 문자 집합, 제약, AUTO_INCREMENT와 기존 행을 대조한다. |

1. 기존 DB와 저장소를 그대로 보존하고, 복원할 대상 이름과 경로를 따로 지정한다. 미디어 원본 디렉터리의 권한도 확인한다.
2. 복구 시점 이후 철회된 권한이 되살아날 수 있다. 사용자에게 열기 전에 권한 변경을 대조하고 기존 세션·재설정 토큰을 폐기한다. 운영 DB에서는 대상과 복구 지점을 확인한 관리자가 이 작업을 수행한다.
3. 배포한 소스의 `migrations status`와 `plan`을 확인한다. 이력과 실제 구조가 다르면 자동 승인하거나 이력 지문을 직접 고치지 않는다. [중단과 재개](DATABASES.md#중단과-재개) 절차를 적용한다.
4. 원래 레코드와 관계, 첨부 바이트, 감사와 알림 수를 확인한다. 새 데이터가 이전 ID를 재사용하지 않는지 확인한다. 백업 시점 이후 들어온 변경과 외부 전달 내역을 대조한다.
5. 복원 대상에서 실제 업무와 권한 검사를 통과한 뒤에만 연결을 전환한다. 실패 시 이전 환경과 원본 백업을 보존한다. 실제 서비스의 복구 시점·복구 시간 목표와 별도 재해 복구 훈련은 배포 환경에서 정한다.

### 이전 버전으로 복원하는 연습

저장소 루트에서 `./db rehearse sqlite` 또는 `./db up pg mysql` 후 `./db rehearse sqlite pg mysql`을 실행한다. [전용 앱](../crates/nuages/tests/storage/restore.rs)은 회원, 권한, UUID 사진, 사진에 연결된 카드, 알림과 비공개 인쇄 원본 두 건을 만든다. [복원 단계와 외부 작업 대조](RECOVERY.md)에서 결과와 시간의 범위를 확인한다. [로컬 도구](../db)는 임시 DB와 임시 디렉터리만 쓰고 외부 백업이나 사용자 지정 접속 주소를 받지 않는다.

1. 앱과 작업자를 멈춘 시점에 이력과 미디어·문서 저장소를 복사한다. SQLite는 온라인 백업 후 무결성과 외래키를 검사한다. 서버 DB는 해당 엔진의 덤프 도구를 쓴다.
2. 원본에 필수 열을 채우는 비가역 작업을 적용한다. 역적용 거부를 확인하고 사진을 교체하고 권한 하나를 회수한다.
3. 백업을 다른 DB에 복원한다. 이전 이력과 실제 구조, 삭제한 번호 뒤의 키 발급, FK, 이미지 두 크기의 해시, 감사와 미전달 이벤트를 대조한다. 백업 이후 철회한 권한을 다시 철회하고 세션을 무효화한 뒤 익명·일반·허가된 사용자로 각각 접근한다.
4. 외부 전달 결과를 잃은 작업과 백업 시점 이후 전달된 작업을 별도의 수신 기록으로 확인한다. 상태를 대조한 뒤 두 인쇄 작업을 다시 보내지 않는지 확인한다.
5. 복원 대상을 정리한 뒤 변경한 원본이 여전히 동작하는지 확인하고 임시 원본도 정리한다.

이 연습은 실제 서비스의 백업 상태나 외부 알림 전송 기록을 확인해 주지 않는다. 운영 전에는 서비스별 백업과 복구 절차로 별도 훈련을 진행한다.

[배포 검토에서 실제로 실행한 범위](RELEASE.md) · [기존 앱 전환](UPGRADING.md) · [첨부 복구](FILES.md#저장교체와-장애-복구)

## P14 운영 후보 평가

[P14 개발판 검토](RELEASE.md#p14-개발판-검토)는 로컬 앱, 격리한 DB와 루프백 프록시를 사용했다. 다음 표는 실제 배포 대상에서 다시 판단할 항목이다. 개발 중인 개별 변경에는 [변경별 검사](DELIVERY.md#변경별-검사-고르기)를 적용한다.

| 판단할 문제 | 후보에서 필요한 근거 |
| --- | --- |
| 정상 부하와 과부하에서 어떤 사용자가 지연되는가 | 공개 목록·인증·예약 경쟁·관리자 집계 등 업무별로 데이터 분포, 동시성, 풀 크기와 빌드를 맞춘다. 오류율·처리량·p50·p95·p99, CPU·메모리·DB 대기와 쿼리 수를 본다. [단일 주문 표본](DELIVERY.md#shop-주문-처리-비교)을 운영 기준으로 사용하지 않는다. |
| 장애를 발견하고 작업을 끝낼 수 있는가 | DB 대여 실패, 외부 전송 지연, 작업 적체, 첨부 정리 실패를 구분한다. 경보 대상과 대응 방법을 정하고 요청·작업 ID로 추적한다. 종료 중 새 작업 수락 중단과 기한 내 완료·취소, 연결 회수와 재시작을 확인한다. |
| 배포와 복귀가 가능한가 | 실제 프록시·인증서 교체, 기존 호환 앱과 새 앱의 병행, 격리된 복원본에서 DB·파일·권한·대기 이벤트를 대조한다. 운영자가 정한 허용 데이터 손실과 복구 시간에 맞춰 복원과 복귀를 판단한다. |
| 다른 개발자가 유지할 수 있는가 | 깨끗한 설치와 [기존 앱 전환](UPGRADING.md#p14-이전-안내의-기준), 오류 위치·해결 안내, 지원 버전과 패키지 고지, 보안 제보 전달과 응답 책임을 확인한다. |

병목이 반복해서 확인될 때만 대체 드라이버·도구를 비교한다. 실행하지 않은 환경과 해결되지 않은 실패는 지원 범위에서 구분하고, 발행은 [배포 검토](RELEASE.md#발행하기-전에-남은-결정) 후 별도로 결정한다.
