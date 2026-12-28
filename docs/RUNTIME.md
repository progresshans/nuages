# 운영 중 지연과 실패 구분하기

[기동과 복구](OPERATIONS.md)에서 준비 상태를 확인한 뒤, 앱의 운영 코드에서 관측 핸들을 보관한다. 프레임워크는 지표 URL이나 외부 수집기를 자동 등록하지 않는다. 관리 권한이 있는 수집기에만 전달한다.

```rust
let metrics = app.metrics();
let tasks = app.tasks();
let auth = app.auth()?.clone(); // Accounts를 등록한 앱
// 위의 핸들은 HTTP 서버에 app을 넘긴 뒤에도 사용할 수 있다.
let requests = metrics.snapshot();
let admission = metrics.request_snapshot();
let database = metrics.database_snapshot();
let cleanup = metrics.cleanup_snapshot();
let queue = tasks.backlog().await?;
let passwords = auth.password_snapshot();
let delivery = mailer.snapshot(); // 앱에 연결하기 전에 복제한 Mailer
```

기존 HTTP 요청용 `metrics.snapshot()`은 이전과 같은 필드만 반환한다. DB와 정리 작업은 독립적으로 읽는다. 이 세 통계와 `mailer.snapshot()`, `auth.password_snapshot()`은 프로세스의 원자 카운터만 읽는다. 동시 처리 중에는 각 값의 관측 시점이 조금 다를 수 있다. `pending`은 현재 진행 중인 수다. 누적값은 같은 인스턴스의 두 시점 차이로 읽는다. 재시작 후에는 새 기준을 잡는다. 지연과 오류에 대한 경보 기준은 평소 부하와 앱의 응답 목표로 정한다.

| 현상 | 확인할 값 | 조치 |
| --- | --- | --- |
| 목록·로그인 등 여러 업무가 함께 느려짐 | `database`의 `pending`·`wait_us`·`failures`·`cancelled` | 연결 대여 실패와 호출자의 기한 만료를 구분한다. 오래 연결을 점유한 트랜잭션과 DB 지연을 함께 살핀다. |
| 로그인 429가 증가함 | 응답의 `Retry-After`와 [실패 정책](SECURITY.md#로그인-실패와-서버-과부하) | 로컬 로그인 한도를 켰는지, 외부 정책과 직원 추가 인증에 어떤 보호가 있는지 확인한다. 생략한 경우 일반 비밀번호 실패는 세지 않는다. |
| 요청이 본문 처리 전에 거절됨 | `admission.rejected`·`timed_out` | 대기 공간 포화와 진입 기한 경과를 구분한다. 여러 메서드에서 함께 쓰는 자리와 읽기 예약을 본다. |
| 로그인 집중 시 503이 증가함 | 같은 구간의 `passwords.rejected`·`timed_out` 증가량과 DB 대여 실패·취소 | 비밀번호 전용 상한을 명시했는지, HTTP 진입 후 남은 시간이 충분했는지 확인한다. 가입·변경·복구도 같은 실행기를 쓴다. 전체 503을 모두 로그인 거절로 계산하지 않는다. |
| 워커가 처리할 일이 늘어남 | `queue.due`·`oldest_due_secs`·`expired` | 실행할 수 있는 작업 버전과 워커 상태를 확인한다. 미래에 예약된 건까지 적체로 세지 않는다. |
| 전달 결과를 확인해야 함 | `queue.unknown`·`stopped`, `delivery.unknown`·`timeouts` | 작업 ID로 공급자 수락 기록을 대조한다. [운영자 복구](TASKS.md#운영자-복구) 전에 외부 전송을 반복하지 않는다. |
| 파일 교체 후 저장소 정리가 지연됨 | `cleanup`의 `failures`·`cancelled` | 저장소 연결과 객체 소유 표식을 대조하고 [정리 절차](FILES.md#용량과-공급자-선택)를 실행한다. 이미 커밋된 소유 레코드는 유지한다. |

## 서버 전체의 요청 수용량

공개 페이지, JSON, 로그인·가입, 관리자, 기본 OPTIONS와 등록하지 않은 주소까지 같은 애플리케이션의 수용량을 공유한다. 별도 서버 프로세스나 같은 프로젝트에서 새로 시작한 앱에는 각각 별도 한도가 적용된다. 연결 수와 이미 보낸 응답의 다운로드 속도는 이 설정으로 제한하지 않는다.

```rust
use std::time::Duration;

let app = App::new("Events")
    .request_capacity(64, 4096)
    .request_read_reserve(8)
    .request_wait_timeout(Duration::from_secs(15));
```

- `request_capacity(실행, 추가_대기)`는 선택 사항이다. 생략하면 HTTP에서 별도 개수 제한을 걸지 않는다. 진입 요청 수를 제한하지 않는 배포에서는 프록시나 앱에서 이 값을 검토한다. 예시에서는 64개가 함께 처리되고 4,096개가 추가 대기할 수 있다. 대기 0은 빈 실행 자리가 없을 때 즉시 503으로 응답한다.
- `request_read_reserve(수)`는 실행 자리 중 GET·HEAD를 위해 비워 두는 수다. 예시의 나머지 메서드는 동시에 최대 56개가 실행된다. 이 요청들이 대기 자리까지 차지해도 GET·HEAD용 8개는 남는다. GET·HEAD는 여유가 있으면 64개를 모두 쓸 수 있다. 이 규칙은 등록한 HTTP 메서드에만 적용한다. DB 연결·CPU나 읽기 권한을 예약하지 않는다.
- `request_wait_timeout`은 HTTP 처리 진입부터 세는 공통 대기 기한이다. 기본은 30초다. 수용량이 꽉 차거나 대기 기한이 지나면 503을 보낸다. 본문을 읽는 `read_timeout`, 이미 시작한 쓰기의 완료, 응답 스트리밍과 별도다. 종료 시점과 실행을 취소할 수 있는 저장 작업은 기존 종료·트랜잭션 규칙을 따른다.
- Host 검사와 응답에 적용할 CORS 정책을 확인하고 미들웨어·세션·본문 처리 전에 자리를 얻는다. 대기 중인 요청은 연결·버퍼 메모리를 사용한다. 대기를 길게 잡아도 계산 능력이 높아지지 않는다. 서비스가 허용할 지연, 메모리와 앞단 제한을 함께 보고 조정한다.

`app.metrics().request_snapshot()`의 `active`와 `waiting`은 각각 응답을 준비 중인 요청과 대기 수다. `admitted`와 `wait_us`는 진입에 성공한 요청의 건수와 대기 시간 합계다. `rejected`는 빈 자리가 없어서 즉시 거절한 수, `timed_out`은 진입 기한 초과, `cancelled`는 대기 중 취소다. 진입 후의 요청 취소는 기존 HTTP 통계를 본다. 처리량과 대기 시간은 같은 구간의 차이로 비교한다.

## 단위와 범위

- `database`, `cleanup`, `delivery.activity`의 `attempts`는 시작 횟수, `failures`는 명시적 오류, `cancelled`는 결과를 받기 전에 취소되거나 중단된 횟수다. `wait_us`는 완료·실패·중단 시점에 더하는 마이크로초 합이다. 동시에 실행된 요청의 대기 시간이 겹칠 수 있다. DB 대여 시간에는 새 연결 준비가 포함되며 대여 이후 SQL과 잠금 대기는 제외된다. 응답 경로 외에 백그라운드 작업과 준비 확인도 같은 풀을 쓴다. 별도 마이그레이션 연결은 포함하지 않는다.
- `cleanup`의 단위는 이미지 또는 문서의 정리 호출이다. 한 번에 여러 파일을 처리할 수 있다. 늦은 전송에 대비해 기록만 유지한 경우 오류가 없을 수도 있다.
- `tasks.backlog()`는 호출할 때만 DB 시계와 상태별 개수를 한 쿼리로 읽는다. 작업 본문을 읽거나 선점하지 않는다. 모든 버전을 포함한 공유 DB 기준이므로 인스턴스별 결과를 합산하지 않는다. `queued` 중 지금 실행 가능한 수가 `due`다. 가장 오래 대기한 작업의 지연(초)이 `oldest_due_secs`이고 대상이 없으면 `None`이다. `running` 중 선점이 만료된 수가 `expired`다. 작업 기능이 꺼져 있으면 모두 0이고 DB 오류는 그대로 반환한다. 실패한 실행의 경고에는 작업 ID와 원래 요청 ID가 있으면 같이 남는다. 식별자는 로그 대조에만 쓰고 지표의 분류 키로 쓰지 않는다.
- [메일](MAIL.md)의 통계는 `Mailer`와 그 복제본이 공유한다. `accepted`는 다음 서버의 수락 또는 로컬 보관이다. `temporary`·`permanent`·`unknown`은 제출 결과다. 전송기의 `timeouts`는 이 중 일시 실패 또는 결과 미확정에 포함된다. 호출자가 더 이른 기한에 중단하면 `activity.cancelled`에 반영된다. 어느 경우에도 전달 여부를 추측해 계정 링크를 다시 보내지 않는다.

[외부 모니터용 적체 명령](OPERATIONS.md#작업-적체를-외부에서-확인하기)은 활성화된 DB 작업 통계를 한 번 조회한다. 별도 프로세스에서 현재 서버의 HTTP·풀·메일 통계를 조회하는 용도로는 사용할 수 없다.

HTTP에서 작업자를 기다리는 시간은 요청이 서버에 진입한 시각부터 남은 예산을 사용한다. 서버 대기·미들웨어·세션 준비에 이미 쓴 시간을 다시 주지 않는다. 비밀번호 처리에만 더 짧은 대기를 지정하면 두 기한 중 이른 시각을 쓴다. 다른 태스크로 분리한 작업, CLI와 직접 호출은 실행 중인 HTTP 요청과 수명을 공유하지 않는다. 요청 밖에서도 별도 대기 한도가 필요하면 [계정 설정](SECURITY.md#계산과-대기-용량-고르기)을 명시한다.

## 비밀번호 계산과 대기 시간

[계산 지표](../crates/nuages/src/auth/password/capacity.rs)는 한 `Auth`와 그 복제본에서 공유한다. 같은 DB를 쓰더라도 별도로 시작한 앱마다 새 카운터가 생긴다. 요청·사용자·저장 방식별 분류는 담지 않는다.

| 항목 | 의미 |
| --- | --- |
| `workers`, `queue_capacity`, `max_wait` | 계산 작업자 수와 별도로 지정한 비밀번호 전용 대기량·기한이다. 뒤의 두 값은 생략하면 `None`이고 JSON에서는 `null`이다. 이때 HTTP 요청은 서버의 남은 대기 기한을 쓴다. |
| `running`, `queued` | 측정 순간의 계산 중·대기 중 작업 수다. Tokio의 작업 스레드 배정을 기다리는 요청도 대기에 포함한다. 요청이 취소돼도 이미 제출한 대기 작업은 런타임이 회수할 때까지 자리를 보유한다. |
| `completed`, `wait_us`, `compute_us` | 끝난 계산 수와 그 작업들의 누적 대기·계산 시간이다. 틀린 비밀번호 검사도 계산 수에 포함한다. 검증과 함께 실행한 해시 갱신은 한 작업이다. |
| `rejected`, `timed_out`, `cancelled` | 자리가 없어 진입하지 못한 수, 진입한 뒤 시작 기한을 넘긴 수, 계산 시작 전 취소된 수다. `auth.password_capacity_rejections()`는 앞의 두 수를 합산한다. |

두 측정 시점 사이에 `completed`가 증가했다면 `wait_us`와 `compute_us`의 증가량을 각각 완료 수 증가량으로 나눈다. 이 평균에는 요청 본문 처리, DB 조회·잠금과 세션 쓰기가 포함되지 않는다. [Agenda의 측정](LOAD.md#결과-읽기)처럼 성공 응답의 지연과 거절 응답의 지연을 분리한다.

대기만 길어질 때는 작업자 수와 CPU·메모리 여유, 다른 차단 작업과의 경합을 확인한다. 대기열을 늘리면 거절이 늦어져 사용자 대기가 길어질 수 있다. 계산 자체가 느려지면 빌드 최적화와 최근 계정 이전 정책을 먼저 점검한다. [수용량 설정](SECURITY.md#로그인-실패와-서버-과부하)에서 이전 계정 한 건당 19 MiB까지 사용할 수 있다는 점도 고려한다.

## 자동 작업자 없이 HTTP 실행하기

`nuages run`은 기본적으로 HTTP 요청 처리와 함께 등록한 로컬 알림 전달, 예약 실행과 DB 작업 선점을 시작한다. 복원한 사본을 점검하거나 작업자를 별도 프로세스에서 운용할 때는 `nuages run --no-workers`를 쓴다. 배포한 실행 파일도 `./agenda run --no-workers`처럼 같은 인자를 받는다. 정상 종료 절차와 대기 기한은 그대로 적용한다.

Rust에서는 `project.start().await?.without_workers().serve(addr).await?`로 시작하거나 `without_workers()` 뒤에 `serve_with_shutdown(listener, signal)`을 호출한다. [실제 HTTP와 대기 작업 검사](../crates/nuages/src/operations/tests.rs)에서는 같은 DB로 기본 서버를 다시 열었을 때 보류한 로컬 알림과 작업·예약 회차가 처리된다.

**이 옵션은 읽기 전용 모드를 제공하지 않는다.** 요청은 여전히 데이터를 변경하고 작업을 등록하거나 외부 서비스를 호출할 수 있다. 앱이 직접 구동한 작업, 다른 프로세스의 작업자, 명시적으로 실행한 `jobs`와 `tasks` 명령도 동작한다. 복원 연습은 DB 사본과 외부 메일·파일·서비스 연결까지 격리한다. 별도 운영에서는 `nuages tasks worker`가 예약과 DB 작업을 맡고, 로컬 알림은 `nuages jobs` 또는 자동 처리를 켠 서버가 전달한다.

## 종료 시간과 중단된 업무

`nuages run`과 `nuages tasks worker`는 Ctrl+C와 Unix의 SIGTERM을 받으면 종료 절차를 시작한다. 기본값은 진행 중인 작업이 끝날 때까지 기다린다. 배포 환경의 종료 유예 시간이 정해져 있다면 DB·전송기의 기한과 프로세스 종료에 필요한 여유를 고려해 앱별로 대기 시간을 설정한다.

```rust
use std::time::Duration;

// 이 앱에서 선택한 예시다.
let definition = definition.shutdown_timeout(Duration::from_secs(20));
```

직접 실행기를 구성한다면 `app.serve_with_shutdown(listener, signal).await` 또는 별도 작업자에서 `app.worker_with_shutdown(signal).await`를 호출한다. `listener`는 미리 바인딩한 `tokio::net::TcpListener`이고 `signal`은 완료 시 `()`를 반환하는 Future다. 브라우저에 노출할 출처는 여전히 앱이 설정한다. 이 함수들은 앱을 소유하고 종료 시 풀을 닫는다. 개별 작업만 구동하는 `tasks.run_until(...)`이나 직접 호출하는 `app.close()`는 기존처럼 스스로 설정한 제한 시간을 두지 않는다.

기본 운영자 로그의 `action`은 HTTP 서버에서 `server_shutdown`, 전용 워커에서 `worker_shutdown`이다. 종료 신호를 받으면 `outcome=draining`을 기록하고, 정리가 끝나면 `outcome=drained`와 종료 절차의 `elapsed_us`를 남긴다. 실패 시에는 `outcome=failed`, `elapsed_us`와 오류 코드가 남는다. 기한을 넘기면 `code=shutdown_timeout`이다. 시작 기록만 있고 끝 기록이 없다면 프로세스 관리자의 강제 종료 여부도 확인한다. 정상 종료가 모든 대기 작업의 완료를 뜻하지는 않는다.

1. 신호를 받으면 `draining`이 켜지고 HTTP 새 연결과 새 작업 선점을 중단한다. 처리 도중이던 요청에서 나중에 커밋된 작업은 다음 실행기가 처리한다. 이미 수락한 요청·알림·진행 중인 워커·계정 메일과 풀 종료가 같은 대기 시간을 공유한다.
2. 시간이 다 되면 `Error::ShutdownTimeout`(`shutdown_timeout`)을 반환한다. 진행 중인 비동기 작업을 중단하고 새 DB 대여를 막는다. 응답을 아직 보낼 수 있으면 수용 대기 중이던 요청에는 메서드와 관계없이 503을 보낸다. 이미 진입한 읽기에는 408, 변경 요청에는 `commit_unknown`을 반환한다. 연결이 끊긴 쓰기는 요청 ID와 감사·버전·작업 이력으로 먼저 확인한다.
3. 처리 중이던 외부 작업은 선점이 만료되기 전까지 `running`일 수 있다. 다음 워커는 만료된 `Task::external`을 `unknown`으로 옮겨 중복 발송을 막는다. [전달 기록 대조](TASKS.md#운영자-복구) 후에만 처리 결과를 확정한다. `Task::idempotent`는 같은 ID로 재처리해도 안전하다는 등록 계약에 따라 복구한다.
4. 강제 종료는 이미 보낸 메일을 회수하거나 커밋한 내용을 취소하지 않는다. 애플리케이션이 별도로 생성한 스레드·하위 작업, 반환하지 않은 연결, 중단 지점이 없는 동기 코드는 이 시간으로 강제 종료할 수 없다. 외부 프로세스 관리자의 종료 정책과 백업·복구 절차도 함께 설정한다.
