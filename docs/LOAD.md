# Agenda 동시 부하 측정

[측정 코드](../examples/agenda/tests/types/load.rs)는 실제 Agenda 라우터·인증·권한·DB를 거쳐 공개 조회, 직원 보고서, 좌석 경합, 로그인을 비교한다. 별도 벤치마크 서버나 외부 사용자가 필요 없다. 기본 테스트에서는 제외하며 운영 후보를 검토하거나 해당 경로의 병목을 조사할 때만 단독 실행한다.

## 한 엔진만 확인하기

저장소 루트에서 실행한다. SQLite는 새 임시 프로젝트를 만든다. PostgreSQL과 MySQL은 [격리 DB 도구](LOCAL_DEVELOPMENT.md)가 만든 주소만 받는다. 아래에서 필요한 명령 하나를 선택한다.

```sh
NUAGES_TEST_ENGINE=sqlite cargo test --locked -p agenda --test agenda -- --ignored --exact load::concurrent_agenda --nocapture

# PostgreSQL 17만 필요한 경우
./db status
./db up pg
NUAGES_TEST_ENGINE=pg ./db test pg -- cargo test --locked -p agenda --features postgres --test agenda -- --ignored --exact load::concurrent_agenda --nocapture
```

MySQL 8.4는 엔진과 기능 이름에 모두 `mysql`을 쓴다. 작업 전에 꺼져 있던 서버만 `./db stop pg` 또는 `./db stop mysql`로 돌려놓는다.

## 세 엔진에서 한 빌드 재사용하기

위 검사를 다시 실행할 필요가 없다. 아래는 Mac에서 Cargo의 실행 파일 하나를 찾아 서버별로 순서대로 실행하는 방법이다. 같은 소스와 프로필로 이미 필요한 기능을 켜고 만든 `agenda` 테스트 실행 파일이 있다면 그 경로를 `bin`으로 지정하고 빌드를 건너뛴다.

```sh
set -eo pipefail
./db status
./db up pg mysql
bin=$(
  cargo test --release --locked -p agenda --features postgres,mysql --test agenda --no-run --message-format=json-render-diagnostics |
  python3 -c '
import json, sys
paths = [m["executable"] for m in map(json.loads, sys.stdin)
         if m.get("executable") and m["target"]["name"] == "agenda"
         and "test" in m["target"]["kind"]]
if len(paths) != 1:
    raise SystemExit("Expected one Agenda integration test binary")
print(paths[0])'
)
NUAGES_TEST_ENGINE=sqlite /usr/bin/time -l "$bin" --ignored --exact load::concurrent_agenda --nocapture
for engine in pg mysql
do
  NUAGES_TEST_ENGINE="$engine" ./db test "$engine" -- /usr/bin/time -l "$bin" --ignored --exact load::concurrent_agenda --nocapture
done
```

`time -l`의 사용자·시스템 CPU 시간과 최대 상주 메모리(RSS, macOS에서 바이트)는 **엔진별 테스트 프로세스 전체**에 대한 값이다. 설치·데이터 준비·예열·응답 검증과 SQLite 라이브러리도 포함한다. 별도 서버의 CPU와 메모리는 포함하지 않는다. Linux에서 GNU time을 쓰면 `-v`를 사용하고 최대 RSS의 KiB 단위에 유의한다. 외부 DB 서버의 비용은 해당 서버에서 별도로 측정한다.

## 요청 구성과 판정

Tokio 작업 스레드 4개와 최대 DB 연결 4개를 설정한다. 각 업무에서 동시 요청 2개와 12개를 비교한다. 한 묶음의 클라이언트가 모두 준비되면 동시에 출발하고, 마지막 요청까지 끝나야 다음 묶음을 보낸다. 업무와 동시성 조합마다 첫 묶음은 결과만 검사하고 통계에서 뺀다. 높은 동시성이 항상 포화를 일으킨다고 가정하지 않는다.

| 업무 | 조합별 측정 요청 | 확인하는 결과 |
| --- | ---: | --- |
| `guide` | 120 | 행사 24개 중 승인된 재즈 행사 8개만 공개 필드로 조회한다. |
| `report` | 120 | 직원이 같은 참가자 2명, 발표 4개, 입장 8건, 매출 60달러, 발표별 잔여석과 가격 순위를 한 시점에서 읽는다. |
| `reserve` | 120 | 같은 좌석에 직원 2명이 경합한다. 60석에서 각각 201과 409 `duplicate`가 한 번씩 발생한다. 예열을 포함해 저장된 모든 예약과 요청별 감사 기록을 대조한다. |
| `login` | 24 | 격리된 직원 계정 12개의 실제 비밀번호 검증과 로그인 응답을 확인한다. 각 요청은 별도의 익명 세션과 CSRF를 미리 준비한다. 동시 12건에서 발생하는 503 `unavailable`도 오류율에 포함한다. |

응답 본문 불일치, 예상 외 상태, 전부 실패한 로그인, DB 연결 획득 실패·취소, 중복 저장이나 누락된 감사가 있으면 검사가 실패한다. 마지막 대조까지 통과한 실행 결과만 사용한다.

## 결과 읽기

각 `agenda_load` 줄 뒤에 JSON 하나를 출력한다. SQL 본문·매개변수·계정 정보·쿠키는 출력하지 않는다.

- `statuses`는 상태별 건수다. `errors`와 `error_pct`에는 좌석 경합의 정상 충돌만 제외한다. 충돌은 `conflicts`에 따로 센다.
- `requests_per_sec`는 모든 응답 건수를 각 묶음의 첫 요청 시작부터 마지막 응답 완료까지 걸린 시간의 합으로 나눈 값이다. `successes_per_sec`는 200·201만 센다. 빠른 거절이 늘면 전체 처리량이 높아질 수 있다.
- `latency_us`는 모든 응답, `success_latency_us`는 200·201 응답의 p50·p95·p99다. 요청 시작부터 응답 본문 수집까지 측정한다. JSON 응답 검증, 브라우저와 외부 HTTP 구간은 제외한다. 오름차순에서 표본 수와 백분위 비율을 곱해 올림한 순번을 쓴다. 24개 로그인 표본의 p99는 가장 느린 한 건에 해당한다.
- `password_rejections`는 해당 구간에서 비밀번호 계산의 동시 처리와 대기 공간이 가득 차 거절된 횟수다. 이 격리된 시나리오에서는 HTTP 503 건수와 일치하는지 대조한다. 운영 중에는 다른 업무도 같은 용량을 쓰므로 개별 사용자의 로그인 결과를 식별할 수 없다.
- `sqlx_queries`는 이 구간에서 관찰한 SQLx 쿼리 이벤트의 합이다. 네트워크 왕복과 일대일로 대응하지 않는다. `db_wait_us`는 연결 획득 시간의 합이며 동시에 발생한 대기는 겹칠 수 있다. `db_acquires`로 나누면 평균 획득 시간이다. SQL 실행과 행 잠금은 여기에 포함되지 않는다.

이 검사는 고정한 소규모 데이터에서의 짧은 동시 요청 비교다. 작업별 요청 사이의 간격, 외부 전송, 실제 혼합 부하, 긴 시간의 메모리 변화나 운영 용량은 별도 환경에서 확인한다. 드라이버 교체 판단에는 [같은 조건의 반복 측정](DELIVERY.md#6-성능-조사는-병목이-있을-때-선택한다)이 필요하다.

## P14 측정 결과

2026-12-25 UTC에 Apple M3 Pro, macOS 27.2.1 ARM64, Rust 1.100.1에서 **최적화한 실행 파일 하나**를 세 엔진에 순서대로 사용했다. [측정한 Rust 소스와 잠금 버전](https://github.com/progresshans/nuages/tree/8e5a9a82c3bc552acfbe9c4ede923eb456dcaa44)으로 위의 `--release` 구성을 실행했다. SQLite는 임시 파일을 사용했다. PostgreSQL 17.12와 MySQL 8.4.13은 OrbStack에서 TLS로 연결했다.

표의 화살표는 동시 요청 **2개 → 12개**를 뜻한다. p95는 거절과 정상 충돌을 포함한 전체 요청의 지연이다. 초당 성공은 200·201 응답만 센다. 평균 대여 시간은 같은 구간의 합산 DB 연결 대기를 대여 시도 수로 나눈 값이다.

| 엔진 | 업무 | 전체 p95 (ms) | 초당 성공 (건) | 평균 대여 (ms) |
| --- | --- | ---: | ---: | ---: |
| SQLite | 공개 조회 | 0.121 → 0.642 | 17719 → 18896 | 0.005 → 0.218 |
| SQLite | 직원 보고서 | 0.417 → 2.878 | 4134 → 4167 | 0.006 → 0.602 |
| SQLite | 좌석 경합 | 1.745 → 13.750 | 577 → 308 | 0.006 → 0.907 |
| SQLite | 로그인 | 17.238 → 66.062 | 130 → 151 | 0.009 → 0.356 |
| PostgreSQL 17 | 공개 조회 | 0.336 → 1.395 | 3550 → 8557 | 0.234 → 0.605 |
| PostgreSQL 17 | 직원 보고서 | 1.389 → 6.234 | 1574 → 2080 | 0.121 → 1.428 |
| PostgreSQL 17 | 좌석 경합 | 2.023 → 7.348 | 547 → 858 | 0.099 → 1.723 |
| PostgreSQL 17 | 로그인 | 17.969 → 73.452 | 116 → 137 | 0.135 → 1.667 |
| MySQL 8.4 | 공개 조회 | 0.321 → 1.361 | 6112 → 8521 | 0.119 → 0.624 |
| MySQL 8.4 | 직원 보고서 | 2.417 → 10.793 | 1464 → 1741 | 0.114 → 1.634 |
| MySQL 8.4 | 좌석 경합 | 3.164 → 10.579 | 352 → 592 | 0.124 → 2.316 |
| MySQL 8.4 | 로그인 | 20.616 → 74.991 | 103 → 133 | 0.130 → 1.790 |

[응답 코드·지연 분포·쿼리·대기 원자료](reference/agenda-load.csv)에 모든 조합의 측정 요청 수, 초당 전체·성공 응답, 전체·성공 p50·p95·p99와 거절 원인을 담았다. 단위는 열 이름에 표시했다.

- **조회** · 공개 조회와 직원 보고서는 1,440건 모두 성공했다. 예를 들어 PostgreSQL의 공개 조회는 초당 처리 건수와 p95가 동시에 증가했다. 한쪽 수치만으로 응답 경험을 판단하지 않는다.
- **좌석** · 여섯 조건 각각에서 같은 자리로 두 요청을 보냈다. 120건 중 60건은 생성, 60건은 409로 끝났고 저장된 예약과 감사 기록을 대조했다. SQLite에서 동시성을 올리자 성공 처리량이 감소했다. 동시 12건의 전체 p95는 13.750 ms, 성공 응답만의 p95는 4.393 ms였다. 실제로 같은 좌석에 요청이 몰리는 빈도와 쓰기 대기부터 확인한다.
- **로그인** · 엔진마다 동시 2건에서는 24건 모두 성공했고 동시 12건에서는 20건 성공, 4건 거절(503, 16.67%)이었다. 기본 비밀번호 처리 설정은 동시 계산 2건, 대기 8건이다. 실제 용량 거절 카운터도 각각 4회 증가했다. DB 대여 실패·취소는 24개 조건 모두 0이었다. 대기 공간을 늘리기 전에 허용 지연과 메모리를 정하고 [앱별 처리 용량](SECURITY.md#비밀번호와-시도-제한)을 검토한다. 이 결과만으로 DB 드라이버를 교체하거나 비밀번호 계산 비용을 낮출 근거는 없다.

| 테스트 프로세스 | 실시간 (초) | 사용자 CPU (초) | 시스템 CPU (초) | 최대 RSS (MiB) |
| --- | ---: | ---: | ---: | ---: |
| SQLite | 1.61 | 1.19 | 0.28 | 65.28 |
| PostgreSQL 17 | 1.65 | 1.08 | 0.17 | 63.63 |
| MySQL 8.4 | 3.45 | 1.20 | 0.21 | 63.20 |

총 2,304건은 예열을 제외한 수치다. 각 조건을 한 번씩 측정했다. 부하 중인 실서비스의 용량, 장기 지연 분포나 프레임워크 간 순위로 일반화하지 않는다.
