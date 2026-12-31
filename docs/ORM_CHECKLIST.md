# ORM·마이그레이션 검수표

[공개 QuerySet 사용 예](QUERYSET.md) · [진행 단계](ROADMAP.md#지금) · [이전 안내](UPGRADING.md)

[개발 순서](ROADMAP.md#orm과-마이그레이션) · [연구 기준](RESEARCH.md#queryset-공통화-전-조사) · [공통화 결정](DECISIONS.md#조회와-저장의-공통-규칙) · [책임 분리](ARCHITECTURE.md#조건부터-실행까지)

[기준 커밋](https://github.com/progresshans/nuages/tree/b5d96130b895065a869b20a1446cc77c18776cb4)의 검토 항목 34개를 원래 식별자로 추적한다. Q34는 읽기와 함께 검토한다. 오른쪽 열은 구현과 관찰 경로다. [검증 결과](#검증-결과)에서 이번에 실행한 범위를 확인한다. 각 항목은 변경으로부터 지킬 의미이며, 이 문서가 있다는 사실로 구현·실행 완료를 판정하지 않는다. [검증 분담](DELIVERY.md#orm-변경을-검증하는-방법)에 따라 달라진 부분을 선택한다.

## 결과 타입과 조건

| 번호 | 항목 | 유지할 동작과 완료 조건 | 적용과 확인 |
| --- | --- | --- | --- |
| Q01 | 결과를 실제로 소비하는 코드 | `projection!` 결과를 Vec·Page·CursorPage에서 옮기고 변환할 때 명시 타입과 동일하게 빌드된다 | [소비 코드 생성](../crates/nuages-derive/src/shorthand.rs) · Supply |
| Q02 | 결과 타입 접근성 | 비공개 래퍼는 공개 타입으로 새지 않으며 다른 크레이트와 별칭·nullable·UUID와 관계 선택이 작동한다 | [고정 결과](../crates/nuages/src/data/named.rs) · 외부 모델 |
| Q03 | 이름 충돌 | 기본 count가 가려지면 확장 선언에서 원인과 대체 이름을 설명한다. 새 이름을 추가할 때 기존 사용자 정의 이름도 확인한다 | [확장 선언](../crates/nuages-derive/src/queryset.rs) · Shop |
| Q04 | 사용자 조회의 입력과 반환 | 기존 쿼리·조건·정렬·권한을 보존한다. 새 쿼리 생성과 실행을 순수 조건 확장 안에서 분리한다 | [사용자 조건](../crates/nuages/src/data/scope.rs) · Orchard |
| Q05 | 클로저와 명시 조건 | 모델 시작과 체인 호출의 문법 및 진단을 일관되게 한다. 모델 상수와 cols()도 유지한다 | [열 조건](../crates/nuages/src/data/selectors.rs) · Books |

## 읽기와 등록

| 번호 | 항목 | 유지할 동작과 완료 조건 | 적용과 확인 |
| --- | --- | --- | --- |
| Q06 | 무상태 계획 | 조건 생성 시 SQL 0회. 같은 계획을 반복해도 이전 실행 결과와 권한을 암묵적으로 공유하지 않는다 | [현재 앱](../crates/nuages/src/data/current.rs) · SQLite |
| Q07 | 소유와 분기 | refine 후 원본 조건·정렬·조직·부모 범위가 유지된다. 재사용을 위해 연결을 복제하지 않는다 | [조건 분기](../crates/nuages/src/data/query.rs) · Books |
| Q08 | 단건 | 없음·1건·2건 이상을 구별한다. 키 조회도 기존 필터를 보존하고 one 중복이면 자식 조회를 생략한다 | [단건과 개수](../crates/nuages/src/data/execute.rs) · SQLite |
| Q09 | 키 묶음 | 입력 순서·중복 유지. 누락과 비공개 행 모두 None. 빈 목록과 바인드 제한 경계도 확인한다 | [복수 키](../crates/nuages/src/resource/report.rs) · Supply |
| Q10 | 결과 변환과 NULL | 원시 DB NULL·필드 누락·부모에 없는 관계·보이지 않는 자식의 표현을 구별한다 | [필드 선택](../crates/nuages/src/resource/report/typed.rs) · Agenda |
| Q11 | 정렬 | order_by 교체, 튜플 동점 기준, clear_ordering 후 수신 경로의 기본값으로 복귀. 동점·NULL·문자열 정렬은 DB별 확인 | [정렬](../crates/nuages/src/data/selectors.rs) · 세 DB |
| Q12 | 번호와 범위 | page(0)·size 0 거절. 다음 페이지 한 행과 선택 범위 구분. limit(0), 대체 limit/offset, 권한별 상한 확인 | [범위](../crates/nuages/src/data/rows.rs) · SQLite |
| Q13 | 커서 | 키·필터·주체·조직·등록·정렬 변경과 호환성 검사. 동적 키를 보장할 수 없으면 거절한다 | [커서](../crates/nuages/src/resource/report/cursor.rs) · 세 DB |
| Q14 | 필드 가림 | 닉네임·필터·정렬·집계·내보내기·관계 키가 모두 같은 공개 범위를 따른다 | [열 접근](../crates/nuages/src/resource/mask.rs) · Board |
| Q15 | 임의 행 정책 | SQL 조건과 결과를 대조한다. SQL로 판단 못 하는 조건은 원래의 Rust 검사를 보존한다 | [권한별 검색](../crates/nuages/tests/storage/listing/profile.rs) · 세 DB |
| Q16 | 관리자와 리소스 등록 | 같은 모델의 다중 리소스를 구분한다. 직접 조회가 제한될 때 진단과 권한 있는 대체 경로를 제공한다 | [등록 전환](../examples/board/tests/flows/policy.rs) · Board |
| Q34 | NULL·부정·정렬 | SQL의 NOT과 일치 집합 제외를 구분한다. NULL 및 동점 순서, 범위별 일치와 커서 누락을 함께 검사한다. | [NULL과 조건](../crates/nuages/tests/storage/comparisons.rs) · 세 DB |

## 관계·집계와 스트리밍

| 번호 | 항목 | 유지할 동작과 완료 조건 | 적용과 확인 |
| --- | --- | --- | --- |
| Q17 | 단일 참조와 역참조 | 보이는 부모의 수와 순서를 유지한다. 숨긴 자식·NULL·조직·별칭·여러 외래키를 구별한다 | [관계 결과](../crates/nuages/src/resource/nested.rs) · Books |
| Q18 | 컬렉션과 다대다 | 부모 범위와 다음 페이지 판정 후 자식 키를 묶는다. 중간 모델의 업무 필드·삭제 권한·감사를 보존한다 | [관계 페이지](../crates/nuages/src/data/query/relations/eager.rs) · Shop |
| Q19 | 독립 집계 | 2명·3건의 합계가 2명·4000 최소 단위다. 같은 가격과 비공개 행 및 빈 관계를 함께 검증한다 | [독립 집계](../crates/nuages/tests/storage/reports.rs) · Agenda |
| Q20 | 식과 집합 | 필터·서브쿼리·distinct·union·difference·intersection 결과 단위별로 정렬·계수·범위를 보존한다 | [집합](../crates/nuages/src/data/query/relations/output/sets.rs) · 세 DB |
| Q21 | 그룹과 순위 | 집계 전 필터와 HAVING, 동점, 상위 그룹, 페이지를 넘는 파티션의 누적합과 행 번호를 확인한다 | [순위](../crates/nuages/src/data/query/window/frames.rs) · Shop |
| Q22 | 스트리밍 | 메모리와 장기 연결 사용량을 함께 측정한다. 중단한 트랜잭션의 재사용·커밋 거절과 새 스냅샷 성공 확인 | [대량 읽기](ORM_PERFORMANCE.md#대량-조회와-최대-메모리) · Supply |

## 저장과 이력

| 번호 | 항목 | 유지할 동작과 완료 조건 | 적용과 확인 |
| --- | --- | --- | --- |
| Q23 | 단건 생성·갱신 | 고유 키 기본값과 기존 값, 동시 생성, 복합 고유 키, 활성 조직을 확인한다 | [고유 키](../crates/nuages/tests/storage/query_flow/unique.rs) · 세 DB |
| Q24 | 일괄 변경 | 중복 키, 필터 밖의 행, 오래된 버전, 부분 실패 후 전부 복구, 최신 버전 성공을 대조한다 | [대량 변경](../crates/nuages/src/data/transaction/batch.rs) · Supply |
| Q25 | 쓰기 보호 | 범위가 있는 읽기를 UPDATE·DELETE·잠금 대상으로 변환하지 않는다. 읽기 전용 스냅샷은 쓰기를 거절한다 | [읽기 제한](../crates/nuages/src/data/rows.rs) · SQLite |
| Q26 | 트랜잭션 수명 | 저장점 취소·바깥 커밋·확정 후 콜백 순서를 확인한다. 미확정 커밋과 재시도 가능 실패를 구분한다 | [저장점](../crates/nuages/src/data/transaction/savepoint.rs) · Shop |
| Q27 | 서버별 충돌 | MySQL 여러 고유 제약과 PostgreSQL 키 지정, 오류 복구와 충돌률별 SQL 수를 확인한다 | [충돌 처리](../crates/nuages/src/data/transaction/unique.rs) · PostgreSQL과 MySQL |
| Q28 | 상태와 초안 | nullable·인덱스 자동 생성, 필수 값·이름·길이 변경 검토 방향, 기존 키와 값 및 이력 지문 보존 | [상태 비교](../crates/nuages/src/data/migration/schema.rs) · Shop |
| Q29 | 과거 모델 | 과거 필드명·표현·관계 및 현재 모델의 계산과 정책을 분리한다. 직접 SQL과 NativeRead는 별도로 검토한다 | [시점 모델](../crates/nuages/src/data/migration/historical.rs) · Books |
| Q30 | 브랜치와 재개 | 앱 간 선행 관계와 분기·병합·압축, 중단 위치부터 재개, 서버별 DDL 잠금과 부분 완료를 구분한다 | [기존 DB](RECOVERY.md) · Orchard |

## 진단과 소비 앱

| 번호 | 항목 | 유지할 동작과 완료 조건 | 적용과 확인 |
| --- | --- | --- | --- |
| Q31 | 비용과 계획 | 문장 수·수신 행·영향 행·계획·RSS·바인드 수를 구분한다. 사용자 값이나 자격 정보를 출력하지 않는다 | [SQL 통계](../crates/nuages/src/data/measurement.rs) · 필요할 때 실측 |
| Q32 | 다른 소비 경로 | 관리자·일반 HTML·JSON·작업 큐·운영 명령에서 원래의 사용자와 감사 범위를 대조한다 | [독립 앱](FIRST_APP.md) · Lantern과 Board |
| Q33 | 베타 공개 기준 | 공개 경로의 추가·삭제·시그니처·매크로 명명 충돌과 실제 컴파일을 점검한다. 기능별 PR에 전체 행렬을 반복하지 않는다 | [외부 설치](PACKAGING.md) · 개발판 |

## 검증 결과

### 공개 QuerySet에 맞춘 검수

[후보와 설치 검사](RELEASE.md#queryset-공개-api-통합-검사)에서 실행한 범위와 이전 측정 결과를 구분한다. 기존 표의 건수를 현재 통과 수에 더하지 않는다.

| 항목 | 변경한 경로와 확인할 결과 |
| --- | --- |
| Q01~05 | [모델·카드의 시작 메서드](../crates/nuages/tests/storage/query_flow/current.rs), [독립 앱의 사용자 정의 조회](../dev/lantern/src/models.rs). 이름 충돌은 선언 위치를 보고하고 권한 조회에서 원래 조건을 유지한다. |
| Q06~16·Q34 | [열·튜플 단건](../crates/nuages/tests/storage/reports/resource/values.rs), [결과 접근](../crates/nuages/tests/storage/relations/named/cardinality.rs), [조건·범위](../crates/nuages/tests/storage/query_flow/bounds.rs). 가린 키, 누락 행, NULL, 중복, 정렬과 커서 방향을 구별한다. |
| Q17~22 | [관계 경로](../crates/nuages/tests/storage/relations/paths.rs), [자식 조건·제한](../crates/nuages/tests/storage/relations/loaded/queries.rs), [지연 조회](../crates/nuages/tests/storage/relations/deferred.rs), [독립 집계](../crates/nuages/tests/storage/relations/annotations.rs)와 [실제 구매자 순위](../examples/shop/src/approval.rs). 컬렉션 수가 부모나 형제의 집계를 늘리지 않는다. |
| Q23~30 | [커밋·중단 뒤 읽기](../crates/nuages/tests/storage/expr_update/deferred.rs), [주문과 영수증](../examples/shop/tests/commerce/concurrency.rs), [앱별 이력과 복구](RECOVERY.md#queryset-이전-이후-orchard-검증). 기존 데이터와 감사·권한 경계를 대조한다. |
| Q31~33 | [관계 비용 측정](../crates/nuages/tests/storage/peer_cost.rs)과 [설치 후 실행](../dev/standalone.py). 실제 결과를 소비해 확인하고, 수동 검사는 기능별 PR에서 반복하지 않는다. |

### 앞선 ORM·마이그레이션 검수 기록

[통합한 소스와 실행 기록](RELEASE.md#orm과-마이그레이션-통합-검사) · [앱별 비용](ORM_PERFORMANCE.md#권한-조회와-묶음-쓰기-실측) · [호출식과 빌드](RESEARCH.md#조회와-변경-초안의-재검증) · [결과표 내려받기](reference/orm-checks.csv)

다음은 해당 커밋에서 확인한 동작이다. 세 DB는 SQLite와 PostgreSQL, MySQL을 가리킨다. 실제 서버를 쓰는 동작과 로컬 데이터·컴파일·진단만으로 확인한 항목을 구분했다. 각 PR은 관련 변경으로 가는 입구다. PR별 경량 검사에서 모든 DB를 실행했다는 의미는 아니다.

| 번호 | 관측 대상 | 결과 | 변경 |
| --- | --- | --- | --- |
| Q01 | 외부 Rust 앱 | [추론형·명시형 바이너리 빌드와 실행, 소유한 결과 변환](reference/orm-consumer-codegen.csv) | [#527](https://github.com/progresshans/nuages/pull/527) |
| Q02 | 외부 크레이트와 SQLite | [UUID·옵션·별칭·사용자 타입을 소비하고 비공개 래퍼와 열의 노출은 거절](../crates/nuages/tests/storage/resource_reads/columns.rs) | [#527](https://github.com/progresshans/nuages/pull/527) |
| Q03 | 외부 Rust 앱 | [예약한 63개 이름은 선언 위치에서 실패하고 다른 이름의 확장은 사용 가능](../crates/nuages-derive/src/queryset.rs) | [#520](https://github.com/progresshans/nuages/pull/520) |
| Q04 | 외부 앱과 워크스페이스 | [기존 조건을 이어받는 메서드는 사용 가능하고 새 원본 조회 반환, 비동기 함수, 부적합한 반환형은 거절](../crates/nuages/src/data/scope.rs) | [#520](https://github.com/progresshans/nuages/pull/520) |
| Q05 | 외부 앱과 Shop | [시작·체인의 filter와 exclude, 기존 열 상수와 명명한 조건을 함께 사용](../examples/shop/src/orders.rs) | [#521](https://github.com/progresshans/nuages/pull/521) |
| Q06 | 독립 SQLite | [조건 생성 SQL 0회, 같은 조회가 새 행을 반영해 5건에서 6건으로 변경](reference/orm-baseline-observations.csv) | [#523](https://github.com/progresshans/nuages/pull/523) |
| Q07 | 기본 조회와 명명한 보고서 | [분기 후 원래 필터·정렬과 권한 유지, 명시한 트랜잭션의 변경을 보고서에 반영](../crates/nuages/tests/storage/reports/resource.rs) | [#531](https://github.com/progresshans/nuages/pull/531) |
| Q08 | SQLite | [0·1·복수 결과를 구분하고 두 부모가 일치하면 자식 확장 없이 중복 오류](../crates/nuages/tests/storage/resource_reads/first.rs) | [#523](https://github.com/progresshans/nuages/pull/523) |
| Q09 | Supply와 세 DB | [반복 스캔과 누락 위치 보존, 빈 요청과 바인드 경계, 행별 키 비공개 처리](../examples/supply/src/stock_check.rs) | [#523](https://github.com/progresshans/nuages/pull/523) |
| Q10 | 독립 앱과 SQLite | [누락된 열, 대상이 보이지 않는 null, 필드만 null인 객체를 구분](../crates/nuages/tests/storage/resource_reads/leaf.rs) | [#524](https://github.com/progresshans/nuages/pull/524) |
| Q11 | 세 DB | [등록 전후 같은 동점 순서, 정렬 교체·추가·초기화와 NULL 위치 확인](../crates/nuages/tests/storage/query_flow/bounds.rs) | [#532](https://github.com/progresshans/nuages/pull/532) |
| Q12 | Board와 SQLite | [작은 페이지와 기본 페이지, 크기 0·초과 오류, 가림 후 정확한 범위와 추가 수신 구분](../crates/nuages/tests/storage/resource_reads/leaf.rs) | [#538](https://github.com/progresshans/nuages/pull/538) |
| Q13 | 세 DB와 SQLite 목록 | [다른 사용자·조직·등록·필터·정렬의 토큰 거절, 키 노출을 보장할 수 없는 커서 차단](../crates/nuages/tests/storage/organization_routes.rs) | [#532](https://github.com/progresshans/nuages/pull/532) |
| Q14 | Board와 Supply | [별칭·중첩 조건·집계·출력에 가린 열을 사용하지 않고 등록별 노출 구분](../examples/board/tests/flows/reuse.rs) | [#535](https://github.com/progresshans/nuages/pull/535) |
| Q15 | 세 DB 수동 부하 | [200페이지에서 행 함수와 SQL 조건의 같은 결과를 확인하고 수신 행·판정 횟수를 따로 측정](../crates/nuages/tests/storage/listing/profile.rs) | [#534](https://github.com/progresshans/nuages/pull/534) |
| Q16 | Board | [직접 조회와 잘못된 정책 타입을 거절하고 resource_for와 선택 가능한 등록 이름 안내](../crates/nuages/src/app/access.rs) | [#535](https://github.com/progresshans/nuages/pull/535) |
| Q17 | Books·Lantern과 세 DB | [단일 참조와 역참조, 서로 다른 외래키, 키가 비었을 때와 숨은 대상이 있을 때의 권한 대조](../crates/nuages/tests/storage/relations/eager.rs) | [#524](https://github.com/progresshans/nuages/pull/524) · [#541](https://github.com/progresshans/nuages/pull/541) |
| Q18 | Shop과 세 DB | [페이지에 남은 키로 항목을 묶고 기존 연결을 재사용, 중간 모델을 거치는 쓰기 경계 보존](../examples/shop/src/spending.rs) | [#528](https://github.com/progresshans/nuages/pull/528) |
| Q19 | 세 DB | [같은 금액을 두 번 포함한 세 항목의 합계 40.00과 참석 2건을 독립 계산](../crates/nuages/tests/storage/reports/aggregates.rs) | [#531](https://github.com/progresshans/nuages/pull/531) |
| Q20 | 세 DB | [NULL이 있는 집합의 제한·계수·존재 여부와 필터가 있는 서브쿼리 검증](../crates/nuages/tests/storage/seek/projected/sets.rs) | [#531](https://github.com/progresshans/nuages/pull/531) |
| Q21 | Shop과 세 DB | [순위가 같은 값·페이지를 넘긴 누적합·범위·필터와 다음 페이지의 관련 항목 확인](../crates/nuages/tests/storage/reports/windows.rs) | [#528](https://github.com/progresshans/nuages/pull/528) |
| Q22 | 취소는 세 DB, 메모리는 SQLite | [방문 중단 후 재사용·커밋 거절과 새 스냅샷, Agenda·Supply의 RSS와 스냅샷 유지 시간](../crates/nuages/tests/storage/deadlines.rs) | [#537](https://github.com/progresshans/nuages/pull/537) |
| Q23 | Shop과 세 DB | [동시 생성, 기본값과 기존 값, 복합 고유 조건, 조직 및 다른 키 충돌 확인](../crates/nuages/tests/storage/query_flow/unique.rs) | [#525](https://github.com/progresshans/nuages/pull/525) |
| Q24 | 세 DB | [322행의 마지막 묶음에서 필터를 벗어난 키로 실패한 뒤 이전 묶음 복구와 버전 대조](../crates/nuages/tests/storage/expr_update/batch.rs) | [#536](https://github.com/progresshans/nuages/pull/536) |
| Q25 | 컴파일 대조와 세 DB | [제한한 조회를 단건·복수 수정·삭제·잠금에 쓰는 여섯 호출 거절, 스냅샷 쓰기 차단](../crates/nuages/tests/storage/snapshot.rs) | [#534](https://github.com/progresshans/nuages/pull/534) |
| Q26 | 세 DB, 커밋 결과 불명은 SQLite | [저장점 취소와 콜백, 실제 서버 교착 재시도, 커밋 결과를 모르는 경우 자동 재실행 금지](../crates/nuages/tests/storage/nested/retry.rs) | [#536](https://github.com/progresshans/nuages/pull/536) |
| Q27 | Shop과 세 DB | [기존 키 0·1·10·20건이 섞인 20행을 무시·갱신 모드로 처리하고 저장 결과와 실패 뒤 키 재사용 확인](../examples/shop/tests/commerce/workload/bulk.rs) | [#526](https://github.com/progresshans/nuages/pull/526) · [#542](https://github.com/progresshans/nuages/pull/542) |
| Q28 | Shop·CLI와 독립 SQLite | [다섯 변경·혼합 변경, 기존 물리 이름과 앱별 선행 이력 확인 및 검토 시 파일 보존](../crates/nuages/src/data/migration/draft/tests.rs) | [#533](https://github.com/progresshans/nuages/pull/533) · [#539](https://github.com/progresshans/nuages/pull/539) · [#540](https://github.com/progresshans/nuages/pull/540) |
| Q29 | Books와 세 DB | [최종 앱이 과거 열을 사용해 출판사를 분리하고 이전 문자열과 도서 여섯 건의 연결을 직접 대조](../examples/books/tests/library.rs) | [#530](https://github.com/progresshans/nuages/pull/530) |
| Q30 | Books·Supply·Orchard와 세 DB | [앱 의존성·병합·압축, 중단 후 재개와 MySQL 부분 완료, 이력 지문과 복원 데이터 대조](../crates/nuages/src/data/migration/graph/tests/installation.rs) | [#530](https://github.com/progresshans/nuages/pull/530) |
| Q31 | 세 DB와 SQLite 프로세스 | [SQL·수신·변경·전체 및 최대 바인드, 실행 계획과 RSS를 분리해 값 없이 측정](../crates/nuages/tests/storage/resource_reads/measurement.rs) | [#529](https://github.com/progresshans/nuages/pull/529) |
| Q32 | Board·Lantern·명령과 작업 | [권한 차이와 감사 롤백을 화면·JSON·운영 명령과 작업자에서 확인](../crates/nuages/tests/storage/tasks.rs) | [#535](https://github.com/progresshans/nuages/pull/535) |
| Q33 | 설치와 공개 표면 | [호출식 569개·확장 조합 64개와 공개 경로 차이 확인, 별도 설치와 코드 생성 대조](reference/orm-api-delta.csv) | [#527](https://github.com/progresshans/nuages/pull/527) |
| Q34 | 세 DB | [NOT과 일치 집합 제외를 나누고 동점·NULL을 두 순서로 커서 끝까지 순회](../crates/nuages/tests/storage/query_flow/bounds.rs) | [#532](https://github.com/progresshans/nuages/pull/532) |
