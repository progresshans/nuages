# 권한이 있는 조회 결과 재사용

`nuages/cache`를 선택하면 [인증한 서비스 명령](../crates/nuages/src/service.rs)의 읽기 스냅샷에서 계산 결과를 재사용할 수 있다. 로그인 응답, 세션, 복구 링크와 개인용 파일 원문은 캐시에 넣지 않는다.

## 요청 하나에서 재사용하기

GET·HEAD에서 연 `ctx.snapshot()`은 계정과 권한을 확인한다. 같은 URL에 서로 다른 본문이 제출될 수 있는 변경 요청에서는 읽기 스냅샷을 열어도 캐시를 허용하지 않는다. 그 명령에 `cached`를 호출하면 **매번** 권한 조건을 검사하고 같은 스냅샷에서 계산한 값을 재사용한다. 로더는 읽기만 담당한다. 조직별 조회는 먼저 `cmd.membership(...)`으로 해당 사용자의 현재 소속을 검사한다. 단순히 `scope`만 지정하거나, 쓰기 명령에서 캐시를 요청하면 거절한다.

```rust
use nuages::prelude::*;

async fn report(ctx: Context) -> Result<Response> {
    let mut read = ctx.snapshot().await?;
    let key = CacheKey::new("reports.daily", 1);
    let total = read.cached(&key, |actor| actor.can("reports.view"), async |_cmd| {
        // 앱에서는 이 스냅샷의 허용된 행을 집계한다.
        Ok(42_i64)
    }).await?;
    read.commit().await?;
    ctx.json(total)
}
```

`CacheKey::new`에는 무효화할 결과 그룹과 표현 버전을 넣는다. 경로·쿼리·표시 언어와 HTML 여부는 요청에서 가져온다. 앱이 사용하는 헤더, 별도 정책의 버전, 시간대나 필터가 더 있으면 `.vary((zone, policy_version))?`로 구분한다. 결과는 JSON으로 왕복할 수 있는 타입이어야 한다. 권한 확인, 부수 효과와 필수 감사는 캐시 적중 시 생략되는 로더 안에 두지 않는다.

## 여러 요청에서 재사용하기

1. `App::new("Festival").accounts(Accounts::username()).commands().cache(Cache::memory("festival-dev", 512)?)`처럼 설정한다. 예시의 512는 프로세스에서 보유할 최대 항목 수다. 오래 사용하지 않은 항목부터 비운다. 공유 캐시를 추가할 때 `migrations make`와 `migrations apply`로 `cache_generation` 모듈을 설치한다.
2. 같은 키에 `.shared(Duration::from_secs(60))?`을 붙인다. 결과 그룹, 표현 버전, 결과의 Rust 타입, 요청 조건 외에 사이트 출처·계정·인증 세대·검증된 조직과 회원 행을 구분한다. 수명은 양의 밀리초 단위다. 공유 저장소를 설정하지 않으면 명령 안에서만 재사용된다.
3. 변경을 알아야 하는 그룹마다 아래처럼 의존 모델을 등록하거나 쓰기 명령에서 직접 무효화한다.

그룹 세대는 업무 DB에서 바뀐다. 저장점이나 전체 명령이 롤백되면 세대도 되돌아간다. 이전 읽기가 늦게 끝나도 새 스냅샷은 새 세대의 키만 사용한다. 구버전 항목은 만료나 용량 회수까지 남을 수 있다. DB 복원·복제 후 이전 캐시를 재사용하지 않도록 배포별 이름을 바꾸거나 해당 캐시를 비운다.

### 자동 저장과 직접 저장을 함께 무효화하기

직원의 재고 현황이 상품과 발주에 의존한다면 앱에서 두 모델을 같은 [결과 그룹](../crates/nuages/src/cache/invalidation.rs)에 연결한다. `inventory.summary`는 조회 시 `CacheKey::new`의 첫 번째 인자와 같아야 한다.

```rust
let app = app
    .cache(Cache::memory("store-dev", 512)?)
    .invalidate_cache_on::<Product>("inventory.summary")
    .invalidate_cache_on::<Purchase>("inventory.summary");
```

- `Product`와 `Purchase`는 리소스나 저장 모델로 별도 등록한다. 의존성 등록으로 조회·쓰기 권한이 생기지 않는다. 등록하지 않은 모델, 비어 있는 그룹 이름이나 공유 캐시 설정 누락은 앱 구성 오류다. 이 기능만을 위해 추가로 설치하는 테이블은 없다.
- 자동 생성한 API와 관리자, 사용자 지정 저장, 전이와 삭제가 같은 규칙을 사용한다. 직접 저장이 허용된 모델에서는 `Transaction`과 `Command`의 `insert`, `update`, `delete`, `insert_many`, `set_many`, `update_where`에도 적용된다. 영향을 받은 행이 없는 일괄 변경은 세대를 올리지 않는다. 단건 쓰기는 쿼리 후 값을 다시 읽다가 실패할 수도 있으므로, 같은 트랜잭션 안에서 오류를 잡고 그대로 커밋할 때는 보수적으로 무효화할 수 있다.
- 같은 트랜잭션에서 바꾼 그룹과 조직의 조합마다 커밋 직전에 한 번만 세대를 올린다. 병합한 저장점도 포함하지만 취소한 저장점의 변경은 제외한다. 세대 저장이 실패하거나 DB가 세대 쓰기를 무시하면 업무 변경도 롤백된다. SQL 오류를 잡고 커밋한 경우 일부 행이 바뀌었을 수 있어 등록한 그룹을 무효화한다. 오류를 처리하며 작업을 취소할 때는 해당 저장점 또는 트랜잭션을 롤백한다.
- 조직 범위가 있는 모델은 해당 조직의 그룹만 무효화한다. 조직 범위가 없는 모델과 `cmd.invalidate_cache("inventory.summary").await?`는 명명한 그룹의 모든 조직을 무효화한다. 가입한 조직과 계정 권한은 캐시를 읽기 전에 매번 확인한다.
- DB 연쇄 삭제나 트리거로 영향을 받는 모델을 자동 추론하지 않는다. 원인이 되는 모델도 등록하거나 같은 쓰기 명령에서 직접 그룹을 무효화한다. 앱 밖의 SQL에는 이 규칙이 적용되지 않는다. 같은 DB를 사용하는 웹 서버와 작업 프로세스에 같은 의존성을 적용한다. 이전 규칙으로 쓰는 프로세스를 정지하고 캐시 이름을 바꾼 뒤 새 규칙으로 읽기를 시작한다.

[실제 저장 경로 검사](../crates/nuages/tests/storage/cache/writes.rs)는 같은 집계에서 자동 CRUD와 직접 저장, 다른 조직의 적중 유지, 수동 무효화와 저장점 복귀를 대조한다. SQLite에서는 세대 저장을 실패시켜 업무 행의 롤백도 확인한다.

## Redis 호환 저장소

`nuages/redis`는 `cache`도 켠다. `Cache::redis("festival-prod", &url, Duration::from_millis(100))?`로 애플리케이션 전용 저장소를 연결한다. 처음 접근할 때 연결하고 GET과 SET의 대기 시간을 각각 제한한다. 시간 초과나 연결 실패, 읽을 수 없는 응답은 적중으로 취급하지 않는다. 세대와 접근 권한을 확인하는 DB 자체가 실패하면 오류를 반환한다. `ctx.snapshot_with(&deadline)`으로 연 조회는 캐시 GET·계산·SET에도 같은 취소 신호와 남은 기한을 적용한다. 스냅샷을 보유하는 동안의 캐시 대기도 서비스의 응답 기한에 맞춘다.

키는 해시하지만 값은 JSON이다. 신뢰하는 서버에만 접근을 허용하고, 원격 연결에는 `rediss://`를 사용한다. URL은 환경 설정에서 읽고 로그에 넣지 않는다. TLS 사용 시 프로세스에서 이미 선택한 rustls 공급자가 있으면 유지한다. 선택하지 않은 앱에서는 AWS-LC를 초기화한다.

[격리 검사](../crates/nuages/tests/storage/cache.rs)는 명령·계정·언어 구분, 회원 역할 변경과 탈퇴, 캐시 장애, 커밋·롤백을 확인한다. 서버 DB는 `./db verify pg mysql --cache`로 선택한다. Redis 호환 저장소는 폐기 가능한 로컬 서버의 `NUAGES_TEST_REDIS_URL`을 지정한 뒤 `cargo test --locked -p nuages --features redis --test storage -- --ignored --exact cache::isolated_redis`로 확인한다. 테스트는 매번 다른 이름을 쓰고 서버 전체를 초기화하지 않는다.
