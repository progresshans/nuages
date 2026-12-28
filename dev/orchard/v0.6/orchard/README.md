# Orchard 0.6 수리 접수와 부품 예약

수리 접수 담당자는 미완료 방문 일정을 보고 작업에 쓸 부품을 미리 확보할 수 있다. [부품 대장](src/supplies.rs)은 신뢰하는 현장 운영자의 로컬 명령으로만 관리한다. 부품 수량이나 작업 번호를 공개 API에 추가하지 않는다. 작업 번호는 접수 ID와 별개이며 사람 이름이나 연락처를 입력하지 않는다.

## 설치와 이전

0.4의 독립 프로젝트에 0.5, 0.6의 변경 파일을 차례로 겹쳐 놓는다. 기존 접수, 비용, 메모, 계정과 연락 기록을 보존하려면 예전 번호 이력 여섯 개를 그대로 둔다. 앱별 이력에는 미완료 방문 조회용 인덱스와 부품 대장이 추가된다.

| 변경 | 내용 |
| --- | --- |
| `orchard.0007_open_visits` | 기존 소유자·상태 인덱스를 유지하고 상태·희망 방문일 인덱스를 추가한다. |
| `supplies.0001_stock` | 앞선 방문 대장 변경에 의존한다. 부품 코드별 가용 수량과 버전, 작업 번호별 예약과 부품 참조를 만든다. |

앱 루트에서 실행 파일을 한 번 만든다. 기본 DB는 SQLite다. 서버 DB를 사용한다면 필요한 드라이버 기능을 선택하고 해당 프로젝트의 DB 설정을 준비한다. 기존 설치는 먼저 별도 위치에 복원 가능한 백업을 준비한다.

```sh
cargo build --locked
orchard="${CARGO_TARGET_DIR:-target}/debug/orchard"
"$orchard" migrations graph --target supplies.0001_stock
"$orchard" migrations check
"$orchard" migrations status
"$orchard" migrations plan
"$orchard" migrations apply
"$orchard" migrations status
```

두 앱 변경을 처음 작성하는 개발자는 번호 이력 여섯 개만 있는 상태에서 다음 명령으로 파일을 만든다. 이미 파일이 있는 설치에서는 다시 만들지 않는다. 첫 변경만으로는 부품 대장이 준비되지 않는다.

```sh
"$orchard" migrations make --app orchard --name 0007_open_visits
"$orchard" migrations make --app supplies --name 0001_stock --depends orchard.0007_open_visits
"$orchard" migrations graph --reverse --target orchard.0007_open_visits
```

역방향 그래프는 의존하는 순서를 보여 준다. 테이블 생성까지 자동으로 되돌릴 수 있다는 뜻은 아니다. 중단 후에는 `status`와 `plan`에서 남은 변경을 확인한다. 기존 파일이나 DB의 이력 행을 직접 고치지 않는다.

## 부품 입고와 예약

부품 코드는 최대 40자, 작업 번호는 최대 64자다. 영문과 숫자를 사용하고 필요하면 하이픈 하나로 구분한다. 대소문자를 구분하지 않고 대문자로 저장한다. 수량에는 앞에 0이 없는 양의 정수를 입력한다.

```sh
"$orchard" app supplies.add SEAL-1 10
"$orchard" app supplies.reserve SEAL-1 3 JOB-001
"$orchard" app supplies.status SEAL-1
```

예약 직후 가용 재고 7개, 누적 예약 3개, 예약 1건이 남는다. 정확한 수량을 유지하기 위해 숫자는 십진 문자열로 출력한다.

```json
{"code":"SEAL-1","stock":"7","reserved":"3","reservations":"1","replayed":false}
```

- 같은 작업 번호, 부품, 수량으로 예약을 다시 실행하면 `replayed`가 `true`이고 재고는 그대로다. 다른 부품이나 수량에 같은 작업 번호를 쓰면 충돌로 중단한다. 입고는 실행할 때마다 수량이 늘어나므로 결과를 받지 못했을 때는 대장을 먼저 확인한다.
- 예약을 만들 때 작업 번호의 유일성 충돌은 안쪽 `atomic`의 세이브포인트까지 되돌린다. 바깥 트랜잭션은 기존 예약의 부품과 수량을 확인한다. 가용 수량이 모자라거나 읽은 뒤 다른 운영자가 재고를 바꾸면 전체 작업을 취소한다. 명령이 끝나기 전에 결과를 출력하지 않는다.
- 예를 들어 위 상태에서 `app supplies.reserve SEAL-1 8 JOB-002`는 실패해야 한다. `app supplies.status SEAL-1`의 수량과 예약 건수를 다시 확인한다. 두 개를 추가 입고한 뒤 같은 작업 번호로 여덟 개를 예약하면 가용 재고 1개, 누적 예약 11개, 예약 2건이 된다. 처음 실패한 예약이 작업 번호를 점유하지 않아야 한다.

## 접수 화면과 기존 API

- [접수 화면](src/tickets.rs)의 장비 번호, 희망 방문일, 예상 수리비는 일반 입력이다. 다른 필드에서 오류가 나면 이번 제출값을 다시 보여 준다. 생성 뒤 접수 JSON이나 수정 폼에 저장된 세 값을 추가로 공개하지 않는다.
- [방문 일정](src/tickets/visits.rs)은 신청자와 담당자의 원래 조회 범위 안에서 `open_repairs()`를 적용한다. 희망일이 있는 미완료 요청을 날짜별로 묶으며, 접수 건별로 권한 밖의 일정을 더 읽지 않는다.
- [수리비 대장](src/tickets/costs.rs)은 `Estimate`의 같은 열을 조회, 읽기 전용 관리자와 다운로드에 사용한다. 기존 직렬화와 응답 명세를 유지한다. `orchard.resolve` 권한이 있는 직원만 접근하며 미입력 금액과 0달러를 구분한다.

0.5의 기존 28개 HTTP 작업과 응답 키는 그대로 사용한다. 부품 대장은 직접 저장 모델만 등록하므로 접수 정책을 우회하는 별도 조회 경로가 없다.
