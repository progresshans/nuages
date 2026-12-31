# Orchard 0.7 전환 연습

[0.6](../../v0.6/orchard/README.md) 소스에 이 폴더의 변경을 반영한다. 예전 파일을 편집하지 않는다. 이 버전은 담당자의 비용표와 방문일 집계에 같은 조회 범위를 사용한다. 28개 기존 API 작업과 관리자 URL을 유지한다.

- [비용표](src/tickets/costs.rs)는 `ctx.read_with`로 종료를 맡기고 `select::<Estimate>().page(page)`를 화면과 다운로드에서 재사용한다.
- [방문일](src/tickets/visits.rs)은 허용된 접수만 날짜별로 묶어 건수와 긴급 건수를 함께 읽는다.
- [모델](src/tickets.rs)에 소유자별 최근 접수용 인덱스를 하나 추가한다. [격리된 연습](../../transition.py)에서 기존 이력 위에 아래 파일을 한 번 생성해 그 파일로 재시도한다. 실제 서비스라면 생성한 파일을 소스와 함께 관리하고 같은 파일을 각 환경에 적용한다.

```sh
nuages migrations make --app orchard --name 0008_owner_queue --depends supplies.0001_stock --dry-run
nuages migrations make --app orchard --name 0008_owner_queue --depends supplies.0001_stock
nuages migrations plan --target orchard.0008_owner_queue
nuages migrations status --json
nuages migrations apply --target orchard.0008_owner_queue
```

[계정 설정](src/lib.rs)의 `rehash_from`은 모든 프로세스가 새 저장 형식을 읽는 시점부터 사용한다. [전환 연습](../../README.md#p66에서-시작하는-전환)은 기존 앱과 새 형식의 호환성을 먼저 확인한다. P66의 DB와 바이너리는 별도 복원본에서만 함께 사용한다.
