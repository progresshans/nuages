# Nuages 설계 근거와 확인 범위

## 모델과 직원 작업 비교

[이전 통합본](https://github.com/progresshans/nuages/tree/5ec4b6d1bca90019f3d3a6a5c37f771f47559d4d)과 Django 6.1.4·SQLite에서 관찰한 동작이다. [후속 계획](ROADMAP.md#지금)의 근거이며 새 코드의 실행 결과와 구분한다.

- Django 6.1은 [values와 in_bulk](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#in-bulk)를 조합한다. 단일 열, 튜플, 계산식과 참조 경로에서 키를 같이 읽고 사전으로 반환했다. 입력 3·1·3·99에서 누락된 99와 중복이 사라진다. Nuages는 위치별 결과를 유지한다. 별도 읽기 전용 SQL 실험에서 고유 키 900개와 901개가 기존 묶음 크기로 각각 1회와 2회였다. 이 값은 조회 개수이며 처리 시간이나 요청 전체 비용이 아니다.
- [일반 트랜잭션과 저장점](https://docs.djangoproject.com/en/6.1/topics/db/transactions/)은 자동 확정과 명시적 업무 경계의 참고 사례다. [비동기 제약](https://docs.djangoproject.com/en/6.1/topics/async/)은 Rust가 따를 필요가 없다. Shop에서 파일이 있는 주문은 준비된 업로드를 소비하므로 일반 주문과 재실행 조건이 다르다.
- [관리자 액션](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/actions/)에 독립 함수와 메서드를 등록해 목록 선택, 검색 전체, 기존 객체 수정 화면의 한 행, 수정 권한에 따른 노출을 확인했다. Django의 [일괄 UPDATE](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#update)는 개별 저장 훅을 생략한다. Nuages의 직원 이력과 대상 검사는 실행 방식과 무관하게 유지한다.
- [범용 모델 필드와 옵션](https://docs.djangoproject.com/en/6.1/ref/models/fields/)은 키를 포함한 일반 항목 30종, 관계 3종, 공통 옵션 19개를 대조했다. SQLite의 PositiveIntegerField 입력 검증은 2,147,483,648도 받아들였지만 PostgreSQL integer에는 저장할 수 없다. [일반 모델 저장](https://docs.djangoproject.com/en/6.1/ref/models/instances/#validating-objects) 시 모든 폼 검증이 자동 실행되지는 않는다. 날짜별 고유성 검증과 DB 제약의 동시성 보장은 다르다.
- [복합 기본 키 제약](https://docs.djangoproject.com/en/6.1/topics/composite-primary-key/)과 [PostgreSQL 확장](https://docs.djangoproject.com/en/6.1/ref/contrib/postgres/fields/)은 별도 비교 대상이다. 생성 열 추가는 [SQLite](https://www.sqlite.org/gencol.html), [PostgreSQL](https://www.postgresql.org/docs/17/ddl-generated-columns.html), [MySQL](https://dev.mysql.com/doc/refman/8.4/en/create-table-generated-columns.html)에서 지원하는 식과 변경 절차가 다르다.

### 실제 사용에서 확인한 차이

- [키 목록 조회](ORM_PERFORMANCE.md#키-목록-조회와-관리자-전체-선택)는 반환 결과의 순서·개수와 수신 행을 구분한다. 권한이 있는 조회에서 명시적인 NULL을 담은 행은 `Some(None)`, 조건에서 제외된 키는 `None`으로 반환한다.
- [직원 액션](ADMIN.md#선택한-행에-일반-함수-실행하기)은 일반 함수에 확인한 선택 집합을 제공한다. [권한에 따른 메모리 비교](ORM_PERFORMANCE.md#키-목록-조회와-관리자-전체-선택)에서 변경 권한 판정 횟수를 줄이지 않고도 미리보기의 최대 상주 메모리를 줄였다.
- DB에서 [계산하는 저장 열](MODEL_FIELDS.md#db가-계산하는-저장-열)은 같은 행의 정수 계산으로 제한한다. [고정소수점](MODEL_FIELDS.md#38자리까지의-고정소수점)은 명시한 자릿수와 부호를 보존한다. [MySQL의 정수부와 소수부 저장 크기](https://dev.mysql.com/doc/refman/8.4/en/storage-requirements.html)를 각각 계산하고 인덱스의 전체 너비를 확인한다. 기존 데이터와 엔진별 실행 근거는 [통합 검증](RELEASE.md#모델-필드와-직원-작업-통합-검증)을 따른다.

## 모델과 관리자 통합 전 대조

[9e55834e](https://github.com/progresshans/nuages/tree/9e55834ebf1d548a8741733a913b2b1659132ed0)와 Django 6.1.4의 SQLite 조회를 비교했다. [공연 자료](https://github.com/progresshans/nuages/blob/9e55834e/crates/nuages/tests/storage/relations.rs#L162-L198)의 관계를 한 조직으로 단순화했다. 유효한 1·3번과 유효하지 않은 2번 입장권이 있을 때 Django에서 두 조건을 한 filter에 주면 0건, 두 호출로 나누면 같은 공연 2건, distinct 후 1건이다. Nuages의 두 독립 EXISTS는 1건, any는 0건이었다. [다중 관계](https://docs.djangoproject.com/en/6.1/topics/db/queries/#spanning-multi-valued-relationships)의 조건 경계를 따르고 부모 중복은 피한다. 발표자 이름의 NULL에는 미지정 발표자도 포함한다.

입장권과 발표자가 각각 세 건인 공연에서 [복수 집계](https://docs.djangoproject.com/en/6.1/topics/db/aggregation/#combining-multiple-aggregations)를 단순 JOIN하면 건수와 합계는 9·9·18, 두 Count만 distinct로 바꾸면 3·3·18이었다. 합계까지 독립 계산한 결과 3·3·6을 유지한다. [alias](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#alias)는 필터·정렬·출력 표현을 공유하는 기준이다. 물리적인 실행 횟수는 계획에서 확인한다.

Django의 [기본 관리자 등록](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/#modeladmin-objects) 전후 기본 조회 SQL이 같았다. [모델 권한](https://docs.djangoproject.com/en/6.1/topics/auth/default/#default-permissions)은 애플리케이션에서도 쓰고 [LogEntry](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/#logentry-objects)는 관리자 변경을 기록한다. Nuages의 기존 보호 리소스는 등록 시 직접 조회 가능 여부까지 바꾼다. 이 차이가 B·D의 분리 근거다.

A–D를 시작할 때 남아 있던 직접 QuerySet 생성은 Shop 승인 5·주문 2, Agenda 강연 5·초대 1곳이었다. [시작 소스](https://github.com/progresshans/nuages/tree/9e55834ebf1d548a8741733a913b2b1659132ed0)와 [소비 앱 이전 후](https://github.com/progresshans/nuages/tree/c409e925af6df8948861e63558e5fcd60c4565dc)에 같은 파일 규칙으로 다시 비교했다.

| 범위 | 이전 | 이후 |
|---|---:|---:|
| 여섯 앱과 모듈의 `examples/*/src/` 아래 Rust 소스 | 53개 | 56개 |
| 해당 소스에서 직접 `QuerySet::new`를 사용한 줄, 타입을 지정한 호출 포함 | 13곳 | 0곳 |
| 해당 소스에서 JSON 객체의 `"properties"`를 직접 적은 줄 | 15곳 | 2곳 |
| 추가 실행 예제와 최상위 Rust 파일까지 포함한 수동 `"properties"` | 18곳 | 5곳 |

테스트 디렉터리는 제외했다. 남은 두 위치는 [Desk Kit 읽음 영수증](../examples/desk-kit/src/acknowledgment.rs)의 요청·응답 계약이다. 모듈은 `dto` 기능 없이도 같은 버전과 시각 표현을 사용한다. 실행 예제에 남은 세 위치는 [Books의 세션 선호 설정](../examples/books/examples/preferences/app.rs)이다. 선언 위치의 개수는 실행 SQL 수나 전체 앱의 코드 감소율을 뜻하지 않는다.

[Supply의 부족 재고 내보내기](../examples/supply/src/inventory.rs)는 반복하던 조회 조건과 열 선택을 `view.objects().low_stock_lines()`에 모았다. [Board의 토론 요약](../examples/board/examples/discussion/tags.rs)은 이름 있는 중간 결과를 사용하면서 소스가 늘었다. 부모와 각각의 미리보기, 전체 건수의 구분 및 가려진 열의 생략을 유지한다. [Lantern](../dev/lantern/src/lib.rs)은 최상위 함수의 길이를 그대로 두고 직원 화면 설정을 분리했다.

[현재 제품 범위](ROADMAP.md#지금) · [리팩토링 결정](DECISIONS.md#전면-리팩토링의-제품-결정) · [비밀번호 방식 비교](#비밀번호-저장-방식을-고른-근거) · [P66 이전의 비교](#p58-이후-조회와-변경을-직접-비교한-결과)

## ORM 공개 API의 추가 비교

2026-12-30에 Q01~34 통합 후의 외부 호출 기록을 다시 분류했다. 똑같은 50개 조회식이 일반 조회·요청·명령·제네릭 권한 소스 모두에서 컴파일되는 수는 17→25, 결과 구조체를 선택한 뒤에는 15→17이었다. 관계 조합은 단일 참조와 평면 투영, 별도 로딩 방식의 제약이 다르다. 고정된 거절 항목과 잘못된 인자도 포함하므로 기능 지원율로 환산하지 않는다.

Django 6.1.4와 SQLite의 외부 동작을 비교했다. 데이터·오류 모양을 맞춘 기본 38개 중 36개, 집계·집합·윈도 13개와 다섯 가지 단일 모델 변경의 최종 결과가 같았다. 연속 슬라이스와 limit·offset의 재설정은 다르다. 서로 다른 카테고리의 상품 20개에서 카테고리와 서가까지 순회하면 Django 지연 읽기는 41회, FETCH_PEERS는 3회, 지정한 select_related는 1회였다. 다대다의 조건 검색과 실제 목록 읽기는 별도 문제다. [다중 관계의 같은 행 조건](https://docs.djangoproject.com/en/6.1/topics/db/queries/#spanning-multi-valued-relationships), [독립 집계](https://docs.djangoproject.com/en/6.1/topics/db/aggregation/#combining-multiple-aggregations)와 [관계 전략 실측](ORM_PERFORMANCE.md)을 기준으로 [새 설계](QUERYSET.md)를 검토한다.

단계별 비교는 해당 소스와 실험 조건에서 확인한 기록이다. 번호가 붙은 1~8절은 구현 전 연구다. 별도 예제와 과거 실험 조합을 일상 CI에서 반복하지 않는다.

## 조회와 변경 초안의 재검증

[기준 실험](#queryset-공통화-전-조사)의 조건으로 [통합한 소스](https://github.com/progresshans/nuages/tree/e4d01029edde83111df147d4a00024ef5b67fe19)를 다시 확인했다. 앱은 저장소의 Cargo 작업 공간 밖에 두고 SQLite·HTML에 DTO와 CSV를 켰다. Rust 1.100.1, macOS Apple Silicon, `verify` 프로필에서 확인한 결과다. 다른 환경은 [통합 검사](RELEASE.md#orm과-마이그레이션-통합-검사)에 구분했다.

| 대조한 동작 | 결과와 해석 |
| --- | --- |
| 같은 [호출식 569개](reference/orm-baseline-calls.csv) | 컴파일 가능 282→313개. [새로 가능해진 31개](reference/orm-changed-calls.csv)는 조건·제외 9개, 단건·복수 키 10개, 권한 범위 9개, 저장·보고서 3개다. 기존 성공이 거절로 바뀐 호출은 없었다. 나머지 256개에는 잘못된 인자와 쓰기 금지 확인이 섞여 있다. |
| 공개 타입과 메서드 | 같은 범위의 문서에서 타입 등 진입점은 208→213개, 구현·트레이트별 멤버는 2,111→2,179개다. [경로·멤버·종류로 합친 차이](reference/orm-api-delta.csv)는 추가 58개, 서명이 달라진 묶음 23개, 사라진 묶음 0개다. 23개는 권한 페이지 인자의 확장이다. 동일 이름의 구현과 제네릭 타입 자체의 모양까지 호환성을 보증하는 수치로 쓰지 않는다. |
| [코드 생성](reference/orm-consumer-codegen.csv) | 추론 타입으로 소유한 벡터와 페이지를 소비하는 대조군 24개에서 오브젝트 파일을 생성했다. 기존 오류 세 건은 소비 코드의 최적화 수준을 3으로 바꿔도 통과했다. 같은 필드를 사용한 수동 구조체와 추론형 페이지의 JSON 응답 명세도 일치했다. 의존성 전체의 최적화 빌드 성능 측정은 포함하지 않는다. |
| 확장과 비공개 타입 | 이름 관련 조합 64개 중 6개는 정상 사용, 51개는 예약 이름, 7개는 반환값·형식 오류로 판정됐다. 별도로 63개 예약 이름과 `new` 등 허용 이름도 대조했다. 별도 모델 크레이트의 공개 별칭을 소비했고 비공개 열과 래퍼를 노출하는 예는 컴파일이 거절됐다. |
| [독립 소비 프로그램의 187개 관측](reference/orm-baseline-observations.csv) | 기존 6개 프로그램의 결과·의도한 오류 57건·수집한 문장과 행 수가 전부 같았다. NULL 허용 열, 인덱스, 이름 변경, 길이 확대, 필수 값 채우기의 기존 ID와 최초 이력도 비교했다. |
| 새 경로를 함께 사용한 외부 앱 | 총 15개 바이너리를 만들고 실행했다. 이 중 신규 앱은 저장 전용 모델에서 고유 키로 저장하고, 같은 DB에 권한 리소스를 등록했다. 추가 DDL 0건, 직접 읽기 거절 시 SQL 0회였다. 반복·누락·비공개 키를 섞은 5개 위치를 동적·고정 결과 각각 SQL 1회와 수신 2행으로 처리했다. 고정 결과에서 숨긴 가격을 요구하면 SQL 전에 거절했다. |

검사 매트릭스에서 `offset(1).all()`이 컴파일되더라도 권한 리소스의 명시적인 최대 행 수가 없으면 실행을 거절한다. 반대로 원래 성공한 식을 보존했다는 관측이 모든 확장 선언의 호환성을 의미하지 않는다. 기존 메서드를 가리는 이름은 의도적으로 선언 단계에서 거절한다. [이전 방법](UPGRADING.md#orm과-마이그레이션-변경-적용하기)

## QuerySet 공통화 전 조사

**2026-12-29**. [b5d96130](https://github.com/progresshans/nuages/tree/b5d96130b895065a869b20a1446cc77c18776cb4)과 Django 6.1.4를 대조했다. 아래 수치와 실패는 이 기준의 관측이다. [채택한 규칙](DECISIONS.md#조회와-저장의-공통-규칙), [진행 상태](ROADMAP.md#orm과-마이그레이션), [검수 항목](ORM_CHECKLIST.md)에서 변경 이후를 구별한다.

### 외부 앱에서 발견한 차이

추적 Rust 파일 678개를 구문 분석하고, 기본 SQLite·HTML에 DTO와 CSV를 켠 Rust 문서의 데이터 모듈과 관련 진입점 208개에서 소스가 연결된 멤버 2,111개를 분류했다. 트레이트 구현과 역참조로 보이는 같은 호출을 포함한다. [호출 실험 569개](reference/orm-baseline-calls.csv) 중 282개는 타입 검사를 통과하고 287개는 거절됐다. 다른 인자 수와 의도한 금지 조합이 섞여 있어 지원 비율을 의미하지 않는다. [여섯 소비 프로그램의 격리 SQLite 결과](reference/orm-baseline-observations.csv)는 값과 상태 130건, 예상된 오류와 거절 57건이다. SQL 미측정 칸은 비워 뒀다.

- **코드 생성**. Rust 1.100.1에서 타입을 추론하는 `projection!`의 일부 결과를 `into_iter().map(...).collect()` 또는 `Page::map`, `Page::try_map`, `CursorPage::map`으로 변환하면 타입 검사 이후 코드 생성에서 `fmt::Pointer` 재귀 한도 오류가 발생했다. [명시적 FromQuery와 대조](reference/orm-baseline-result-codegen.csv)했다. Nuages 없는 Rust 대조군에서도 마지막 필드에 출력 연관 타입을 통해 간접적으로 타입을 전달하는 형태로 재현했다. 구체 타입의 무조건 노출은 외부 모델의 비공개 래퍼와 충돌하므로 함께 검사한다. [Cargo의 검사 범위](https://doc.rust-lang.org/cargo/commands/cargo-check.html)
- **이름**. `#[queryset]`의 사용자 메서드 `count(self) -> Self`가 기존 건수 조회를 가려 모델·기본 조회·권한 조회 호출의 `await`가 깨졌다. 64개 선언·호출 대조군으로 동작을 확인했다. [기존 사용자 선언 6곳](reference/orm-baseline-extensions.csv)은 조사한 기본 이름과 충돌하지 않았다. [Rust 메서드 탐색 순서](https://doc.rust-lang.org/reference/expressions/method-call-expr.html)
- **조회 형태**. `QueryScope`의 조건·정렬과 이름 있는 조회는 이미 공유한다. `one`은 고정 결과로 선택한 뒤, `get_many`는 권한이 있는 동적 결과에서 제공됐다. 고정 열 선택 뒤의 집계와 임의 열 가림은 구분한다. `limit`이 붙은 읽기를 쓰기와 잠금 입력으로 다시 쓰지 못하는 규칙을 보존한다.
- **등록 전환**. 원래의 데이터와 이력은 그대로인데 보호 리소스를 붙인 뒤 저장 전용 조회가 SQL 전에 거절됐다. 같은 모델의 두 등록에서 5건과 3건을 읽었다. 등록 이름을 임의로 추측하거나 전역 캐시를 공유할 수 없다. `get_many`는 누락 위치와 중복을 유지한다. Django의 `in_bulk`는 존재하는 키만 매핑한다.
- **NULL**. 같은 SQLite에서 `NULL, 1, 5, 5, 7, NULL` 중 Django의 `exclude(points=5)`는 4행, Nuages의 `!eq(Some(5))`는 2행을 반환했다. Nuages의 오름차순과 내림차순 기본은 모두 NULL을 뒤에 둔다. Django의 기본 순서는 DB를 따른다. 같은 의미로 비교하려면 NULL 순서를 명시한다. [SQL의 미정 값](https://www.postgresql.org/docs/current/functions-comparison.html) · [Django 정렬](https://docs.djangoproject.com/en/6.1/ref/models/expressions/#using-f-to-sort-null-values)
- **권한 비용**. 동일한 84행에서 SQL로 표현한 가림, 열별 함수, 전체 행 함수 모두 검색 일치 39건이었다. 건수 한 번의 수신 행은 각각 1·58·58, 검색 3페이지는 8·33·33행이었다. 전체 행 함수가 키를 가릴 수 있으면 커서를 거절했다. [이전 통합 실행](https://github.com/progresshans/nuages/actions/runs/52421588580/job/162164933387)의 200페이지에서는 같은 결과에 21행과 4,573행을 받았다. 기존 위치에서 이어 읽는 커서의 비용을 200페이지로 바로 이동하는 비용으로 해석하지 않는다.
- **관계와 집계**. Django 질문 20개와 주제의 SQL은 일반 접근 21회, 조인 1회, 미리 읽기 2회였다. Nuages의 별도 소비자는 저장 단일 참조 10건에 1회, 부모 3건과 자식 9건에 2회였다. Shop의 주문 20건 지출표는 기존 서버 비교에서 45회와 6회의 결과가 같았다. Django에서 조건을 만족하는 출석 2건과 발표 3건의 두 관계를 바로 조인하면 6명·80.00, 두 값에 DISTINCT를 적용하면 2명·20.01이었다. 같은 가격이 두 번 있어 독립 집계로 2명·40.00을 확인했다. Nuages에서도 2명·4,000 최소 단위를 확인했다. [Django 복수 집계](https://docs.djangoproject.com/en/6.1/topics/db/aggregation/#combining-multiple-aggregations)
- **저장과 이력**. 고유 키 경쟁, 저장점에서 취소한 콜백, 일괄 수정의 오래된 버전과 다른 조직의 키·커서를 확인했다. 두 행이 있는 DB에서 NULL 허용 열과 인덱스는 자동 감지, 이름 변경·길이 확대·필수 열은 명시 지시로 적용했다. 다섯 경우 모두 원래 ID, 내용과 최초 이력을 보존했다. Django는 이름 변경을 승인하고 일회성 값을 주는 조건으로 초안을 확인했다. [Django 마이그레이션 연산](https://docs.djangoproject.com/en/6.1/ref/migration-operations/)

### 비교한 설계와 채택 범위

[Django Manager](https://docs.djangoproject.com/en/6.1/topics/db/managers/)의 조건 재사용과 [Diesel](https://docs.diesel.rs/2.3.x/diesel/prelude/trait.QueryDsl.html#method.then_order_by)의 정렬 교체·추가 구분을 유지한다. [SQLAlchemy](https://docs.sqlalchemy.org/en/20/orm/queryguide/relationships.html#select-in-loading), [SeaORM](https://www.sea-ql.org/SeaORM/docs/relation/model-loader/), [EF Core](https://learn.microsoft.com/en-us/ef/core/querying/single-split-queries)의 로딩 전략은 부모 범위, 반환 행·바이트와 스냅샷을 함께 판단하는 데 참고했다. [Prisma](https://www.prisma.io/docs/orm/fundamentals/relations-and-joins)의 관계 연결과 [Drizzle](https://orm.drizzle.team/docs/select#partial-select)의 부분 선택, [Active Record](https://guides.rubyonrails.org/active_record_querying.html#strict-loading)의 불필요한 지연 로딩 진단을 대조했다. Django 외 제품은 문서 비교다. 프레임워크 간 속도 순위나 SQLx 교체 근거로 사용하지 않는다.

## 서버 수용량과 계정별 실패 정책

[실제 측정](LOAD.md#동시-로그인과-일반-api)에서 서버 입구를 공유하면 로그인과 동시에 들어온 일정 조회와 행사 등록 모두 영향을 받았다. 읽기 자리만 남겼을 때도 행사 등록은 먼저 들어온 로그인 뒤에서 기다렸다. 그래서 한 쓰기 작업이 차지할 수 있는 자리도 선택적으로 줄일 수 있게 했다. 여러 종류의 요청이 동시에 포화될 수 있으므로 배포 환경에서 로그인 성공률, 일반 조회와 다른 쓰기의 지연을 함께 확인한다.

[이전 측정](LOAD.md#로그인-수용량-변경-전후)에서 1,000명이 전부 로그인했어도 같은 속도로 로그인이 계속 들어오거나 더 큰 묶음이 들어오면 결과가 달라진다. 대기 공간은 일시적인 집중을 흡수한다. CPU와 DB의 지속 처리량이 부족할 때 대기만 늘리면 응답 지연과 메모리 사용량이 함께 증가한다. [Google SRE의 대기열 관리](https://sre.google/sre-book/addressing-cascading-failures/#queue-management)

- **서비스 진입**. 이전에는 세션을 읽고 계정을 조회한 뒤 계산 자리가 없다는 사실을 알았다. 일반 조회와 같은 DB 풀에 수천 건이 먼저 쌓일 수 있다. 미들웨어와 세션 처리 전에 진입 수를 제어하고, 일반 조회와 로그인에 필요한 자리를 실제 소비 앱에서 함께 검증한다.
- **연산 실행**. [Tokio의 blocking 작업](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)은 이미 시작하면 임의로 중지할 수 없다. 로그인 인원만큼 스레드를 만들지 않고 CPU와 메모리에 맞춘 계산 병렬도를 유지한다. 대기하던 요청을 취소하면 아직 시작하지 않은 연산에 비밀번호를 넘기지 않는다.
- **인증 정책**. [Django의 기본 인증 백엔드](https://docs.djangoproject.com/en/6.1/topics/auth/customizing/#specifying-authentication-backends)처럼 실패 기록을 앱이 선택하도록 한다. [NIST의 인증 실패 제한 지침](https://pages.nist.gov/800-63-4/sp800-63b.html#throttle)이 적용되는 서비스는 앱이나 모든 진입점을 포괄하는 외부 계층에서 보호를 구성해야 한다. 서버 전체의 수용량 설정은 개별 계정의 연속 실패를 세지 않는다.
- **비교 방법**. 기존 설정이 일부 로그인을 즉시 거절하면 로그인과 함께 실행한 조회 수까지 줄어들 수 있다. 매 회차 동일한 간격으로 공개 일정을 읽고 조용한 구간, 같은 길이의 혼합 구간, 실제 로그인과 겹친 시점을 구분한다. 로그인 성공률·지연과 함께 일반 요청 오류율, 성공한 요청의 p95·p99, 전송 일정 지연을 기록한다. 같은 수의 계정이 전부 성공하는 대조군과 기존 기본값도 나눠 본다.

## 리팩토링 후 Django와 비교한 운영 기본값과 앱 작성 비용

비교 대상은 [Django 6.1.4](https://github.com/django/django/tree/6.1.4)와 [리팩토링 직후 Nuages](https://github.com/progresshans/nuages/tree/c4bf372ee30cc1a2181d1beb3dd3bf6d10222f89)다. 아래는 당시 관측이고 이후 선택은 [제품 결정](DECISIONS.md#로그인과-앱-구성의-기본값)에 정리한다.

### 로그인 요청이 몰릴 때

[이후 실측](LOAD.md#로그인-수용량-변경-전후)은 이전·변경 기본값을 교차 실행하고 작업자 수를 맞춘 대조군과 실제 HTTP도 따로 확인했다. 로그인 수용량이 늘면서 한꺼번에 처리할 수 있는 수와 사용 CPU 시간이 함께 증가했다. 아래 수치는 변경 필요성을 처음 확인한 기준 실행이다.

- [Django ModelBackend](https://docs.djangoproject.com/en/6.1/topics/auth/customizing/#specifying-authentication-backends)는 자체 실패 횟수 제한을 제공하지 않는다. 웹 서버나 앱에서 맡을 수 있다. 배포 형식에 따라 요청이 별도로 대기하거나 거절된다. 예를 들어 [Uvicorn의 동시 요청 한도](https://uvicorn.dev/settings/#resource-limits)는 선택 옵션이다. 같은 장비에서 Django를 부하 측정한 결과는 없다.
- [Nuages 기준 실행](reference/refactor-candidate-logins.csv)의 1,000건은 서로 다른 합성 계정의 로그인 요청이 약 1.45 ms 안에 출발한 묶음이다. 기본 수용량에서 140건이 성공하고 860건이 계산 진입 전에 거절됐다. 대기 기한 초과와 DB 대여 실패는 없었다. 성공한 요청의 p95가 459 ms여도 전체 사용자의 14%만 성공했다. 500건도 136건만 성공했다.
- 작업자 4개를 유지하고 대기 1,024건과 시작 기한 300초를 함께 지정했을 때는 1,000명이 성공했다. 성공 p95는 2.88초였다. 두 변수를 동시에 바꾼 실험으로 어느 하나의 효과를 단정할 수 없다. 기본 대기 32건의 근거인 작업당 약 57 ms는 당시 PBKDF2 관측이다. 기본 Argon2id 7 MiB에서는 같은 후보의 건당 평균 계산이 약 12 ms였다. [이전 프로필 비교](LOAD.md#개발판의-로그인-비용)
- 같은 두 실행의 DB 대여 시도는 2,140회와 3,000회였다. 로그인 전 세션과 계정을 읽고, 성공 시 자격을 재확인해 쓰므로 거절률만큼 DB 부하가 줄지는 않는다. 실제 SQL 횟수와 대여 횟수는 다르다. 후속 비교에서는 정상 응답과 거절의 지연, 계산·대기, CPU와 메모리, DB 실패 및 후속 로그인까지 분리한다.
- [Tokio의 공용 blocking 풀](https://docs.rs/tokio/latest/tokio/runtime/struct.Builder.html#method.max_blocking_threads)은 기본 512개까지 스레드를 만들고 대기 작업을 별도로 제한하지 않는다. 파일과 이미지도 이 풀을 쓴다. 동시 계산을 모두 넘기면 7 MiB 작업 512개의 명목 합계만 3.5 GiB다. 실제 RSS로 관측한 수치는 아니다. [CPU 연산의 동시 실행 관리](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)를 유지한다.

### 공개 API와 실제 앱

| 개발자가 하는 일 | 잘 작동하는 부분 | 다음에 확인할 차이 |
| --- | --- | --- |
| 모델에서 화면·API·관리자 만들기 | [Lantern](#독립-앱-lantern과-django-비교)의 필드와 권한을 재사용한다. | 같은 단어로 이름·주소 세 곳을 반복한다. 루트 함수에 관계 입력과 화면 옵션까지 섞이고 [Shop의 기존 등록](https://github.com/progresshans/nuages/blob/c4bf372ee30cc1a2181d1beb3dd3bf6d10222f89/examples/shop/src/lib.rs#L14-L22)은 호출이 네 번 중첩된다. |
| 조건과 결과 조합 | 모델과 리소스가 정렬 교체와 이름 있는 조건을 공유한다. [Shop](reference/refactor-orders.csv)은 20건 지출표를 6문장으로 읽는다. | 저장용 조회와 권한 조회에서 필터·페이지·전체 읽기 조건이 다르다. 단일 참조는 권한을 보존하면서 [Django의 단일 JOIN](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#select-related)처럼 왕복을 줄일 여지가 있다. 동적 숨김과 임의 행 판정은 별도로 측정한다. |
| 모델 변경과 이전 | 앱 간 이력, 병합, 재개, MySQL 부분 실패 복구를 지원한다. | [자동 감지](DATABASES.md#자동-감지-범위)는 필수 열, 이름·타입 변경에 명시적 지시가 필요하다. [Django 연산](https://docs.djangoproject.com/en/6.1/ref/migration-operations/)을 참고해 검토 가능한 후보와 실제 잠금 영향을 먼저 보여 준다. |
| 입력·권한·감사 | 기본 CRUD를 구성할 때 별도 전송 타입이 필요 없다. | 폼·DTO·OpenAPI에서 생략, 빈 값, NULL, 금액을 같은 의미로 다룬다. 회원 소유권과 직원별 CRUD가 만나는 경우를 예제로 확인한다. 일반 서비스용 결재 규칙은 앱에 둔다. |
| 사용자 정의 화면과 API | 직원 편집·이력, 중첩 입력과 명세 생성이 가능하다. | [Django 관리자](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/)의 폼·목록 확장과 비교한다. 서버에서 지원하는 여러 경로 인자·UUID와 선택형 클라이언트의 지원 차이, 재시도 정보 손실을 줄인다. |
| 개발·운영 | 임시 SQLite 앱, 재시작, 격리 서버 검증과 이전 앱 복구 근거가 있다. | [Django의 테스트 DB](https://docs.djangoproject.com/en/6.1/topics/testing/overview/#the-test-database)처럼 서버 DB도 앱에서 쉽게 검증하고, 공용 모듈 감시와 정적 파일 수정 피드백을 개선할 여지가 있다. 장기 운영과 여러 호스트의 복구는 별도 검증이 필요하다. |

이 비교에서 Django 앱에는 실제 수신자와 알림 본문을 기록하는 전달 명령이 있다. Nuages의 기본 로컬 알림은 사건 ID·리소스·대상·동작·버전을 기록한다. 반대로 일반 회원 수정의 감사 범위와 직원의 추가 권한 적용 화면은 Nuages 쪽이 넓다. 아래의 초기 코드량과 SQL 표는 당시 구현으로 한정한다. 이후 예제를 모듈로 나눠도 이전 줄 수를 새 구현의 수치로 사용하지 않는다.

### 앱 등록을 나눈 뒤

[이전 Lantern](https://github.com/progresshans/nuages/blob/c4bf372ee30cc1a2181d1beb3dd3bf6d10222f89/dev/lantern/src/lib.rs)과 [분리한 앱](../dev/lantern/src/lib.rs)을 비교했다. `app()`은 선언부터 닫는 중괄호까지 27줄에서 6줄이 됐고 최대 들여쓰기는 공백 20개에서 8개로 줄었다. 라이브러리 전체는 104줄에서 세 파일 121줄로 늘었다. 루트에서 사이트와 설치 순서를 읽고 [문의 모듈](../dev/lantern/src/desk.rs)에서 경로와 선택기를, [모델](../dev/lantern/src/models.rs)에서 소유자·직원 권한을 고친다. 일반 API·HTML·관리자와 관계 선택은 같은 규칙을 사용한다.

[Board](../examples/board/src/lib.rs)의 `app()`도 같은 기준에서 55줄에서 6줄이 됐다. [Shop](../examples/shop/src/lib.rs)은 9줄에서 12줄이 됐지만 네 겹의 호출을 설치 순서대로 나열했다. [Agenda](../examples/agenda/src/lib.rs)에서는 기본 앱의 계정 설정을 측정에도 사용한다. 변경 전후의 물리적 줄 수는 위치를 이해하기 위한 기록이다. 이를 자동 검사의 기준이나 생산성 점수로 사용하지 않는다.

## 독립 앱 Lantern과 Django 비교

2026-12-28, 같은 Mac에서 [별도 생성한 Nuages 앱](FIRST_APP.md)과 Django 6.1.4 앱을 각각 실행했다. Nuages는 [소스](https://github.com/progresshans/nuages/tree/436ce136c91f2850478eb1b1f3b559f8fa4e6b19)의 공개 API와 새 최소 템플릿을 썼다. Django는 Python 3.13.1에서 기본 세션·인증·관리자, ModelForm과 직접 작성한 JSON 뷰를 썼다. DRF, 외부 메일, 외부 큐는 사용하지 않았다. 두 쪽 모두 별개 SQLite와 로컬 수신함을 썼다.

### 무엇을 실제로 만들었나

두 회원이 자신이 등록한 문의만 읽는다. 세션에서 소유자를 정하고 주제는 생성할 때만 고른다. 담당자는 글을 검토하고 수정 이력을 확인한다. 등록 시 영속 알림을 남긴다. 빈 제목과 CSRF 없는 요청, 타인 조회, 읽기 전용 직원의 수정과 오래된 버전의 재저장을 확인했다. JSON·회원 폼·직원 화면에서 버전 충돌은 모두 409였다. 21개의 문의를 두 페이지로 확인했고, 중단 뒤 첫 처리에서 알림 21건이 전달되고 두 번째에는 0건이었다.

- [비교 당시 Nuages 앱](https://github.com/progresshans/nuages/blob/c4bf372ee30cc1a2181d1beb3dd3bf6d10222f89/dev/lantern/src/lib.rs)은 직접 작성한 라이브러리 한 파일 104줄과 생성된 진입점 3줄이다. 초기 96줄 예시에서 담당자에게 지정한 추가·수정 권한을 모든 화면에서 유지하는 분기를 더했다. 추가 전후의 SQL 집계는 같았다. 화면은 기본 HTML이다. `topic(create_only)`와 `nested_with_picker`를 합치고, 사용자와 직원이 쓰는 같은 모델에 `scope`와 `allows`를 둔다. 저장에 쓰는 `topic_id`와 응답의 `topic`을 별도 DTO 두 개로 만들지 않았다. 알림은 `notify_on_create`를 사용한다.
- 비교 앱은 Django의 모델·폼·관리자·뷰·URL·작업자 6개 파일 341줄, 부트스트랩과 설정 56줄, HTML 39줄이다. 생성·수정 폼에 공통인 `subject`와 `body`를 각 폼에서 고른다. JSON 출력과 관리자 목록은 별도로 선택하고 공개 응답에서 작성자를 제외한다. 조건부 갱신과 영속 사건·수신함을 앱이 구현한다.
- 물리적 줄 수에는 빈 줄과 주석이 포함된다. 테스트·환경·생성 이력은 제외했다. 독립적으로 만든 두 구현에서 한쪽에 기본 화면과 알림 처리가 있고 다른 쪽에는 앱용 템플릿과 전달 명령이 있다. 이 차이를 일반적인 개발 생산성 비율로 바꿀 수 없다. Django에는 정교한 화면·관리자 설정을 확장할 여지가 있고 Nuages도 전용 화면을 추가하면 작성량이 늘어난다.

### 읽기와 쓰기의 비용

[시나리오별 수치](reference/lantern-queries.csv) · [Nuages의 요청 검사](../dev/lantern/tests/ownership.rs) · [집계 범위](../crates/nuages/src/data/measurement.rs)

| SQLite에서 실행한 작업 | Nuages 문장 수 | Django 문장 수 | 해석 |
| --- | ---: | ---: | --- |
| 회원 JSON·HTML 목록 또는 상세 | 3 | 3 | 1건·20건 동일. 목록은 다음 행 한 건을 더 요청해 다음 페이지 유무를 정한다. |
| 직원 JSON 목록 또는 상세 | 3 | 5 | 이 Django 앱은 직접 권한과 그룹 권한을 각각 읽었다. |
| 인증 준비 후 목록 데이터만 | 2 | 1 | Nuages는 접근 정책이 있는 주제를 모아서 따로 읽고 Django는 `select_related("topic")`으로 조인했다. |
| 관리자 목록, 21건 보유 | 4 | 7 | 양쪽의 전체 건수 표시와 작성자 정보가 다르다. |
| 회원 JSON 생성 | 8 | 6 | Django 원시 기록 8개에서 BEGIN·COMMIT을 제외했다. |
| 회원 JSON 수정 | 7 | 4 | Django의 조건부 UPDATE와 Nuages의 강제 감사·검증을 포함한 경로가 다르다. |

Nuages는 드라이버의 직접 트랜잭션 제어를 세지 않는다. `fetches`는 RETURNING을 포함해 결과를 요청한 명령이다. Django는 `CaptureQueriesContext`에서 실제 문장을 구분했다. SQL 수만으로 처리 시간이나 행당 비용을 판단하지 않는다. Django 비교 앱에 소유자·ID 인덱스가 있고 이 Nuages 최소 앱에는 해당 인덱스를 별도 선언하지 않았다. 대규모 환경은 실제 분포에 맞춰 인덱스와 계획을 다시 봐야 한다.

**남은 차이**는 선택 조건이 단순한 to-one 조회에서의 왕복과 편집 후 대기 시간이다. 열 가림이나 관계의 독립 권한이 필요하면 부모 행이 사라지거나 비공개 값이 섞이지 않아야 한다. 20건에서도 조회 2회가 유지되므로 단순히 1회에 맞추려고 검사를 제거하지 않는다.

### 수정하고 다시 실행하기

표시 문구를 바꾸면서 세 번 측정했다. Nuages는 외부 프로젝트의 `verify` 프로필(디버그 정보·증분 빌드 끔), 잠금 고정·오프라인에서 앱 라이브러리와 실행 파일만 다시 빌드했다. 3.30·1.74·1.90초, 중앙값 1.90초였다. 이미 빌드한 뒤 실행한 `check` 중앙값은 0.92초였다. 그 다음 프로세스를 띄워 루프백에서 가입 폼을 읽는 데 37ms가 걸렸다.

Django 앱은 모듈을 변경하고 새 프로세스에서 `manage.py check`를 실행하는 데 중앙값 179ms, 별도 프로세스에서 초기화 후 내부 테스트 클라이언트로 가입 폼을 확인하는 데 199ms였다. Rust 컴파일과 Python 재로딩, 실제 HTTP와 내부 라우터의 경계가 서로 다르다. 두 수치를 나눠 배수를 내거나 개발 서버의 파일 감시 지연으로 해석하지 않는다.

## P66 소비 앱에서 남은 반복

2026-12-28에 [P66 최종 소스](https://github.com/progresshans/nuages/tree/fb9386c329134f5552d056664216dbf681c9c240)와 Django 6.1.4를 비교했다. 기본 CRUD는 모델에서 바로 시작할 수 있다. 이제 개발 비용이 커지는 곳은 **같은 데이터를 다른 권한·반환 타입으로 읽거나 여러 업무를 한 화면에 조합하는 시점**이다. [변경할 호출](API.md#전면-리팩토링에서-검토할-호출)과 [검증할 앱](ROADMAP.md#구현과-소비-앱-전환)을 연결한다.

| 업무 | 확인한 차이 | 리팩토링에서 비교할 동작 |
| --- | --- | --- |
| 재고표와 내보내기 | [Supply 화면](../examples/supply/src/restock.rs)은 JSON의 ID를 꺼내고 [부족 수량 계산](../examples/supply/src/inventory.rs)은 문자열을 정수로 다시 읽는다. 같은 앱의 CSV는 `StockLine`을 쓴다. | 고정 열은 계산이 끝날 때까지 타입을 보존한다. 권한에 따라 열이 사라지는 결과는 별도 표현을 유지한다. |
| 조건을 이어 붙인 뒤 결과 선택 | [QuerySet](../crates/nuages/src/data/scope.rs)은 `Query`와 같은 계획이고 `QueryScope`에서 조건과 정렬을 공유한다. [Selected](../crates/nuages/src/data/execute.rs)는 단건과 페이지를, [ReadScope](../crates/nuages/src/resource/scope.rs)는 권한이 있는 고정 열의 `page_as` 등을 제공한다. | [Django의 집계 이후 조건 조합](https://docs.djangoproject.com/en/6.1/topics/db/aggregation/)처럼 선택 후에도 동일한 조건과 정렬을 쓴다. Nuages의 `all().await`는 실제로 읽는다. 암묵적인 결과 캐시는 추가하지 않는다. |
| 관리자 추가와 읽기 | [등록 규칙](../crates/nuages/src/app/access.rs)상 리소스·필수 감사로 직접 접근이 달라진다. [Orchard 비용표](../dev/orchard/v0.6/orchard/src/tickets/costs.rs)는 권한을 확인한 스냅샷을 직접 종료한다. | 기존 앱에 영향을 줄 때 다른 진입점을 안내한다. 단순 조회는 자동 종료하고 같은 시점의 재고·집계처럼 묶어야 하는 읽기는 보존한다. |
| 다단계 관계 | [Django](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#select-related)는 여러 단계의 경로를 연결한다. [Shop 태그](../examples/shop/src/catalog.rs)는 중간 열과 양쪽 조회를 넘긴다. [이름 있는 결과](MODELS.md#이름-있는-조회-결과와-관계)의 관계는 한 단계다. | 반복적인 관계 지정은 줄이되 추가 속성·삭제 규칙과 요청별 대상 조건은 앱이 지정한다. 쿼리 수와 부모별 결과를 함께 확인한다. |
| 주문·문의 입력 | [Shop의 폼](../examples/shop/src/routes/checkout.rs), [주문 DTO와 명령](../examples/shop/src/orders.rs)에서 양수 수량을 세 곳에서 표현한다. [Agenda](../examples/agenda/src/inquiries.rs)는 모델 열과 폼을 재사용하지만 값 추출에는 이름을 다시 쓴다. | 타입·제약·변환은 공유하고 직접 호출에서도 유효성을 검사한다. [ModelForm의 필드 선택](https://docs.djangoproject.com/en/6.1/topics/forms/modelforms/#selecting-the-fields-to-use)과 [DRF의 별도 직렬화](https://www.django-rest-framework.org/api-guide/serializers/#modelserializer)를 구별한다. |
| 관리자와 API | [Django 관리자](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/)는 관계 선택·폼·목록을 따로 확장한다. [DRF 목록](https://www.django-rest-framework.org/api-guide/permissions/#limitations-of-object-level-permissions)은 각 객체의 권한을 자동 검사하지 않는다. | 기본 직원 CRUD·이력을 유지하고 행·필드 가림을 HTML·JSON·검색·집계에 동일하게 적용한다. [검색 실험](LOAD.md#검색과-커서)에서 SQL로 표현한 경우에만 수신 행이 4,573개에서 21개로 줄었다. |
| 오래된 DB와 새 앱 | [Django의 앱별 이력과 압축](https://docs.djangoproject.com/en/6.1/topics/migrations/)에 비해 P66에서는 [앱별 이력 전환 후](DATABASES.md#앱별-의존성과-기존-이력-이어-쓰기) 일부 기능의 조합이 제한된다. | Orchard는 프레임워크만 올렸을 때, 새 앱이 추가 변경을 기록했을 때, 별도 복원본에 쓸 때를 구별한다. 처음 사용하는 사람의 경험은 새 프로젝트로 따로 평가한다. |

Board·Agenda·Books·Shop·Supply·Desk Kit과 `dev/orchard/v0.6/orchard`의 `src/**/*.rs`에서 `ctx.snapshot().await?`는 14개 파일에 24회, 단일 변수 뒤의 `.commit().await`는 23개 파일에 44회 나타났다. 정적 문자열 집계에는 쓰기와 의도적으로 분리한 읽기도 포함된다. 이 숫자를 삭제 목표로 삼지 않는다.

비동기 `atomic`과 세이브포인트, DB 작업 큐와 워커, HTML·API·관리자의 권한 공유는 유지한다. [Django의 비동기 트랜잭션 제약](https://docs.djangoproject.com/en/6.1/topics/async/)과 [Tasks 실행기의 범위](https://docs.djangoproject.com/en/6.1/topics/tasks/)도 비교에 포함했다. [테스트 DB](https://docs.djangoproject.com/en/6.1/topics/testing/overview/), 장기 호환과 사용자 문서, 실제 외부 연동과 장애 경험은 독립 앱 한 번의 성공으로 판단하기 어렵다.

## 비밀번호 저장 방식을 고른 근거

**비교 기준은 신규 계정 저장, 기존 계정 검증, 설치 조건, 서버 자원이다.** 2026-12-28 기준으로 프레임워크 기본값, 선택형 모듈과 공식 예제를 구분했다. 아래 사례를 시장 점유율로 해석하지 않는다.

| 생태계와 근거 | 확인한 선택과 적용할 점 |
| --- | --- |
| [Django 6.1](https://docs.djangoproject.com/en/6.1/topics/auth/passwords/) · [ASP.NET Core Identity V3](https://github.com/dotnet/aspnetcore/blob/v11.0.0/src/Identity/Extensions.Core/src/PasswordHasher.cs) | 각각 PBKDF2-SHA256과 SHA512 기반이다. Django는 Argon2에 외부 패키지가 필요하다. 기존 저장 형식에 따라 검증기를 선택하고 갱신하는 방식을 참고한다. |
| [Laravel](https://laravel.com/docs/13.x/hashing) · [Rails 인증 생성기](https://guides.rubyonrails.org/security.html) · [Spring Security](https://docs.spring.io/spring-security/reference/features/authentication/password-storage.html) | 신규 저장에 bcrypt를 쓴다. Laravel의 드라이버 선택과 Spring의 신규 저장·기존 검증 분리를 참고한다. bcrypt의 일반적인 72바이트 입력 제약은 긴 다국어 비밀번호에 영향을 준다. |
| [Goravel 1.19 설정](https://github.com/goravel/goravel/blob/v1.19.x/config/hashing.go) · [스타터 키트 안내](https://www.goravel.dev/security/hashing.html) | 확인한 설정 파일은 bcrypt를 지정하고 스타터 키트 문서는 Argon2id를 안내한다. Nuages도 기본 계정 설정과 CLI가 생성한 프로젝트를 각각 실행해 결과를 대조한다. |
| [AdonisJS](https://docs.adonisjs.com/guides/security/hashing) · [Better Auth](https://better-auth.com/docs/authentication/email-password) · [Werkzeug](https://github.com/pallets/werkzeug/blob/3.1.3/src/werkzeug/security.py) | scrypt를 기본 제공한다. Node.js 내장 지원 등 설치 비용이 선택에 영향을 준다. scrypt도 메모리 비용을 사용하므로 저메모리 목적만으로 추가하지 않는다. |
| [Loco](https://github.com/loco-rs/loco/blob/master/src/hash.rs) · [Cot](https://github.com/cot-rs/cot/blob/master/cot/src/auth.rs) · [Reinhardt Auth](https://docs.rs/crate/reinhardt-auth/0.3.25) · [FastAPI 안내](https://fastapi.tiangolo.com/tutorial/security/oauth2-jwt/) | Rust의 세 사례는 Argon2id를 쓴다. FastAPI의 선택은 공식 튜토리얼의 예다. [RustCrypto password-auth](https://docs.rs/password-auth/latest/password_auth/)처럼 여러 저장 형식을 읽을 수 있어도 앱의 신규 저장 선택, 계산 예산과 계정 전환은 별도 문제다. |
| [Keycloak 운영 정책](https://www.keycloak.org/docs/latest/server_admin/index.html) · [기본 파라미터](https://www.keycloak.org/server/all-provider-config#_password_hashing) | 일반 배포에서 Argon2id 7 MiB·5회·병렬도 1, FIPS 환경에서 PBKDF2-SHA512를 기본으로 쓴다. 실행 병렬도는 별도로 관리한다. [업그레이드 기록](https://www.keycloak.org/docs/latest/upgrading/index.html)은 CPU와 메모리, 전환 중 추가 DB 작업을 함께 다룬다. |

먼저 Python Cryptography와 OpenSSL의 단건 연산에서 CPU 시간과 메모리의 차이를 확인했다. 최종 판단에는 [Nuages의 실제 Rust HTTP 비교](LOAD.md#로그인-해시-선택-실험)를 사용했다. [OWASP가 제시한 구성](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html#argon2id) 중 7 MiB·5회는 기존 19 MiB·2회보다 시험 서버의 총 CPU 시간과 최대 메모리를 줄였다. PBKDF2는 상주 메모리가 가장 작아 선택 방식으로 남긴다. [확정한 정책과 미결 사항](SECURITY.md#비밀번호-저장-정책-전환)

P66의 비밀번호 설정에서 `attempt_limit`을 0으로 만들면 설정 검사가 실패한다. [당시 시도 기록](https://github.com/progresshans/nuages/blob/fb9386c329134f5552d056664216dbf681c9c240/crates/nuages/src/auth/mod.rs)을 공유하는 호출 지점 12곳은 로그인 외에 복구, 이메일, MFA 설정과 소셜 계정 처리에도 쓰인다. 작업별 카운터는 구분되지만 한도 설정은 공통이다. 로그인 실패 정책을 분리할 때 다른 인증 절차의 보호는 보존한다. [Django의 기본 인증 백엔드](https://docs.djangoproject.com/en/6.1/topics/auth/customizing/)와 [새 프로젝트 검증기 설정](https://docs.djangoproject.com/en/6.1/topics/auth/passwords/#password-validation)에서 기본 제공과 앱 선택을 구분하는 방식을 참고했다.

## P66에서 다시 본 프레임워크 선택 기준

[P58의 개발 경험 비교](#p58-이후-조회와-변경을-직접-비교한-결과)에서 반복해서 드러난 문제는 같은 모델의 조건을 여러 곳에 선언하고도 페이지·권한·마이그레이션에서 다르게 해석할 수 있다는 점이었다. P66의 [공개 API](API.md)와 [실행 경계](ARCHITECTURE.md#조회에서-실제로-공유하는-부분)를 다음처럼 평가한다. Django의 장기 호환성과 운영 실적은 기능별 확인과 구분한다.

| 앱을 만들 때 반복하는 일 | Nuages에서 실제 달라진 점 | 여전히 앱이 결정할 일 |
| --- | --- | --- |
| 상품을 찾고 조건을 확장하기 | `Product::get(id)`와 `Product::filter(...)`로 시작한다. 선택 전후의 필터·정렬과 [앱의 이름 붙인 조회](MODELS.md#자주-쓰는-조회에-이름-붙이기)를 함께 사용할 수 있다. | `available` 같은 업무 조건을 적용할 곳과 범위. 금지된 행을 숨기는 규칙은 일반 조회 함수 대신 접근 정책으로 둔다. |
| 여러 작업을 한 번에 확정하기 | 일반 호출은 독립적으로 완료한다. `atomic`이 열려 있으면 세이브포인트와 같은 연결을 쓴다. 예약 이력과 재고 변경을 하나의 성공 조건으로 묶었다. | 업무 잠금, 재전송 식별자 및 외부 작업의 전달·확인 방법. 다른 DB와 이미 별도로 시작한 작업은 자동으로 묶이지 않는다. |
| 목록과 관리 보고서를 맞추기 | [검색 필드별 공개 조건](WEB.md#검색과-무관한-열만-행마다-숨기기), 보이는 부모별 댓글 묶음과 합계, 연속 커서에 같은 사용자·리소스 범위를 적용한다. | 임의 콜백을 쓰면 공개 여부를 행별로 확인하는 비용이 남는다. 수집한 행과 DB 안에서 검사한 행은 다르다. |
| 기존 프로젝트를 나누어 배포하기 | [앱 이름과 변경 이름](DATABASES.md#앱별-의존성과-기존-이력-이어-쓰기)으로 선행 작업을 선택하고, 실제로 설치한 순서를 보존한다. | 백필 중 구버전과 신버전의 쓰기 계약, 분기 충돌과 비가역 변경의 복구 시점. 한 가지 DDL 보장으로 세 DB를 동일하게 다루지 않는다. |
| 외부 계약을 유지하면서 관리자·입력 변경하기 | 선택한 열은 `#[projection(read, dto)]`로 재사용한다. 기존 응답과 맞아야 하는 Orchard는 같은 열로 읽기만 공유하고 기존 직렬화 방식을 유지했다. | 편집할 열과 권한·번역, 기존 숫자와 문자열의 호환성, 응답에서 빠진 입력을 실패 시 다시 보여 줘도 되는지. |
| 운영 가능성을 판단하기 | [독립 프로젝트와 기존 앱 전환](RECOVERY.md#p66-앱별-변경과-기존-서비스-복구), 서비스 재시작, 복구한 DB에 대한 쓰기와 [부하 측정](LOAD.md#p66에서-측정한-조회와-동시성)을 분리했다. | 실제 트래픽과 데이터 분포에서의 서비스 목표, 장기 유지와 업그레이드, 실제 외부 공급자의 장애·비용과 지원 범위. |

이 기준에서는 Django의 QuerySet과 같은 조합성을 저장용 조회, 반환 타입을 선택한 조회, 권한이 적용된 조회에 공유할 수 있다. 리소스가 노출할 수 있는 값과 원본 모델의 차이를 지우면 관리자·목록이 숨긴 열에 접근할 수 있다. 따라서 조합 규칙만 공유하고 데이터 접근과 반환 형태는 각 호출이 소유한다. 매크로의 컴파일 오류, 관계 모양이 달라지는 결과, 동적 쿼리 이식은 Python 앱과 개발 방법이 다르다. 대규모 프로젝트와 여러 버전에 걸친 호환성은 별도로 경험을 쌓아야 한다.

## P58 이후 조회와 변경을 직접 비교한 결과

[검토 기준 e5b567e2](https://github.com/progresshans/nuages/tree/e5b567e238a21264d9f4f820d6cbe4757b80c298)에서 앱의 코드와 실행 경로를 살폈다. Django 6.1.4와 별도 패키지인 DRF 3.18.3의 사례를 메모리 SQLite로 확인했다. 아래의 관찰과 [이후 계획](ROADMAP.md#p59부터-p66까지-공개-api와-독립-앱)을 구분한다.

### 조회를 작성하는 비용

- Django의 [Manager와 QuerySet](https://docs.djangoproject.com/en/6.1/topics/db/managers/)에서는 조건을 연결한 뒤에도 사용자 조회를 부를 수 있다. [정렬](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#order-by)은 재호출하면 교체된다. Nuages의 쿼리, 제한된 조회, 리소스, 열 선택은 공통 SQL을 사용해도 호출법이 갈린다. 누적 정렬에서는 기존 순서가 앞에 남아 요청한 정렬이 눈에 띄지 않을 수 있다. Supply처럼 여러 열이 필요한 곳에서는 기준과 동점 순서를 한눈에 확인할 수 있게 한다.
- Django의 [자동 커밋과 atomic](https://docs.djangoproject.com/en/6.1/topics/db/transactions/)을 비교했다. 재고 2에서 1개 차감 후 다음 작업이 실패했을 때 자동 커밋은 1개, 한 트랜잭션으로 묶은 사례는 2개가 남았다. Nuages도 한 SQL, 여러 SQL이 필요한 업무 하나, 여러 업무를 함께 확정하는 경우를 구분해야 한다. 커밋이 확인되지 않은 업무를 암묵적으로 재전송하지 않는다.
- 일반 단건에서 연결·트랜잭션 인자와 한 행짜리 페이지 처리를 반복할 이유가 적다. SQL 실행 시점에 현재 앱과 주체를 확인한다. 사용자가 선택한 권한 범위, 잠금과 다단계 업무는 명시적으로 유지한다. 서버 DB 드라이버를 바꿔도 이 작성 비용과 다음의 페이지 문제는 해결되지 않는다.

### 검색 200페이지의 의미

4,800건을 키 내림차순으로 정렬하고 모두 일치하는 제목을 20건씩 읽었다. Django의 [페이지](https://docs.djangoproject.com/en/6.1/ref/paginator/)는 건수와 OFFSET 3,980의 20건을 읽었다. 기본 관리 목록은 두 번의 건수 집계를 포함해 SQL 세 번이었다. DRF 목록에서 요청 권한은 한 번, 개별 객체 권한은 0번이었다. [목록 권한](https://www.django-rest-framework.org/api-guide/permissions/#limitations-of-object-level-permissions)은 개별 객체마다 자동 실행되지 않는다. 공개 조건이 있는 서비스는 조회 자체를 제한해야 한다. [Nuages P17](LOAD.md#p17-검색-페이지-비교)은 전체 건수가 필요 없는 페이지에 다음 한 행을 더 받았다.

| 같은 데이터로 시도한 방법 | 관찰과 판단 |
| --- | --- |
| 제목을 8건에 한 번 숨기고 먼저 20건 자르기 | 820~801에서 18건만 남는다. 실제 허용된 200페이지는 251부터 229까지의 20건이다. 빠른 오답이다. |
| 허용 여부를 먼저 결정하기 | 제한 없는 순회는 다음 한 건까지 4,001건, 숨긴 제목을 제외하면 4,573건을 확인했다. SQL로 조건을 내리면 애플리케이션은 21건만 받아도 된다. DB가 읽은 인덱스·행 수와 구분한다. |
| 공개 메모도 함께 검색하기 | 제목 조건을 전체 WHERE에 적용하면 메모만 일치한 4건을 누락했다. 각 검색 열에 공개 조건을 적용한 뒤 OR로 합친다. |
| 직전 공개 키 252를 알 때 | 다음 페이지를 구성하는 데 순회 24건이면 됐다. 순서가 바뀌거나 임의 페이지로 건너뛰는 경우에는 이 시작점을 가정할 수 없다. |

31회 교차 실행한 Python·SQLite 실험의 중앙값은 건수 포함 SQL 1.144ms, 다음 한 건을 포함한 SQL 0.693ms, 순차 판정 12.627ms, 직전 키 이후 SQL 0.476ms, 직전 키 이후 Python 판정 0.270ms였다. 특정 데이터에서 방법별 비용을 본 값이다. Rust 웹 요청과의 속도 순위나 다른 DB의 실행 계획으로 해석하지 않는다. 앱이 임의로 작성한 정책을 추정해 생략하지 않는다.

### 독립 앱을 변경하고 되돌릴 때

Django [앱별 의존성](https://docs.djangoproject.com/en/6.1/topics/migrations/#dependencies)을 사용해 `orders.0013_buyer`가 `accounts.0005_user_profile`과 `orders.0012_order_status`에 의존하도록 했다. 배송 변경은 새 주문을 참조했다. 주문을 0012로 돌릴 때 배송부터 되돌렸고 기존 주문·계정과 무관한 보고서는 유지됐다. 빠진 부모, 순환, 적용 순서가 맞지 않는 이력은 정상 적용할 수 없었다.

P58의 모듈 등록 순서, 데이터 작업 선행 조건, 프로젝트 전체 스키마 순번은 서로 다른 문제를 다룬다. Orchard의 여섯 번째 파일은 예상 금액 한 열을 추가하지만 전후 스키마를 담았다. 파일 크기 자체보다 별개 앱의 작업이 같은 다음 순번과 같은 부모를 요구하는 점이 문제다. 앱별 변경 내용과 부모를 기록하고 실제로 적용한 순번을 DB별로 검증한다. 기존 로그를 소급 변경하지 않는다.

### 앱 편의성과 운영 비용

- 타입과 열을 선언한 후에도 입력, 표시, JSON과 관리 목록에서 같은 지식을 반복했다. [폼의 필드 선택](https://docs.djangoproject.com/en/6.1/topics/forms/modelforms/#selecting-the-fields-to-use)과 [관리자 설정](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/)처럼 앱이 공개할 열을 선택하고 필요한 곳만 바꾸게 한다. 입력 거절과 비공개 필드, 큰 정수의 전송 형태는 UI에서만 고칠 수 없다.
- 선택된 브라우저 작업에 202 접수 또는 본문 없는 304를 더하면 기존 생성기는 이를 표현하지 못했다. 생성 결과, 서버가 보낸 헤더와 상태, 실제 캐시 사용을 함께 확인한다. 검증되지 않은 명세를 받아 임의 클라이언트를 생성하는 기능과는 구분한다.
- 세션·번역·관리 작업, 업로드의 메모리, 외부 설치·복구가 실제로 앱 코드량과 운영 비용을 결정한다. [파일 처리](https://docs.djangoproject.com/en/6.1/topics/http/file-uploads/), [테스트](https://docs.djangoproject.com/en/6.1/topics/testing/)처럼 일반 서비스에서 반복하는 업무를 우선한다. 수년간의 장기 호환 실적, 다양한 DB 버전, 운영 지원은 한 번의 검증으로 대체하지 않는다.
- [P51 서버 검사](LOCAL_DEVELOPMENT.md#p51-서버-db-검사의-실행-위치-비교)는 54개 동작을 같게 두었을 때 Mac 쓰기가 20.192 GB에서 0.579 GB로 줄었다. P58 개발 75분간 34.102 GB는 장치 전체 값이다. 전체 구간끼리 증가량을 비교할 때는 다른 앱과 OS 작업까지 포함된다. 남은 패키지·외부 앱 빌드도 원격에서 재현하고 로컬에서는 경량 도구와 재현에 필요한 단일 빌드를 재사용한다.

## P50 이후 앱 코드와 운영 비용

[소스 e698d060](https://github.com/progresshans/nuages/tree/e698d0607e82acf3fdf20bbc95579cdc251218c8)과 [P50 독립 앱](RELEASE.md#p50-독립-앱과-배포-판단)을 [Django 6.1](https://docs.djangoproject.com/en/6.1/releases/6.1/) 및 별도 [DRF](https://www.django-rest-framework.org/)와 비교했다. 아래는 당시 상태이며 이후 결과와 구분한다.

| 개발자가 한 일 | 확인한 마찰과 채택 기준 |
| --- | --- |
| ORM으로 카탈로그 작성 | Django의 [QuerySet](https://docs.djangoproject.com/en/6.1/ref/models/querysets/)과 [공통 조회](https://docs.djangoproject.com/en/6.1/topics/db/managers/)는 짧고 조합하기 쉽다. 6.1에는 FETCH_PEERS와 FETCH_RAISE도 있다. Nuages는 명시적 관계와 컴파일 단계 검사를 유지하고 구조체의 타입 반복과 접근 경로에 따른 메서드 차이를 줄인다. |
| 화면과 동일한 보고서 | [DRF의 목록 권한](https://www.django-rest-framework.org/api-guide/permissions/#limitations-of-object-level-permissions)은 조회 조건을 별도로 구성해야 한다. Nuages는 Desk Kit의 두 경로가 같은 권한과 SQL 집계를 사용한다. 행별 제한을 안전하게 SQL에서 판단할 수 없는 깊은 페이지의 비용은 계속 남는다. |
| 서버 DB를 외부 서비스와 공유 | P50은 네이티브 열을 명시적으로 읽지만 관리 테이블은 일부 값을 정수와 텍스트로 저장한다. [Django PostgreSQL](https://github.com/django/django/blob/6.1.4/django/db/backends/postgresql/base.py)과 [MySQL](https://github.com/django/django/blob/6.1.4/django/db/backends/mysql/base.py)처럼 일반 SQL과 BI에서 다루기 쉬운 물리 타입을 선택할 수 있어야 한다. JSON 원문·숫자와 구조화 인덱스의 차이도 보존한다. |
| 서로 다른 변경을 배포 | Django의 [이력 의존성](https://docs.djangoproject.com/en/6.1/topics/migrations/#dependencies)과 [상태 변경](https://docs.djangoproject.com/en/6.1/ref/migration-operations/)은 유연하다. 기존 순번과 지문을 보존하면서 충돌 이유와 실제 전환 순서를 보여 준다. 지원하는 단순 확장과 보편적인 무중단 보장을 구별한다. |
| API와 관리자 확장 | P50 예제의 `src`에서 이전 `schema::<…>`가 7곳, `read_as::<…>`가 1곳이었다. Shop과 Agenda는 Page와 같은 응답을 따로 만들었다. Orchard의 방문 일정은 기존 24개 응답을 보존하면서 집계 결과와 정수 표시를 직접 변환했다. [ModelForm](https://docs.djangoproject.com/en/6.1/topics/forms/modelforms/)과 [ModelSerializer](https://www.django-rest-framework.org/api-guide/serializers/#modelserializer)의 필드 재사용을 참고한다. |
| 운영과 테스트 | Nuages의 작업자·전달 대조와 필수 감사는 장점이다. [Django Tasks](https://docs.djangoproject.com/en/6.1/topics/tasks/)는 실행 인프라를 별도로 정한다. 반대로 [관리자의 동적 구성](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/), 일반 세션, 사용자 템플릿 필터, 번역 추출, 큰 파일의 분할 처리와 [테스트 DB 재사용](https://docs.djangoproject.com/en/6.1/topics/testing/overview/#the-test-database)은 Django가 편리하다. 계정·제공자·장기 부하와 다중 서버는 실제 지원 약속에 맞춰 검증한다. |

[로컬 빌드 비교](LOCAL_DEVELOPMENT.md#p43-로컬-빌드-비교)는 동일 테스트 28개의 중복 제거 효과다. 별도 개발 중 약 75분간 장치 전체 쓰기는 124.265 GB였다. 다른 앱, VM과 운영체제 작업도 겹쳤다. 파일 크기·논리 쓰기·메타데이터·스왑아웃을 장치 카운터와 합산하거나 특정 앱의 물리 기록량으로 환산하지 않는다. [Apple의 측정 구분](https://developer.apple.com/documentation/xcode/reducing-disk-writes)에 따라 같은 시나리오로 실행 위치 변경을 따로 측정한다. 프로젝트와 무관한 프로세스 기록을 공개하지 않는다.

### P58에서 다시 확인한 개발 경험

- [Supply의 승인 대기 발주](API.md#화면과-명령에서-같은-보고서-쓰기)는 화면과 명령에서, [Orchard의 수리비](../dev/orchard/v0.5/orchard/src/tickets/costs.rs)는 관리 화면과 API에서 같은 조회 함수를 쓴다. [재고 목록의 `projection!`](API.md#보이는-열을-구조체로-읽기)은 타입 재입력을 줄인다. 모델에서 내보낼 필드는 명시하고 행마다 가림이 다르면 동적 응답을 유지한다.
- [P50 앱 전환](UPGRADING.md#p50-앱을-p58로-옮기기)에서 기존 마이그레이션과 API 작업 27개를 유지했다. 직원 그룹 부여는 운영 스크립트를 고쳐야 한다. HTML 폼은 오류가 나면 일반 필드는 보존하고, 응답에서 숨긴 선택 입력은 다시 받는다. 화면에서 한 번에 여러 값을 받을 때는 [실제 재입력 비용](../dev/orchard/v0.5/orchard/README.md)도 고려한다.
- [서버 저장 표현](NATIVE_STORAGE.md)은 관리 모델과 선택 열의 전환까지 넓어졌다. [분기 검토](DATABASES.md#두-이력의-부모와-검토한-결과-고정하기)와 [복원 후 쓰기](RECOVERY.md#p58-수리비-추가와-복원-후-쓰기)를 확인했다. 여러 앱의 임의 의존성 그래프, 이미 따로 적용한 변경의 자동 합류와 다중 DB 운용은 계속 앱별 검토가 필요하다.
- [오프라인 설치](PACKAGING.md#로컬-레지스트리에서-새-앱-설치-검토)와 [격리 공급자](PROVIDER_TESTS.md)는 독립 앱과 서비스 경계를 재현하는 수단이다. 공개 패키지의 장기 호환, 실제 공급자의 장애·재전송과 지원 이력은 운영 근거가 더 필요하다. 프레임워크를 도입할 때는 기능 유무와 기존 서비스를 이전하는 비용을 함께 본다.

## P42 이후 실제 앱과 Django 비교

[소스 892c9547](https://github.com/progresshans/nuages/commit/892c9547b1632dff7db654140c49a529dafab347)의 제품 코드와 예제는 [P42 통합 후보](RELEASE.md#p42-첫-배포-후보-검증)와 같다. [Django 6.1.4](https://docs.djangoproject.com/en/6.1/releases/6.1/)와 별도 패키지 [DRF 3.18.3](https://www.django-rest-framework.org/community/release-notes/)의 역할을 구분했다. 기존 [Fielddesk 측정](reference/p34-fielddesk.csv)은 P34 결과이며 후보 간 속도 순위를 뜻하지 않는다.

| 앱이 겪은 일 | 유지할 동작과 보완점 |
| --- | --- |
| Shop에서 카테고리와 태그를 함께 조회 | [Django 관계 조회](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#prefetch-related)처럼 관계를 지정한 뒤 필드 이름으로 결과를 쓴다. 기존 선택 열, 조직 범위, 정렬과 일괄 로딩을 보존하고 중첩 튜플 변환을 줄인다. |
| Desk Kit의 공지 개수와 Orchard의 집계 | 요청과 트랜잭션의 권한 있는 조회가 같은 결과 정의를 쓸 수 있어야 한다. [QuerySet 재사용](https://docs.djangoproject.com/en/6.1/topics/db/managers/#creating-a-manager-with-queryset-methods)을 참고하되 결과를 전역에 저장하거나 별도 연결에서 주체를 재구성하지 않는다. |
| 동적 필드와 여러 키 | P38에서 검색과 무관한 열만 가린 경우 4,001행 수신과 4,001회 판단이 21행과 20회로 줄었다. 일반 행별 판단에서는 같은 절감이 보장되지 않는다. 키 6개는 1회 조회로 중복·누락 위치를 보존했다. |
| 기존 DB와 신규 모델 | [P39 SQLite 표본](RELEASE.md#p35부터-p39까지-소비-앱과-기존-데이터)은 초안 6개, 부분 2개, 건너뜀 12개였다. 물리 타입의 표현, 해석과 제약을 구분한다. [inspectdb](https://docs.djangoproject.com/en/6.1/ref/django-admin/#inspectdb)도 초안이므로 자동 쓰기 전환을 약속하지 않는다. |
| 스키마 변경과 삭제 | [Django의 의존성 그래프](https://docs.djangoproject.com/en/6.1/topics/migrations/#dependencies)와 DB 전용 변경은 유연하다. 순번 기반 이력을 보존하면서 이미 배포된 분기와 잠금 범위, 참조 영향, 기본 권한의 이전을 먼저 해결한다. 조건부 고유 키는 DB가 보장할 수 있는 형태만 허용한다. |
| 관리자와 계정 | [기본 직원 권한](https://docs.djangoproject.com/en/6.1/topics/auth/default/#default-permissions), 조건별 편집 화면과 [삭제 영향 확인](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/#django.contrib.admin.ModelAdmin.get_deleted_objects)이 유용하다. 기존 직원별 화면·감사는 유지한다. 접근 규칙을 임의의 업무 승인 언어로 확대하지 않는다. |
| HTML과 API에 새 입력 추가 | 모델 필드, 독립 Form, 반환 DTO와 명세의 역할을 구별한다. [ModelForm](https://docs.djangoproject.com/en/6.1/topics/forms/modelforms/)과 [ModelSerializer](https://www.django-rest-framework.org/api-guide/serializers/#modelserializer)를 별도 프레임워크로 복제하지 않는다. 정규화 후 길이가 늘 때의 재사용과 닫힌 응답의 새 열을 확인한다. |
| API 버전 추가 | P37에서 공개 작업 ID를 고정했어도 짧은 URL 이름은 중복될 수 있다. CORS, 미들웨어와 링크를 함께 검토한다. Orchard는 새 자산 조회를 분리해 20개 작업을 유지했다. [DRF 스키마 지원의 범위](https://www.django-rest-framework.org/api-guide/schemas/)와 Nuages의 선택형 생성기를 구분한다. |
| 일반 HTTP와 화면 확장 | [요청 헤더](https://docs.djangoproject.com/en/6.1/ref/request-response/#django.http.HttpRequest.headers), [세션](https://docs.djangoproject.com/en/6.1/topics/http/sessions/), 템플릿 확장, 번역 추출과 [큰 파일의 분할 처리](https://docs.djangoproject.com/en/6.1/topics/http/file-uploads/)가 Django에서 편리하다. 민감한 세션 정보의 소유권과 파일 처리 용량을 먼저 정한다. |
| 테스트와 문제 해결 | [테스트 DB 준비](https://docs.djangoproject.com/en/6.1/topics/testing/overview/#the-test-database), 설정 검사와 관리 명령 재사용을 참고한다. P41의 실제 계정·SQL 검사에 앱 준비와 종료 도우미를 더한다. |
| 운영과 장기 호환 | Nuages는 작업자와 전달 결과 대조까지 포함한다. [Django Tasks](https://docs.djangoproject.com/en/6.1/topics/tasks/)의 실행기는 외부에서 구성한다. P34 로그인 동시 12건에서 엔진별 24건 중 4건이 포화로 거절됐다. 운영 용량, 다중 프로세스 제한, 발행·지원 기간은 별도 검증 대상이다. |

[후속 우선순위](ROADMAP.md#p43부터-p50까지-앱을-유지하는-비용)를 정할 때는 기존 앱의 전환 비용을 기준으로 삼는다. [DB별 실행 계획과 드라이버 비교](ORM_PERFORMANCE.md#p34-이후-드라이버와-왕복-비교)에서 전체 교체의 근거를 찾지 못했다. MySQL은 일부 데이터 분포에서 개선됐으나 다른 검색의 지연은 늘었다. SQL 수와 읽은 행, 조건·인덱스와 꼬리 지연을 함께 본다.

### P50에서 다시 확인한 범위

[Shop·Agenda·Books·Supply·공용 모듈](ROADMAP.md#p43부터-p50까지-앱을-유지하는-비용)에서 반복하던 조회 결과 변환과 권한 적용을 공통 API로 옮겼다. [독립 앱 Orchard](RELEASE.md#p50-독립-앱과-배포-판단)는 기존 응답을 유지하며 새 화면·입력·보고서를 추가했다. 선택 열 하나를 추가할 때도 SQLite의 기존 쓰기가 새 열에 영향을 받았다. 반환할 열을 명시한 뒤 신·구 앱의 동시 수정을 대조했다. 실제 스키마를 바꾸는 검사는 현재 모델로 만든 임시 테스트 앱과 별도로 유지한다.

여전히 네이티브 열의 자동 쓰기 전환, 임의의 이력 그래프와 무중단 변경 전반, 외부 전달을 포함한 장기 운영의 근거는 부족하다. [지원 경계](SUPPORT.md#p50을-평가할-때의-지원-경계)를 적용하고 Django와 기능 전체가 동등하다고 판단하지 않는다. [개발 비용 비교](LOCAL_DEVELOPMENT.md#p43-로컬-빌드-비교)는 테스트 선택을 고정한 로컬 실행에 한정한다.

## P34 이후 독립 서비스 비교

2026-12-27에 [P34의 마지막 통합본](https://github.com/progresshans/nuages/tree/dc5fb486f76527dcf0d0b6f106cbd84e0aa2f47c)을 [Django 6.1.4](https://docs.djangoproject.com/en/6.1/) 및 별도 패키지 [Django REST framework 3.18.3](https://www.django-rest-framework.org/)과 대조했다. 독립 앱 Fielddesk의 글·작성자·상품을 각각 별도 DB에 설치했다. SQLite에서 버전 충돌·관리자 변경·입력·스키마 이전과 되돌리기를 비교했다. 목록·초안 생성과 추가 재고 실험은 SQLite·PostgreSQL 17.12·MySQL 8.4.13에서 실행했다. 아래는 P34 당시의 관측이다. [후속 단계](ROADMAP.md#p35부터-p42까지-첫-배포-후보-개발)에서 개선한 기능의 상태와 구분한다.

### 조회와 확장

- **공통 조회.** 저장 전용 상품은 10,000개였다. 읽기 리소스를 붙이면 같은 직접 조회는 거절되고 등록된 경로에 공개된 상품은 8,572개였다. 별도 6개 상품에서 비공개와 재고 0인 상품을 제외한 두 그룹의 합계는 5와 11이었다. 저장 전용 그룹 연산과 보호된 목록은 있었으나 둘을 연결하려면 앱에서 페이지를 합산해야 했다. 페이지 크기 2에서는 두 SQL과 다음 행 확인을 포함한 5행이 필요했다. Django의 [공통 QuerySet](https://docs.djangoproject.com/en/6.1/topics/db/managers/)과 [집계](https://docs.djangoproject.com/en/6.1/topics/db/aggregation/)처럼 같은 조건을 이어 쓰고 Nuages의 권한 범위를 보존하는 것이 목표다.
- **동적 가림.** 8의 배수인 공지에서 메모만 감추고 제목을 검색했다. 20행씩 200페이지를 열 때 일반 글은 21행, 검색 없는 동적 공지는 21행과 정책 20회, 제목을 검색한 동적 공지는 4,001행과 정책 4,001회였다. 세 경우 모두 SQL 1회다. 앞 3,980개와 결과 20개, 다음 행 확인용 1개가 포함된다. [P17의 4,021회](LOAD.md#p17-검색-페이지-비교)와 자료 및 계측 대상이 다르다. 숨겨진 열이 조건에 영향을 줄 수 있으면 행 판정 전에 자르지 않는다.
- **조회 시간.** [같은 응답을 반환한 측정표](reference/p34-fielddesk.csv)는 조합별 720건이다. `values`는 Django의 값 조회, `django`는 모델을 사용하는 경로, `drf`는 별도 직렬화 경로다. 검색은 같은 결과를 낸 입력을 사용했지만 기본 대소문자 처리와 DB 정렬 규칙이 다르다. HTTP와 독립 SQL 실험은 합산하지 않는다. MySQL에서 계정 2명과 작성자 2명을 유지하고 통계를 갱신한 뒤 첫 페이지 HTTP 중앙값은 5.150ms였다. 글과 작성자를 그대로 두고 계정 수만 250명으로 늘리자 0.483ms였다. [쿼리 형태와 드라이버를 분리한 비교](ORM_PERFORMANCE.md#p34-이후-드라이버와-왕복-비교)를 참고한다.

### 사용자 입력과 공개 인터페이스

- Django의 [업무 필드](https://docs.djangoproject.com/en/6.1/howto/custom-model-fields/)에서도 저장 변환과 폼 검증 시점은 다르다. 폼에 변환을 명시했을 때 양쪽 품번이 `BOOK-A`로 일치했다. Nuages의 저장형 래퍼도 표준화 시점을 직접 정해야 했다. 입력한 값, 표준값과 저장값을 혼동하면 조회 조건과 재편집에서 문제가 생긴다.
- Fielddesk에 `reader.posts`를 추가하자 기존 작업 6개 중 GET 두 개의 이름이 `posts_list`에서 `desk.posts_list`, `posts_detail`에서 `desk.posts_detail`로 바뀌었다. URL은 같았다. 짧은 경로 별칭의 중복 해소 규칙이 외부 [OpenAPI 작업 ID](https://spec.openapis.org/oas/v3.1.1.html#operation-object)에 영향을 주면 생성된 코드가 바뀐다.
- 공백 제거를 쓰는 제목 입력 11개에서 JSON Schema 검증기와 서버가 3건에서 달랐다. 공백 세 개, 전각 공백 한 개를 서버는 빈 값으로 거절했다. 한글 32자와 앞뒤 공백은 변환 후 허용했지만 원문 길이 검사는 거절했다. 범용 클라이언트에서 변환을 재현할 수 없는 제약을 원문에 걸지 않는다.
- **운영 화면.** 글 수정과 승인에서 버전 충돌을 거절하고 변경 이력을 한 경로로 남겼다. [Django 관리자](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/)는 조회·편집 폼·관계 선택·읽기 전용 필드를 화면별로 바꾸는 지점이 세분돼 있다. Nuages는 기존 직원 CRUD, 프로필, 인라인·일괄 편집과 감사를 재사용한다. API나 커스텀 화면에서도 제출 시점에 권한·관계를 확인한다. 임의의 기존 사용자 테이블과 인증 백엔드가 자동으로 호환된다고 가정하지 않는다.

### 기존 앱에서 출발하기

- [20개 표본](reference/p34-catalog.csv)에서 엔진별로 Django의 `inspectdb`는 20개 초안, Nuages는 5개 초안을 만들었다. Nuages의 5개는 실제 컴파일과 한 행 조회까지 확인했다. 숫자의 정밀도·부호, 불리언, 생성 열과 키의 업무 의미는 자동으로 복원되지 않는다. 전체 이식률로 일반화할 수 없다. 6열 중 `id`와 `code`만 읽으려 할 때 Nuages의 `existing()`은 4개 열 차이를 거절했다. 명시한 SQL과 Django의 [관리 제외 모델](https://docs.djangoproject.com/en/6.1/ref/models/options/#managed)은 같은 값을 읽었다. 관리 제외는 쓰기 금지를 뜻하지 않는다.
- **제약.** Django에서 취소하지 않은 예약의 조건부 유일성을 모델 검증은 세 엔진에서 확인했다. DB에 직접 중복을 저장하면 SQLite와 PostgreSQL은 거절했고 MySQL에는 해당 인덱스가 설치되지 않아 두 행이 저장됐다. 이 사례는 Django로 만든 DB의 결과다. 적용 전에 물리 제약, 대체 구현, 앱 검사만 가능, 미지원 상태를 구별한다. 무결성에 필요한 조건을 조용히 생략하지 않는다.
- **분기.** 같은 1번 이력에서 독립 열 둘을 추가한 SQLite DB를 대조했다. Django는 두 선행 변경과 병합 노드로 합류했다. Nuages는 A 기준 이력으로 새 DB와 A를 갱신했으나 B의 2번 체크섬은 달랐다. B 기준으로 A 변경을 다시 병합하자 두 원본 값도 유지됐다. 이미 배포한 이력은 고쳐 쓰지 않는다. 두 분기를 각각 배포하는 서비스에 여러 선행 이력이 필요한 이유다. [Django 마이그레이션](https://docs.djangoproject.com/en/6.1/topics/migrations/)
- **진단.** 잘못된 경로 두 개의 순서를 바꾸자 Nuages에서는 첫 오류만 바뀌었다. [Django 시스템 검사](https://docs.djangoproject.com/en/6.1/topics/checks/)에서는 경로 경고 두 건과 앱 경고 한 건을 함께 확인했다. 독립 오류를 모으고 의존한 후속 오류를 줄이되 잘못된 앱은 시작을 거절한다.

인증 제공자, 메일·파일·작업, 선택형 프런트엔드와 외부 운영 환경은 소스 및 문서 검토와 [P34 검증](RELEASE.md#p34-독립-설치와-운영-복구)을 인용했다. 장기 지원 기간이나 모든 서비스의 운영 성능을 이 자료에서 추론하지 않는다. [선택한 라이브러리와 근거](DEPENDENCIES.md#p34-이후-라이브러리-채택-판단)

## P30 이후 Django와 공개 API 재검토

2026-12-27 UTC에 [P30 통합본](https://github.com/progresshans/nuages/tree/970dd77cd384d5ec42695a7f5debdf1d7f5d0ffd)과 [Django 6.1.4](https://docs.djangoproject.com/en/6.1/releases/6.1.4/)를 비교했다. 모델을 중심으로 화면·관리·API를 연결하고 저장 실패를 처리하는 일은 Nuages의 다섯 소비 앱에서 검증할 수 있다. Django의 확장 생태계, 장기간의 이전 경험, 제3자 백엔드와 지원 정책에 해당하는 근거는 쌓아야 한다. 지원하는 기능의 개수만으로 성숙도나 전체 동등성 비율을 산정하지 않는다.

### 실행해 본 차이

Django 6.1.4를 별도 경로에 설치해 CPython 3.13과 메모리 SQLite에서 아래 흐름을 실행했다. Nuages는 공개 API를 쓰는 테스트와 실제 앱의 측정값을 썼다. HTTP 처리 범위가 다른 두 실행의 시간과 총 쿼리 수로 속도 순위를 매기지 않았다.

| 개발 상황 | Django 6.1.4에서 관찰한 동작 | Nuages에서 바꾼 것과 한계 |
| --- | --- | --- |
| 명찰을 가입 때 또는 나중에 입력 | [ModelForm](https://docs.djangoproject.com/en/6.1/topics/forms/modelforms/)의 문자열에 앞뒤 공백을 붙이면 제거되고 전각 공백만 입력하면 실패했다. [일대일 프로필](https://docs.djangoproject.com/en/6.1/topics/auth/customizing/#extending-the-existing-user-model)은 사용자를 생성해도 따로 작성해야 했다. `transaction.atomic()`에서 명찰 중복을 발생시키자 기존 계정과 명찰 각 한 건만 남았다. | `signup_profile`이 프로필 생성 시점을 결정한다. 가입만 다듬고 나중에 편집할 때 공백을 허용하던 Agenda에 같은 필드 정책을 적용했다. [사용자명·메일·소셜과 기존 계정](RELEASE.md#p30-가입과-직원-권한)에서 생성·연결·복구를 나눴다. |
| 행을 비우고 다시 정렬하거나 삭제 | [FormSet](https://docs.djangoproject.com/en/6.1/topics/forms/formsets/)은 관리 필드가 없으면 유효하지 않았다. 세 행을 선언하고 첫 행에 줄바꿈, 셋째 행에 제목을 보내니 정렬된 폼 한 건이 남았다. [inlineformset_factory](https://docs.djangoproject.com/en/6.1/topics/forms/modelforms/#inline-formsets)로 기존 자식 한 건을 지우고 한 건을 변경했다. | Nuages는 HTML의 행 주소로 원래 위치를 식별한다. 반복 입력에 줄바꿈만 있는 빈 행을 실수로 검사하던 동작을 [일반 폼](../crates/nuages/tests/storage/forms/formset.rs)과 [인라인](../crates/nuages/tests/storage/inline/controls.rs)에서 고쳤다. 자동 순서 열·다단계 관계 편집은 제공하지 않는다. |
| 한 건만 읽거나 관계가 있는 목록 표시 | [first()](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#first)는 LIMIT 1 한 번으로 결과를 주며 없으면 None을 반환했다. 발표마다 직접 행사 이름을 읽었을 때 1건과 6건에서 SQL 2회와 7회, `select_related`를 쓰면 각 1회였다. | [첫 행 읽기](../crates/nuages/tests/storage/resource_reads/first.rs)는 선택한 열과 권한을 보존한다. 관계 값이 NULL이면 조회 한 번, 관련 행이 필요하면 두 번이었다. [Agenda](RELEASE.md#p29-관리자-화면과-권한)의 인증과 권한을 포함한 목록은 1건과 6건 모두 조회 4회였다. 행별 정책으로 제외되는 행이 많으면 후보 평가가 계속 발생할 수 있다. |
| 관리자 화면에서 역할과 관계 사용 | [ModelAdmin](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/)의 `get_readonly_fields`를 요청에 맞춰 바꾸고 `search_fields`로 행사명까지 검색해 세 건을 확인했다. | 공통 목록·계산 열·[별도 심사 화면](WEB.md#기존-목록으로-별도-관리-화면-만들기)·직원별 메뉴·선택기와 이력을 조합한다. 조건 필터의 대상은 선택한 로컬 스칼라다. 임의 관계 검색, 시작부터 끝까지 폼 클래스를 바꾸는 확장은 Django가 더 넓다. |

### 실제 앱에서 반복되는 작업과 남은 차이

- **ORM과 이전** · [Django QuerySet](https://docs.djangoproject.com/en/6.1/ref/models/querysets/)은 지연 평가와 연쇄 조회를 제공한다. Nuages는 타입이 있는 열과 명시적인 명령·읽기 시점을 사용한다. [P26 기준](ORM_PERFORMANCE.md) 이후에도 장기간 누적된 이력의 수동 보정과 운영 중 잠금의 검증 폭은 한정돼 있다. [Django의 이력 압축](https://docs.djangoproject.com/en/6.1/topics/migrations/#squashing-migrations)과 비교할 때 부분 적용 상태, 다른 분기와 압축 범위의 전제부터 확인한다. Shop의 기존 행 채움은 여전히 Rust `Upgrade`를 사용하므로 P33에서 CLI 통합을 다룬다.
- **인증과 권한** · [Django의 기본 권한과 그룹](https://docs.djangoproject.com/en/6.1/topics/auth/default/#permissions-and-authorization)에 대응하는 직원별 CRUD·그룹 권한과 행별 정책은 [Supply](../examples/supply/tests/restock/rights.rs)에서 편집과 이력에 적용했다. 권한 변경으로 세션이 무효화되는 경우와 새로 로그인한 직원의 권한 부족은 구분한다. 조직도나 특정 업무 결재 구조를 프레임워크 계약으로 고정하지 않는다.
- **선언과 표시** · 일반 리소스와 관리자의 필터를 `filter_by`·`filter_by_as`로 통일하고 기존 관리자 호출도 유지했다. `Input::alias`로 모델에서 가져온 길이·방향을 보존하고 가입 등록 검사는 폼의 타입 정보를 직접 읽는다. DTO는 여러 모델의 계산 결과와 독립 응답에 남긴다. [번역](https://docs.djangoproject.com/en/6.1/topics/i18n/translation/)의 추출·타 언어 검수와 사용자 정의 화면 전체의 품질은 앱별 추가 작업이다.
- **웹과 운영** · [미들웨어](https://docs.djangoproject.com/en/6.1/topics/http/middleware/), [테스트 도구](https://docs.djangoproject.com/en/6.1/topics/testing/tools/), [관리 명령](https://docs.djangoproject.com/en/6.1/ref/django-admin/)에서 사용자 코드를 얼마나 줄일 수 있는지 P31~P33에서 확인한다. [Django Tasks](https://docs.djangoproject.com/en/6.1/topics/tasks/)의 실행은 별도 처리기가 필요하다. Nuages의 DB 작업 큐도 외부 전달 성공을 저장 커밋만으로 단정하지 않는다. 독립 설치와 기존 앱·파일·DB·작업 복원은 [P34](ROADMAP.md#p34-통합-검증과-릴리스-판단)에서 같은 후보로 점검한다.

## P22 데이터베이스별 값 처리

[조회 사례](../crates/nuages/tests/storage/expr_update/json_edit/lookups.rs)에서 세 엔진의 기본 동작이 달랐던 부분을 공통 API에 반영했다.

- [SQLite JSON 함수](https://www.sqlite.org/json1.html)의 경로 비교에서 저장 키 `x\u0000y`가 `x`와 일치하는 경우를 재현했다. 이스케이프된 NUL이 있을 수 있는 문서에서만 `json_each`로 전체 키와 인덱스 타입을 대조한다.
- [MySQL JSON 값의 속성](https://dev.mysql.com/doc/refman/8.4/en/json-attribute-functions.html)을 조회했을 때 `9007199254740993`이 `UNSIGNED INTEGER`였다. 정수 유형 이름만으로 배제하지 않고 원래 숫자가 부호 있는 64비트 범위에 드는지 검사한다. JSON 함수와 연결의 문자열 비교 규칙도 맞춘다.
- PostgreSQL에서는 다른 키에 [NUL 이스케이프](https://www.postgresql.org/docs/current/datatype-json.html)가 있어도 정상 키를 조회할 수 있게 JSON을 읽는 동안에만 표현을 바꾼다. 실제 역슬래시와 이스케이프를 구분하고 추출한 문자열에는 `COLLATE "C"`를 지정한다. JSON의 `-0`은 숫자로 읽을 때 0으로 정규화한다. 문자열 `"-0"`은 그대로 두고 일반 정수 파싱 규칙으로 거부한다. [상수식 사전 평가](https://www.postgresql.org/docs/current/functions-conditional.html#FUNCTIONS-CASE)로 `1e+2`가 정수 변환 오류를 낸 사례 때문에 유효한 토큰이나 NULL에만 형변환을 적용한다.

[부분 수정](MODELS.md#json-경로와-부분-수정)은 DB별 JSON 변환으로 다른 숫자의 자릿수가 바뀌지 않도록 한 행의 원문을 잠금 안에서 처리한다. [저장과 조회의 차이](DATABASES.md#json-문서와-없는-값)와 전체 문서 전송 비용을 함께 고려한다.

## P21 이후 ORM 작성 방식 비교

[Shop 상품 조회](../examples/shop/src/catalog.rs)에서는 한두 열로 조건과 순서만 지정한다. [승인 보고서](../examples/shop/src/approval.rs)에서는 같은 구매 열이 조건, 그룹 키와 집계에 반복해서 등장한다. [Books](../examples/books/src/book.rs)는 책을 읽을 수 있어도 본인이 등록한 책만 내 서재에 넣는다. 이 차이에 맞춰 [세 표기](MODELS.md#모델에서-조건과-정렬-선택하기)를 선택했다.

| 사용 상황 | 선택과 이유 |
| --- | --- |
| 한 번의 조건과 정렬 | `Product::filter(\|p\| p.stock.gt(0)).desc(\|p\| p.price)`처럼 모델에서 시작한다. 이미 조건이나 권한을 적용한 조회에는 `filter_with`로 조건을 더한다. 일반 필터 값과 클로저의 타입을 같은 인자에서 추론할 필요가 없다. |
| 여러 조건·집계·관리 열 | `let p = Purchase::cols();`로 묶음을 빌려 쓴다. [Diesel의 테이블 모듈](https://docs.rs/diesel/latest/diesel/macro.table.html)은 한 테이블의 열을 한꺼번에 가져올 수 있다. Nuages에서는 두 모델의 `id`나 지역 변수 `price`가 겹치지 않게 모델별로 접근한다. |
| 기존 설정이나 공유 조건 | `Purchase::CURRENCY` 등 기존 상수를 그대로 쓴다. 세 표기는 같은 열을 선택하므로 별도의 SQL 컴파일러나 이름 조회가 필요 없다. |

[Rust의 비교 연산](https://doc.rust-lang.org/std/cmp/trait.PartialOrd.html#method.gt)은 `bool`을 돌려준다. DB에서 평가할 조건은 `gt(0)`처럼 만들고 `&`, `|`, `!`로 조합한다. 호출할 때마다 별도 문법을 해석하는 쿼리 매크로는 도입하지 않았다.

[Django의 정렬](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#order-by)과 [Diesel의 정렬](https://docs.rs/diesel/latest/diesel/query_dsl/trait.QueryDsl.html#method.then_order_by)은 `order_by`를 다시 쓰면 이전 정렬을 교체한다. P58까지 Nuages는 이전 기준을 누적했다. 공용 조회에 기본 정렬이 있으면 호출자가 요청한 정렬이 동점에만 적용되고, 먼저 고유 키로 정렬한 경우에는 효과가 없었다. P60부터 `order_by`는 정렬을 교체하고 `then_by`는 추가한다. 기존 목록의 첫 기준과 페이지 경계를 유지하는 [전환 방법](UPGRADING.md#p60-정렬-호출-옮기기)을 제공한다. 상위 n개만 필요하면 `limit(n)`, 다음 페이지의 유무도 필요하면 `page`를 사용한다.

이 비교는 API의 사용성과 의미를 다룬다. [동일 SQL과 결과 비교](../crates/nuages/tests/storage/resource_reads.rs)는 이 예제의 동등성을 확인한다. 프레임워크 사이의 성능 순위나 IDE별 자동완성은 측정하지 않았다.

## P18 소비 앱과 Django 비교

2026-12-26 UTC에 [P18 통합본](https://github.com/progresshans/nuages/tree/f42695901ce46dbc53d38e516ca20776f5fd41c7)을 [Django 안정판 6.1.4](https://docs.djangoproject.com/en/6.1/releases/6.1.4/)의 공개 동작과 대조했다. 소스 분석과 기존 실행 기록의 재검토다. 아래의 동시 실행 가능성과 API 제약은 정적 분석이고 [실제 P18 전환 시험](RELEASE.md#p18-기존-앱-이전과-운영)은 별도다. Django와 동일 환경의 처리량 순위나 기능 완성률을 산출하지 않았다.

[이전 비교](#p14-소비-앱으로-확인한-조합-문제) 이후 P15에서 경로 이름·링크·필터 별칭, 수동 JSON 계약과 관계 ID 입력·중첩 응답이 개선됐다. P16의 직원별 CRUD·변경 감사·관리 홈과 재사용 모듈, P17의 관계 묶음 읽기, P18의 이전·복구는 대표 앱에서 쓸 수 있다. 단순 CRUD를 확장할 때 반복되는 작업을 [다음 단계](ROADMAP.md#p19부터-p26까지-orm과-마이그레이션)의 우선순위로 삼았다.

| 앱에서 하려는 일 | P18에서 확인한 차이와 개선 방향 |
| --- | --- |
| 같은 조회로 화면과 통계 만들기 | [Supply](https://github.com/progresshans/nuages/blob/f426959/examples/supply/src/restock.rs#L77-L100)는 부족 조건을 두 번 작성한다. `ResourceQuery`는 단건·페이지·개수로 끝난다. 일반 저장과 등록된 리소스의 권한 차이를 지키며 [조회 조건을 다시 쓰고](https://docs.djangoproject.com/en/6.1/topics/db/queries/#filtered-querysets-are-unique) 페이지·계산으로 확장할 수 있어야 한다. 핸들러에 별도 제한이 있는 뷰 전용 리소스는 독립 보고서로 간주하지 않는다. |
| 통화별 구매 통계 | [Shop](https://github.com/progresshans/nuages/blob/f426959/examples/shop/src/spending.rs#L46-L143)은 저장 모델 8개를 직접 등록하고 회원 범위를 결정한다. 관계·그룹 집계·순위·상관 조회는 가능하다. [그룹 키 정렬과 전체 반환](https://github.com/progresshans/nuages/blob/f426959/crates/nuages/src/data/query/aggregate.rs#L292-L348) 때문에 집계 순으로 상위 10개만 요청하기 어렵다. [Django annotate 이후 정렬](https://docs.djangoproject.com/en/6.1/topics/db/aggregation/#order-by)처럼 결과를 다시 조합하는 것이 우선이다. |
| 관리자 설정을 공개 목록에 재사용 | [Resource](https://github.com/progresshans/nuages/blob/f426959/crates/nuages/src/resource/mod.rs#L416-L434)는 검색·필터·정렬의 마지막 열만 남기고 관리자는 검색과 필터를 추가한다. 선언 방법과 검증은 공유하되 관리자의 추가 옵션을 공개 목록에 자동 노출하지 않는다. |
| 공지 현황을 명령과 화면에서 비교 | [Desk Kit](https://github.com/progresshans/nuages/blob/f426959/examples/desk-kit/src/lib.rs#L82-L126)의 CLI는 쓰기 명령으로 전체와 게시 건수를 각각 센다. [PostgreSQL](https://www.postgresql.org/docs/17/transaction-iso.html#XACT-READ-COMMITTED)과 [MySQL](https://dev.mysql.com/doc/refman/8.4/en/innodb-consistent-read.html)의 READ COMMITTED에서는 중간 삽입으로 두 번째 건수가 첫 번째보다 클 수 있다. 관리자 화면처럼 사용자별 읽기 스냅샷에서 두 집계를 수행해야 한다. |
| 다음 페이지를 보여 주기 | Board 댓글·Agenda 일정·Supply 재고 현황에서 JSON을 다시 해석하고 이전·다음 링크를 각각 만든다. ORM의 페이지에는 번호가 없고 Shop은 별도 목록 타입도 사용한다. 페이지 메타데이터, 이동, 링크를 재사용하고 원본 모델과 공개 값은 구분한다. |
| 깊은 검색의 비용 | [P17 원본 집계](LOAD.md#p17-검색-페이지-비교)는 4,800건 중 200페이지를 비교했다. 행 규칙이 없으면 전달 4,001→21행, 동일 계측 콜백을 유지하면 판정 4,021→4,001회다. 실제 가림이 있는 SQLite 검색의 p95는 증가했다. [Shop](LOAD.md#shop-지출-보고서의-조회-비용)의 주문별 반복 조회를 줄여 SQLx 이벤트 중앙값이 38회 줄었다. 드라이버 교체보다 조회 방식과 전달량을 먼저 본다. |
| 기존 데이터 유지 | [고유 품번](https://github.com/progresshans/nuages/blob/f426959/examples/supply/src/inventory.rs#L6-L20)은 일반 열 이름 변경의 범위 밖이다. 과거 상태에 의존한 [데이터 변환](https://docs.djangoproject.com/en/6.1/topics/migrations/#historical-models)과 이력 압축, 실제 배포 분기의 대사가 필요하다. 파일 비교와 설치 상태·데이터 대조를 구분한다. |

### 데이터 기능 이후에 다시 볼 영역

- **입력과 API** · 모델 공개 필드, 읽기 전용 `schema!`, 리소스별 `with_schema`, 사용자 DTO의 JSON 스키마를 목적에 따라 구분한다. [Shop](https://github.com/progresshans/nuages/blob/f426959/examples/shop/src/orders.rs#L14-L57)의 양수·비음수 형식 패턴은 앱 src에서 각각 15·10번 나온다. [Agenda](https://github.com/progresshans/nuages/blob/f426959/examples/agenda/src/talks.rs#L50-L64)와 Shop은 같은 스키마 생성기를 따로 구성한다. 자동 입력의 문자열 정수와 DTO의 숫자, 날짜·금액·키 전송 방식, 모델 길이·폼 검증·OpenAPI의 재사용을 개선한다. 사용자 정의 목록은 명세와 성공 응답을 함께 확인한다. [DRF도 중첩 쓰기](https://www.django-rest-framework.org/api-guide/serializers/#writable-nested-representations)는 생성·수정 의미를 직접 정의한다. 부모와 자식의 흔한 반복 입력부터 다룬다.
- **관리자·계정·화면** · 기본 직원 권한과 변경 기록은 간단히 유지한다. [Django 관리자](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/)의 요청별 폼과 검색 확장, 계산 열, 전용 입력, 동적 메뉴와 [FormSet](https://docs.djangoproject.com/en/6.1/topics/forms/formsets/)을 검토한다. 신규 템플릿의 `record`·`links`와 기존 관리자·첨부의 `article` 표현을 정리한다. 계정 타입과 별도 프로필을 가입 과정에서 연결한다. 번역 추출과 누락 진단도 검토한다.
- **HTTP와 클라이언트** · 공개 GET과 인증된 쓰기를 구별한다. 비회원 문의·신청, 공급자 웹훅, 요청별 상태와 응답을 다룰 [미들웨어](https://docs.djangoproject.com/en/6.1/topics/http/middleware/)는 각각 별도의 사용 사례다. API 전용 실행과 HTML 관리자를 유지하며 React 어댑터·클라이언트 생성·SSR·HMR은 실제 수요에 맞춘다.
- **운영** · [Django Tasks](https://docs.djangoproject.com/en/6.1/topics/tasks/)는 운영 워커를 외부에 맡긴다. Nuages는 큐와 워커·재시도·전달 불명 대조를 제공한다. 로컬 알림 `jobs`와 `tasks`의 이름, 전체 입력과 요약 페이지 차이를 명확히 한다. 요청 ID 조회 비용, 보고서 캐시 무효화, 대표 이미지와 일반 첨부의 저장 수명, 대형 파일 전송과 실제 외부 SMTP·버킷은 별도로 평가한다.
- **개발 도구와 배포** · Board 예제 외에 빈 앱과 API 시작점, 모듈 생성·자동 재시작·명령별 도움말, 임시 DB와 테스트 계정 준비, 쿼리 수 관측이 필요하다. [Django 테스트 도구](https://docs.djangoproject.com/en/6.1/topics/testing/tools/)와 [재사용 앱](https://docs.djangoproject.com/en/6.1/intro/reusable-apps/)처럼 독립 앱에서 실습한다. 소스 묶음과 레지스트리 발행, 장기 지원·외부 운영 증거는 구분한다.

**리팩토링 근거** · P14 이후 첫 부모 기준 PR 47개(#129~#175)에서 `app.rs` 12회, `resource/mod.rs` 10회, `resource/http.rs` 8회 변경됐다. `data/query.rs`와 `resource/read.rs`가 5회, `resource/read.rs`와 `resource/report.rs`가 4회 함께 바뀌었다. 파일 길이나 변경 횟수를 기준으로 분리하지 않는다. 공통 조회·페이지·전송 규칙부터 정리하고 앱 조립과 요청 처리의 경계를 살핀다. 엔진별 DDL, HTML 빈 값과 JSON NULL, 업무별 권한과 외부 전달 복구의 차이는 보존한다.

## P5 범용성 검토

[설계 기준](https://github.com/progresshans/nuages/blob/87d9573f8671a759c4d4de93af4e33330f4e4b03/docs/ROADMAP.md#L54-L84)과 [검토한 P5 소스](https://github.com/progresshans/nuages/tree/ed9d3fc61187ff6b5ac170289f49d685e4e430a1)를 대조했다. 단계표의 여섯 행과 [제품 결정](DECISIONS.md#채택한-일곱-가지)의 일곱 행은 같았다. 실제 차이는 사용자가 호출할 수 있는 기능에서 발견했다. 아래 결과는 당시 개발판에 대한 기록이다. 이후 계획이 구현되면 해당 기능의 현행 문서에서 상태를 확인한다.

**실행 조건** · 2026-12-19 UTC, macOS ARM64, Rust 1.100.1과 기본 SQLite 구성. 독립된 소스 복사본에서 Board 일반 통합 검사 19개와 Shop SQLite 업무 검사를 실행했다. 두 앱의 `describe` 결과는 openapi-spec-validator 0.9.0에서 구조 오류가 없었고 문서별 작업 ID가 고유했다. Board 15경로·20작업, Shop 11경로·12작업이다. 명세 형식 검사는 모든 권한별 응답을 입증하지 않는다. Linux·서버 DB·React·설치와 복원은 [이전 실행](RELEASE.md#검토-기준과-실행-결과)을 참조했다.

별도 행사 예제에서 공개 API로 프로젝트를 구성하고 실제 라우터와 SQLite를 사용했다. 브라우저에서 전송할 일반 필드와 미선택 체크박스를 테스트 클라이언트로 제출했다. 다음은 재현에 필요한 선언과 관측값이다. 이 실험용 앱을 저장소나 CI에 추가하지 않았다.

| 사례 | P5 관찰 결과 | 영향을 받는 설계 |
| --- | --- | --- |
| Event에 제목·장소·선택 좌석 수·메모·승인 여부·버전 등록 | [JSON 생성](../crates/nuages/src/resource/bind.rs)으로 세 선택값을 null로 저장하면 201이다. 같은 폼을 열어 빈 정수를 보내면 생성·수정 모두 422였다. 좌석 수를 50으로 채워 수정하자 303 이후 메모는 빈 문자열, 미결정 승인은 false가 됐다. | [P6 입력 보존](MODELS.md#p6-선택-입력의-저장-의미) |
| JSON으로 메모만 지우기 | 명시한 키만 null이 되고 승인 값은 유지됐다. 이전 버전으로 재전송하면 409였다. | 버전과 누락의 기존 의미 유지 |
| `Route::get`으로 `/guide/{slug}/` 등록 | 계정 모듈 없이 등록할 수 없었다. 익명 숫자 주소는 401, 로그인 후 숫자는 200, `jazz`는 404, 숫자 주소에 `?q=abc`를 더하면 400이었다. 명세도 숫자 경로를 요구했다. | [P6 서비스 경로](WEB.md#p6-공개-경로와-입력-선언) |
| 일반 모델·계정 확장 | 공개 필드가 없는 Track의 `schema init`은 거부했다. Event는 기존 목록에서 읽기 전용 선언을 생성했다. 계정 공개 열에 `display_name`을 추가하거나 Talk에서 일반 관계 `track(id, name)`를 중첩하면 등록을 거부했다. | [스키마](MODELS.md#p10-스키마-확장) · [계정](SECURITY.md#p11-계정과-조직별-업무-권한) |
| 행사 검색과 운영자 동작 | `search(title)` 다음에 `search(room)`을 지정하면 제목 Jazz는 0건, 장소 Hall은 1건이었다. 같은 리소스의 두 전이, 읽기 전용 리소스와 관리자 조합을 거부했다. | [관리자](WEB.md#p12-조직별-관리자) |
| 조직별 Pass 발급 | 자동 리소스 등록은 거부했다. 일반 명령에서 웹에 등록한 Event 조회는 금지됐고 저장 전용 Track 조회는 가능했다. 범위를 지정한 뒤 Pass와 감사·알림을 저장했다. 같은 큐를 두 번 처리해 첫 호출에서만 전달됐다. | [권한과 명령](API.md#p10-자동-처리를-교체하는-경계) |
| 같은 선행 이력에서 8가지 변경 생성 | nullable 열을 끝·중간에 선언한 두 경우와 제약 없는 텍스트의 명시적 이름 변경은 성공했다. 기존 열에 인덱스 추가, 복합 UNIQUE 추가, 문자열 길이 40→80, 기본값 false인 필수 열 추가, 정수 열의 명시적 이름 변경은 거부했다. 이 관찰은 이력 생성 단계까지다. | [기존 데이터 변경](DATABASES.md#p8-기존-테이블-변경) |

### Django와 비교한 업무

[공식 6.1 문서](https://docs.djangoproject.com/en/6.1/)와 Django 6.1.4, Python 3.13.3, 메모리 SQLite 3.49.2를 사용했다. 아래 왼쪽은 직접 실행한 Django 사례다. 오른쪽은 위 실험과 Nuages 공개 API를 대조한 결과다. 실행 속도나 전체 기능의 백분율을 산출하지 않았다.

| Django에서 확인한 동작 | Nuages P5와의 차이 |
| --- | --- |
| [모델 필드](https://docs.djangoproject.com/en/6.1/ref/models/fields/)에 UUID, 날짜·시각·일시, Decimal과 JSON을 저장·재조회했다. [AbstractUser](https://docs.djangoproject.com/en/6.1/topics/auth/customizing/)에 표시 이름을 선언했다. | 현재 정수 ID·참조를 사용한다. Shop의 금액은 통화와 최소 단위 정수다. 계정 표식과 테이블을 바꿀 수 있으며 추가 프로필은 별도 모델에 둔다. |
| [ModelForm](https://docs.djangoproject.com/en/6.1/topics/forms/modelforms/)에서 `null=True, blank=True`인 빈 숫자·메모·미결정 불리언이 유지됐다. [관리자](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/)에 두 작업과 목록 편집을 등록하고 두 열을 검색했다. 인라인 폼셋으로 자식 2건을 저장했다. | 선택값 보존과 관계 편집의 차이가 드러났다. Django 관리자 설정 검사와 폼셋 실행을 했으며 관리자 브라우저 제출은 검사하지 않았다. |
| [집계](https://docs.djangoproject.com/en/6.1/topics/db/aggregation/)와 [표현식](https://docs.djangoproject.com/en/6.1/ref/models/expressions/)으로 건수 2·합계 22.33·최고가 이름을 SQL 한 번에 조회했다. 그룹 순위 1·2, 조건부 좌석 50→49, [관계 조회](https://docs.djangoproject.com/en/6.1/ref/models/querysets/#prefetch-related) 2회도 확인했다. | 건수·존재 조건·키별 묶음 갱신은 제공한다. 일반 집계·윈도·계산식과 관계 사전 조회를 앱에서 조합하기 어렵다. 이 예의 SQL 횟수는 다른 질의의 고정 목표가 아니다. |
| [마이그레이션](https://docs.djangoproject.com/en/6.1/ref/migration-operations/)이 길이·인덱스·고유 제약을 감지했다. 적용·역적용 후 제약과 기존 행을 확인했다. [중첩 트랜잭션](https://docs.djangoproject.com/en/6.1/topics/db/transactions/)을 취소하자 외부 콜백만 실행됐다. | P5의 실패 롤백과 DDL 재개는 적용 완료한 이력의 역실행과 다르다. Django의 길이는 모델 상태로 확인했으며 SQLite가 같은 물리적 길이 제약을 강제한다고 추론하지 않는다. |
| [공개 뷰](https://docs.djangoproject.com/en/6.1/topics/http/urls/)로 `/guide/jazz/?q=live`를 익명 호출해 200과 두 입력값을 확인했다. | Nuages의 공개 글 조회는 동작한다. 직접 등록하는 서비스 뷰의 계약이 좁다. |

**공식 문서에서 확인한 범위** · Django에는 [관리 이력](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/#logentry-objects)이 있지만 [객체 권한의 실제 판정](https://docs.djangoproject.com/en/6.1/topics/auth/customizing/#handling-object-permissions)은 별도 구현이 필요하다. [복합 PK](https://docs.djangoproject.com/en/6.1/topics/composite-primary-key/)의 관계·관리자 제약과 [비동기 트랜잭션](https://docs.djangoproject.com/en/6.1/topics/async/)의 제약도 있다. [Tasks](https://docs.djangoproject.com/en/6.1/topics/tasks/)는 운영 워커를 포함하지 않는다. Nuages가 비동기 명령에서 객체·필드 정책, 버전, 필수 감사와 알림을 연결한 것은 유지할 장점이다.

API 비교에서는 [DRF ModelSerializer](https://www.django-rest-framework.org/api-guide/serializers/#modelserializer)와 [ViewSet](https://www.django-rest-framework.org/api-guide/viewsets/)을 별도 라이브러리로 보았다. DRF의 [내장 명세 생성 안내](https://www.django-rest-framework.org/api-guide/schemas/)도 구분한다. DRF를 실행한 결과는 없다. Nuages의 [Shop 입력·영수증](../examples/shop/src/orders.rs)과 [명세 연결](../examples/shop/src/routes.rs)은 앱이 직접 작성한 사례다.

**운영과 확장 비교** · [Django 미들웨어](https://docs.djangoproject.com/en/6.1/topics/http/middleware/), [폼 검증](https://docs.djangoproject.com/en/6.1/ref/forms/validation/), [정적 파일 수집](https://docs.djangoproject.com/en/6.1/ref/contrib/staticfiles/), [번역](https://docs.djangoproject.com/en/6.1/topics/i18n/translation/)은 P10~P13에서 사용자 앱이 교체할 부분을 판단하는 참고 사례다. [파일 저장소](https://docs.djangoproject.com/en/6.1/ref/files/storage/), [메일](https://docs.djangoproject.com/en/6.1/topics/email/)과 [캐시](https://docs.djangoproject.com/en/6.1/topics/cache/)는 제공자 선택 방식이 다르다. Nuages는 [P13](ROADMAP.md#p13-파일과-비동기-작업)에서 일반 문서용 S3, SMTP, Redis 호환 캐시를 선택할 수 있다. 공급자 지원 범위와 데이터 전환은 제품별로 확인한다. [배포 검사](https://docs.djangoproject.com/en/6.1/howto/deployment/checklist/)와 [지원 기간 안내](https://www.djangoproject.com/download/#supported-versions)는 P14에서 확인할 운영 경험으로 남긴다. [다중 DB](https://docs.djangoproject.com/en/6.1/topics/db/multi-db/)처럼 현재 채택하지 않은 기능은 비교표에 있더라도 필수 검증으로 확대하지 않는다.

### P14에서 다시 본 구현 범위

위 표는 P5 당시 비교다. 같은 업무에 대해 현재 선택할 수 있는 공개 API와 제약을 다시 나눴다. P6~P13에서 구현한 동작은 각 단계의 사례를 참조한다. 모든 Django 검사나 생태계 패키지를 다시 실행한 결과는 아니다.

| 업무 | 현재 지원 | 남은 범위 |
| --- | --- | --- |
| 모델·계정 | [날짜·소수점·JSON·UUID](DATABASES.md#p7-타입별-왕복과-호환), [공개 계정 키 전환](UPGRADING.md#공개-계정-키를-바꾸는-앱) | 임의의 계정 열과 관계 구성, 범용 복합 기본 키 |
| 입력·관리자 | [빈 값 구분](MODELS.md#p6-선택-입력의-저장-의미), [일괄 작업과 인라인](WEB.md#p12-조직별-관리자), 역할별 조회·쓰기 | 관계 인라인은 부모 아래 한 단계다. 임의 깊이의 중첩 쓰기는 별도 결정이다. |
| 조회·쓰기 | [관계 묶음 조회와 집계](MODELS.md#p9-복합-조회와-집계), 순위·조건부 갱신과 [예약 경쟁](LOAD.md) | 일반 SQL의 모든 표현을 지원하지 않는다. 다중 DB 연결과 분산 트랜잭션은 별도 수요를 검토한다. |
| 이전·복구 | [열과 제약 변경, 이력 병합](DATABASES.md#p8-기존-테이블-변경), [복원본 대조](RECOVERY.md) | 역연산이 있는 변경만 되돌린다. 모든 변경의 무중단 적용이나 자동 롤백을 보장하지 않는다. |
| 공개 화면·별도 앱 | [직접 만든 뷰](API.md#p10-자동-처리를-교체하는-경계), [도서 예제](../examples/books/README.md), [Board 클라이언트](../examples/react/README.md) | 클라이언트 생성은 선택한 작업에 한정된다. 일반 SDK와 SSR·HMR 통합은 보류한다. |
| 운영 지원 | [개발판 설치와 업그레이드](RELEASE.md#p14-개발판-검토), [지원 기준](SUPPORT.md) | 공개 레지스트리 설치와 장기 지원, 실서비스별 장기 부하와 장애 대응은 미확정이다. |

## P14 소비 앱으로 확인한 조합 문제

[분석 기준 f58f4df](https://github.com/progresshans/nuages/tree/f58f4dff63569158766bc629f6531a413cb0fb0b)에서 독립 Rust 앱과 SQLite로 확인했다. 비교용 버전은 Django 6.1.4, Django REST framework 3.18.3, FastAPI 0.168.4다. 아래는 수정 전의 관찰이다. [후속 단계](ROADMAP.md#p15-기능을-함께-쓸-때의-일관성)에 구현 상태를 기록한다. 운영 애플리케이션의 오류율이나 프레임워크별 속도 순위를 뜻하지 않는다.

| 비교한 업무 | 실제로 관찰한 차이 | 결정 |
| --- | --- | --- |
| 모델에 화면 추가 | 동일한 1건에서 읽기 API 장착 후 직접 트랜잭션의 `count`가 거부됐다. API는 200이고 DDL은 같았다. Django의 관리 사이트 등록 전후 기본 조회는 1건을 유지했다. | 직접 접근 제한을 유지하고 등록한 표현과 권한으로 조회·집계하는 경로와 이전 안내를 제공한다. |
| 앱과 API 버전 | `catalog.items`와 `library.items`가 모두 `items_list`였다. 목록이 받던 `q`를 링크로 만들 수 없었다. `page`라는 필터는 API에서는 등록 거부, HTML에서는 생성한 폼을 제출할 때 400이었다. | [Django URL 네임스페이스](https://docs.djangoproject.com/en/6.1/topics/http/urls/)처럼 모듈을 구분하고 인자를 한 곳에서 정한다. |
| 직접 작성한 경로 | 자동 생성, FormView, 직접 작성한 POST와 PATCH에 입력 6종을 보냈다. 24건 중 길이 0·6과 추가 키 등 명세 위반 5건을 수동 경로가 받아들였다. 문자열 응답 선언에 정수 42도 성공했다. | Serde 역직렬화와 입력 제약을 구분한다. [FastAPI 응답 모델](https://fastapi.tiangolo.com/tutorial/response-model/)처럼 실행 결과와 문서의 일치를 확인한다. 비공개 필드의 거부와 일반 검증 오류는 구분한다. |
| 기존 외래키 연결 | 필수 관계를 중첩하면 읽기 전용을 요구했고, 읽기 전용으로 바꾸면 생성할 수 없었다. 계정 두 개와 빈 검토자도 제약이 있었다. | [DRF 관계 실험](https://www.django-rest-framework.org/api-guide/relations/)에서 성공한 ID 입력과 중첩 응답을 지원한다. 자식의 동시 생성·수정은 별도 문제다. |
| 목록 비용 | 4,800건에서 200페이지의 20건을 읽을 때 검색 유무에 따라 정책이 4,021회 또는 20회 호출됐다. | [조회 측정](LOAD.md#목록의-필터-비용)에서 SQL 실행 횟수와 앱의 판정 비용을 나눴다. [P17 재측정](LOAD.md#p17-검색-페이지-비교)은 행 규칙 없음, 계측용 콜백과 실제 숨김을 구분한다. |
| 관리 사이트·번역 | 두 관리자 목록은 200, 공통 진입점은 404였다. 프랑스어로 언어를 선택해도 앱의 `tr`만 번역되고 기본 버튼은 영어였다. | [Django AdminSite](https://docs.djangoproject.com/en/6.1/ref/contrib/admin/#adminsite-objects)와 비교해 공통 메뉴와 번역 대체 규칙을 우선한다. |
| 템플릿과 위젯 | 일반 도서도 `article`을 참조했다. 실제 열 `cover`와 달리 같은 외부 별칭은 거부됐다. 문자열 길이는 서버에서 검사하지만 기본 입력 위젯에 표시되지 않았다. | 데이터와 버튼·파일 링크를 분리한다. 문자 수 기준이 다른 HTML 위젯에 서버 제약을 기계적으로 복제하지 않는다. |
| 이력과 배포 | 선언 검사와 마지막 이력은 검사 대상이 다르다. 선택 열 추가 후 `check`는 성공하고 `plan`은 거부했다. 이름 변경은 명시적 `Upgrade::rename`을 주면 이력을 만들었다. | 자동 삭제·이름 변경 추측을 피한다. 이전 이력 판독과 읽기 전용 차이 확인을 강화한다. 이 실험은 생성까지 확인했다. [P18에서 보완한 이력 진단](DATABASES.md#선언과-이력의-차이만-확인하기)과 [실제 프로세스 중단·복귀 결과](RECOVERY.md#직접-확인한-중단-지점)는 따로 기록했다. |

**소스와 변경 이력에서 본 경계** · PR #3~#128의 126개 병합 중 `app.rs`는 30회, `spec.rs`는 26회, 두 파일은 14회 함께 바뀌었다. 테스트 모듈도 포함한 값이다. 변경 빈도만으로 파일을 분리하지 않는다. [공통 의미가 달라진 위치](ARCHITECTURE.md#여러-화면과-명령에서-공유하는-결정)를 먼저 고친다. 미들웨어의 사전 통과·사후 관측, 응답 종류, 등록 가능한 명령, 계정의 공개 필드와 모듈 이전 방식은 코드 검토 사항이다.

**비교 기준** · [Django의 객체 권한 확장](https://docs.djangoproject.com/en/6.1/topics/auth/customizing/#handling-object-permissions), [작업 실행의 책임](https://docs.djangoproject.com/en/6.1/topics/tasks/), [관리 명령](https://docs.djangoproject.com/en/6.1/howto/custom-management-commands/), [마이그레이션](https://docs.djangoproject.com/en/6.1/topics/migrations/), [DRF의 버전 선택](https://www.django-rest-framework.org/api-guide/versioning/)을 참고한다. 객체 권한의 모든 경우를 기본 엔진으로 옮기지 않는다. 기존 인증·복구와 DB 워커, 선택형 외부 연동을 유지한다. 한 앱에서 검증한 개발판을 장기 호환, 생태계 패키지, 실제 배포 또는 공식 지원 약속으로 확대하지 않는다.

## 1. 검증 비용을 줄여야 하는 이유

GoDj의 [실행 기록](https://github.com/progresshans/godj/blob/d459e187347b20f1722197c673e9ed84f5360ca2/docs/status/TEST_EVIDENCE.md#L797-L811)과 [이전 행렬](https://github.com/progresshans/godj/blob/d459e187347b20f1722197c673e9ed84f5360ca2/docs/status/TEST_EVIDENCE.md#L862-L870)에서 확인한 사례다. 소스와 분담 방식이 바뀐 과거 실행이므로 동일 조건의 전후 속도 비교로 쓰지 않는다.

| 실행 | 관측한 사실 | 설계에 가져올 교훈 |
| --- | --- | --- |
| 이전 177개 작업 기준 | 전체 경과 7시간 35분 45초 | 모든 조합을 반복하는 의무로 고정하지 않는다. |
| 이후 141개 작업의 한 기준 실행 | 전체 경과 1시간 36분 32초. Linux 러너 합은 36시간 35분 37초, macOS는 5시간 29분 51초 | 사용자가 기다리는 시간과 총 러너 사용 시간을 따로 본다. |
| 다른 141개 작업 실행 | 마지막 ARM64 작업은 준비 가능 시점부터 45분 8초 대기 후 50분 24초 실행 | 실행만 최적화해도 대기열이 병목으로 남을 수 있다. |
| Apple Silicon의 로컬 준비 비교 | 테스트 준비 33.06초에서 19.90초, 전체 실행은 118.79초에서 117.10초 | 준비 비용 감소를 전체 피드백 개선으로 과장하지 않는다. |

이전 검증 계약이 바뀌었는데 과거 행렬을 계속 요구한 테스트가 실제 실패 원인이 된 사례도 있었다. 그래서 새 프로젝트에서는 검사의 목적과 책임을 명시하고 시험의 내부 모양이나 옛 작업 개수를 제품 계약으로 고정하지 않는다. [실행 정책](DELIVERY.md)

## 2. 게시판의 빌드 폴더 공유 실험

질문은 세 DB 기능을 각각 빌드할 때 같은 작업 공간의 산출물을 재사용하는 편이 유리한지였다. 2026-12-19에 로컬 macOS의 별도 Linux arm64 컨테이너에서 이전 Rust 게시판 소스를 빌드했다. CPU 할당은 4개, 컨테이너 메모리 설정은 4400m, Cargo 병렬 작업 수는 4개다. Rust·Cargo 1.100.1, SQLx 0.9.1, 잠금 파일과 소스를 고정했다.

| 같은 회차에서 세 DB를 순차 처리 | 1회차 | 2회차 | 평균 | 회차별 새 컴파일 산출물 이벤트 |
| --- | ---: | ---: | ---: | ---: |
| DB마다 빈 target 사용 | 39.980초 | 41.931초 | 40.956초 | 485 |
| 동일 체크아웃·빈 target 하나 공유 | 25.090초 | 31.448초 | 28.269초 | 201 |
| 공유 target에서 세 check 후 세 build | 36.141초 | 40.794초 | 38.468초 | 362 |
| 공유 빌드 직후 같은 세 build 반복 | 0.281초 | 0.304초 | 0.293초 | 0 |

**실험 해석** — 순차 빌드 시간 합계는 공유 시 평균 12.69초, 약 31.0% 감소했다. 최종 바이너리가 필요한 경로 앞에 같은 기능의 check까지 넣으면 공유 build만 수행한 경우보다 평균 약 10.20초 더 걸렸다. 개발 중 타입 오류만 빠르게 볼 때에는 check가 여전히 유용하다. 독립 러너 3개를 실제 병렬 실행한 시간, 서비스 준비, 테스트 실행 시간, 원격 캐시 업로드·다운로드, 큐 대기, 호스팅 요금은 포함하지 않았다. 두 회차로 일반적인 p95나 실제 CI 절감률을 추정하지 않는다.

**산출물 수**는 Cargo의 `compiler-artifact` 이벤트 중 `fresh=false`인 개수다. 서로 다른 패키지의 수나 rustc 프로세스 수와 동일하지 않다. [30개 호출의 원자료](reference/build-sample.csv)에서 `separate`, `shared`, `check-build`, `warm`은 위 표의 네 행이다.

재현할 때 기존 게시판과 동등한 프로젝트에서 의존성을 먼저 내려받고 네트워크 없는 빌드를 비교한다. 아래 명령의 `$db`를 sqlite, postgres, mysql 순으로 바꾸고, 두 번째 회차에는 역순으로 바꾼다. 회차와 실험 종류마다 새 출력 폴더를 사용하고, 공유하는 실험 내부에서만 같은 경로를 쓴다. check-build는 build와 동일 옵션의 check를 세 DB에서 먼저 실행한다. 각 build 직후 앱의 `describe` 출력이 고정한 리소스 명세와 일치하는지 확인했다.

```sh
CARGO_TARGET_DIR="$target" cargo build --offline --locked \
  --no-default-features --features "$db" --bins --examples --message-format=json
```

경과 시간에는 로컬 컨테이너 실행 호출과 Cargo 완료까지가 포함된다. 리소스 비교는 타이머 밖에서 했다. 의존성 다운로드는 제외했으며 디스크·OS 캐시까지 비우지는 않았다. 기존 프로젝트의 Cargo.lock SHA-256은 `e1f1946c73216931d5d4b58884b6cef8b83ff36773d306366d940dce6c975c65`다.

같은 이름의 서로 다른 실험 프로젝트가 한 Cargo target을 공유했을 때 앞선 실행 파일이 다시 사용된 별도 사례도 있다. 후보와 기준본은 출력 폴더를 분리한다. 최적화의 단위는 같은 소스의 호환 가능한 빌드다.

## 3. 기능과 이식성 실험

`Kit`은 Nuages를 설계하기 전에 사용한 실험용 게시판의 이름이다. 이 실험에서는 애플리케이션·폼·권한 코드를 유지하고 DB 구현을 바꾸어 SQLite 3.54.1, PostgreSQL 16.15, MySQL 8.4.13과 9.7.0에 연결했다. 각 DB 기능으로 나눠 빌드했다.

- 공통 100개 기록은 가입·인증 12, 일반 흐름 70, 관리자 14, 감사 실패 4개다. 조작과 사전 로그인 등이 포함돼 고유 기능 100개를 뜻하지 않는다. 일반 동작 결과가 네 환경에서 같았다.
- 두 세션이 같은 버전을 수정할 때 하나는 200, 다른 하나는 409였다. 감사 삽입 실패 시 변경 전후의 게시글을 대조하고 감사 레코드 27개가 유지됨을 확인했다. 서버 장애·장기 부하·커밋 불명까지 확인한 것은 아니다.
- 직접 작성한 뷰 12개와 OpenAPI 11개 성공 작업을 대조했다. 명세 관련 기록은 세션·로그인을 포함해 13개다. 이식성 추가 기록 14개 중 악센트 대문자 검색 하나가 달랐다. [전체 139개 기록](reference/board-cases.csv)
- 전체 게시판과 별개로 한 실행 파일에 세 드라이버를 포함하고 실행 시 설정만 바꿔 매개변수 41을 전달해 42를 받았다. 단일 바이너리의 게시판 전체, 여러 연결을 쓰는 하나의 업무, 분산 커밋은 미검증이다.
- 기존 실험의 공개 JSON ID는 숫자였다. 새 제품은 [결정 D3](DECISIONS.md)에 따라 문자열을 목표로 한다. 숫자형 API에 이미 의존하는 클라이언트에는 버전 전환이 필요하다.

### 같은 SQL의 다른 결과

- 인라인 FK를 썼을 때 MySQL 8.4.13은 실제 제약 0개, 9.7.0은 1개였다. 명시적 테이블 FK는 둘 다 1개였다. [DB별 근거](DATABASES.md)
- 두 MySQL 모두 `가`를 120회 반복한 결과의 LENGTH는 360, CHAR_LENGTH는 120이었다. 별도 DDL 앞의 INSERT가 ROLLBACK 뒤에도 남았다.
- Café를 CAFÉ로 찾았을 때 기본 LOWER 비교는 SQLite에서만 실패했다. 한글 완성형과 분해형 비교는 네 환경에서 모두 실패했다. 고정한 Unicode 16.0.0의 NFC → casefold → NFC 키를 따로 만들어 비교한 8개 사례는 일치했다. 실제 게시판의 검색 동작을 바꾼 결과는 아니다. [검색 대조 데이터](reference/search.csv) · [SQLite의 유니코드 처리](https://www.sqlite.org/quirks.html#sqlite_does_not_do_full_unicode_case_folding_by_default)

### 라이브러리 교체와 앱의 공개 API 의존성

| 변경 | 관측 | 반영한 설계 |
| --- | --- | --- |
| DB 실행기와 비공개 응답 변환 변경 | 일반 앱 소스는 컴파일. 외부 impl에 의존한 별도 소비자는 E0277 | 일반 앱 API에서 실행기의 구체 타입을 요구하지 않는다. |
| 크레이트 이름을 소비자가 변경 | 매크로의 고정 경로 때문에 E0433 | P0에서 실제 별칭 import 검사 |
| 업무 작업 enum에 Archive 추가 | 기존 match에서 E0004 | 사용자 정의 작업을 등록하고 알 수 없는 작업은 기본 거부 |
| Tag 선언 | 작성자와 버전을 요구한 실험 매크로가 거부 | 기본 모델과 추가 기능 분리 |
| 경로를 /api/에서 /v1/으로 이동 | 첫 구현은 GET 200, JSON POST 415. 등록 정보로 변경 후 POST 201 | 입력 형식을 경로 문자열에서 추론하지 않는다. |
| Axum과 단순 라우터 비교 | 첫 자체 구현에서 HEAD 405, 인코딩된 2는 404. 조정 후 두 라우터와 두 PG 드라이버의 38개 사례 일치 | HTTP 호환성을 소스 호환과 별도로 확인한다. |

여기서 관측한 것은 실험에 사용된 사례들이다. 모든 HTTP 상태·쿠키·헤더·오류·권한과 모든 컴파일 조합이 동일하다는 뜻은 아니다.

## 4. 드라이버 선택 근거

[이전 드라이버 측정의 발췌](reference/drivers.csv)는 게시판의 성능이 아니다. 각 행은 해당 실험의 여러 회차 중앙값이며 단건, 20행 목록, 연결 수와 동시성을 구분한다.

- PostgreSQL의 연결 16개, 동시성 128, 직렬 단건에서 SQLx와 tokio-postgres 처리량 중앙값은 155,693과 158,208 요청/초였다. 파이프라이닝의 이득은 실행 방식까지 바뀐 비교다.
- MySQL 9.7.4의 직접 직렬 비교에서 mysql_async가 단건 약 4.1%, 20행 목록 약 7.8% 앞섰다. 풀과 세션 재설정 조건을 바꾸거나 다른 서버 버전을 사용하면 차이가 달랐다.
- SQLite 3.55.0의 20행 목록에서 rusqlite 워커의 처리량은 두 연결 구성에서 SQLx 직렬 대비 약 1.76배와 2.22배였다. 행 전달 방식도 달랐고 연결 8개 구성의 p99는 각각 약 0.95ms와 0.77ms였다.
- SQLx 0.9.1의 SQLite 기능과 rusqlite 0.44.0은 libsqlite3-sys 요구 버전 때문에 조합되지 않았다. SQLx에 PostgreSQL만 켠 조합은 소형 프로젝트의 컴파일 검사를 통과했다. 같은 네이티브 라이브러리를 붙이는 변경은 [Cargo links](https://doc.rust-lang.org/cargo/reference/resolver.html#links) 호환성도 확인한다.

이 근거로 초기의 세 DB 실행기를 SQLx로 통일한다. 실제 전환은 [교체 기준](ARCHITECTURE.md)을 따른다. 이전 이식성 실험 전체 묶음의 SHA-256은 `ca351d01c71bfeeaabad8da48b8cca18d6dd2b4bc39d00c5228a32c5c9939f92`다. 이 저장소에는 해당 실험의 구현체와 전체 로그 대신 위 선택을 이해하는 데 필요한 요약과 작은 원자료만 보관한다.

## 5. 구현 전 검토에서 확인한 동작

아래는 [`35ec90d`](https://github.com/progresshans/nuages/tree/35ec90d926f5142b632cb75d0f162c5c464dc58e) 시점의 예시를 검토한 독립 실험이다. 이전 검토서에서 제안한 외부 서버용 ORM 단독 사용은 제품 범위에서 제외했다. 별도 크레이트 실험은 한 프레임워크 프로젝트에서도 생기는 타입·이름·권한 문제를 보여 준다. 실제 제품이 아래 결함이나 해결책을 그대로 가지고 있다는 뜻은 없다.

### Rust와 데이터 표현

| 조건 | 관측 | 설계에 반영한 점 |
| --- | --- | --- |
| Rust 1.100.1에서 앱이 외부 trait을 외부 모델에 구현 | E0117. 같은 모델과 trait의 중복 구현은 E0119. 앱 소유 정책 타입 두 개는 컴파일·실행 성공 | 앱이 이름 있는 사용처에 로컬 정책 타입을 제공한다. |
| `Key<M>`에 단순 파생 Copy·Clone, 모델은 String 소유 | 키를 두 번 전달할 때 E0382. 정수 표현에 맞춘 수동 구현은 성공, 타 모델 키 혼용은 E0308 | 모델 전체의 Copy 제약을 피한다. |
| Serde 1.0.230, serde_json 1.0.157 | 기본 `Option<Option<String>>`에서 누락·null 모두 None. 키 존재 여부를 먼저 처리하면 Keep·Set(None)·빈 문자열·일반 값을 구분 | 변경 입력 상태를 따로 둔다. |
| 중첩 중복 키와 비공개 멤버 | 해당 구조체로 직접 읽으면 중복 오류, Value를 통하면 마지막 값만 남음. 파생 Serialize는 비공개 멤버까지 포함 | 키가 지워지기 전에 확인하고 정책을 통과한 표현만 직렬화한다. |
| Node 24.11.1 | 😀 61개가 UTF-16 122단위, scalar 61개, UTF-8 244바이트. 한글 `가`는 분해 시 scalar 2개. 숫자 9007199254740992와 그 다음 수가 같게 읽히지만 문자열은 구별 | 길이 규칙과 입력 위젯을 구분하고 공개 ID는 문자열을 쓴다. |

[Rust 구현 규칙](https://doc.rust-lang.org/reference/items/implementations.html#orphan-rules) · [Serde 기본 처리](https://serde.rs/field-attrs.html) · [JSON 중복 키](https://www.rfc-editor.org/rfc/rfc8259.html#section-4) · [문자열 길이](https://infra.spec.whatwg.org/#string-length)

### SQL, 관계와 발급 이력

SQLite 3.49.2와 3.54.0에서 작성자 9의 글 1·2를 만든 뒤 글 2를 삭제했다. 같은 작성자가 다른 글을 쓴 다음 과거 편집 화면의 `id=2 AND owner=9 AND rev=1` 조건으로 변경했다. 이전 게시판은 이미 AUTOINCREMENT를 썼다. 이 실험은 테이블 재작성까지 포함해 무엇을 보존해야 하는지를 보여 준다.

| SQLite 키와 교체 방식 | 새 ID | 과거 조건으로 변경된 행 |
| --- | ---: | ---: |
| INTEGER PRIMARY KEY | 2 | 1 |
| AUTOINCREMENT | 3 | 0 |
| AUTOINCREMENT, 남은 행만 복사해 테이블 교체 | 2 | 1 |
| 해당 사례에서 교체 전 최대 발급 번호까지 보존 | 3 | 0 |

다음 비교는 SQLite 3.49.2, PostgreSQL 16.15, MySQL 9.7.0의 빈 DB에서 실행한 SQL이다. 제품 ORM으로 생성한 쿼리는 아니다.

| 사례 | SQLite | PostgreSQL | MySQL |
| --- | ---: | ---: | ---: |
| Cafe·Café·CAFE·끝 공백이 있는 Cafe의 기본 DISTINCT 개수 | 4 | 4 | 2 |
| 비교 규칙을 각각 BINARY·C·utf8mb4_0900_bin으로 지정 | 4 | 4 | 4 |
| 타 조직의 상품을 참조한 행 수. 상품 ID만 FK로 지정 | 1 | 1 | 1 |
| 동일한 입력에 조직·상품 복합 FK 적용 | 0 | 0 | 0 |
| LEFT JOIN에서 하위 조회 조건을 ON에 둔 경우 남은 부모 수 | 2 | 2 | 2 |
| 같은 조건을 WHERE로 옮긴 경우 | 0 | 0 | 0 |
| 수량 5인 항목 둘과 태그 셋을 조인한 합계 | 30 | 30 | 30 |
| 같은 조인에 SUM(DISTINCT 수량) 적용 | 5 | 5 | 5 |
| 태그 유무를 EXISTS로 분리한 합계 | 10 | 10 | 10 |

기본 비교는 각각 BINARY, en_US.utf8, utf8mb4_0900_ai_ci였다. 네 문자열로 유니코드 전체 동등성을 보장할 수 없다. [MySQL 비교 규칙](https://dev.mysql.com/doc/refman/9.7/en/charset-collation-names.html) · [외부 조인](https://www.postgresql.org/docs/16/queries-table-expressions.html) · [발급 번호](https://sqlite.org/autoinc.html)

### HTTP와 템플릿

- Axum 0.8.9, Tower 0.5.3에서 특정 경로의 본문 한도를 시험용 3 MiB로 정했다. 2,097,152바이트는 세 경로 모두 200이었다. 2,097,153바이트는 원 요청에서 200, 본문만 새 요청에 옮긴 경로와 레이어 적용 뒤 등록한 경로에서 각각 413이었다. 이 수치를 제품 상한으로 채택하지 않는다.
- GET 경로의 HEAD는 200, OPTIONS·POST는 405였으며 Allow는 GET과 HEAD였다. 자동 OPTIONS와 CORS 처리는 자체 등록 정보로 확인한다.
- MiniJinja 2.24.0의 `A & B` 출력은 `detail.html`과 `detail.html.j2`에서 `A &amp; B`, `detail.tpl`과 확장자 없는 이름에서 원문이었다. [기본 동작](https://docs.rs/minijinja/2.24.0/minijinja/fn.default_auto_escape_callback.html)

## 6. 실제 연결과 통합 빌드 실험

이전 실험과 같은 SQLx 0.9.1의 기본 기능 해제·Tokio·DB 기능만 사용한 별도 예제에서 신규 MySQL 9.7.0 계정의 첫 TCP 연결은 인증 기능 구성 오류로 실패했다. 컴파일과 테스트 목록 확인은 성공한 상태였다. 이전 게시판의 성공 당시 캐시 상태는 알 수 없다. [MySQL 인증 캐시](https://dev.mysql.com/doc/refman/9.7/en/caching-sha2-pluggable-authentication.html) · [해당 드라이버의 처리](https://raw.githubusercontent.com/launchbadge/sqlx/30f4eae0793ecaafbf6808623c84ff57e8001222/sqlx-mysql/src/connection/auth.rs)

서버용 드라이버에 `tls-rustls-ring-webpki`를 포함한 별도 시험에서 임시 CA와 서버 인증서를 사용했다. PostgreSQL 16.15는 `verify-full`, MySQL 8.4.13과 9.7.0은 `VERIFY_IDENTITY`를 사용하고 활성 TLS 세션을 확인했다. 서버와 메모리 SQLite에서 바인딩한 41을 트랜잭션 안에 삽입·조회하고 롤백 뒤 행이 없는 것을 확인했다. 개별·통합 빌드 모두 실제 실행했다. 전체 게시판 통합 바이너리, 잘못된 인증서·주소 거절과 운영 중 교체·장애 복구는 미검증이다.

### 이미 출력 폴더를 공유한다면

소형 테스트 앱에서 DB별로 기능을 바꿔 순차 빌드 세 번을 한 경우와, 같은 세 테스트를 한 번에 빌드한 경우를 비교했다. Linux arm64, Rust·Cargo 1.100.1, CPU 4개, 컨테이너 메모리 3250m, 작업 수 4개였다. 의존성을 미리 받고 테스트 프로필 디버그 정보와 증분 빌드를 껐다. `cargo test --lib --no-run --offline --locked` 호출부터 반환까지 측정했다. 방법별·회차별 빈 target으로 시작해 개별 세 빌드끼리는 공유했다. 빌드 순서와 DB 순서를 바꿨고 OS 캐시는 비우지 않았다.

| 비교 범위 | 개별 순차 평균 | 통합 평균 | 평균 시간 감소율 |
| --- | ---: | ---: | ---: |
| 첫 4쌍. 마지막 통합 빌드에 이미지 다운로드가 겹침 | 13.333초 | 11.033초 | 17.25% |
| 다운로드가 끝난 뒤 재측정 4쌍 | 15.966초 | 11.052초 | 30.78% |
| 전체 8쌍 | 14.650초 | 11.043초 | 24.62% |

[회차별 결과](reference/driver-test-builds.csv)의 `first`는 먼저 빌드한 방식, `driver_order`는 개별 빌드 순서, `overlap=1`은 다른 다운로드와 겹친 경우다. 8쌍 중 7쌍에서 통합이 빨랐다. 새 산출물 이벤트는 161개에서 149개로, 테스트 파일 합계는 30,390,408바이트에서 18,714,360바이트로 줄었다. 실행할 파일과 실제 테스트 이름을 대조했다. 제어용 빈 구성과 TLS 미포함 실패 구성은 이 비교에 넣지 않았다.

이 표에 서비스 준비·실제 테스트 실행·원격 캐시·큐 대기 시간은 포함되지 않는다. 이전 게시판의 폴더 공유 실험과 합산하지 않는다. 제품 앱의 빌드 시간이나 원격 CI 절감률은 아직 모른다. [검사 선택](DELIVERY.md)에 이 결과를 적용하되, 실험 도구와 반복 횟수를 정규 CI 의무로 옮기지 않는다.

## 7. 로컬 개발 환경 확인

2026-12-19에 [로컬 도구](LOCAL_DEVELOPMENT.md)를 도입하면서 확인한 범위다. 위 6절의 Linux 컨테이너 빌드 시간과는 목적과 실행 환경이 다르다.

- Apple Silicon Mac의 Rust·Cargo 1.100.1로 SQLx 0.9.1 시험용 코드를 한 번 빌드했다. 이전 연결 실험의 DB별 테스트가 각 호출의 `DATABASE_URL`을 받도록 했다. 이 작은 시험 코드는 프레임워크 본체에 포함하지 않았다.
- 같은 테스트 파일에서 SQLite와 PostgreSQL 16.16·17.12·18.7, MySQL 8.4.13·9.7.4의 해당 사례를 골라 실행했다. Mac에서 각 서버로 연결해 활성 TLS와 바인딩·쓰기·조회·롤백 결과를 확인했다. 기본 PostgreSQL 17과 MySQL 8.4에 상대편 CA를 지정한 경우는 인증서 검증 오류로 연결이 거절됐다.
- `./db test`의 기본 SQL은 SQLite와 위 다섯 서버에서 열을 추가하고 기존 값과 롤백을 확인했다. 별도 프로젝트에서 PostgreSQL 18의 빈 볼륨 기동·포트 변경·재시작 후 기존 행 유지도 확인했다.
- 기본 서버 두 개의 선택 기동·중지·데이터 유지, 같은 엔진의 병렬 테스트, 실패 종료 코드 전달과 임시 계정·DB 정리를 확인했다. 같은 폴더의 개발 데이터는 `stop` 후 유지했다.

제품의 ORM, 변경 이력 생성·재개, 실제 서비스 부하와 원격 CI를 검증한 결과는 아니다. 각 버전은 환경 도구를 만들 때 확인한 표본이며 일상 변경에 이 조합 전체를 요구하지 않는다.

## 8. 파일·이미지 라이브러리 선정 근거

2026-12-19에 crates.io 배포 기록과 공개 API를 확인했다. 아래 버전은 조사 시점의 비교 기준이다. 이 조사 당시에는 Cargo 의존성 선언이나 제품 코드가 없었다. 아래 표에는 패키지 설치·실제 이미지 변환·성능·전체 의존성 보안 검증을 포함하지 않았다. 이후 P0에서 사용한 [의존성](../Cargo.lock)과 [이미지 처리](FILES.md)를 별도로 확인한다.

| 역할 | 확인한 배포본 | 배포일 | 선언한 최소 Rust | 채택 이유와 제약 |
| --- | --- | --- | --- | --- |
| 업로드 | [axum 0.8.9](https://crates.io/crates/axum/0.8.9) | 2026-04-14 | 1.80 | 기존 라우터의 선택 기능인 multipart가 필드별 읽기를 제공한다. 본문 한도와 추출기 적용 순서는 앱이 확인한다. |
| 임시 파일 | [tempfile 3.27.0](https://crates.io/crates/tempfile/3.27.0) | 2026-03-11 | 1.63 | 생성과 수명 관리에 표준적인 파일 핸들을 활용할 수 있다. 이름 있는 임시 경로를 장기 보관하거나 요청 뒤 재사용하지 않는다. |
| 사진 | [image 0.25.10](https://crates.io/crates/image/0.25.10) | 2026-03-10 | 1.88.0 | JPEG·PNG, 방향 처리, 축소와 인코딩을 한 라이브러리에서 시작할 수 있다. 기본 기능에는 여러 포맷과 Rayon이 포함되므로 사용 범위를 줄인다. |
| 객체 저장 | [object_store 0.14.3](https://crates.io/crates/object_store/0.14.3) | 2026-12-13 | 1.95 | 로컬 파일을 우선 사용하고 공급자별 기능을 추가할 수 있다. 기능에 따라 필요한 Rust 버전과 의존성, 생성·취소 보장이 달라진다. |

배포 간격을 함께 확인했다. `image`는 0.25.8·0.25.9·0.25.10, `object_store`는 0.14.1·0.14.2·0.14.3이 서로 다른 시점에 배포됐다. 이력은 유지보수 판단의 한 근거다. 업데이트가 계속된다는 보증이나 보안 감사 결과로 해석하지 않는다.

**라이브러리 선택이 바뀔 수 있는 조건**

- 현재 로컬 도구 체인에서 위 최소 버전을 충족하더라도 전체 조합의 최소 Rust 버전은 아직 미정이다. 특히 파일 저장 기능을 켰을 때의 요구 버전을 기본 앱과 구분한다. 실제 선택 시 Cargo 해석 결과·기능 결합과 공급자별 최소 버전을 확인한다.
- 저장소는 한 종류부터 사용한다. [Apache OpenDAL](https://docs.rs/opendal/latest/opendal/)은 다른 서비스 지원이나 계층별 기능이 필요할 때 비교한다. 같은 추상화를 두 라이브러리로 구현해 유지하지 않는다.
- [fast_image_resize](https://docs.rs/fast_image_resize/latest/fast_image_resize/)는 대표 사진에서 축소 작업이 병목일 때 비교한다. 전체 처리 시간, 메모리, 색상·투명도·방향과 결과 품질을 같은 입력으로 본다. 결과를 측정하기 전에 코덱이나 SIMD 코드를 직접 작성하지 않는다.
- 실제 의존성을 추가하거나 갱신할 때는 사용 중인 코덱까지 포함한 전체 버전과 보안 공지·라이선스·지원 상태를 확인한다. [RustSec의 image 기록](https://rustsec.org/packages/image.html)과 [object_store 기록](https://rustsec.org/packages/object_store.html)은 해당 버전 범위까지 함께 읽는다. 과거 공지의 존재만으로 현재 버전의 영향 유무를 단정하지 않는다.

라이브러리가 제공하는 동작은 [파일 관리 문서](FILES.md)에 연결했다. 업로드·변환 경로를 처음 실제로 붙일 때 작은 이미지로 수신, 저장, 권한 있는 조회, 교체 실패와 정리를 확인한다. 배포 이력 조사나 후보 비교를 일반 변경의 CI 조건으로 추가하지 않는다.
