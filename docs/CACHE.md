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
3. 바뀐 데이터에 의존하는 그룹마다 **쓰기 명령 안에서** `cmd.invalidate_cache("reports.daily").await?`를 호출한 뒤 `cmd.commit().await?`로 확정한다. 별도의 조회나 자동 CRUD에 의존 관계를 추정하지 않는다. 쓰기 경로가 여러 개라면 공통 업무 함수에서 모두 무효화한다.

그룹 세대는 업무 DB에서 바뀐다. 저장점이나 전체 명령이 롤백되면 세대도 되돌아간다. 이전 읽기가 늦게 끝나도 새 스냅샷은 새 세대의 키만 사용한다. 구버전 항목은 만료나 용량 회수까지 남을 수 있다. DB 복원·복제 후 이전 캐시를 재사용하지 않도록 배포별 이름을 바꾸거나 해당 캐시를 비운다.

## Redis 호환 저장소

`nuages/redis`는 `cache`도 켠다. `Cache::redis("festival-prod", &url, Duration::from_millis(100))?`로 애플리케이션 전용 저장소를 연결한다. 처음 접근할 때 연결하고 GET과 SET의 대기 시간을 각각 제한한다. 시간 초과나 연결 실패, 읽을 수 없는 응답은 적중으로 취급하지 않는다. 세대와 접근 권한을 확인하는 DB 자체가 실패하면 오류를 반환한다. `ctx.snapshot_with(&deadline)`으로 연 조회는 캐시 GET·계산·SET에도 같은 취소 신호와 남은 기한을 적용한다. 스냅샷을 보유하는 동안의 캐시 대기도 서비스의 응답 기한에 맞춘다.

키는 해시하지만 값은 JSON이다. 신뢰하는 서버에만 접근을 허용하고, 원격 연결에는 `rediss://`를 사용한다. URL은 환경 설정에서 읽고 로그에 넣지 않는다. TLS 사용 시 프로세스에서 이미 선택한 rustls 공급자가 있으면 유지한다. 선택하지 않은 앱에서는 AWS-LC를 초기화한다.

[격리 검사](../crates/nuages/tests/storage/cache.rs)는 명령·계정·언어 구분, 회원 역할 변경과 탈퇴, 캐시 장애, 커밋·롤백을 확인한다. 서버 DB는 `./db verify pg mysql --cache`로 선택한다. Redis 호환 저장소는 폐기 가능한 로컬 서버의 `NUAGES_TEST_REDIS_URL`을 지정한 뒤 `cargo test --locked -p nuages --features redis --test storage -- --ignored --exact cache::isolated_redis`로 확인한다. 테스트는 매번 다른 이름을 쓰고 서버 전체를 초기화하지 않는다.
