# ORM·마이그레이션 검수표

[개발 순서](ROADMAP.md#orm과-마이그레이션) · [연구 기준](RESEARCH.md#queryset-공통화-전-조사) · [공통화 결정](DECISIONS.md#조회와-저장의-공통-규칙) · [책임 분리](ARCHITECTURE.md#조건부터-실행까지)

[기준 커밋](https://github.com/progresshans/nuages/tree/b5d96130b895065a869b20a1446cc77c18776cb4)의 검토 항목 34개를 원래 식별자로 추적한다. Q34는 읽기와 함께 검토한다. 오른쪽 열은 관련 구현과 관찰할 경로다. 각 항목은 변경으로부터 지킬 의미이며, 이 문서가 있다는 사실로 구현·실행 완료를 판정하지 않는다. [검증 분담](DELIVERY.md#orm-변경을-검증하는-방법)에 따라 달라진 부분을 선택한다.

## 결과 타입과 조건

| 번호 | 항목 | 유지할 동작과 완료 조건 | 적용과 확인 |
| --- | --- | --- | --- |
| Q01 | 결과를 실제로 소비하는 코드 | projection! 결과를 Vec·Page·CursorPage에서 옮기고 변환할 때 명시 타입과 동일하게 빌드된다 | [소비 코드 생성](../crates/nuages-derive/src/shorthand.rs) · Supply |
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
| Q11 | 정렬 | order_by 교체, then_by 추가, clear_ordering 후 수신 경로의 기본값으로 복귀. 동점·NULL·문자열 정렬은 DB별 확인 | [정렬](../crates/nuages/src/data/selectors.rs) · 세 DB |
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
