# 커밋한 작업을 처리하고 복구하기

예약 확정과 안내 메일 요청은 같은 DB 트랜잭션으로 저장한다. [리소스의 이름 있는 작업](../crates/nuages/src/resource/tasks.rs)에 `.enqueue(CONFIRM, CONFIRM_MAIL)`을 붙이고 앱에 처리 함수를 등록한다. `.notify(CONFIRM)`을 함께 쓰면 기존 로컬 알림도 남는다. 첫 작업을 추가할 때 `nuages migrations make`, `plan`, `apply`로 별도의 작업·이력·회차 테이블을 설치한다. SQLite, PostgreSQL, MySQL에서 같은 API를 쓴다.

```rust
use nuages::{TaskRetry, tasks::{Task, TaskKey}};
use std::time::Duration;

const CONFIRM_MAIL: TaskKey = TaskKey::new("agenda.confirmation", 1);
const RETRY: TaskRetry = TaskRetry::max_attempts(4, Duration::from_secs(10), Duration::from_secs(30));

let app = app.task(Task::external(CONFIRM_MAIL, RETRY, send_confirmation));
```

`send_confirmation`은 `TaskContext`를 받아 `Outcome`을 돌려주는 비동기 함수다. [공개 API 예제](../crates/nuages/tests/storage/tasks.rs)에서 리소스·명령·스케줄의 등록부터 실제 처리를 확인할 수 있다.

## 무슨 정보를 전달하는가

- **리소스 이벤트**에 리소스·동작 이름, 대상 키, 변경 후 버전을 기록한다. `ctx.verified_resource::<Reservation>().await?`는 활성 계정, 확인한 이메일, 조직과 역할, 조회 범위, 숨김 정책, 대상 버전을 한 스냅샷에서 확인한 뒤 `(actor, reservation, email)`을 돌려준다. 다른 버전의 행이나 정책으로 숨긴 필드가 있는 모델은 거부한다. 결과는 앱 내부용 모델이다. 메일에 포함할 필드와 첨부 자료의 권한을 따로 확인한다. `ctx.resource::<Reservation>()`과 `ctx.verified_email()`도 호출할 때마다 다시 검사한다.
- **서비스 명령**에서는 `cmd.enqueue(PROCESS, order.id, order.version.get()).await?`로 작업 ID를 받는다. 버전 열이 없는 모델에는 앱이 관리하는 양의 회차 번호를 넘긴다. 핸들러는 `ctx.command().await?`로 현재 계정의 명령을 시작한다. 조직이 있는 작업에는 `ctx.member_command::<Company, Member, User>(Member::ACCOUNT, Member::ACTIVE).await?`로 원래 조직의 활성 회원을 다시 확인한다. 반환된 명령과 회원으로 현재 업무 권한과 대상 상태를 판단한다. 외부 I/O를 시작하기 전에 명령을 끝낸다.
- **정기 작업**은 일정 이름과 현지 날짜, 예정된 UTC 시각을 받는다. 사용자 권한이 없고 `ctx.transaction()`으로 앱의 저장 전용 모델을 다룬다.

요청에서 시작한 작업은 계정·조직 식별자와 요청 ID로 원래 감사에 연결한다. 요청 본문, 주소, 첨부 원문, 세션이나 토큰을 큐에 복사하지 않는다. 로그아웃으로 이미 커밋한 사실이 취소되지는 않는다. 앱이 권한을 다시 확인한 시점과 외부 공급자가 요청을 수락한 시점 사이의 변경까지 원자적으로 통제할 수는 없다.

## 모델에 연결되지 않은 작업

운영 프로그램이나 배치에서 시작하는 작업에도 등록한 핸들러를 사용한다. 예를 들어 `TaskInput::Job { reference, not_before }`에서 보고서 식별자를 읽고 필요한 데이터를 조회한다. 사용자 세션은 전달되지 않는다.

```rust
let queue = app.tasks();
let now = queue.enqueue(REPORT, "report-2026-12").await?;
let at = "2027-01-02T09:00:00+09:00".parse()?;
let later = queue.enqueue_at(REPORT, "report-2027-01", at).await?;
```

작업 이름과 업무 식별자가 같으면 동시 요청도 같은 작업 ID를 받는다. 같은 식별자에 다른 예정 시각을 제출하면 충돌로 처리한다. DB는 초 단위로 시각을 비교하므로 소수 초가 있으면 다음 초부터 실행한다. 예약한 작업을 중단 후 다시 시작해도 원래 시각보다 앞당기지 않는다. 식별자에는 비밀값이나 사용자가 제출한 원문을 넣지 않는다. 업무 변경과 원자성이 필요한 경우에는 리소스나 명령의 `enqueue`를 사용한다.

## 실행과 중복

`nuages run`은 HTTP와 함께 작업을 처리한다. 별도 프로세스는 같은 DB와 공개 주소 `NUAGES_ORIGIN`을 설정하고 `nuages tasks worker`를 실행한다. `nuages tasks run`은 일정을 한 번 확인하고 지금 가능한 작업을 처리한다. 기존 `nuages jobs`는 로컬 알림 전용이다. 앱에서는 `app.tasks().schedule_due()`, `run_one()`, `run_until(stop)`을 사용할 수 있다. 정상 종료 시 진행 중인 작업을 마친 뒤 연결 풀을 닫는다.

같은 작업 이름·대상·동작·버전은 같은 작업 ID를 사용한다. 요청 ID가 바뀌어도 새로 발행하지 않는다. 다른 계정이나 조직이 같은 이벤트를 차지하려 하면 충돌로 거부한다. 저장 실패·롤백·취소한 세이브포인트의 작업은 전달되지 않는다. 커밋 결과가 불명확하면 감사와 작업 목록에서 원래 요청을 대조한다. `after_commit`은 프로세스가 끝나면 잃어도 되는 로컬 콜백에 쓴다.

워커는 짧은 트랜잭션으로 한 건을 선점하고 연결을 반환한 뒤 핸들러를 호출한다. 시도할 때마다 `ctx.id()`가 같다. 외부 요청의 멱등키와 전달 기록에 이 값을 사용한다. DB 선점만으로 외부 공급자의 정확히 한 번 전송을 보장할 수 없다.

| 핸들러 결과 | 저장되는 상태와 다음 행동 |
| --- | --- |
| `Outcome::Done` | `done`으로 종료한다. |
| `Outcome::Retry` | 전달 실패가 확실할 때 사용한다. 예시 정책은 최초 시도를 포함해 최대 4회, 10초·20초·30초 간격으로 재시도한 뒤 `stopped`에서 멈춘다. |
| `Outcome::Stop` | 권한 회수나 영구 오류 등으로 중단한다. |
| `Outcome::Unknown` | 전송 여부가 불분명하면 자동 재시도 없이 대조를 기다린다. |

시도 횟수와 지연은 작업별로 정한다. 지연과 `Task::timeout`은 양의 정수 초 단위다. 기본 제한 시간은 5분이며 선점과 처리를 포함한다. 워커가 사라지면 DB 시계로 선점이 만료된 뒤 다른 워커가 복구한다. 외부 전달용 `Task::external`의 시간 초과·중단은 `unknown`으로 남긴다. 같은 ID로 다시 수행해도 안전한 `Task::idempotent`는 재시도 정책을 따른다. 핸들러가 별도 프로세스나 백그라운드 작업에 넘긴 동작은 제한 시간 뒤에도 계속될 수 있다.

## 상태와 요청별 작업 조회

DB 운영자는 작업이 생긴 시각과 현재 상태를 기준으로 [한 페이지씩 조회](../crates/nuages/src/tasks/listing.rs)할 수 있다. `nuages tasks list`만 실행하면 기존처럼 모든 작업을 한 줄에 하나씩 JSON으로 출력한다. 옵션을 하나라도 주면 `{"items":[...],"next":...}` 한 페이지를 출력한다. 기본 20건이며 `--limit`에 양의 정수를 지정해 크기를 바꾼다.

```sh
nuages tasks list --help
nuages tasks list --state unknown --since 2026-12-01T00:00:00Z --until 2027-01-01T00:00:00Z
nuages tasks list --state stopped --limit 10
# 같은 필터로 앞 페이지의 next 값을 전달한다.
nuages tasks list --state stopped --limit 10 --after "$next"
nuages tasks list --request-id "$request_id"
```

- 인자 없는 출력을 파이프로 처리하면 읽기를 마치기 전에 일부 줄이 출력될 수 있다. 마지막 종료 코드까지 확인한 뒤 전체 결과로 사용한다. 큰 큐는 필터와 페이지로 나눠 읽는다.
- `--state`는 `queued`, `running`, `done`, `stopped`, `unknown` 중 하나다. 여러 종류의 필터를 주면 모두 만족하는 작업을 표시한다.
- `--since`는 시작 시각을 포함하고 `--until`은 끝 시각을 제외한다. 두 값은 `Z` 또는 시차를 붙인 RFC 3339다. 기준은 DB가 초 단위로 기록한 생성 시각 `created_at`이다. `ready_at`은 대기 중에는 실행 가능 시각, 실행 중에는 선점 만료 시각이다. 두 출력값 모두 Unix 초 단위다.
- `--request-id`는 작업을 처음 등록한 요청의 32자리 소문자 16진수 ID다. 감사·운영 로그와 대조할 수 있다. 중복 제출과 재처리로 최초 ID가 바뀌지 않는다. 독립 작업과 정기 작업에는 요청 ID가 없다. 기존 입력에서 이 값만 SQL로 추출하므로 과거 작업을 다시 쓸 필요가 없다. 이 값에는 별도 인덱스가 없으므로 큰 큐에서는 기간과 상태도 지정한다.
- `created_at` 오름차순에 이어 같은 초는 작업 ID 오름차순이다. `next`가 `null`이면 끝이다. 커서는 필터를 바꾸면 거부되며, 이전 결과와 같은 시점의 DB를 보장하지 않는다. 앞선 위치에 새로 들어온 작업이나 나중에 상태가 바뀐 작업을 보려면 첫 페이지부터 다시 조회한다. 이 커서는 신뢰된 운영자를 위한 위치 표시이며 외부 HTTP API에 노출하지 않는다.

```rust
use nuages::tasks::{State, TaskQuery};

let queue = app.tasks();
let query = TaskQuery::default()
    .state(State::Unknown)
    .since("2026-12-01T00:00:00Z".parse()?)
    .until("2027-01-01T00:00:00Z".parse()?);
let mut page = queue.page(query, 20).await?;
loop {
    for task in &page.items {
        println!("{} {}", task.id, task.generation);
    }
    let Some(next) = page.next.as_deref() else { break };
    page = queue.page(query.after(next), 20).await?;
}
```

`page`는 핸들러가 다른 버전으로 바뀐 작업도 `TaskSummary`로 보여 준다. 작업 ID, 이름, 버전, 상태, 시도 횟수, 세대 번호, 시각, 최초 요청 ID만 받는다. 작업 입력·대상 키·계정·조직 정보는 출력하지 않는다. 기존 Rust `list()`와 `get(id)`는 작업 입력이 있는 `TaskRecord`를 반환하므로 운영 화면에는 `page`를 사용한다. 변경하려면 본인이 검토한 세대 번호를 아래 운영 명령에 전달한다.

### 보존과 중복 방지

완료된 작업도 동일한 업무를 재발행하지 않게 하는 이벤트 키와 처리 이력을 보존한다. `unknown`은 제공자 대조가 필요하며 `stopped`에는 재처리 가능성이 있다. 프레임워크가 일괄 만료일을 정하거나 상태만 보고 삭제하지 않는다. 서비스에서 보존 기한을 정할 때는 중복 요청을 허용하는 기간, 외부 전달 대조, 감사와 백업 복원 시점을 함께 검토한다. 대조 기록과 중복 방지 키를 따로 유지할 수 없는 상태에서 큐나 이력 행을 지우면 복원 후 같은 작업이 다시 실행될 수 있다.

### 접수와 작업 완료를 구분하는 예

[Shop 배송 알림](../examples/shop/README.md#배송사-알림과-재전송)은 배송사 원문을 확인한 뒤 이벤트와 `cmd.enqueue`를 함께 저장한다. 수신 204 뒤 작업을 실행하기 전에 프로세스가 종료돼도 큐에 남아 있다. 작업자는 `member_command`로 현재 조직·계정과 권한을 다시 확인한다. 배송 접수 때의 권한이 계속 유효하다고 가정하지 않는다. 구매자용 알림은 DB에 이벤트별로 한 번만 생성한다. 작업 중단 후 권한을 돌려주고 같은 HTTP 요청을 보내도 중단된 작업은 다시 실행되지 않는다. 원인을 처리한 운영자가 현재 세대를 확인한 뒤 재개한다.

## 운영자 복구

DB 관리 권한이 있는 운영자가 앱 디렉터리에서 실행한다. 관리 명령은 HTTP에 노출하지 않는다.

```text
nuages tasks list
nuages tasks history <id>
nuages tasks stop <id> <generation>
nuages tasks replay <id> <generation>
nuages tasks resolve <id> <generation> delivered
nuages tasks resolve <id> <generation> not-delivered
```

목록의 작업 ID와 세대 번호를 사용한다. 상태가 바뀌면 다시 조회한다. 대기 중인 작업만 중단할 수 있다. 중단 원인을 해결한 뒤 `replay`하면 같은 ID로 시도 횟수를 초기화한다. `unknown`은 공급자 기록에서 해당 ID의 전달이 확인될 때만 `delivered`로 끝낸다. 진행 중인 전송이 없고 미전달이 확인되면 `not-delivered`로 중단한 뒤 새 세대 번호로 재처리한다. 증거가 부족하면 미확정 상태로 둔다.

입력 의미가 바뀌면 같은 이름에 새 버전을 등록한다. 구버전과 신버전 핸들러를 함께 배포한 뒤 발행하는 쪽의 버전을 바꾼다. 워커는 모르는 버전이나 다른 복구 방식의 작업을 선점하지 않는다. 발행자가 모두 전환되고 이전 버전의 대기·진행·미확정·재처리 대상을 해결한 후 구버전 핸들러를 제거한다.

## 시간대별 일일 일정

```rust
use nuages::tasks::{Missed, Schedule};
let schedule = Schedule::daily(
    "daily_report", REPORT, "Asia/Seoul", "09:00".parse()?, Missed::Latest,
);
let app = app.schedule(schedule);
```

기본 시작일은 첫 확인 시점의 현지 날짜다. 최초 설치 전부터 계산하려면 `.starting(date)`로 지정한다. `Missed::All`은 매번 가장 이른 미처리 날짜 한 건을 등록한다. `Missed::Latest`는 가장 최근 예정 시각 한 건으로 합친다. 서머타임으로 사라진 시각은 건너뛰고 중복된 시각은 먼저 오는 시각을 택한다. 회차 등록과 다음 날짜 저장은 같은 트랜잭션에서 처리하므로 여러 워커가 같은 날짜를 등록해도 한 건만 남는다. 시각·시간대·연결된 작업 이름을 바꾸려면 기존 일정을 중단하고 새 일정 이름과 시작일을 정한다.

서버 DB의 예약·선점·재시도 경계는 `./db verify pg mysql --tasks`로 확인한다. 다른 저장 검사와 함께 실행하면 엔진별 실행 파일을 다시 만들지 않는다.
