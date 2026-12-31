# Nuages 구현 순서와 현재 위치

## 지금

### A–E · 모델에서 서비스와 직원 작업까지

**구현과 소비 앱 적용, 통합 검증을 완료했다.** [최종 코드](https://github.com/progresshans/nuages/tree/352fe64c9ef8c6d46966803b9b4d105819734a87)에서 기본 검사 804건, PostgreSQL·MySQL 격리 검사 각 44회가 통과했다. 독립 설치와 복구에 사용한 소스는 [실행 기록](RELEASE.md#모델-필드와-직원-작업-통합-검증)에서 구분한다. [이전 A–D 기준](https://github.com/progresshans/nuages/tree/5ec4b6d1bca90019f3d3a6a5c37f771f47559d4d)에서 출발한 별도 작업이다. [Django 대조](RESEARCH.md#모델과-직원-작업-비교) · [채택한 방향](DECISIONS.md#모델과-서비스-실행-규칙) · [구조](ARCHITECTURE.md#필드에서-서비스와-관리자로) · [기존 앱 이전](UPGRADING.md#모델과-서비스-호출-이전) · [병렬 개발과 리뷰](DELIVERY.md#모델과-직원-작업의-통합) · [후보별 실행 결과](RELEASE.md#모델-필드와-직원-작업-통합-검증)

| 영역 | 앱 개발자가 쓰는 기능 | 확인한 업무와 경계 |
| --- | --- | --- |
| A 조회 | [모델·이름 있는 결과·값 선택](QUERYSET.md#통합한-공개-계약)에 같은 `get(id)`와 `get(ids)`를 쓴다. | [Supply 스캐너](../examples/supply/src/stock_check.rs)와 [보호 조회](../crates/nuages/tests/storage/reports/resource/values.rs)에서 정수·UUID, 계산, 관계, 중복·누락과 NULL을 구분한다. 가린 필드와 필터를 유지한다. |
| A 실행 | 단일 변경은 자동 확정하고 서비스에는 [읽기 스냅샷·atomic·재시도](MODELS.md#현재-앱과-트랜잭션-고르기)를 붙인다. | [Books 대출](../examples/books/src/loans.rs)과 [Shop 주문](../examples/shop/src/orders.rs)에서 같은 문맥으로 조회·변경한다. [실패·취소](../crates/nuages/tests/storage/query_flow/current.rs)와 외부 부수 효과, 결과가 불명확한 커밋을 구분한다. |
| B 저장 값 | [정수 범위·실수·바이트·정확한 소수](MODEL_FIELDS.md)와 [UUID 값·IP·기간·이메일·주소·슬러그](TEXT_FIELDS.md)를 고른다. | [Agenda의 정원 축소와 재개](../examples/agenda/tests/types/talk_upgrade.rs)에서 결제 내역과 좌석을 보존한다. [고정소수점·빈 바이트·NULL](../crates/nuages/tests/storage/query_flow/physical.rs)과 [사용자 정의 JSON](../crates/nuages/tests/storage/dto.rs)을 대조한다. |
| B 필드 규칙 | [폼](MODEL_FORMS.md)과 JSON·관리자가 검증, 표시·오류 문구와 쓰기 방향을 공유한다. [상수·함수·DB 기본값](MODEL_FIELDS.md#생략한-값-채우기)과 자동 시각을 구분한다. | [Supply 이동](../examples/supply/src/inventory/movements.rs), [기존 행](../crates/nuages/tests/storage/defaults.rs), [기간별 중복 검사](../crates/nuages/tests/storage/forms/periods.rs)에서 생략·기존 값 유지·명시적 NULL을 확인한다. 동시성까지 보장할 고유성은 DB 제약으로 선언한다. |
| C 관리자 등록 | [독립 모델과 보호된 리소스](ADMIN.md)는 `admin.register::<T>()`와 `admin.resource(handle)`로 구분하고 목록과 경로 설정을 공유한다. | [Books](../examples/books/src/admin.rs)의 저자와 도서가 서로 다른 정책을 유지한다. 직원 홈의 접두사, 명시 경로와 [기존 등록 충돌](../crates/nuages/tests/storage/admin/bindings.rs)을 확인한다. |
| C 직원 액션 | [일반 비동기 함수](ADMIN.md#선택한-행에-일반-함수-실행하기)로 단건·선택·필터 전체를 처리한다. 확인·추가 입력, 변경, 메시지·이동·내려받기와 작업 등록을 지원한다. | [Board 내보내기](../examples/board/src/admin.rs), [권한·버전·감사](../crates/nuages/tests/storage/admin/functions.rs), [전체 선택 미리보기](../crates/nuages/tests/storage/admin/preview.rs)를 확인한다. 원자적 함수와 기존 발주 승인처럼 항목별 결과를 주는 전환을 구분한다. |
| D 관계 | [일대일·자동 다대다·명시적 중간 모델](RELATION_PATHS.md), [참조 자동완성과 인라인](ADMIN.md#검색해서-참조를-고르고-하위-행-편집하기)을 쓴다. | [Shop의 이전 태그와 연결](../examples/shop/tests/commerce/upgrade.rs), [일대일의 양방향 조회](../crates/nuages/tests/storage/relations/unique.rs)와 [Books 서가](../examples/books/tests/library/shelves.rs)에서 고유성·빈 관계·편집 권한을 확인한다. |
| D 파일 | [파일·이미지를 모델에서 선언](FILES.md#모델에서-파일과-이미지를-선언하기)한다. 기존 파일 이름을 받는 선택 입력과 업로드 수명 주기를 나눈다. | [Board 표지](../examples/board/tests/flows/covers.rs), [Agenda 첨부](../examples/agenda/tests/delivery.rs), [직원 전용 파일](../crates/nuages/tests/storage/attachments/staff.rs)에서 공개 경로 없이 사용하거나 기존 권한을 유지한다. |
| D 계산 열 | [정수 계산 열](MODEL_FIELDS.md#db가-계산하는-저장-열)은 DB가 저장하며 사용자 입력에서 제외된다. | [Shop 결제 단가·수량과 소계](../examples/shop/src/models.rs), [기존 데이터·범위 초과·복구](../crates/nuages/tests/storage/resource_reads/generated.rs)를 대조한다. |
| E 복합 키 | [직접 저장 모델](MODELS.md#여러-열을-기본-키로-쓰는-저장-모델)과 [기존 복합 키 읽기](EXISTING_DATABASES.md#복합-기본-키를-가진-외부-테이블)에 순서 있는 키를 쓴다. | [Supply 선반](../examples/supply/src/shelves.rs), [Books 소장 자료](../examples/books/examples/legacy_codes.rs)로 같은 번호·다른 창고, 실제 기본 키와 고유 제약을 구별한다. 단일 키 전제인 관리자와 기존 외래키는 계속 단일 키 모델에서 제공한다. |
| E 정밀도 | [WideDecimal](MODEL_FIELDS.md#38자리까지의-고정소수점)은 최대 38자리를 지원한다. 이전 18자리 타입과 저장 방식을 유지한다. | [Shop 견적](../examples/shop/src/catalog.rs), [외부 DECIMAL](../crates/nuages/src/data/migration/catalog/tests/native.rs), [같은 정밀도·스케일의 양방향 복사와 재개](../crates/nuages/src/data/migration/catalog/tests/managed/wide.rs)에서 한 단위 차이도 보존한다. |
| E 엔진별 기능 | [PostgreSQL 배열·구간](MODEL_FIELDS.md#postgresql-전용-배열과-구간), [열 주석과 인덱스 위치](DATABASES.md#열-설명과-인덱스-위치의-변경)를 명시적으로 선택한다. | [Agenda 행사장 검색](../examples/agenda/tests/types/venues.rs)과 [MySQL 연결 중단 직후 주석·식 대조](../crates/nuages/src/data/migration/server/tests/created.rs)를 해당 엔진에서 확인한다. |

**이후 검토** · 공개 API와 저장 형식의 호환 기간, 기존 앱의 전환 지원 범위는 [배포 검토](RELEASE.md)에서 별도로 판단한다. 공개 레지스트리 발행과 운영 배포에는 별도 승인이 필요하다.

### A–D · 모델 하나로 일반 업무와 운영 화면 만들기

**A–D 구현·소비 앱 적용·통합 검증 완료.** [기존 QuerySet](#공개-queryset-재설계)을 바탕으로 저장 모델, 서비스, 입출력과 직원 화면의 책임을 나눴다. [통합 검사와 재검증](RELEASE.md#모델과-관리자-통합-검증)에서 36개 항목에 관련된 실행 환경과 한계를 확인할 수 있다. [구조](ARCHITECTURE.md#모델과-화면) · [조회 의미](QUERYSET.md#통합한-공개-계약) · [입력과 결과](MODELS.md#모델에서-입력과-출력으로) · [관리자](WEB.md#독립-관리자) · [개발과 검증](DELIVERY.md#모델과-관리자-개발)

| 항목 | 제공하는 동작과 확인 경로 |
|---|---|
| A1 | [사용자 정의 조회](MODELS.md#자주-쓰는-조회에-이름-붙이기)에서 받은 조건과 호출 주체를 유지하며 결과 타입을 바꾸거나 비동기 집계를 실행한다. |
| A2 | [단건과 여러 키](MODELS.md#여러-키를-한-번에-조회하기)를 같은 `get`으로 읽는다. [Supply 스캐너](../examples/supply/src/stock_check.rs)에서 입력 순서·중복·누락을 유지한다. |
| A3 | [다중 관계](RELATION_PATHS.md#같은-자식과-서로-다른-자식-구분하기)의 한 필터와 별도 호출, 명시적인 `any`를 구분한다. [Shop](../examples/shop/tests/commerce/isolation.rs)에서 조직 경계와 중복을 검증한다. |
| A4 | [공연과 출연자](../crates/nuages/tests/storage/relations/paths.rs)의 참조가 없거나 대상 열이 NULL인 경우와 두 조건이 모두 참인 동일 자식을 검사한다. |
| A5 | [집계와 별칭](ANNOTATIONS.md)을 조건·정렬·결과에 다시 사용한다. 독립 관계의 수를 곱하지 않으며 키 순서로 반환할 때 정렬에만 쓰는 집계를 생략한다. |
| A6 | [Shop 태그 집계](../examples/shop/src/catalog.rs)는 `#[derive(Annotations)]`로 집계 결과에 이름을 붙이고 장바구니에서도 여러 키를 받는다. |
| A7 | [모델 기본 정렬](ORDERING.md)을 조회·화면별로 교체할 수 있다. 커서와 키 읽기에서 [가려진 값 처리](../crates/nuages/tests/storage/resource_reads/ordering.rs)를 구분한다. |
| A8 | [세 DB, 60개 조건](ORM_PERFORMANCE.md#실험-결과와-선택)에서 두 단계 경로를 비교했다. 일반 객체의 지연 읽기는 `load`를 유지한다. |
| A9 | [관계 조회](QUERYSET.md)에서 `with`·`prefetch`를 유지한다. [Board의 요약 목록](../examples/board/examples/discussion/tags.rs)은 허용된 한 페이지에 댓글 미리보기·전체 댓글 수·태그를 붙인다. |
| A10 | [Shop 7곳과 Agenda 6곳](https://github.com/progresshans/nuages/pull/583)의 직접 생성 코드를 모델 조회로 옮겼다. 복잡한 식에 사용하는 열 상수와 열 선택기는 유지한다. |
| B1 | [일반 저장 모델](ADMIN.md#모델을-유지하면서-http-경로-추가)에 별도로 `App::resource`를 추가할 수 있다. |
| B2 | [보호 모델](../crates/nuages/tests/storage/resource_reads/independent.rs)의 기존 `mount`, 필수 감사와 조직 범위는 원본 저장소에 우회 접근을 허용하지 않는다. |
| B3 | [독립 관리자](ADMIN.md#한-줄로-직원용-편집기-등록)를 등록해도 API가 열리지 않는다. 별도 정책이 있는 화면은 같은 모델의 리소스에서 조립한다. |
| B4 | [변경 이력](ADMIN.md)은 직원 편집에 기본 적용한다. 일반 업무에는 명시한 감사와 기존 필수 조건을 적용한다. |
| B5 | [서비스 트랜잭션](../crates/nuages/src/data/writes.rs)에서 잠금·조건부 갱신을 실행한다. [주문](../examples/shop/src/orders.rs)과 [승인](../examples/shop/src/approval.rs)은 기존 주체와 트랜잭션을 이어 쓴다. |
| B6 | [Desk Kit](../examples/desk-kit/src/lib.rs)는 앱별 설치와 의존성 선언을 공유한다. [Board](../examples/board/src/lib.rs)는 모델·뷰·직원 화면을 분리한다. 서비스와 저장소 계층은 선택한다. |
| B7 | [이전 안내](UPGRADING.md#모델과-직원-화면을-분리할-때)와 [재시작 검사](../crates/nuages/tests/storage/resource_reads/independent.rs)에서 등록 순서가 바뀌어도 데이터·이력·필수 제약을 보존한다. |
| B8 | [CLI](../crates/nuages-cli/src/new.rs)는 모델과 경로를 나눠 만들고 HTML 앱에는 관리자 모듈을 추가한다. [Lantern](../dev/lantern/src/lib.rs)도 같은 방식으로 조립한다. |
| C1 | [모델 필드](MODELS.md#모델에서-입력과-출력으로)의 저장 타입·제약·방향에서 폼, 관리 화면, API 정보를 얻는다. |
| C2 | [생성·수정 시각](MODEL_FIELDS.md)과 [문자열 규칙·선택값](TEXT_FIELDS.md)을 추가했다. 기존 행을 읽는 행위로 기본값을 다시 쓰지 않는다. |
| C3 | [모델 폼](MODEL_FORMS.md)은 공통 열에서 생성과 수정의 입력 방향, 생략·NULL·빈 값의 차이를 정한다. [Agenda 프로필](../examples/agenda/src/profile.rs)에 적용했다. |
| C4 | [프로필 폼 검사](../crates/nuages/tests/storage/forms/fields.rs)에서 저장 열과 확인용 비밀번호·약관을 함께 검증한다. [Agenda 문의](../examples/agenda/src/inquiries.rs)는 HTML·JSON에서 같은 정규화를 쓴다. |
| C5 | [관계 키와 중첩 출력](MODELS.md#관계-키를-입력하고-중첩-객체로-읽기)을 분리한다. [허용된 출력만 읽되 입력은 검증한다](../crates/nuages/tests/storage/resource_reads/responses.rs). |
| C6 | [목록·상세·생성·수정](API.md#하나의-api에서-작업별-응답-선택하기) 응답을 따로 지정한다. [Agenda의 좌석 문서](../examples/agenda/src/performances.rs)는 목록에서 제외한다. |
| C7 | [중첩 DTO](MODELS.md#관계까지-포함하는-사용자-정의-dto)는 고정된 타입으로 생성한다. 계정에 따라 필드가 달라지는 Board는 [권한을 검사한 결과](../examples/board/tests/flows/discussion.rs)와 집계에 이름을 붙여 조합한다. |
| C8 | [공통 입력과 명세](WEB.md)를 HTML·JSON에서 검증하고 [선택한 브라우저 계약](../examples/react/README.md)의 필수·반복 쿼리, 키, 빈 값과 TypeScript 선언을 확인한다. |
| C9 | [Books 저자](../examples/books/src/authors.rs)·[대출](../examples/books/src/loans.rs)·[예약](../examples/books/src/holds.rs)과 [Supply 재고 이동](../examples/supply/src/inventory/movements.rs)의 수동 응답 명세를 타입에서 만든다. |
| D1 | `admin.register::<Book>();`으로 [기본 편집기](ADMIN.md#한-줄로-직원용-편집기-등록)를 등록한다. [Books](../examples/books/src/admin.rs)에서는 저자 편집기를 커스터마이즈했다. |
| D2 | [기본 CRUD](../crates/nuages/tests/storage/admin/standalone.rs)는 편집 가능 열을 추론한다. [Books의 이름 교정](../examples/books/tests/library/reading.rs)은 서비스와 입력 규칙을 공유한다. |
| D3 | [직원 및 그룹 권한](SECURITY.md#직원별-권한을-지정하는-방법)을 모델별로 확인한다. 읽기 전용 화면과 관련 모델의 조회 권한을 구분한다. |
| D4 | [변경·삭제와 이력](../crates/nuages/tests/storage/admin/standalone/operations.rs)을 함께 커밋하거나 롤백한다. 단순 조회는 기록하지 않는다. |
| D5 | [Agenda 입장 내역](../examples/agenda/src/talks.rs)에 단일 참조 이름 검색·정렬·빈 값 필터를 적용한다. 조건부 관계 자동완성에는 [리소스 선택기](../crates/nuages/src/resource/picker.rs)를 쓴다. |
| D6 | [Supply 발주 순위](../examples/supply/src/demand.rs)는 권한 범위 안에서 관계별 건수를 계산하고 정렬한 뒤 페이지를 자른다. |
| D7 | [Agenda의 인라인·일괄 작업](../examples/agenda/tests/types/presentations.rs)과 [Supply 직원 작업](../examples/supply/tests/restock/desk.rs)에서 권한과 동시 변경을 확인한다. |
| D8 | [사용자 정의 조회 화면](ADMIN.md#직원용-조회-화면과-내려받기)은 허가된 결과를 사용한다. 변경은 [업무를 수행하는 명령](../examples/supply/src/purchasing.rs)으로 분리한다. |
| D9 | [200페이지 검색](ORM_PERFORMANCE.md#관리자-200페이지-검색-비용)에 로그인 세션·직원 권한·HTML을 포함해 수신 행·SQL·판정 비용과 실제 표시 순서를 비교한다. |

[기능별 CI와 리뷰](DELIVERY.md#모델과-관리자-개발)는 변경한 경로에서 실행했다. 서버 DB·기존 앱 이전·설치와 복구는 통합 시 확인했다. [필드 타입별 경계](MODEL_FIELDS.md#저장-타입과-입력-타입을-정하는-법), [독립 편집기와 보호된 화면](WEB.md#독립-관리자) 및 [클라이언트 생성 범위](../examples/react/README.md)를 유지한다. 공개 발행과 운영 배포는 별도 결정으로 남겨 두었다.

### 공개 QuerySet 재설계

**구현·소비 앱 이전·통합 검증 완료** · [공개 문법과 검증 경계](QUERYSET.md) · [관계 전략 비교](ORM_PERFORMANCE.md) · [기존 34개 항목](ORM_CHECKLIST.md)

| 개발 단위 | 확인한 결과 |
| --- | --- |
| 공통 계획과 실행 | `QuerySet`을 실제 구조체로 사용하고 이전 `Query` 별칭을 제거했다. 입력 소스와 결과 형태를 보존한다. |
| 공개 문법과 생성기 | 모델과 단일 원본 결과 타입에서 조회를 시작한다. 조건·정렬·범위·페이지·값 선택과 명명한 조건의 호출을 통일했다. |
| 관계와 집계 | 단일·다중 관계 경로, 부모별 조건·미리보기·한도, 별도 집계와 순위, SQL 함수 선언을 확인했다. 같은 실행에서 자식 조건을 재평가하지 않는다. |
| 실제 앱 | Shop·Books·Board·Agenda·Supply·Desk Kit, 외부 Lantern과 Orchard에서 호출을 이전했다. 권한과 감사, 주문·재고·영수증 무결성을 검증했다. |
| 비용과 개발 피드백 | [48개 관계 조회 비교](ORM_PERFORMANCE.md#실제-queryset에서-관계를-읽는-비용)로 자동 일괄 지연 조회를 기본값에서 제외했다. [큰 측정 Future](ORM_PERFORMANCE.md#조회를-측정할-때의-호출-비용)와 [로컬 스왑](LOCAL_DEVELOPMENT.md#queryset-재설계-때의-로컬-메모리와-쓰기)을 다뤘다. |
| 후보 | [커밋별 결과](RELEASE.md#queryset-공개-api-통합-검사)에 기본 검사와 격리 DB, 별도 실행, 설치·복구의 범위를 구분했다. 공개 발행과 운영 배포는 별도 결정이다. |

#### 적용한 동작과 검증 경계

- [공통 실행기](../crates/nuages/src/data/execute.rs), [결과 타입](../crates/nuages/src/data/named.rs)과 [열 선택](../crates/nuages/src/data/values.rs)이 같은 원본과 권한을 유지한다. [조회 이전](UPGRADING.md#공개-queryset으로-이전할-때)에는 조건식, 정렬, 범위, 번호와 커서의 변경을 함께 적용한다.
- [Shop](../examples/shop/src/catalog.rs)은 조직 회원을 확인한 뒤 결과 타입으로 카탈로그를 읽고, [Books](../examples/books/src/authors.rs)는 저자의 페이지를 실제 관계 데이터로 검증한다. [Board](../examples/board/examples/discussion/tags.rs)는 권한 조회에서 미리보기와 전체 집계를 분리한다. 저장 모델의 관계 조회로 등록 정책을 건너뛰지 않는다.
- [관계 조건과 로딩](RELATION_PATHS.md)은 부모 행과 자식의 개수, 보이는 필드와 관계의 비용을 따로 검사한다. [SQL 비교](ORM_PERFORMANCE.md)는 SQLx 클라이언트의 네트워크 실험과 Nuages를 통해 실제 결과를 읽은 비용을 구분한다.

[통합 소스](https://github.com/progresshans/nuages/tree/3801e88317471cc972f6ec20a48c01776d148873)의 [서버 DB·설치·복구 검증](https://github.com/progresshans/nuages/actions/runs/52737649313)과 [워크스페이스 재실행](https://github.com/progresshans/nuages/actions/runs/52768071987/job/163325503453)을 구분한다. [실제 주문 목록](../examples/shop/src/orders.rs)은 직접 ID를 모으는 코드를 관계 일괄 조회로 바꿨다. [독립 앱 Lantern](../dev/lantern/src/desk.rs)은 질문의 제목과 ID만 읽는 사용자별 추천 목록을 시험한다. [Orchard](../dev/orchard/README.md)는 원래의 런타임과 앱을 보존하고, 후보 런타임에서는 허용한 조회 호출의 변경만 반영한다.

기능별 브랜치는 검토 가능한 독립 단위부터 함께 열고 경량 CI와 Codex 검토를 확인한 뒤 일반 머지로 통합한다. 서버 DB와 설치 검사, 전체 조합은 관련된 통합 시점에만 실행한다. 모델·폼·응답 스키마·관리자의 후속 결과는 [A–D](#지금)에서 확인한다.

### 이전 통합 기준

**ORM·마이그레이션 집중 개발 범위 Q01~Q34를 통합했다.** [소비 앱과 계약별 결과](ORM_CHECKLIST.md#검증-결과) · [실제 호출 변화](RESEARCH.md#조회와-변경-초안의-재검증) · [업그레이드](UPGRADING.md#orm과-마이그레이션-변경-적용하기)

- 처음 시작하면 [독립 앱 Lantern](FIRST_APP.md)에서 가입·모델·폼·API·권한·관리자를 함께 구성한다. [업무별 API](API.md#작업에-맞는-선언-고르기) · [Django와 실제 비교](RESEARCH.md#독립-앱-lantern과-django-비교)
- 기존 앱은 [P66에서 이전](UPGRADING.md#p66-앱을-현행-개발판으로-옮기기)할 때 모든 실행 주체가 새 저장 형식을 읽을 수 있는지부터 확인한다. [Orchard의 중단·복귀·복구](RECOVERY.md#orchard-06에서-07로-전환하고-p66-백업-복원하기)
- 검증한 소스와 남은 제한은 [배포 검토](RELEASE.md#orm과-마이그레이션-통합-검사)에 있다. [지원 정책](SUPPORT.md#현행-개발판에서-평가할-범위) · [보안 제보](../SECURITY.md) · [일반 요청과 로그인](LOAD.md#동시-로그인과-일반-api)

## ORM과 마이그레이션

[기준 동작과 차이](RESEARCH.md#queryset-공통화-전-조사) · [결정](DECISIONS.md#조회와-저장의-공통-규칙) · [실행 경계](ARCHITECTURE.md#조건부터-실행까지) · [검증 비용 분담](DELIVERY.md#orm-변경을-검증하는-방법)

[구현과 검사에 사용한 소스](https://github.com/progresshans/nuages/tree/e4d01029edde83111df147d4a00024ef5b67fe19) · [기능별 PR](reference/orm-pr.csv) · [검증 범위와 한계](RELEASE.md#orm과-마이그레이션-통합-검사)

| 작업 | 검수 항목 | 구현과 소비 앱 |
| --- | --- | --- |
| 공개 타입과 확장 | [Q01~05](ORM_CHECKLIST.md#결과-타입과-조건) | `projection!` 결과를 소유한 채 변환할 수 있다. 기존 조회를 가리는 메서드를 선언에서 거절한다. 모델과 체인에서 `filter`를 쓰고 [Shop의 미확인 주문](../examples/shop/src/orders.rs)은 NULL을 남기는 제외 조건을 사용한다. |
| 읽기 | [Q06~16·Q34](ORM_CHECKLIST.md#읽기와-등록) | 단건·복수 키·범위의 동작을 맞췄다. [Board](../examples/board/src/views.rs)는 현재 사용자의 더 작은 페이지, [Supply](../examples/supply/src/stock_check.rs)는 키 순서가 있는 고정 결과를 쓴다. 사용자·조직·등록이 달라진 커서는 재사용할 수 없다. |
| 관계와 보고서 | [Q17~22](ORM_CHECKLIST.md#관계집계와-스트리밍) | Books와 Lantern은 허용된 참조를 같이 읽는다. [Shop 지출표](../examples/shop/src/spending.rs)는 순위를 붙인 뒤 필요한 주문의 상품만 묶어 읽는다. Agenda와 Supply에서 대량 조회의 스냅샷 유지 시간과 최대 메모리를 함께 측정했다. |
| 저장과 변경 | [Q23~30](ORM_CHECKLIST.md#저장과-이력) | Shop의 고유 키 저장과 부분 실패 복구를 확인하고, MySQL에서 키 하나가 충돌할 때도 행마다 다시 쓰던 비용을 줄였다. [초안 검토](DATABASES.md#자동-변경과-결정할-사항)는 번호·앱 이력에서 자동 변경과 작성자가 결정할 작업을 나눈다. Books와 Orchard에서 과거 앱을 실제로 전환했다. |
| 진단과 통합 | [Q31~33](ORM_CHECKLIST.md#진단과-소비-앱) | 문장별 최대 바인드와 총량, SQL 및 수신 행, 조회 계획을 구분한다. 외부 앱의 타입·실행 결과, 클라이언트와 독립 설치를 대조했다. [비용과 해석](ORM_PERFORMANCE.md#권한-조회와-묶음-쓰기-실측) |

### 집중 개발 이후

- **앱 이전**. 새 프로젝트와 기존 프로젝트에서 등록·열 선택·쓰기·이전 방식을 대조한다. 반복되는 불편이나 성능 문제가 발견되면 해당 앱의 작은 재현으로 추적한다. 34개 전부를 매 PR에서 돌리지 않는다.
- **출시 판단**. [남은 지원 조건](SUPPORT.md)과 [배포 검토](RELEASE.md)를 유지한다. 실제 서비스의 풀 대기와 지연 목표, DB의 잠금·백업 정책은 운영 환경에서 결정한다. 공개 패키지 발행과 운영 배포는 각각 별도 승인 대상이다.
- **범위**. 여러 DB를 한 번에 커밋하는 쓰기, 깊이 제한 없이 자동으로 따라가는 조인, 임의 Rust 함수의 SQL 변환, 독립 ORM 제품, 드라이버 교체는 이번 범위에서 다루지 않았다.

## 요청 수용량과 로그인

**[서버 요청 수용량과 로그인](#요청-수용량과-로그인)을 통합했다.** 이번 기준은 [검증한 소스 5f115c68](https://github.com/progresshans/nuages/tree/5f115c68716d233d3b7357c149bd293fefe7e26f)다. [실제 처리량](LOAD.md#동시-로그인과-일반-api)과 [이전 시 설정](UPGRADING.md#서버-요청-관리로-이전하기)을 먼저 확인한다.

[비교한 동작](RESEARCH.md#서버-수용량과-계정별-실패-정책) · [선택한 기본값](DECISIONS.md#서버-수용량과-선택형-인증-정책) · [실행 경계](ARCHITECTURE.md#서버의-공통-대기와-실행-경계)

| 적용 | 결과와 확인 경로 |
| --- | --- |
| 로그인 정책 | 기본 계정은 일반 비밀번호 실패를 기록하지 않는다. [Board](../examples/board/src/lib.rs)는 로컬 제한을 명시한다. [설정과 주의점](SECURITY.md#로그인-실패와-서버-과부하)에서 미설정·명시적 한도·외부 위임과 직원 추가 인증의 차이를 확인한다. |
| HTTP 실행 | [서버 입구](../crates/nuages/src/app/admission.rs)에서 세션과 본문을 처리하기 전 실행·대기 수를 제한할 수 있다. [요청 검사](../crates/nuages/tests/storage/http_contract/middleware/admission.rs)는 읽기와 다른 쓰기의 자리 보존, HTML·JSON의 동일 작업 처리, 대기 취소와 반납, 앱 격리와 응답 처리까지 검증한다. |
| 비밀번호 연산 | [실행기](../crates/nuages/src/auth/password/capacity.rs)가 공통 대기 기한을 이어받는다. 기본 계산 작업자와 메모리 정책을 유지하고 기존 전용 상한은 명시할 때만 적용한다. [HTTP 검사](../crates/nuages/tests/storage/login.rs)에서 미들웨어가 이미 사용한 시간을 차감했다. |
| 소비 앱과 운영 | [Agenda](../examples/agenda/src/lib.rs)에서 로그인 및 일반 POST와 공개 일정을 함께 처리한다. [부하 실험](LOAD.md#동시-로그인과-일반-api)에서 변경 전후, 기존 인증 대기만 넓힌 경우, 공통 대기에서 예약을 끈 경우와 읽기만 예약한 경우를 나눴다. 일반 POST로 추가한 행사는 다시 읽어 대조했다. [배포 진단](OPERATIONS.md#서버-요청-수용량-확인하기)과 [실행 중 지표](RUNTIME.md#서버-전체의-요청-수용량)를 따로 제공한다. |

기능별 경량 검사와 Codex 리뷰를 거쳐 일반 병합했다. 최적화 부하 측정은 일상 PR에서 제외한다. [통합 검증](RELEASE.md#서버-요청-관리와-로그인-정책)과 [이전의 완료 범위](#공개-개발판을-다듬는-순서)를 구분한다.

## 공개 개발판을 다듬는 순서

[리팩토링 이후 재검토](RESEARCH.md#리팩토링-후-django와-비교한-운영-기본값과-앱-작성-비용) · [제품 결정](DECISIONS.md#로그인과-앱-구성의-기본값) · [책임 분리](ARCHITECTURE.md#요청-수용과-기능-등록의-책임)

### 구현과 소비 앱 확인

아래는 [이전 소스 190f2a0c](https://github.com/progresshans/nuages/tree/190f2a0cde8a36f24b589f64cdd02a634bc7b153)의 범위다.

| 영역 | 실제 적용과 결과 |
| --- | --- |
| 로그인 실패와 다른 계정 작업 | [설정 이전](UPGRADING.md#로그인-실패-제한과-용량-설정-옮기기)에서 기존 `attempt_limit`을 분리했다. Board에서 정상 로그인과 작업별 제한을 구분한다. [브라우저](../examples/react/README.md)는 429와 503에 포함된 재시도 헤더를 전달한다. 자동 재전송은 하지 않는다. |
| 비밀번호 계산 | 작업자 수와 대기량을 독립적으로 조정한다. [배포 전 예상량](OPERATIONS.md#비밀번호-계산-수용량-확인하기)과 [실행 중 지표](RUNTIME.md#비밀번호-계산과-대기-시간)를 제공한다. [Agenda](LOAD.md#로그인-수용량-변경-전후) 기본값에서 1,000명씩 6회 모두 성공했다. 이전 기본값은 회차별 중앙값 144명이었다. [루프백 서버](LOAD.md#로컬-tcp에서-실제-서버와-세션-확인)도 별도 3회 대조했다. |
| 화면과 API | [Books](../examples/books/src/book.rs), [CLI의 Board](../examples/board/src/lib.rs)와 [Lantern](../dev/lantern/src/desk.rs)에 선택형 기본 주소를 적용했다. 사용자 지정 경로, 중복 진단, JSON 전용 실행과 권한 검사를 보존한다. |
| 앱 조립 | [Shop](../examples/shop/src/lib.rs)은 모듈을 순차 설치한다. [Agenda](../examples/agenda/src/lib.rs)의 관리·안내·예약 구성과 계정 설정을 나눴다. [Lantern](FIRST_APP.md)은 모델·직원 정책, 중첩 주제 선택과 경로, 루트를 분리했다. 인증된 읽기 스냅샷은 쓰기 명령을 켜지 않고 사용할 수 있다. |

설계와 기능 PR 11개를 일반 병합으로 통합했다. 동시에 열린 PR은 최대 5개였다. 각 최종 커밋의 경량 CI와 Codex 리뷰를 확인했다. 부하 실험은 일상 PR에서 제외했다. [통합 확인과 남은 제한](RELEASE.md#로그인과-앱-구성-통합-검증) · [병렬 작업과 검증](DELIVERY.md#전면-리팩토링의-병렬-개발)

### 후속 검토와 공개 조건

1. **조회와 저장 변경**. 관계 권한을 지키는 단일 참조 조인, 고정 결과와 동적 결과의 실행 문법, 관리자 등록 시 기존 직접 조회 이전을 먼저 본다. 이름·필수 열·타입 변경은 검토 가능한 마이그레이션 초안과 기존 데이터 보존, 서버별 온라인 변경과 복구 계획을 함께 다룬다.
2. **공개 API**. 모델·Form·DTO·명세의 입력 의미, 소유자와 직원의 기본 정책, 관리자 확장 지점과 선택형 클라이언트의 UUID·복수 인자 경로 타입을 다듬는다. 재시도 횟수와 CLI 출력 옵션도 같은 원칙으로 검토한다.
3. **개발 환경**. 형제 크레이트 변경 감지와 템플릿·정적 파일 반영, 앱에서 선택하는 격리 PostgreSQL·MySQL 검사를 개선한다. 반복 편집 시간과 쓰기량을 실측한다. 드라이버 교체는 같은 SQL과 실행 계획에서 병목이 확인된 경우 별도로 판단한다.
4. **발행과 운영**. [OIDC 의존성](DEPENDENCIES.md#현재-소스에서-다시-확인한-의존성), 원본 패키지 설치와 업그레이드, 유지보수 정책을 정리한다. 실제 배포 환경의 혼합 부하, 장시간 작업, 다중 인스턴스, 백업 복구와 외부 전달 확인은 따로 검증한다. 패키지 공개 발행과 실제 배포는 각각 별도 승인 대상이다.

## 전면 리팩토링

기준은 [P66의 반복 지점](RESEARCH.md#p66-소비-앱에서-남은-반복)과 [앱에서 바뀐 호출](API.md#전면-리팩토링에서-검토할-호출)이다. 업무 화면에 필요한 선언, 기존 데이터, SQL 횟수와 실패 후 동작을 비교했다. [제품 결정](DECISIONS.md#전면-리팩토링의-제품-결정) · [책임 분리](ARCHITECTURE.md#전면-리팩토링의-책임-분리) · [병렬 개발과 CI](DELIVERY.md#전면-리팩토링의-병렬-개발)

### 구현과 소비 앱 전환

| 영역 | 공통 동작 | 적용과 확인 |
| --- | --- | --- |
| 계정 | 새 비밀번호는 Argon2id 7 MiB·5회다. 19 MiB·2회와 PBKDF2-HMAC-SHA256을 선택할 수 있다. 호환 판독과 성공한 로그인 후 선택한 형식의 갱신을 분리했다. | [Agenda](../examples/agenda/tests/types/load/login.rs)의 혼합 계정, 복구, 대기 취소와 일반 요청. 실패 제한 429와 서버 수용량 503은 [서로 다른 설정과 지표](SECURITY.md#로그인-실패와-서버-과부하)를 갖는다. |
| ORM과 실행 | 모델·고정 결과·리소스에서 조건, 정렬과 구간을 조합한다. 기본 모델 조회는 앱 문맥을 사용하고, 인증된 여러 읽기는 `ctx.read`에서 함께 종료한다. | [Supply 재고](../examples/supply/src/inventory.rs)의 화면·CSV·관리자가 같은 수량을 쓴다. [Orchard 비용표](../dev/orchard/v0.7/orchard/src/tickets/costs.rs)와 [Shop 지출](../examples/shop/src/spending.rs)에서 접근 범위와 스냅샷을 보존한다. |
| 관계와 집계 | `ManyToMany`로 연결 정의를 재사용한다. 관련 자식과 그 자식의 단일 참조를 일괄 조회한다. `group_by` 뒤에 `annotate`, `having`, 정렬과 상위 결과를 연결한다. | [관계의 배치 비용](MODELS.md#이름-있는-조회-결과와-관계), Shop 주문·태그, Books 저자 기여, Board 댓글·답글, Supply 그룹 집계. 임의 깊이의 복수 컬렉션은 명시적 배치로 나눈다. |
| 마이그레이션 | 번호 이력 위에 앱 의존성을 이어 쓰고 분기와 명시적 병합, 빈 설치의 압축, 선택 복귀와 이전 앱 계획을 연결했다. `migrations status --json`과 텍스트가 같은 이력을 읽는다. | [Books와 Supply의 이력 병합](DATABASES.md#앱별-변경을-분기하고-병합하기), Desk Kit 공용 모듈, Orchard 기존 이력 보존. 불일치·부분 실패·비가역 복귀를 구별한다. |
| 모델·폼·DTO | 독립 명령은 `for_value`로 제약을 가져온다. 생성·수정에 선택한 입력은 선언한 모델의 대입 목록으로 변환한다. | [Shop 주문](../examples/shop/src/routes/checkout.rs)의 HTML·JSON·이미지·승인 접수와 [Agenda 문의](../examples/agenda/src/inquiries.rs)의 공백·생략·NULL·재전송을 확인했다. |
| 관리자·HTTP·클라이언트 | 직원에게 기본 CRUD와 변경 이력을 제공한다. 형식이 정해진 키·계산 열, 중첩 선택기, 입력 위치별 번역과 작업 ID 기반의 JS·타입 생성을 지원한다. | [Lantern 직원 권한](../dev/lantern/src/models.rs), [Books 출판사](../examples/books/tests/library/picker.rs), [Agenda 오류](../examples/agenda/tests/types/presentations.rs), [Shop 202·304](../examples/react/order-requests.test.js)를 확인했다. HTML과 API 전용 서버에 Node.js를 요구하지 않는다. |
| 앱·도구 | 오프라인 등록·진단과 실제 자원 초기화를 분리했다. 관리 명령은 인자를 먼저 해석한다. 테스트 앱에서 계정·권한·메일함·작업과 재시작을 확인한다. | [앱 진단](OPERATIONS.md#모델에-리소스를-추가하기-전에), [CLI](../crates/nuages-cli/README.md), [테스트 도구](API.md#테스트-계정과-브라우저-준비). 빈 위치에서 생성한 각 템플릿의 소유권 검사를 설치한 앱 바이너리와 함께 빌드한다. |

### 함께 확인할 사용자 흐름

- **신규 앱**은 [Lantern 검사](../dev/lantern/tests/ownership.rs)에서 소유자와 타인, 읽기 전용 직원과 변경 담당자, 오래된 요청과 변경 이력, 알림 재시작까지 이어진다. [실측 비교](RESEARCH.md#읽기와-쓰기의-비용)에는 동일한 화면의 선언과 SQL 비용을 남겼다.
- **기존 앱**은 [Orchard](../dev/orchard/README.md#p66에서-시작하는-전환)에서 0.6 앱 소스를 유지한 런타임 변경과 0.7 코드·DB 변경을 구분한다. 기존 28개 작업의 계약과 회원별 공개 범위, 정상 복귀와 별도 백업 복원 후 쓰기를 대조했다.
- **운영 중 변경**은 [작업과 재시도](TASKS.md), [캐시 세대](CACHE.md), [문서·이미지](FILES.md)와 [복구 순서](RECOVERY.md)를 함께 본다. 공급자 연동은 격리된 시험 대상이다. 외부 전달이 미확정이면 실제 내역부터 대사한다.

### 완료 판단과 남은 출시 조건

이 목표의 범위는 프레임워크 안에서 사용할 공통 API와 실제 앱의 이전·복구였다. Django 생태계 전체와의 동등성, 운영 규모의 보장이나 정식 버전 선언은 포함하지 않는다. 다음 결정은 [공개 발행 조건](RELEASE.md#발행하기-전에-남은-결정)을 기준으로 한다.

1. [OIDC 출처](DEPENDENCIES.md#현재-소스에서-다시-확인한-의존성)를 공개 레지스트리에서 해결한 원본 매니페스트로 다시 확인한다. 현재의 임시 레지스트리 성공은 공개 발행 근거와 구별한다.
2. 지원 버전·기간, 제보 담당과 인수인계, 공개 파일의 고지와 호환 정책을 확정한다. 실제 배포 대상의 DB·프록시·외부 서비스·복구 목표는 서비스별로 확인한다.
3. 앱 사용성을 더 개선할 때는 중첩 단일 참조의 왕복과 수정 반영 시간을 우선 측정한다. 동시 로그인은 [혼합 부하](LOAD.md#동시-로그인과-일반-api)에 이어 배포 대상의 실제 CPU 할당량, 프록시 마감과 다중 호스트를 검증한다. 구현 범위를 넓히기 전에 같은 앱에서 의미가 유지되는지 확인한다. [검증 비용](LOCAL_DEVELOPMENT.md#전면-리팩토링에서-관찰한-쓰기)은 장치 전체와 작업 구간을 구분한다.

## 이전 구현 기록

[P59~P66 공개 API와 독립 앱](#p59부터-p66까지-공개-api와-독립-앱) · [P51~P58 기존 앱](#p51부터-p58까지-기존-앱과-출시-준비) · [P43~P50 개발 비용](#p43부터-p50까지-앱을-유지하는-비용) · [P35~P42 첫 후보](#p35부터-p42까지-첫-배포-후보-개발) · [P27~P34 풀스택](#p27부터-p34까지-풀스택-개발) · [P19~P26 데이터](#p19부터-p26까지-orm과-마이그레이션) · [P6~P18](#p6-이후-개발-순서) · [초기 범위](#p0부터-p5까지-확인한-범위)

아래 기록의 계획과 확인 결과는 해당 버전 기준이다. 현재 우선순위는 [전면 리팩토링](#전면-리팩토링)에서 관리한다.

<details>
<summary>버전별 사용법과 검증 기록 찾기</summary>

**[P59~P66 구현과 후보 검증](#p59부터-p66까지-공개-api와-독립-앱)을 마쳤다.** [검증한 변경과 남은 결정](RELEASE.md#p66-통합-후보와-배포-판단) · [P58 앱 이전](UPGRADING.md#p58-앱을-p66으로-옮기기) · [공개 API와 지원 범위](SUPPORT.md#p66을-평가할-때의-지원-경계) · [업무별 측정](LOAD.md#p66에서-측정한-조회와-동시성)

기본 모델 조회와 이름 붙인 조건, 권한이 적용된 관계·집계, 앱별 의존 이력과 입출력 규칙을 실제 앱에 적용했다. [기존 서비스 이전](RECOVERY.md#p66-앱별-변경과-기존-서비스-복구)은 세 DB에서 확인했다.

[P58 연구](RESEARCH.md#p58-이후-조회와-변경을-직접-비교한-결과) · [설계 결정](DECISIONS.md#p59부터-p66까지-공개-api와-데이터) · [실행 경계](ARCHITECTURE.md#p59-이후-실행-경계) · [PR과 후보 분담](DELIVERY.md#p66-개발에서-확인한-병렬-검토와-통합) · [앱 관점 재검토](RESEARCH.md#p66에서-다시-본-프레임워크-선택-기준)

**[P51~P58](#p51부터-p58까지-기존-앱과-출시-준비)을 구현하고 [후보 0739850f6add](RELEASE.md#p58-독립-앱과-배포-판단)에서 독립 설치·업그레이드·복원 후 쓰기를 확인했다.** 소스와 고정 Git으로 평가할 수 있다. [발행 전 검토](RELEASE.md#발행하기-전에-남은-결정) · [기존 앱 이전](UPGRADING.md#p50-앱을-p58로-옮기기) · [지원 경계](SUPPORT.md#p58을-평가할-때의-지원-경계) · [P50에서 찾은 문제](RESEARCH.md#p50-이후-앱-코드와-운영-비용) · [설계 원칙](DECISIONS.md#p51부터-p58까지-공개-계약) · [구현 분담](DELIVERY.md#p51부터-p58까지-합류와-검증)

**[P43~P50](#p43부터-p50까지-앱을-유지하는-비용)을 구현하고 [소스 후보 4244ba81652a](RELEASE.md#p50-독립-앱과-배포-판단)에서 독립 설치와 세 DB의 전환·복원을 확인했다.** P58 전환의 기존 앱으로도 사용했다. [기존 앱 전환](UPGRADING.md#p42-앱을-p50으로-옮기기) · [Django 비교](RESEARCH.md#p42-이후-실제-앱과-django-비교) · [설계 기준](DECISIONS.md#p43부터-p50까지-호환성과-확장) · [분담과 빌드](DELIVERY.md#p43부터-p50까지-개발과-검증)

**[P35~P42](#p35부터-p42까지-첫-배포-후보-개발)를 구현하고 [소스 후보 69202e7cdb57](https://github.com/progresshans/nuages/tree/69202e7cdb577806a8de1c1a632d92a80f3f880f)에서 설치·데이터 이전·운영·복원을 확인했다.** 새 앱의 설치와 기존 계약을 유지한 전환은 [후보 검증](RELEASE.md#p42-첫-배포-후보-검증)에 정리했다. 공개 발행과 실제 운영 배포는 보류한다. [기존 앱 전환](UPGRADING.md#p42-후보로-옮기기) · [연구 근거](RESEARCH.md#p34-이후-독립-서비스-비교) · [발행 전 남은 결정](RELEASE.md#발행하기-전에-남은-결정)

**[P28~P34](#p27부터-p34까지-풀스택-개발)의 구현과 [독립 설치·운영·복구](#p34-통합-검증과-릴리스-판단) 검증을 마쳤다.** 평가용 개발판은 소스 또는 고정 Git 커밋으로 설치한다. [공개 발행과 운영 지원](RELEASE.md#발행하기-전에-남은-결정)은 보류했다. [실행 결과](RELEASE.md#p34-독립-설치와-운영-복구) · [기존 앱 전환](UPGRADING.md#p34-독립-설치와-운영-복구) · [전체 계획](#p27부터-p34까지-풀스택-개발) · [관련 검사](DELIVERY.md#변경별-검사-고르기)

[P26 성능과 공개 API](#p26-성능과-공개-api-결과) · [실행 계획과 측정](ORM_PERFORMANCE.md) · [독립 앱 전환과 복구](RELEASE.md#p26-성능과-공개-api) · [안정화 범위](SUPPORT.md#p26-데이터-api-안정화-범위)

[P25 기존 프로젝트와 장기 유지](#p25-기존-프로젝트와-장기-유지-결과) · [기존 DB 연결](EXISTING_DATABASES.md) · [이력 관리](DATABASES.md#이력-분기와-순서를-보존하는-병합) · [검증 결과](RELEASE.md#p25-기존-프로젝트와-장기-유지) · [전환 절차](UPGRADING.md#p25-기존-프로젝트와-장기-유지)

[P24 쓰기와 동시성](#p24-쓰기와-동시성-결과) · [쓰기 API](MODELS.md#고유-키로-생성과-갱신-구분하기) · [실제 동시 요청](RELEASE.md#실제-http-서버의-동시-쓰기) · [DB 전환과 복구](RECOVERY.md#p24-쓰기-충돌과-스키마-변경-복구) · [기존 앱 업그레이드](UPGRADING.md#p24-쓰기와-동시성)

[P23 대량 조회와 이전](#p23-대량-조회와-이전-결과) · [조회 API](MODELS.md#대량-조회와-sql-조합) · [메모리 측정](LOAD.md#p23-대량-조회와-메모리) · [중단 후 복구](RECOVERY.md#p23-구간-복사-중단과-재개) · [업그레이드](UPGRADING.md#p23-대량-조회와-이전)

[P22 값과 DB 함수](#p22-값과-db-함수-결과) · [두 앱에서 사용하기](API.md#현지-날짜와-승인-월로-조회하기) · [기존 앱 업그레이드](UPGRADING.md#p22-값과-db-함수) · [세 DB 검사](RELEASE.md#p22-값과-db-함수)

[P21 이후 ORM 공개 API](#p21-이후-orm-공개-api-개선) · [조회 작성 방식](MODELS.md#모델에서-조건과-정렬-선택하기) · [기존 앱 호환성](UPGRADING.md#p21-이후-orm-공개-api) · [검증한 동작](RELEASE.md#p21-이후-orm-공개-api)

[Shop 통화별 상위 구매자](API.md#통화별로-상위-구매자-조회하기) · [Books의 기존 도서 이전](../examples/books/README.md#8-실행-예제에서-출판사-연결하기) · [P21 기존 앱 변경 안내](UPGRADING.md#p21-표현식과-데이터-이전) · [세 DB 검사](RELEASE.md#p21-표현식과-데이터-이전)

[P19 기본 조회와 변경 확인](#p19-기본-조회와-변경-확인-결과) · [P20 관계와 기존 데이터](#p20-관계와-기존-데이터-결과) · [P20 기존 앱 전환](UPGRADING.md#p20-관계와-이름-변경) · [관계 조회 횟수](LOAD.md#p20-관계-조회와-연결-추가) · [검증한 환경](RELEASE.md#p20-관계와-기존-데이터)

[P18 이전과 운영 호환성](#p18-이전과-운영-호환성) · [P17 앱과 P18 앱을 직접 교체](RECOVERY.md#p18-agenda-실행-파일-교체와-복귀)해 세 DB의 기존 데이터와 작업을 확인했다. 기존 앱은 [적용 순서와 복귀 시점](UPGRADING.md#적용-순서와-복귀-시점)을 먼저 확인한다. [검증한 환경과 남은 일](RELEASE.md#p18-기존-앱-이전과-운영)

[P17 ORM과 조회 비용](#p17-orm과-조회-비용)의 [검색 200페이지 비교](LOAD.md#p17-검색-페이지-비교)에서 사용자별 공개 필드가 고정된 목록과 행마다 필드를 숨기는 목록을 구분했다. 기존에 `Policy::restrict`를 구현한 앱은 [행별 규칙을 이전](UPGRADING.md#p17-행별-필드-규칙)한다. [검증한 범위](RELEASE.md#p17-조회와-소비-앱)

[P16 범용 앱과 관리자 경험](#p16-범용-앱과-관리자-경험)에서는 [관리 홈과 직원 권한](SECURITY.md#직원별-권한을-지정하는-방법)을 작은 모델 하나에서 시작할 수 있다. [Board 댓글](../examples/board/README.md)과 [Supply](../examples/supply/README.md)는 [직원 공지 모듈](../examples/desk-kit/README.md)을 재사용한다. [기존 앱 전환](UPGRADING.md#p16-관리자를-추가하는-앱) · [검증한 범위](RELEASE.md#p16-관리자와-소비-앱)

[P14 운영 후보](#p14-안정-api와-운영-후보)에서는 [소스 묶음으로 앱 설치](PACKAGING.md)부터 [모델·상세 페이지 추가](../examples/books/README.md), [기존 게시판 이전](UPGRADING.md#p14-이전-안내의-기준), [공통 종료 기한](RUNTIME.md), [세 DB 복구](RECOVERY.md)와 [동시 부하](LOAD.md#p14-측정-결과)까지 확인했다. 현재 `0.1.0-dev`의 적용 범위와 한계는 [개발판 검토](RELEASE.md#p14-개발판-검토)에 정리했다.

[P13 예약 확정과 발송](#p13-파일과-비동기-작업)은 [Agenda](../examples/agenda/README.md#첨부와-확정-메일)에서 실행할 수 있다. [작업 이력과 복구](TASKS.md#운영자-복구)

[P11 계정과 권한](#p11-계정과-조직별-업무-권한)에서 정수·UUID 계정, 직원 MFA와 [소셜 가입·연결·복구](#p11-소셜-로그인-확장)를, [P12 관리자](#p12-범용-관리자)에서 [발표 신청 검토](../examples/agenda/README.md#발표-신청-검토하기)를 확인할 수 있다. [워크숍 예약](../examples/agenda/README.md#초대받은-워크숍-예약하기)은 [P10 폼과 뷰](#p10-통합-스키마와-직접-작성하는-뷰)를 사용한다.

**공개 발행과 운영 적용은 별도 결정이다.** [발행 전 결정](RELEASE.md#발행하기-전에-남은-결정)에 따라 인증 의존성의 레지스트리 전환, 패키지 소유권, 지원 기간과 운영 환경을 확인한다. 공개 버전 번호와 발행일은 정해지지 않았다. 일반 변경은 [영향받는 검사](DELIVERY.md#변경별-검사-고르기)만 실행한다.

[행사 앱 시작](../examples/agenda/README.md) · [선택 필드의 값 보존](MODELS.md#p6-선택-입력의-저장-의미) · [공개 경로와 쿼리](WEB.md#p6-공개-경로와-입력-선언) · [이전 템플릿](UPGRADING.md#p6-폼과-경로를-사용하는-앱) · [초기 게시판·주문 범위](#p0부터-p5까지-확인한-범위)

[좌석 예약](../examples/agenda/README.md#좌석-하나를-예약하고-확인하기)은 정수 공연 키와 UUID 예약·티켓 키, 공연 일정, 고정 소수점 금액, JSON 요청 사항을 사용한다. 기존 열과 제약 변경은 [지원 연산과 복구 경로](DATABASES.md#p8-기존-테이블-변경)를 먼저 확인한다. [AI 분담과 합류 순서](DELIVERY.md#이후-함께-진행할-수-있는-일) · [변경별 검사](DELIVERY.md#변경별-검사-고르기)

</details>

## P6 이후 개발 순서

**목표**는 개발자가 공개 사이트, 조직별 업무 도구와 API를 한 앱에서 만들고 기존 데이터와 함께 오래 운영할 수 있는 수준이다. 앱 개발자는 [제품의 공개 API](API.md)만으로 [범용 풀스택의 완성 기준](DECISIONS.md#범용-풀스택의-완성-기준)을 충족할 수 있어야 한다. Django 6.1의 일반적인 개발 업무를 비교 기준으로 삼고 Nuages의 통합 폼·JSON·권한·감사 흐름을 유지한다.

| 사용자가 하려는 일 | 관련 단계 |
| --- | --- |
| 공개 페이지와 실제 데이터로 동작하는 앱 만들기 | [P6 폼·주소](#p6-입력-보존과-공개-url) · [P7 타입](#p7-모델-타입과-키) · [P8 변경 이력](#p8-기존-데이터와-스키마-변경) |
| 업무 규칙과 조회를 여러 화면에서 재사용하기 | [P9 ORM](#p9-관계-조회와-트랜잭션) · [P10 스키마·뷰](#p10-통합-스키마와-직접-작성하는-뷰) · [P11 권한](#p11-계정과-조직별-업무-권한) |
| 조직별 서비스를 운영하고 업그레이드하기 | [P12 관리자](#p12-범용-관리자) · [P13 연동](#p13-파일과-비동기-작업) · [P14 안정 후보](#p14-안정-api와-운영-후보) |
| 같은 모델에 새 화면과 보고서를 더하기 | [P15 일관성](#p15-기능을-함께-쓸-때의-일관성) · [P16 관리자·확장](#p16-범용-앱과-관리자-경험) |
| 데이터가 늘고 버전이 바뀌어도 운영하기 | [P17 조회 비용](#p17-orm과-조회-비용) · [P18 이전·운영](#p18-이전과-운영-호환성) |

세 번째 사례인 [Agenda](../examples/agenda/src/lib.rs)에서는 직원이 행사를 편집하고 비회원이 분야별 안내를 본다. 직원이 공연별 좌석을 예약하고 확정하며 초대받은 개인은 워크숍을 직접 예약한다. 편집자는 발표 신청을 승인·반려하고 조회 직원은 권한이 있는 내역만 확인한다. 취소 흐름, 참가자 관리와 서비스 중 스키마 변경은 이후 확장 범위다. 제품 코드에 행사 전용 필드나 분기를 넣지 않는다.

각 단계의 구현 범위와 완료 판단을 함께 읽는다. 단계 순서는 사용자가 얻을 결과의 우선순위다. 독립된 기능을 먼저 제공하고 공유 타입·저장 형식·권한 결정이 필요한 지점에서만 합류한다. 아래의 완료 기준을 모든 PR에서 반복하지 않는다.

### P6 입력 보존과 공개 URL

- **입력** · 일반·관리 폼에서 빈 좌석 수, 0, 메모의 값 없음과 빈 문자열, 미결정·승인·거절을 구분한다. JSON PATCH는 키를 생략하면 기존 값을 유지한다. 잘못된 값·버전 충돌은 저장되지 않으며 자동 수정 감사에 변경한 열만 남는다. [실제 폼·API 검사](../examples/agenda/tests/agenda.rs)
- **경로** · 계정 없이도 공개 GET·HEAD 경로를 명시해 열 수 있다. `GET /guide/jazz/?q=live`처럼 문자열 경로와 조회 인자를 선언하고 이름으로 주소를 생성한다. 인증 기본값·기존 정수 키·변경 요청 보호는 유지한다. [독립 서비스 검사](../crates/nuages/tests/storage/routes.rs)
- **확인 범위** · macOS ARM64와 SQLite에서 기존 앱·Agenda·HTML 제외 구성을 확인했다. 브라우저에서 공개 목록, 빈 입력과 제목만 수정, 관리자 오류·값 재표시와 재저장을 확인했다. [P5의 재현 사례](RESEARCH.md#p5-범용성-검토)와 구분한다. P6에서 PostgreSQL·MySQL과 Linux를 다시 실행하지 않았다.

### P7 모델 타입과 키

[값의 계약](DATABASES.md#p7-타입별-왕복과-호환)을 기준으로 UUID 키·참조, UTC 시각·날짜·현지 시각, 고정 소수점과 JSON 열을 **타입별로** 연결한다. 한 타입의 모델 선언, 새 테이블 DDL, 쿼리와 바인딩, 입력·출력·명세가 함께 동작하면 그 범위를 제공한다. 기존 정수 키와 Shop의 최소 단위 정수 금액을 보존한다.

**구현 범위** · [공연 시간표](../examples/agenda/src/performances.rs)의 날짜·현지 시각·UTC 순간, USD 요금과 좌석 배치 JSON 문서, [UUID 예약과 티켓](../examples/agenda/src/reservations.rs)을 연결했다.

- [공통 검사](../examples/agenda/tests/types/portable.rs)는 이전 이력에서 시작해 날짜 경계, 정확한 금액 합계, SQL NULL과 JSON null을 비교한다. [예약 검사](../examples/agenda/tests/types/reservations.rs)는 공연 참조, 수령인, 좌석 수정, 확정, 권한, 감사와 재시작 후 알림을 확인한다. SQLite, PostgreSQL 17, MySQL 8.4에서 같은 흐름을 실행했다.
- 모델 키와 조직별 범위, 혼합 참조와 묶음 저장은 세 DB에서 확인했다. [이미지 첨부와 직접 작성한 서비스 경로](../crates/nuages/tests/storage/uuid_service.rs), HTML 제외 구성은 SQLite에서 확인했다. [공개 계정 식별자는 P11 경로로 전환](DATABASES.md#공개-계정-키를-uuid로-전환하기)한다. 일반 테이블의 정수 기본 키를 임의로 UUID로 교체하지 않는다.

**완료 판단** · 세 DB에서 같은 예약을 저장·조회·수정하고 키와 관계, 시간대 경계, 금액 합계, SQL NULL과 JSON null을 대조한다. 지원하지 않는 정밀도와 조합은 손실 전에 진단한다. 기존 테이블 전환은 P8과 함께 확인한다.

### P8 기존 데이터와 스키마 변경

[스키마 변경 계획](DATABASES.md#p8-기존-테이블-변경)은 기존 행이 있는 앱에서 변경할 구조, 위반 행의 진단, 재개와 복귀 절차를 다룬다. 구간별 채우기는 앱이 두 열에 함께 쓰는 동안 진행할 수 있다. 일부 DDL과 최종 전환에는 잠금이나 쓰기 중지가 필요하다.

**구현 범위**

- [일반 열 변경](DATABASES.md#기존-주문의-열-이름-변경과-통화-채우기)은 정수·UUID 기본 키 테이블에서 일반 정수 열 이름 변경, 제목 길이 40→80, 필수 불리언 채우기와 신규 행 기본값 분리를 지원한다. [정수 하한과 불리언 기본값](DATABASES.md#기존-열의-최소값과-기본값)을 변경하거나 제거할 수 있다. [정수와 문자열 기본값](DATABASES.md#일반-정수와-문자열의-기본값)도 기존 데이터 채우기와 구별한다.
- [키 변경](../crates/nuages/src/data/migration/key_tests.rs)은 인덱스와 모델·열 단위 고유 제약을 추가·제거하며, 중복 진단, 정리 후 재개와 역적용까지 지원한다. [기존 정수 열의 외래키](DATABASES.md#기존-정수-열에-외래키-연결하기)는 고아 행과 다른 조직을 가리키는 행을 진단하며 같은 열에 단일 또는 조직별 복합 참조를 추가하거나 제거한다.
- [행별 복사](DATABASES.md#행마다-다른-정수-값을-복사하기)는 정수 원본을 보존하며 새 정수·문자열 열을 채운다. 이미 설치된 선택 열에는 [두 열의 합·곱](DATABASES.md#두-열로-금액-계산하기)이나 [구간별 복사와 대사](DATABASES.md#온라인-구간별-복사와-대사)를 거쳐 [필수 제약](DATABASES.md#구간-복사-후-필수-열로-전환하기)을 적용할 수 있다. 여기까지 세 DB에서 확인했다. [분기 이력 병합](DATABASES.md#분기한-추가-이력-병합)은 공통 지문과 양쪽의 추가 작업을 대조하고 누락분만 기록한다. [독립적인 키·검사식 변경](DATABASES.md#분기한-제약-변경-병합)은 별도 가역 파일로 합친다.
- [정수 단위 전환](DATABASES.md#정수를-금액과-날짜로-해석하기)은 고정 소수점, 날짜, 현지 시각, UTC 시각과 일반 정수 간에 원시값을 보존한다. 비가역 변경은 [별도 DB 복원](OPERATIONS.md#이전-버전으로-복원하는-연습)으로 확인했고, 현재 역적용은 정수와 UUID 모델의 키 변경(v4)과 [검사식 변경](DATABASES.md#모델-검사식)(v5)을 지원한다. [지원 경계](DATABASES.md#남은-전환-범위)

**완료 판단** · 사용 중인 행사에 인덱스와 고유 제약을 추가한다. 중복 데이터를 알리고 정리한 뒤 재개하며 기존 예약·관계·다음 키를 보존한다. 빈 설치와 이전 버전 업그레이드가 같은 결과를 내고, 되돌릴 수 있는 변경은 실제 역적용한다. 긴 변경은 구버전과 신버전이 공존할 수 있는 순서를 설명한다.

### P9 관계 조회와 트랜잭션

[쿼리와 집계](MODELS.md#p9-복합-조회와-집계)는 조건부 갱신, 필요한 열 선택, 단일 관계 조인, 다중 관계 묶음 조회, 그룹·집계 후 필터, 상관 서브쿼리, 순위와 커서 페이지를 지원한다. [트랜잭션](DATABASES.md#p9-트랜잭션과-취소)은 읽기 전용 스냅샷, 저장점, 커밋 후 콜백, 기한·취소와 결과 스트림을 지원한다.

- [관계 검사](../crates/nuages/tests/storage/relations.rs)는 부모 1건과 20건의 조회 횟수를 비교하고, 905건은 DB 바인딩 한도에 맞춰 나눠 읽는다. [보고서 검사](../crates/nuages/tests/storage/reports.rs)는 같은 가격의 발표도 각각 더하고, 참석자 수가 늘어도 발표 금액의 합계가 달라지지 않는지 확인한다.
- [저장점](../crates/nuages/tests/storage/nested.rs)에서 실패한 내부 작업의 감사·알림과 콜백은 취소한다. DB가 전체를 취소한 트랜잭션에서는 이후 쓰기와 성공 콜백을 거부한다. [기한과 스트리밍](DATABASES.md#서비스의-기한과-결과-스트리밍)은 호출자가 선택한다.
- 직접 저장 모델의 조직 범위는 조회와 변경에 계속 적용된다. 웹 리소스와 필수 감사 모델에는 직접 쓰기를 열지 않는다. 자동 리소스의 입력을 바꾸는 일은 P10에서 다룬다.

[직원용 발표 입장과 보고서](../examples/agenda/README.md#발표-입장과-행사별-보고서)는 행사별 고유 인원, 입장 매출, 최고가 발표와 트랙별 순위를 계산한다. [두 접수대](../examples/agenda/tests/types/talks.rs)는 한 자리를 두고 경쟁하거나 같은 배지를 동시에 접수한다.

**완료 판단** · 행사별 참석 인원·합계·최고가 발표·그룹 내 순위를 권한 안에서 산출한다. 데이터 수에 비례해 관계 조회가 늘거나 다중 관계로 합계가 불어나지 않는다. 남은 한 자리의 동시 예약은 하나만 성공하며 내부 작업 취소 시 해당 알림만 사라진다.

### P10 통합 스키마와 직접 작성하는 뷰

[입력과 표현](MODELS.md#p10-스키마-확장)에서 모델 필드를 한 번 선택하고 작업별 예외, 가상 입력·계산 결과·중첩 조회와 독립 폼을 정의한다. [뷰 교체](API.md#p10-자동-처리를-교체하는-경계)는 자동 생성·수정 중 필요한 동작만 바꾸어도 같은 정책·버전·감사 명령을 호출하게 한다. [HTTP 확장](WEB.md#p10-앱별-화면과-api)은 앱별 메서드와 입력, 템플릿·미들웨어·정적 자산, API 버전과 명세를 잇는다.

**완료 판단** · 초대 코드가 필요한 등록, 예약 변경과 발표자 중첩 조회를 HTML·JSON에서 제공한다. 직접 만든 뷰에서도 금지 필드가 포함된 요청은 전부 거부한다. 고정된 응답에 새 DB 열이 노출되지 않고 API 전용 앱의 실제 요청·오류가 OpenAPI와 맞는다.

**구현과 확인 범위**

- [워크숍](../examples/agenda/src/workshops.rs)은 동의한 발표자의 이름만 중첩하고 공개된 값으로 일정 요약을 만든다. [예약](../examples/agenda/src/workshops/bookings.rs)의 등록에는 초대 코드가, 수정에는 변경 사유가 필요하다. [앱 검사](../examples/agenda/tests/types/workshops.rs)는 코드 재사용, 좌석 경합, 충돌 뒤 재시도, 필드 위조와 비공개 프로필 누출을 다룬다.
- [리소스별 입력](../crates/nuages/tests/storage/contracts.rs)과 [독립 폼](../crates/nuages/tests/storage/forms.rs), 정책에 따른 중첩·계산 결과와 초안 생성을 지원한다. `read_all`은 향후 일반 열 추가를 수용하는 별도 읽기 전용 선택이다. 고정된 공개 목록은 해당 선택 없이 유지한다.
- [HTTP 동작](../crates/nuages/tests/storage/http_contract.rs)과 [앱별 템플릿·자산](../crates/nuages/tests/storage/assets.rs)을 연결했다. 명세는 등록된 작업과 입력의 계약을 설명한다. 동적 권한에 따른 항목 생략과 앱이 직접 정의한 JSON은 소비 앱에서도 확인한다. 중첩 쓰기와 외부 클라이언트 생성은 자동으로 제공하지 않는다.
- SQLite, PostgreSQL 17, MySQL 8.4에서 Agenda의 등록·변경, 기존 데이터 전환과 조직별 요청을 확인했다. SQLite에서는 HTML 의존성을 뺀 실제 요청도 검사했다. [전환 범위](UPGRADING.md#p10과-p11-입력과-접근-권한)

### P11 계정과 조직별 업무 권한

[계정·조직·감사](SECURITY.md#p11-계정과-조직별-업무-권한)를 일반화한다. 모델과 로그인 식별자 교체, 검증한 이메일, 사이트별 인증 수단, 조직 선택과 회원 자격, 사용처별 행·필드 권한, 성공 감사와 실패 로그의 책임을 정한다. UUID 계정은 P7의 키 경로와 P8의 데이터 전환이 필요한 범위에서 연결한다.

**완료 판단** · 서로 다른 두 조직에서 같은 사용자의 권한이 다르다. 한쪽 권한 회수 후 기존 폼·세션·목록·집계·첨부·관리 명령에서 이전 권한을 재사용하지 않는다. 승인 감사에 조직과 주체가 남고 감사 실패 시 업무 변경과 알림이 모두 취소된다.

**구현한 범위**

- [계정과 로그인](SECURITY.md#계정과-식별자)에서 사용자명과 확인한 이메일 중 하나를 선택한다. [가입·주소 변경](../crates/nuages/tests/storage/login.rs)은 소유 확인과 기존 세션 회수를, [API 토큰](../crates/nuages/tests/storage/tokens.rs)은 사이트·작업별 허용 범위와 폐기를 다룬다. 자동 작성자와 계정 투영은 등록한 Rust 타입까지 대조한다.
- [조직별 자동 리소스](SECURITY.md#조직별-자동-리소스)는 같은 조직 안의 읽기·쓰기·집계·관계·관리 작업과 첨부에 회원 자격을 적용한다. [필드 권한](../crates/nuages/tests/storage/field_access.rs)은 조회, 등록과 수정을 따로 제한한다.
- [Shop의 주문 승인](../examples/shop/README.md#조직별-주문-승인)에서 두 조직에 서로 다른 역할을 부여하고 한쪽만 회수한다. [승인 검사](../examples/shop/tests/commerce/approval.rs)는 옛 요청·관리 명령, 감사 실패 시 취소와 이미 확정된 사실의 발송을 구별한다. [운영 로그](SECURITY.md#로그와-남은-범위)는 비밀값 없이 거부와 실패를 표시한다.
- [공개 계정 키 전환](DATABASES.md#공개-계정-키를-uuid로-전환하기)은 새 UUID 계정, 기존 정수 계정의 준비와 외래키 변경, 중간 실패 후 재개와 빈 설치를 다룬다. 인증에 쓰는 기존 정수 번호는 보존된다.
- [직원 다중 인증과 복구](SECURITY.md#직원-다중-인증과-복구)는 인증기 등록, 일회용 복구 코드, 재인증과 기존 세션 회수를 다룬다. [소셜 로그인](SECURITY.md#소셜-로그인-연결과-확인)은 본인 확인과 브라우저의 명시적 승인으로 기존 계정에 연결한다. [두 인증 수단을 함께 사용한 전환](../crates/nuages/src/auth/github/tests/uuid_transition.rs)에서도 미완료 승인과 이전 인증은 만료되고 기존 연결과 미사용 직원 MFA 복구 코드는 남는다. 계정 복구 키는 인증 버전 변경으로 만료된다.

#### P11 소셜 로그인 확장

| 동작 | 구현과 확인 경로 |
| --- | --- |
| 기존 GitHub 사용자로 로그인 | [GitHub OAuth](../crates/nuages/src/auth/github/provider.rs)가 기존 숫자 ID 및 콜백 경로를 유지한다. [호환 검사](../crates/nuages/src/auth/github/tests.rs)는 이미 연결된 계정과 만료·재사용을 확인한다. |
| Google과 Microsoft 계정 연결 | [공통 OIDC](../crates/nuages/src/auth/social/oidc.rs)에서 인가 코드와 ID 토큰을 확인하고 [동일한 계정 서비스](../crates/nuages/src/auth/social/mod.rs)에서 연결·로그인·해제를 처리한다. |
| 계정과 조직 분리 | [제공자·테넌트 검사](../crates/nuages/src/auth/social/oidc_tests/microsoft.rs)가 다른 발급자와 같은 사용자 식별자를 구별한다. 서로 다른 제공자의 콜백·확인값을 혼용할 수 없다. |
| 기본 앱의 의존성 유지 | 기본 기능에 소셜 로그인을 추가하지 않는다. GitHub만 쓸 때 OIDC 코드를 빌드하지 않고, 함께 쓸 때 Cargo가 같은 OAuth 클라이언트를 공유한다. [의존성 선택](DEPENDENCIES.md#openid-connect-의존성) |
| 비밀번호 없이 가입 | [제공자별 확인과 경합](../crates/nuages/src/auth/social/oidc_tests/enrollment.rs), [승인·가입 조건과 롤백](../crates/nuages/src/auth/github/tests/enrollment.rs)에서 같은 주소·식별자로 동시 가입해도 계정이 하나만 남는다. |
| 기존 주소에 연결 | [이미 연결된 다른 제공자](../crates/nuages/src/auth/social/oidc_tests/returning.rs)나 [기존 로그인과 직원 MFA](../crates/nuages/src/auth/github/tests/staff_connect.rs)로 소유자를 확인한다. 새 세션에서 승인하기 전까지는 연결하지 않는다. |
| 로그인 수단 변경과 복구 | [비밀번호 없는 주소 변경](../crates/nuages/src/auth/github/tests/address.rs), [비밀번호 추가와 마지막 수단 보호](../crates/nuages/src/auth/social/oidc_tests/management.rs), [일회용 키 동시 사용](../crates/nuages/src/auth/github/tests/access.rs), [확인된 메일로 복구](../crates/nuages/src/auth/credentials/tests.rs)를 확인한다. |
| 브라우저와 API | [가입과 복구](../crates/nuages/src/auth/github/tests/pages.rs), [이메일 확인과 연결](../crates/nuages/src/auth/github/tests/mail_pages.rs)이 [같은 API 규칙](WEB.md#소셜-로그인과-콜백)을 쓴다. |

**확인 범위** · SQLite와 PostgreSQL 17, MySQL 8.4에서 기존 계정과 외부 식별자의 연결·로그인·해제에 더해 [이메일 소유 확인과 변경, 가입, 기존 계정의 승인, 첫 비밀번호와 키 복구](../crates/nuages/src/auth/social/oidc_tests/enrollment.rs)와 [기존 직원의 MFA 도입과 재시도](../crates/nuages/src/auth/github/tests/staff_connect.rs)를 확인했다. 기본 화면의 제출과 추가 가입 조건, 직원 MFA와 타 제공자 로그인으로 이어지는 연결은 SQLite에서 확인했다. 테스트 제공자는 로컬에서 응답하며 OIDC에서는 실행 시 생성한 키로 서명한다. Google과 Microsoft의 공개 설정과 키 형식도 대조했다. 실제 사용자 동의와 운영 콜백은 배포할 앱의 등록 정보로 따로 확인해야 한다.

**이후 검토** · 임의의 OIDC 제공자, Microsoft의 다른 클라우드 및 클라이언트 인증서 방식은 수요가 있을 때 별도로 설계한다. 릴리스 전에는 고정한 OIDC 소스를 수정이 반영된 레지스트리 버전으로 전환한다.

### P12 범용 관리자

[관리자 설계](WEB.md#p12-조직별-관리자)에서 읽기 전용 등록, 다중 검색·필터·정렬, 관계 선택·인라인 편집, 목록 수정, 여러 작업, 이력과 사용자 정의 화면을 연결한다. 검색·표시와 폼 편집은 앞서 만들고 조직별 변경은 P11 권한과 합친다.

**완료 판단** · 직원이 행사와 발표 두 건을 함께 편집하고 신청을 승인하거나 반려한다. 충돌·부분 실패의 결과가 보이고 이력·관계 선택기에도 같은 범위가 적용된다. 조회 전용 직원은 읽을 수 있지만 직접 변경을 제출해도 저장되지 않는다. 기존 Board 일괄 승인 결과는 유지한다.

**구현과 확인 범위**

- [행사와 발표 신청](../examples/agenda/tests/types/presentations.rs)은 행사 편집, 발표 두 건의 동시 저장과 충돌, 행사명 목록 수정, 승인·반려, 심사 이력과 승인 대기 JSON 내려받기를 다룬다. 읽기 전용 직원의 직접 요청도 검사한다.
- [두 조직에서 받은 서로 다른 권한](../crates/nuages/tests/storage/organization_routes.rs)으로 검색·필터·정렬·편집·관계·이력과 전용 화면을 제한한다. 회원 자격 회수 후 이전 화면으로 보내는 쓰기와 다른 조직의 자식 키를 거절한다. [항목별 처리와 전체 취소](../crates/nuages/tests/storage/admin/actions.rs)는 저장 내용·감사·알림을 함께 확인한다.
- SQLite, PostgreSQL 17, MySQL 8.4에서 Agenda와 조직별 업무 및 Board의 기존 경로를 확인했다. 일반 폼·인라인의 입력과 오류 표시, 작업별 결과도 브라우저에서 확인했다. 인라인은 부모 아래 한 단계의 등록·수정을 제공한다. 생략은 삭제 요청으로 해석하지 않는다. 앱 전용 화면은 허가된 GET과 JSON 내려받기를 제공한다.

### P13 파일과 비동기 작업

[예약 확정 인수 사례](../examples/agenda/tests/delivery.rs)는 확정·감사·로컬 알림·메일 작업을 한 번에 커밋한다. 작업 등록에 실패하면 함께 되돌린다. 워커가 발송 전에 권한과 버전을 다시 확인한다. 전달 여부가 불분명하면 운영자가 대조할 때까지 재전송을 멈춘다. 기본 앱에는 외부 서비스 계정과 Node.js가 필요 없다.

| 구현 범위 | 확인한 동작과 한계 |
| --- | --- |
| [일반 파일](FILES.md#p13-파일과-외부-저장소) | 행사 포스터·비공개 신청서, 예약 안내·내부 기록을 권한별로 구분한다. 여러 파일을 교체하고, 충돌·실패·정리 후 현재 파일을 보존한다. 로컬과 S3 호환 저장소를 선택한다. 기존 대표 이미지의 외부 이전과 대용량 분할 전송은 제공하지 않는다. |
| [작업과 일정](TASKS.md) | 리소스·서비스 명령에서 등록한 작업, 독립 배치와 시간대별 일일 일정을 업무 DB에 저장한다. 같은 이벤트를 중복 등록하지 않고 시도·중단·복구를 기록한다. 임의의 cron 식이나 별도 메시지 브로커는 지원 범위에서 제외한다. |
| [메일](MAIL.md) | 로컬과 SMTP로 일반 텍스트·HTML·첨부를 보낸다. 가입·주소 확인·복구 링크는 발급 후 한 번 전송을 시도한다. 강제 종료로 놓친 링크는 재발급한다. |
| [캐시](CACHE.md) | 읽기 스냅샷과 선택형 메모리·Redis 호환 저장소를 연결한다. 적중 시에도 권한을 확인하고 쓰기 명령이 지정한 그룹의 무효화를 함께 커밋한다. |
| [현지화와 클라이언트](WEB.md#p13-현지화와-클라이언트) | 번역·복수형·숫자·날짜·시간대 표시를 추가한다. [React 예제](../examples/react/README.md)는 Board가 제공하는 작업 여섯 개의 호출 코드를 만들고 세션 변경·중복 제출·편집 충돌을 처리한다. SDK 발행과 SSR·HMR 통합은 별도 결정이다. |

**검증 범위** · SQLite, PostgreSQL 17, MySQL 8.4의 작업·파일·캐시 경로와 격리한 RustFS의 S3 API, Valkey, Mailpit을 사용했다. 브라우저에서 Agenda 첨부·확정 후 메일 본문과 첨부 바이트를 대조하고 Board의 두 탭에서 충돌과 로그아웃을 확인했다. 운영 버킷·원격 TLS 인증·외부 수신함 도착·반송과 장애 복구는 배포 대상별로 확인한다.

### P14 안정 API와 운영 후보

[개발판의 지원과 호환성](SUPPORT.md)은 Rust·매크로·CLI, HTTP·화면, 변경 이력, 비동기 작업의 변경을 구분한다. 개발판에서는 최신 `main`에 수정 사항을 반영한다. [비공개 제보](../SECURITY.md)는 저장소 소유자가 담당한다.

| 완료 기준 | 개발판에서 확인한 결과 |
| --- | --- |
| 앱을 설치하고 확장한다 | CLI 패키지와 소스 묶음에서 [HTML과 API 전용 앱](../examples/books/README.md)을 만들었다. 선언 오류의 원인과 필드 위치를 [컴파일 진단](MODELS.md#모델-선언-오류를-고칠-때)으로 확인했다. |
| 기존 앱을 이전하고 복귀한다 | [Board의 구버전과 신버전](RELEASE.md#p14-개발판-검토)을 같은 데이터로 실행하고 HTTPS 프록시·인증서를 전환했다. 같은 스키마에서 이전 바이너리로 복귀했다. 비가역 변경은 [별도 DB와 파일 복원](RECOVERY.md)으로 확인했다. |
| 장애를 분류하고 복구한다 | [운영 지표](RUNTIME.md)로 연결 대기·거절·메일 지연·작업 적체·정리 실패를 분리한다. 종료 기한 만료 후 외부 작업이 자동 재전송되지 않는지 확인했다. |
| 부하와 제약을 공개한다 | [세 DB의 측정 결과](LOAD.md#p14-측정-결과)는 좌석의 정상 충돌과 용량을 넘긴 로그인을 구분한다. 대표 앱의 단기 측정이며 실제 서비스의 장기 용량은 배포 환경에서 판단한다. |

[운영 후보 평가](OPERATIONS.md#p14-운영-후보-평가)와 [발행 전 결정](RELEASE.md#발행하기-전에-남은-결정)을 별도로 다룬다. 개발판 검토가 끝나도 레지스트리 발행, 운영 배포나 장기 지원이 자동으로 시작되지 않는다.

### P15 기능을 함께 쓸 때의 일관성

[P14 소비 앱에서 확인한 제약](RESEARCH.md#p14-소비-앱으로-확인한-조합-문제)을 다음 사용자 동작으로 확인했다. 두 앱 모두 Nuages의 공개 API만 사용한다. 직원 제한과 업무 규칙은 앱이 정한다.

| 사용처 | 구현한 동작과 남은 경계 |
| --- | --- |
| [이름과 링크](WEB.md#자동-목록의-링크와-필터-이름) | 같은 `items` 목록을 여러 모듈·버전에서 사용한다. 고유한 기존 작업 ID를 유지한다. HTML·관리자·API에서 예약 키가 겹치면 등록할 때 알려 주고 조회 별칭을 지정할 수 있다. |
| [조회와 권한](API.md#등록한-리소스를-보고서에서-읽기) | 등록한 이름으로 단건·목록·개수를 같은 트랜잭션에서 읽는다. 직접 접근이 제한되는 모델을 기동 전에 확인한다. 원본 모델을 돌려주지 않으며 저장 권한이 추가되지 않는다. |
| [폼과 JSON](MODELS.md#모델-필드를-폼과-직접-만든-api에서-재사용하기) | 모델의 생성·수정 필드를 폼과 직접 작성한 API가 재사용한다. [수동 스키마](WEB.md#직접-작성한-json-경로의-계약)는 명세에 쓴 입력과 성공 응답을 검사한다. 업무 권한과 트랜잭션은 앱이 결정한다. |
| [관계](MODELS.md#관계-키를-입력하고-중첩-객체로-읽기) | 기존 대상의 ID로 저장하고 응답에는 허용된 필드를 중첩한다. 다중 계정과 빈 검토자를 한 조회에서 표현한다. 자식 객체의 동시 작성은 포함하지 않는다. |
| [Board 댓글](../examples/board/README.md) | 기존 글과 계정에서 시작해 게시 후 댓글 작성·검색·수정·숨김·복원을 제공한다. 기본 Board와 CLI 생성 앱은 유지한다. |
| [Supply](../examples/supply/README.md) | 공개 상품과 직원 재고를 분리한다. 재고 부족과 승인 대기 합계를 한 시점에 읽는다. 발주 승인과 실제 입고는 다른 동작이다. Nuages는 매장 업무 규칙을 정의하지 않는다. |

[검증한 환경과 제약](RELEASE.md#p15-소비-앱과-공개-api) · [병렬 개발과 선별 검사](DELIVERY.md#p15-이후-소비-앱과-함께-작업할-때). 공개 규칙 변경은 기존 DB의 DDL을 바꾸지 않는다. 댓글 모델과 Supply의 업무 테이블을 새로 도입할 때는 각 앱의 변경 이력을 만든다.

### P16 범용 앱과 관리자 경험

운영자가 두 앱에서 같은 공지를 관리하고 명령으로 집계하는 흐름을 확인했다. Board와 Supply는 각자의 계정과 DB를 유지한다. 공용 모듈이 제공하는 화면과 명령은 같고 업무 규칙은 각 앱이 소유한다.

| 영역 | 구현과 실제 사용처 |
| --- | --- |
| [관리 홈](WEB.md#여러-모델을-묶는-관리-홈) | 접근 가능한 목록과 부가 화면, 추가 링크와 내 최근 작업을 모은다. 일반 앱에는 조직을 요구하지 않는다. 조직을 선택한 앱은 해당 조직에서 허용된 항목만 연결한다. 기존 검색·필터·정렬, 인라인, 관계 선택, 목록 편집과 일괄 작업을 이어 쓴다. |
| [기본 권한과 변경 감사](SECURITY.md#작은-앱에서-시작하는-권한) | 직원 전용 모델은 설정 한 개로 조회·추가·수정·삭제와 변경 이력을 사용한다. 위임받은 운영자가 직원별 권한을 편집한다. 조직과 결재 규칙의 책임은 앱에 있다. [재고와 발주 분리](../examples/supply/README.md#여러-직원에게-다른-역할-맡기기) |
| [화면 데이터](MODELS.md#데이터와-화면-조작을-구분하는-템플릿) | `record`, `links`, `actions`, `fields`와 미디어를 분리한다. [도서 예제](../examples/books/detail.html)가 새 표현을 쓴다. P15 당시 제공한 이전 템플릿 키는 [P59에서 이전](UPGRADING.md#p59-리소스와-화면-이전)했다. [입력](MODELS.md#선택지와-반복-입력-사용자-위젯)은 도움말, 선택지, 주체별 동적 옵션, 반복 값과 사용자 위젯을 제공한다. |
| [모듈과 명령](API.md#모듈과-관리-명령) | [Desk Kit](../examples/desk-kit/src/lib.rs)가 관리자·API·전용 화면·정적 자산·번역과 명령을 함께 설치한다. [프랑스어 팩](../examples/desk-kit/src/french.rs)은 기본 라벨, 오류와 메일의 대체 문구를 제공한다. Agenda의 `viewer`와 `invite`도 같은 CLI를 쓴다. |
| [계정과 테스트](API.md#로그인한-계정의-표시와-프로필) | Agenda의 프로필은 앱 소유 모델이다. 계정 표시는 공개 식별자와 사용자 이름을 사용한다. [테스트 계정](API.md#테스트-계정과-브라우저-준비)은 실제 로그인 경로를 통과한다. |
| [HTTP 확장](WEB.md#응답-헤더와-내려받기) | 요청 메타데이터, 제한된 응답 헤더, 파일 스트림과 선택형 CSV를 지원한다. [Supply](../examples/supply/README.md#재고-현황-내려받기)에서 현재 권한으로 선택한 페이지를 내려받는다. 공개 폼·웹훅·분산 호출 제한은 [별도 설계 범위](WEB.md#앱-미들웨어와-경로별-예산)다. |
| [선택형 클라이언트](../examples/react/README.md) | Board와 Supply가 OpenAPI 생성기와 호출기를 공유한다. 서로 다른 두 카탈로그 버전, 검색, 누락 필드·추가 언어와 계약 변경을 확인한다. 기본 관리자는 HTML로 제공한다. |

동적 플러그인 ABI, 외부 감사 보관소, 전역 웹훅 검증기, 다중 서버 통합 호출 제한과 범용 SDK 발행은 구현 범위에 포함하지 않았다. 권한에 따라 다른 공개 결과와 조회 비용은 P17에서 함께 비교했다.

### P17 ORM과 조회 비용

[이전 측정](LOAD.md#목록의-필터-비용)의 4,021회는 행별 함수가 등록된 검색 200페이지에서 나왔다. [P17 비교](LOAD.md#p17-검색-페이지-비교)에서는 같은 계측 함수를 유지하면 4,001회다. 앞 페이지에 있는 행도 보이는지 확인해야 한다. 행별 규칙이 없을 때는 SQL로 페이지를 결정해 앱으로 넘어오는 행이 4,001개에서 21개로 줄었다.

| 완성한 동작 | 실제 적용과 확인 |
| --- | --- |
| 검색·필터·정렬·건수 | [목록 판단](ARCHITECTURE.md#p17-목록에서-페이지를-정하는-곳)은 조직·계정 범위와 허용한 열을 확인한다. 같은 읽기에서 행 판정을 재사용하고, 숨김이 있는 경우 순서를 지키며 허용된 결과만 센다. |
| 필요한 열과 관계 | [Board 카드와 Supply 카탈로그](MODELS.md#저장-모델과-조회-결과)는 읽기 전용 응답에 필요한 열만 조회한다. 중첩 대상은 키별 묶음으로 가져온다. 모델 전체가 필요한 경로는 그대로 유지한다. |
| 커서 | [Agenda 접수대](../examples/agenda/README.md#접수대에서-다음-발표-찾기)는 행사·트랙과 정렬을 유지하고 매번 직원 자격을 확인한다. 기존 매출 보고서는 페이지 번호로 조회한다. |
| 집계와 갱신 | [Shop의 개인 지출](../examples/shop/README.md#개인-지출-보고서)은 통화별 집계, 윈도 순위, 수량 상관 서브쿼리와 주문 항목을 경유한 상품 조회를 함께 사용한다. 본인의 미확인 주문에만 일괄 표시한다. [측정](LOAD.md#shop-지출-보고서의-조회-비용)에서 같은 응답에 필요한 SQLx 이벤트가 세 엔진 모두 중앙값 기준 38회 줄었다. |
| 타입 확장 | [필드 타입의 구현 지점](MODELS.md#내장-필드-타입을-추가할-때)에 저장·DDL·입력·표시·OpenAPI의 연결을 정리했다. 기존 Agenda의 선택 소수점 타입과 Shop의 기존 주문 전환을 확인했다. |

[SQLite·PostgreSQL·MySQL 검사](RELEASE.md#p17-조회와-소비-앱)에서 항목 순서와 페이지 경계, 집계 결과와 실제 비용을 대조했다. DB별 드라이버는 교체하지 않았다. 이번에 확인한 비용은 후보 읽기, 판정 중복과 주문별 반복 조회에서 발생했다. SQLx를 교체할 근거가 생기면 같은 업무와 공개 범위에서 다시 비교한다.

### P18 이전과 운영 호환성

[기존 Agenda](../examples/agenda/README.md#첨부와-확정-메일)의 예약에 수령 창구를 추가하고, 작업 하나는 발송 중이고 다른 하나는 대기 중인 상태에서 새 버전으로 전환했다. 세 엔진에서 원래 데이터를 유지했고 대기 작업은 이어서 실행했다. 발송 결과가 불명확한 건은 수신 내역과 대조한 뒤에만 완료로 처리했다.

| 구현한 범위 | 동작과 확인 방법 |
| --- | --- |
| 선언과 실제 이력 | [`migrations check`](DATABASES.md#선언과-이력의-차이만-확인하기)는 DB를 열지 않고 선언과 파일을 비교한다. 실제 적용 상태는 `status`와 `plan`으로 확인한다. |
| 작업 저장 모듈 | [모듈 식별자와 버전](DATABASES.md#작업-모듈의-저장-버전)은 이전 SQL을 읽고 원본 파일과 선행 지문을 유지한다. 기존 DB에는 조회 인덱스 두 개만 추가한다. |
| 중단과 복구 | [실제 CLI 중단](RECOVERY.md#직접-확인한-중단-지점)과 [이전 실행 파일로 복귀](RECOVERY.md#처리-중이던-메일과-대기-작업)를 확인했다. 새 버전으로 직접 설치한 저장 정의와 이전 후의 최종 정의도 대조했다. |
| 작업 운영 | [상태·기간·커서·요청 ID 조회](TASKS.md#상태와-요청별-작업-조회), [외부 모니터 예](OPERATIONS.md#작업-적체를-외부에서-확인하기)와 종료 결과를 제공한다. [보존 기준](TASKS.md#보존과-중복-방지)은 처리 이력과 중복 방지를 함께 다룬다. |
| 공유 결과와 저장소 | [Supply](../examples/supply/README.md)는 선택한 보고서의 세대를 상품·발주와 함께 커밋한다. [Gallery](RECOVERY.md#경로를-옮길-때-확인할-파일)에서 공개·비공개 문서와 두 크기의 사진을 다른 경로로 복원했다. |
| 개발자 경험 | [서재 실습](../examples/books/README.md)으로 독립 프로젝트를 만들고 기존 책에 새 열을 추가했다. [지원과 폐기 정책](SUPPORT.md)과 [잠금 파일 및 고지](DEPENDENCIES.md#p18-잠금-파일과-고지)를 갱신했다. |

P18의 완료 기준은 이번에 확인한 앱과 DB에서 데이터를 유지하며 전환하고 중단 후 재개할 수 있는 것이다. **모든 스키마 변경의 무중단 배포, 자동 역적용, 외부 공급자까지 포함한 단 한 번의 전송**은 보장하지 않는다. [발행 전 결정](RELEASE.md#발행하기-전에-남은-결정)과 실제 운영 환경의 지원 범위, 독립 사용자의 실습 피드백은 별도로 다룬다.

### 언제 범용성을 판단할까

Board는 기존 앱 확장, Supply는 작은 매장의 공개·직원 화면, Shop은 조직·금액·경합, Agenda는 공개 웹·관계 편집·기존 데이터 변경의 기준이다. 한 앱에서만 가능한 동작은 범위를 표시한다. 공통 기능은 앱 밖의 공개 API로 재사용하고 기본 설정만으로도 시작할 수 있어야 한다. [P18에서 다시 본 범위](RESEARCH.md#p18-소비-앱과-django-비교)에서 지원·제한·보류를 구분한다. 단계 번호나 검사 개수로 완성률을 계산하지 않는다.

## P19부터 P26까지 ORM과 마이그레이션

[소비 앱에서 확인한 P18의 제약](RESEARCH.md#p18-소비-앱과-django-비교)을 바탕으로 두 영역을 먼저 완성한다. 목표는 **조회 조건을 재사용하고 관계·집계로 확장하며 데이터가 쌓인 뒤에도 앱을 바꾸는 경험**이다. 아래 표는 개발 순서다. 이미 있는 기능은 이어 쓰며, 실제 제공 범위와 실행 증거는 단계별 결과에서 확인한다. 한 단계 안에서도 서로 독립적인 일은 [나눠 진행한다](DELIVERY.md#orm과-이전-작업을-나눌-때).

| 단계 | ORM과 소비 앱 | 저장 구조와 이전 | 다음 단계에서 재사용할 결과 |
| --- | --- | --- | --- |
| **[P19 · 기본 조회와 변경 확인](#p19-기본-조회와-변경-확인-결과)** | 모델에서 조회 시작, 조건 분기와 재사용, 타입 페이지, 여러 정렬 기준과 목록 입력, 권한을 적용한 조회, 사용자별 스냅샷, 실행 전 SQL 확인 | 선언·이력 비교를 파일 생성과 공유한다. 작성 전 미리보기와 일반 열의 명시적 이름 변경을 개선한다. | Supply의 재고 목록과 개수, Desk Kit 통계, Agenda 이전을 앱에서 확인한다. 공개 화면과 관리자의 데이터 범위를 각각 유지한다. |
| **[P20 · 관계](#p20-관계와-기존-데이터-결과)** | 외래키·일대일·다대다·중간 모델·역참조·자기 참조·동일 대상의 복수 관계·선택 관계를 다룬다. JOIN, 조건부 묶음 조회, 관계 필터·정렬·집계와 추가·제거·교체를 연결한다. | 모델·테이블·고유 열·인덱스 열 이름 변경, 외래키 추가·교체·제거, 중간 테이블 생성·변경을 지원한다. | Board의 글·댓글·태그에서 행별 반복 조회와 부모 중복을 피한다. Supply 품번 이름을 바꿔도 고유 제약과 기존 연결이 유지된다. |
| **[P21 · 표현식과 집계](#p21-표현식과-데이터-이전-결과)** | 논리식, 열 참조·산술·비교·변환, CASE, COALESCE, NULLIF, 조건부 집계와 평균을 확장한다. 계산 열·별칭, 복수 그룹·HAVING, DISTINCT, 결과 기준 정렬·제한·페이지를 조합한다. | 과거 모델 상태로 사용자 정의 데이터 이전을 작성한다. 버전 고정, 여러 테이블 간 복사·계산, 역변환 가능 여부를 명시한다. | Shop에서 통화를 구분해 승인된 범위의 구매자별 합계 상위 10명만 DB에서 반환한다. Books의 출판사 문자열을 별도 테이블로 옮긴다. |
| **[P22 · 값과 DB 함수](#p22-값과-db-함수-결과)** | 문자열 결합·길이·검색·치환·일부 추출, 날짜 절삭·추출·시간대·기간, 수학·반올림, JSON 경로·조건·부분 변경, 형변환, NULL 정렬, 사용자 정의 함수의 확장 경계를 정한다. | 길이 축소·확대, 숫자와 문자열·소수 정밀도·시각 변환, NULL·기본값 변경 전 기존 값의 적합성과 변환 손실을 확인한다. | Agenda의 날짜 경계와 Shop의 월별 매출에서 시간대·금액 단위를 보존한다. 지원하지 않는 의미는 분명히 알린다. |
| **[P23 · 대량 조회와 이전](#p23-대량-조회와-이전-결과)** | 일반·상관 서브쿼리, EXISTS·IN, 윈도 프레임·누적 합계·이동 평균·이전/다음 값·복수 순위, 집합 연산, 커서와 스트리밍, 필요한 열만 읽는 범위를 확장한다. | 구간별 백필과 진행률, 중단·재개, 동시 변경 대사, 호환 버전 배포를 연결한다. | Supply 이동 내역과 Agenda에서 큰 데이터의 순서·누락·중복과 메모리 사용을 확인한다. |
| **[P24 · 쓰기와 동시성](#p24-쓰기와-동시성-결과)** | 고유 제약 기반 조회 후 생성·갱신, 충돌 처리, 여러 행의 서로 다른 값 수정·삭제와 관계 삭제, 조건부 수정·버전·행 잠금·세이브포인트·커밋 후 작업을 함께 쓴다. 지원 DB에서 NOWAIT·SKIP LOCKED를 검토한다. | 명시적 열·테이블 삭제, 참조 제거, 제약 교체와 목표 버전 이동을 다룬다. 손실이 있는 작업과 가능한 역연산을 구분한다. | Shop의 주문, Supply의 재고 변경과 Agenda 좌석 경합에서 성공·충돌·재전송 후 상태를 확인한다. Books의 이전 열은 대사 후 제거한다. |
| **[P25 · 기존 프로젝트와 장기 유지](#p25-기존-프로젝트와-장기-유지-결과)** | 기존 테이블 읽기, 모델 초안, 사용자 필드·조회 확장, 필요한 직접 SQL의 명시적 실행 경계를 다룬다. | 기존 DB 대조와 기준점 지정, 앱 간 의존성, 분기 병합과 충돌 진단, 이력 압축과 이전 형식 판독을 지원한다. | 두 앱에 설치한 공용 모듈과 Books에서 업그레이드 중인 설치와 새 설치가 같은 구조로 수렴한다. |
| **[P26 · 성능과 공개 API](#p26-성능과-공개-api-결과)** | 실행 계획·SQL 횟수·반환 행과 바이트, 반복 조회·모델 생성·JSON 변환·할당 비용, 오류 진단·자동완성·컴파일 시간·실행 파일 크기를 검토한다. | 설치·장기 이전·복구 경로와 변경 안내를 실제 독립 앱에서 점검한다. | 같은 업무와 권한·데이터로 측정한 결과를 근거로 API 안정 범위와 남은 제약을 공개한다. 실행 계층이 병목일 때만 SQLx와 대안을 비교한다. |

### P19 기본 조회와 변경 확인 결과

[로컬 검증과 한계](RELEASE.md#p19-조회와-마이그레이션) · [기존 앱 변경 안내](UPGRADING.md#p19-조회와-열-이름-변경)

- **조회 계획** · [Shop](../examples/shop/src/spending.rs)은 모델에서 조회를 시작하고 원래 범위를 유지하며 현재 페이지 조건을 분기한다. [SQL 미리보기](MODELS.md#조회-분기와-sql-미리보기)는 직접 저장 모델의 전체·건수·번호 조회를 실행하기 전에 현재 DB의 문장과 바인딩 개수를 보여 준다.
- **권한과 페이지** · [등록한 리소스](API.md#등록한-리소스를-보고서에서-읽기)와 뷰에서 조건과 정렬을 재사용한다. [Supply](../examples/supply/src/restock.rs), [Board 댓글](../examples/board/examples/discussion/comments.rs), [Agenda 안내](../examples/agenda/src/lib.rs)는 같은 페이지와 링크 API를 쓴다. [직원 통계](API.md#운영자-명의의-읽기-전용-보고서)는 명령에서도 계정과 여러 조회를 한 시점에 고정한다.
- **목록 계약** · [여러 열의 검색·필터·정렬](WEB.md#여러-열에서-검색하고-정렬하기)을 일반 목록과 관리자에서 같은 방식으로 선언한다. 직접 작성한 JSON 목록은 장착한 리소스의 출력 형식으로 검사한다.
- **이전** · [작성 전 비교](DATABASES.md#기록-전에-변경-내용-미리-보기)와 [일반 열 이름 변경](DATABASES.md#일반-열-이름-변경)을 제공한다. 기존 파일을 유지하면서 실패 후 재개와 빈 설치를 확인했다. 앱의 공개 이름만 바뀐다면 필드 별칭을 먼저 검토한다.

### P20 관계와 기존 데이터 결과

- **관계 조회** · [선택한 열에 단일 관계를 결합](MODELS.md#한-페이지에-관계를-연결하기)하고 부모 페이지를 정한 뒤 조건에 맞는 자식과 중간 모델을 묶어 읽는다. 자기 참조와 같은 대상을 가리키는 여러 열, 선택 관계, 고유 역참조를 구분한다. 부모를 중복하지 않는 [존재 조건](MODELS.md#부모를-한-번만-세는-관계-조건)과 [관계별 집계](MODELS.md#여러-관계의-독립-집계)를 제공한다.
- **변경** · [Shop 상품의 태그](API.md#중간-모델로-관계-집합-바꾸기)는 연결만 담은 행을 추가·제거·교체한다. 수량과 가격을 보관하는 [주문 항목](../examples/shop/README.md#기존-주문과-상품에-중간-모델-연결하기)은 독립 모델로 만들고 기존 데이터에 인덱스와 수량을 추가했다.
- **권한과 실제 앱** · [Board 토론](../examples/board/README.md#토론-모아보기의-조회-방식)은 게시글마다 보이는 댓글과 태그를 같은 스냅샷에서 가져온다. 감사가 필요한 연결은 관리자와 API의 명령을 거친다. [Supply](../examples/supply/README.md#기존-상품의-고유-품번-옮기기)는 이전 품번을 쓰는 상품과 기존 발주의 연결, 권한과 승인 이력을 확인했다.
- **이력** · [고유·인덱스·참조 열 이름 변경](DATABASES.md#일반-열-이름-변경), [외래키 추가·교체·해제](DATABASES.md#외래키-대상-교체), [모델·테이블 이름 변경](DATABASES.md#모델과-테이블-이름-변경)을 명시적으로 기록한다. [세 DB의 전환·실패 복구와 한계](RELEASE.md#p20-관계와-기존-데이터)를 확인했다.

### P21 표현식과 데이터 이전 결과

- [계산 열과 별칭](MODELS.md#한-행에서-값을-계산하고-결과별로-정렬하기)은 입력 열을 확인한 뒤 CASE, COALESCE, NULLIF, 정수·문자열 변환과 연산을 조건과 조회 결과에 재사용한다. DISTINCT에서는 선택한 값으로 중복을 제거하고 페이지 순서를 정한다.
- [조건부 집계와 복수 그룹](MODELS.md#조건부-집계와-상위-그룹)은 [계산식으로 만든 그룹 키](MODELS.md#계산식으로-그룹-나누기), HAVING, 정렬, 구간별 상한과 전체 페이지를 조합한다. [평균](MODELS.md#평균의-정밀도)은 합계와 개수를 보존하고 출력 시점에 반올림 방식을 지정한다.
- [Shop](../examples/shop/src/approval.rs)은 현재 조직의 승인 담당자에게 통화별로 승인 주문 합계 상위 구매자 열 명까지 반환한다. [실제 SQL 반환 행](LOAD.md#p21-통화별-상위-구매자)과 권한 회수를 확인했다.
- [사용자 정의 이전](DATABASES.md#과거-모델로-데이터-옮기기)은 이전 시점의 모델과 코드 버전을 고정한다. 여러 테이블을 읽고 계산한 결과와 완료 기록을 한 트랜잭션으로 적용한다. 역방향은 앱이 따로 등록한다.
- [Books](../examples/books/README.md#8-실행-예제에서-출판사-연결하기)는 기존 출판사 문자열을 유지한 상태로 이름 중복과 미상 값을 분류하고 선택 외래키를 채운다. [실패한 이전과 재시도](RECOVERY.md#p21-데이터-이전-실패와-복구)를 세 DB에서 확인했다. 기존 열 제거는 데이터 대사 후 별도 단계에서 다룬다.

### P21 이후 ORM 공개 API 개선

- [기본 조회](MODELS.md#모델에서-조건과-정렬-선택하기)는 `Model::filter`와 `asc`·`desc`로 작성한다. 여러 열을 함께 쓰면 `Model::cols()`를 사용한다. 기존 상수와 조건식도 유지한다. [선택 근거](RESEARCH.md#p21-이후-orm-작성-방식-비교) · [내부 구조](ARCHITECTURE.md#모델-열과-조회-구간)
- [읽을 행 수와 시작 위치](MODELS.md#정해진-행-수와-페이지-구분하기)를 지정할 수 있다. P19 당시 `order_by`는 누적 방식이었다. [P60](#p60-queryset과-기본-실행)에서는 정렬을 교체한다. `page`의 다음 행 확인과 정확한 범위 읽기는 구별한다.
- [Shop](../examples/shop/src/catalog.rs)은 조직별 상품·주문 조회와 [승인 집계](API.md#통화별로-상위-구매자-조회하기)에 적용했다. [Books](../examples/books/src/book.rs)는 내 서재와 검색·관리 열에 적용했다. 공개 도서 열람과 등록자별 서재를 구별한다.

### P22 값과 DB 함수 결과

- [문자열·달력·금액 함수](MODELS.md#값과-db-함수)는 모델 열과 계산식에 함께 사용한다. [JSON 경로](MODELS.md#json-경로와-부분-수정)에서 SQL NULL, JSON null과 없는 키를 구분한다. 문서 수정은 잠근 행에서 경로 하나를 바꿔 수치 정밀도를 보존한다. [정렬에서 NULL 위치](MODELS.md#null-위치-고르기)를 선택하고 커서에도 반영한다.
- [Agenda](../examples/agenda/README.md#현지-날짜로-공연-찾기)는 현지 날짜의 정확한 UTC 구간을 기존 공연 정책에 더한다. [Shop](../examples/shop/README.md#승인-시각-기준-월별-매출)은 승인 시각과 조직을 기준으로 통화별 매출을 계산한다. 시각을 모르는 기존 승인 건수는 별도로 제공한다.
- [열 변경과 변환](DATABASES.md#p22-기존-열의-범위와-값-변환)은 길이·정밀도·NULL과 기본값을 점검한다. 다른 타입이나 스케일로 옮길 때는 원본 열을 보존하고 별도 열에 정확히 표현할 수 있는 값만 쓴다. [중간 실패와 재시도](RECOVERY.md#p22-범위-검사와-값-변환-복구)를 확인했다.
- [확장 범위](ARCHITECTURE.md#p22-값의-변환과-함수-확장)는 앱에서 타입이 있는 함수를 조합하는 데까지다. 임의 SQL 함수 설치, 자동 통화 환산과 무중단 쓰기 전환은 포함하지 않는다.

### P23 대량 조회와 이전 결과

- [서브쿼리와 집합](MODELS.md#대량-조회와-sql-조합)은 각 입력의 모델과 접근 범위를 확인한다. EXISTS·IN, 첫 값, 합집합·교집합·차집합과 중복 보존 결합을 제공한다. 선택 열로 커서를 넘기고 계산 결과를 한 행씩 읽을 수 있다.
- [Supply](../examples/supply/README.md#상품별-재고-이동-읽기)는 상품 수정과 이동 내역을 함께 저장한다. [윈도](MODELS.md#윈도와-누적-계산)로 페이지 경계를 넘어 누계와 이동평균, 이전·다음 수량과 순번을 계산한다. [Agenda](../examples/agenda/README.md#접수대에서-다음-발표-찾기)는 입장 기록 유무로 발표를 거르고 동점이 있는 목록을 중복 없이 이어 읽는다.
- [조회 측정](LOAD.md#p23-대량-조회와-메모리)에서 두 앱의 순서·행 수와 프로세스 최대 메모리를 대조했다. 대량 측정은 필요할 때만 수행한다.
- [재개 가능한 구간 복사](DATABASES.md#체크포인트로-구간-복사-재개하기)는 진행 파일과 실제 데이터의 완료 판정을 구분한다. [중단·재개 검사](RECOVERY.md#p23-구간-복사-중단과-재개)로 오래된 위치 재처리, 뒤늦은 변경 감지, 복구와 재실행을 확인했다. [검증 범위](RELEASE.md#p23-대량-조회와-이전)

### P24 쓰기와 동시성 결과

- [고유 키 조회·생성·갱신과 대상 지정 대량 삽입](MODELS.md#고유-키로-생성과-갱신-구분하기)을 구현했다. [일괄 수정·삭제](MODELS.md#행마다-다른-수정과-삭제)는 기대 버전과 조회 조건, 같은 대상에 생기는 연쇄 삭제까지 확인한다.
- [행 잠금과 재시도](DATABASES.md#행-잠금과-재시도)는 쓰기 트랜잭션과 인증된 명령에서 사용한다. PostgreSQL·MySQL은 NOWAIT와 SKIP LOCKED를 지원한다. SQLite는 트랜잭션의 쓰기 예약을 사용한다. [실제 교착과 커밋 후 처리](RELEASE.md#p24-쓰기와-동시성)를 확인했다.
- [Shop](../examples/shop/README.md#금액-재전송과-실패-처리)은 동일 주문 재전송, [Supply](../examples/supply/README.md#같은-입출고-전표를-두-번-반영하지-않기)는 버전과 전표 중복, [Agenda](../examples/agenda/README.md#초대받은-워크숍-예약하기)는 두 참가자의 동시 예약·변경과 실패 후 재시도를 다룬다.
- [목표 버전 이동](DATABASES.md#목표-버전까지-적용하거나-되돌리기)과 [명시적인 열·테이블 제거](DATABASES.md#열과-테이블을-명시적으로-제거하기)를 추가했다. 참조 해제와 제약 교체는 기존 이력 연산을 사용한다. [Books의 출판사 원문](../examples/books/README.md#대사와-원문-열-제거)은 관계를 확인한 뒤 제거한다. 제거는 비가역이다.

### P25 기존 프로젝트와 장기 유지 결과

- [기존 DB에서 초안 생성](EXISTING_DATABASES.md), 선택한 모델의 읽기 전용 구조 비교와 조회, 고정된 직접 SELECT를 지원한다. [기준점 등록](EXISTING_DATABASES.md#기존-구조를-첫-이력으로-등록하기)은 선언과 실제 설치가 일치하는 초기 모델 이력으로 한정한다.
- [사용자 정의 필드와 조회 조건](MODELS.md#사용자-정의-필드와-조회-조건)은 기존 저장 타입과 쿼리 검사를 재사용한다. [앱과 데이터 이전의 의존성](ARCHITECTURE.md#p25-기존-db와-앱-의존성)은 각각 설치 전과 이력 검증 시 확인한다.
- [이력 분기·병합](DATABASES.md#이력-분기와-순서를-보존하는-병합)은 기존 파일과 공통 조상을 보존한다. [압축 설치](DATABASES.md#빈-db에-압축-이력-적용하기)는 검증한 앞부분을 빈 DB에서 한 번에 설치한다. 이전 이력과 콜백은 유지한다.
- [Books](../examples/books/README.md#9-저자와-대출을-분리해서-추가하기)는 출판사 이전 후 저자 다대다 연결과 대출·반납을 독립적으로 추가했다. [Desk Kit](../examples/desk-kit/README.md#두-앱의-이전과-압축-설치-확인)은 Board 토론 앱과 Supply에서 게시한 공지의 버전별 읽음 확인을 제공한다. [세 DB의 실제 비교](RELEASE.md#p25-기존-프로젝트와-장기-유지)

### P26 성능과 공개 API 결과

- [조회 계측과 실행 계획](MODELS.md#sql-실행-횟수와-계획-확인하기)을 공개했다. Shop의 같은 지출 보고서에서 반복 조회와 일괄 조회를 대조했고, Books의 도서 접근 확인에서 불필요한 출판사 조회를 없앴다.
- [선택 열과 수집](MODELS.md#필요한-열을-벡터로-받기)을 Agenda와 Supply에 적용했다. [P25와 같은 대량 데이터](ORM_PERFORMANCE.md#대량-조회와-최대-메모리)에서 전체 모델, 선택 열과 스트림의 비용을 따로 확인했다.
- [독립 소비 앱](RELEASE.md#p26-성능과-공개-api)에서 기존 글과 권한을 유지하고 충돌 후 이전을 재개했다. 입력 오류와 완성 후보, 정의 이동, [처음 빌드와 수정 후 시간](ORM_PERFORMANCE.md#빌드와-편집기)을 확인했다. [안정화 대상](SUPPORT.md#p26-데이터-api-안정화-범위)을 공개했다.
- 조회 계획이 보여 준 [혼합 방향 인덱스](ORM_PERFORMANCE.md#정렬과-인덱스를-따로-바꿔-본-결과)는 엔진별 효과가 달랐다. 방향을 지정하는 모델 선언, 이력 호환성과 쓰기 비용은 후속 검토로 남긴다. 이번 측정만으로 SQLx 교체나 운영 성능 등급을 결정하지 않는다.

### 데이터 기능의 완료 기준

- Board는 글·댓글·태그·좋아요와 인기 순위, Shop은 고객·상품·월별 통계와 동시 주문, Supply는 공급업체·입출고 이력·현재 재고, Agenda는 기간별 예약과 참석자·좌석 경합을 공개 API로 처리한다. 등록한 권한을 거치며 불필요한 전체 행 복사와 관계별 반복 쿼리를 피한다.
- Books는 [P18에서 추가한 출판사 문자열](../examples/books/README.md#6-기존-책을-유지하며-출판사-추가하기) → 출판사 테이블과 선택 참조 → 중복·미상 값 처리와 연결 → 대사 후 기존 열 정리 → 저자 다대다 → 대출·반납 → 이력 압축 순으로 발전시킨다. 앱에서 데이터의 동일성 기준을 정한다. 처음부터 최신 스키마를 만드는 것만으로 이 경로를 대신할 수 없다.
- 지원하는 변경에 대해 SQLite·PostgreSQL·MySQL의 신규 설치와 실제 전환을 비교한다. 기존 키·관계·값·제약·업무 이력과 다음 삽입을 확인한다. 실패 시 적용된 작업, 재개할 지점, 복원해야 하는 경우를 구분한다. [P18의 복구 기준](RECOVERY.md#직접-확인한-중단-지점)을 유지한다.
- [설계 경계](ARCHITECTURE.md#조회와-이전의-공유-기준), 실제 앱에서 쓴 공개 예제와 변경 안내로 독립 프로젝트를 만들고 발전시킬 수 있어야 한다. Django의 내부 구현, 모든 공급자별 함수, 모든 예외 입력 조합은 종료 조건에 넣지 않는다.

### 데이터 기능 이후

이후에도 [P26의 데이터 API](SUPPORT.md#p26-데이터-api-안정화-범위)를 실제 앱에서 사용하며 필요한 기능과 회귀 수정을 함께 다룬다. 기존 인증·관리자·API·폼·파일·캐시·작업·React 경로는 계속 유지한다.

## P27부터 P34까지 풀스택 개발

[남은 앱 개발 과제](RESEARCH.md#데이터-기능-이후에-다시-볼-영역)를 실제 앱에서 자주 작성하는 코드부터 다룬다. 아래 단계의 **완료 기준**은 구현 후 확인할 사용자 동작이다. 지원을 확인한 버전과 환경은 [배포 검토](RELEASE.md)에 따로 기록한다.

| 우선순위 | 작업 순서 | 먼저 병렬로 진행할 수 있는 일 |
| --- | --- | --- |
| 입력과 저장 | [P27 입력 규칙](#p27-모델과-폼-api-입력의-일관성) → [P28 반복 입력](#p28-반복-입력과-부모자식-함께-저장하기) | Shop의 주문과 Agenda의 발표 등록에서 정상 요청·실패 응답을 비교하고 폼과 API의 중복을 각각 줄인다. |
| 관리자와 계정 | [P29 HTML 관리자](#p29-html-관리자의-확장) · [P30 가입과 프로필](#p30-가입-프로필과-권한) | P27의 필드 규칙이 정해지면 관리자 목록과 프로필을 나눠 개발한다. 여러 행을 저장하는 관리 화면은 P28과 합친다. |
| 외부 요청과 클라이언트 | [P31 HTTP](#p31-http-확장과-외부-입력) · [P32 타입스크립트](#p32-선택형-프런트엔드와-타입스크립트) | P27의 명세로 클라이언트 생성을 시작할 수 있다. 새 공개 요청은 해당 경로의 인증·오류·재전송 의미가 정해진 뒤 연결한다. |
| 개발과 전달 | [P33 CLI](#p33-cli와-개발-환경) → [P34 통합 검증](#p34-통합-검증과-릴리스-판단) | 새 앱 시작점과 로컬 개발 도구는 앞 단계와 병행한다. 실제 후보 소스가 정해지면 독립 설치와 기존 앱 전환을 비교한다. |

[병렬 개발](DELIVERY.md#ai와-병렬로-개발할-때)에서는 먼저 호출 예, 요청·응답 예와 실패 시 남을 상태를 정한다. 공용 타입·의존성·공개 이름은 담당자를 한 명으로 두고, 앱별 적용과 문서 예제는 동시에 작업한다. 독립 변경은 [기능별 PR](DELIVERY.md#브랜치와-풀-리퀘스트)로 함께 열고, 의존 변경은 검토한 공용 동작 위에서 확인한다. [가벼운 CI](DELIVERY.md#4-pr의-가벼운-ci)는 바뀐 동작에 가까운 검사부터 선택한다. 단계별 완료 기준을 모든 PR에서 반복하지 않는다. 통합 시 같은 실행 파일을 공유하고 실물 DB·브라우저·외부 서비스는 해당 차이를 확인할 때만 추가한다.

### P27 모델과 폼, API 입력의 일관성

[기존 폼](MODELS.md#모델-필드를-폼과-직접-만든-api에서-재사용하기)은 모델의 생성·수정 입력을 선택할 수 있다. [직접 작성한 JSON 경로](WEB.md#직접-작성한-json-경로의-계약)도 요청과 성공 응답을 검사한다. 앱마다 다시 작성하던 전송 규칙과 스키마 생성 코드를 줄인다.

- 모델의 쓰기 가능 필드에서 길이·최솟값·선택 여부와 소수 정밀도를 가져오고 폼에서 업무에 맞게 좁힌다. 서버가 정하는 값, 비공개 필드와 읽기 전용 관계를 입력으로 자동 추가하지 않는다. HTML과 JSON은 같은 폼 검사를 한 번 거치며 누락·빈 값·명시적 NULL의 차이를 보존한다.
- 여러 모델에 걸친 요청과 계산 결과에는 앱이 정한 전송용 구조체(DTO)를 사용한다. 선택 기능 `dto`의 `dto::request`와 `dto::response`로 역직렬화와 직렬화 방향에 맞는 명세를 만든다. 키·정수·날짜·금액의 형식은 모델과 DTO에서 재사용하고 실제 타입의 값 범위를 검사한다. 자동 CRUD, `FormView`와 직접 작성한 경로에서 같은 의미의 값을 일관되게 표현하되 기존 수동 스키마도 유지한다.
- [Shop 주문](../examples/shop/src/orders.rs)의 상품 키·수량·금액은 문자열로, [Agenda 발표](../examples/agenda/src/talks.rs)의 정원은 숫자로, 요금은 고정 소수점 문자열로 유지한다. 잘못된 배열 항목은 행과 필드 위치를 표시하고 거부한 값이나 비밀값을 되돌려 주지 않는다. 형식 검사와 앱의 재고·접수 권한 판정은 구분한다.

**합류와 완료 기준** · 폼의 변환 규칙, DTO와 OpenAPI 생성, 입력 오류 경로를 나눠 개발한다. Shop의 일반 주문과 이미지 포함 주문, Agenda의 발표 등록과 입장에서 실제 요청·응답과 명세를 대조한다. 경계값과 알 수 없는 입력의 오류 경로를 확인하고 거부된 요청이 주문·재고·입장 상태를 바꾸지 않아야 한다. HTML과 API의 권한, 유효한 기존 요청과 저장 이력도 유지한다.

**적용 결과** · [Agenda 발표 폼](../examples/agenda/src/talks.rs)과 [Shop 주문 명세](../examples/shop/src/orders.rs)는 각각 모델 필드와 [방향을 구분한 DTO](API.md#전송-구조체에서-요청과-응답-만들기)를 사용한다. [실제 앱의 전환과 3개 DB 검사](RELEASE.md#p27-모델-폼과-api)에서 기존 데이터, 권한, 영수증 재전송과 입력 오류 위치를 대조했다. [선택형 클라이언트](../examples/react/README.md)의 기존 작업도 새 숫자 키와 문자열 규칙을 해석한다.

### P28 반복 입력과 부모·자식 함께 저장하기

[반복 단일 값](MODELS.md#선택지와-반복-입력-사용자-위젯)과 [관리자 인라인 편집](WEB.md#부모와-자식-함께-편집하기)은 이미 지원한다. P27에서 정한 필드 규칙을 여러 행에 적용하는 폼셋(FormSet)을 일반 HTML 폼과 API에서도 사용한다.

- Shop의 상품·수량처럼 저장 전 검증만 필요한 여러 행부터 다룬다. HTML의 행 번호와 JSON 배열 위치를 같은 오류 경로에 연결한다. 완전히 비운 새 행, 일부만 채운 행, 중복 항목, 전체 행을 대상으로 하는 검사를 구분한다. 주문 수량을 합치는 기준은 앱이 정한다.
- Agenda의 행사와 발표 신청처럼 관계가 정해진 부모와 한 단계의 자식에는 생성·수정·삭제 허용 여부를 선언한다. 기존 행은 키와 버전으로 식별하고 부모와 조직은 서버에서 확인한다. 빠뜨린 기존 행을 지우지 않고 명시적인 삭제 요청만 검사한다. 읽기용 중첩 표현으로 쓰기를 허용하지 않는다.
- 부모와 자식마다 접근·필드 권한과 버전을 확인하고 함께 저장하는 범위의 변경과 필수 감사를 같은 트랜잭션에 둔다. 행 수 제한은 사용 사례와 요청 예산에 따라 선택한다.

**합류와 완료 기준** · 행별 입력과 오류 표시, 관계 검증과 저장, 두 앱의 제출 사례를 병렬로 준비한다. 중간 행 오류·다른 부모의 키·오래된 버전을 제출하면 허용된 입력과 행 위치가 유지되고 일부 변경이나 감사만 남지 않아야 한다. 정상 재제출 후 저장값과 이력을 비교한다.

**적용 결과** · [Shop](../examples/shop/src/routes/checkout.rs)의 HTML·JSON·이미지 주문은 같은 [폼셋](MODELS.md#여러-행을-받는-formset)으로 검사한다. [Agenda](../examples/agenda/src/lib.rs)는 [자식 쓰기](WEB.md#일반-폼과-api의-자식-저장)를 명시해 편집 화면과 API에서 행사와 발표 신청을 한 번에 저장한다. [보존과 복구 검사](RELEASE.md#p28-반복-입력과-자식-저장)에서 재전송, 거절과 올바른 재제출을 대조했다.

### P29 HTML 관리자의 확장

[관리 홈과 모델별 화면](WEB.md#여러-모델을-묶는-관리-홈), 목록 수정, 일괄 작업과 변경 이력이 있다. 기본은 서버가 제공하는 HTML이다. Django 관리자처럼 기본 화면에서 필요한 부분만 바꿀 수 있게 한다.

- [Supply 재고](../examples/supply/README.md#여러-직원에게-다른-역할-맡기기)에서 계산 열, 조건별 검색과 필터, 직원별 메뉴·폼·읽기 전용 필드를 조합한다. 공개 상품 API와 직원 전용 화면의 허용 목록을 따로 유지한다.
- [Agenda 발표 검토](../examples/agenda/README.md#발표-신청-검토하기)에 P28의 행별 오류와 저장 규칙을 연결한다. 사용자 정의 화면에서 목록·관계 선택기·이력 링크를 재사용하고, 기본 템플릿의 공통 레코드·링크와 번역 규칙을 정리한다. 기존 화면을 바꿀 때는 전환 예를 제공한다.

**합류와 완료 기준** · 목록과 검색, 입력과 인라인, 템플릿과 메뉴를 나눠 진행한다. 같은 직원의 목록·내려받기·상세·직접 제출에서 허용 범위가 일치해야 한다. 일괄 작업의 개별 성공·실패와 한 번에 저장하는 편집의 롤백을 구분한다. 실제 변경자·시각·작업과 허용된 변경 항목을 확인하고 계산 열이나 관계를 표시할 때 행 수만큼 조회가 늘지 않는지 살핀다.

**적용 결과** · Supply에서 재고 부족량을 계산하고 운영자 검색과 메뉴를 추가했다. Agenda는 [공통 관리 목록](WEB.md#기존-목록으로-별도-관리-화면-만들기) 위에 발표 심사 화면을 두었다. [실행 결과](RELEASE.md#p29-관리자-화면과-권한)에서 직원별 직접 요청과 작업의 실패 범위, 계산 열과 관계의 조회 횟수를 확인했다.

### P30 가입, 프로필과 권한

현재 [계정과 가입](API.md#2-회원가입), [소셜 계정 연결](SECURITY.md#신규-가입과-같은-이메일의-계정-연결), 다중 인증과 복구, [직원별 CRUD](API.md#직원-전용-crud로-시작하기)를 지원한다. [Agenda의 프로필](../examples/agenda/README.md#내-프로필)은 가입 후 처음 작성할 때 생성한다.

- 앱이 P27의 폼으로 추가 가입 정보를 선택하고 계정 생성 시점에 프로필을 함께 저장하거나 나중에 입력받도록 한다. 사용자명 가입, 이메일 확인 후 생성, 소셜 신규 가입과 기존 계정 연결을 구별한다. 재시도해도 기존 프로필이나 권한을 덮어쓰지 않는다.
- 직원은 기본 조회·추가·수정·삭제와 변경 이력부터 사용한다. P29의 관리자와 API에서 같은 작업을 쓸 때 재사용할 수 있는 권한 예를 제공한다. 개별 권한, 그룹, 행별 판정의 결합과 회수 시점을 명확히 한다. 승인 절차·부서 계층·업무별 직책은 앱이 정한다.

**합류와 완료 기준** · 가입·연결과 프로필 저장, Supply의 직원 권한과 감사, 기존 계정 전환을 나눠 진행한다. 신규·기존 사용자의 프로필 생성 실패와 재개, 같은 이메일 본인 확인, 마지막 로그인 수단의 보호와 복구를 해당 흐름에서 확인한다. 권한을 회수하면 이전 화면에서 뒤늦게 제출한 변경도 거부해야 한다.

**적용 결과** · [가입 프로필](API.md#신규-가입과-프로필을-함께-저장하기)을 선택한 앱에서는 계정과 프로필이 함께 저장된다. 기존 사용자는 자신의 프로필을 별도로 보완한다. [저장과 재시도 검사](RELEASE.md#p30-가입과-직원-권한)에서 계정 전환과 직원 권한 변경을 확인했다.

**P30 뒤 재검토** · [Django 6.1.4와 실제 입력·조회 비교](RESEARCH.md#p30-이후-django와-공개-api-재검토)에 따라 일반 리소스와 관리자 목록 선언, [첫 행 조회](API.md#등록한-리소스를-보고서에서-읽기), 모델 입력의 별칭, 빈 반복 행과 명찰 공백 규칙을 정리했다. P33에서는 앱·모듈·재시작에 더해 비대화형 이전 명령으로 기존 행의 값을 채우는 과정과 명령별 도움말을 확인했다.

### P31 HTTP 확장과 외부 입력

현재 [미들웨어와 경로별 예산](WEB.md#앱-미들웨어와-경로별-예산)은 요청 진입·응답 상태 관찰·본문 한도·기한을 지원한다. `public()`은 읽기에 사용한다. 외부 요청은 브라우저와 서버 간 호출로 구분해 필요한 경로에만 선택한다.

- 요청별 상태와 응답 헤더를 다루는 확장을 설계한다. 처리 순서, 조기 종료, 오류·취소 시 정리와 요청 ID 연결을 정한다. 인증·권한·본문 소비가 여러 번 일어나지 않게 한다.
- Agenda의 비회원 문의는 로그인 없이 제출하되 출처·CSRF 확인, 입력 제한, 유효 기간과 중복 처리 규칙을 명시한다. Shop의 주문 후속 알림은 별도 웹훅에서 공급자의 원문 검증과 이벤트 식별자, 재전송과 수신 확인 시점을 정한다. 기존 세션과 API 토큰 경로의 조건은 그대로 둔다.

**합류와 완료 기준** · 요청 수명, 문의 폼, 웹훅과 비동기 후속 작업을 분리한다. 성공·거절·시간 초과의 상태와 헤더를 확인한다. 검증하지 못한 알림은 업무에 반영하지 않고, 같은 알림을 다시 받아도 한 번만 반영한다. [외부 전달 결과를 모를 때의 복구](TASKS.md#운영자-복구)와 재시도를 구분한다.

**적용 결과** · [요청 데이터와 응답 헤더](WEB.md#요청-상태와-응답-헤더), [비회원 폼과 웹훅](SECURITY.md#비회원-양식과-서버-알림)을 추가했다. [실행 결과](RELEASE.md#p31-요청과-외부-입력)에서 만료·중복·종료와 작업 재개를 구분했다.

### P32 선택형 프런트엔드와 타입스크립트

[Board와 Supply의 React 예제](../examples/react/README.md)는 선택한 OpenAPI 작업에서 자바스크립트 클라이언트를 생성한다. HTML 기본 앱과 API 전용 앱은 계속 독립적으로 실행한다.

- P27의 입력·출력 구분, P28의 배열 오류와 P31의 경로별 인증을 타입스크립트(TypeScript) 클라이언트에 반영한다. 키·금액의 문자열, 선택 항목과 NULL, 페이지·충돌·오류 타입을 보존한다. 지원하지 않는 스키마는 생성 전에 위치와 이유를 알리고 기존 정상 파일을 지킨다.
- 프런트엔드와 독립된 호출 코드 위에 선택적인 React 연동을 둔다. Board의 초안 수정·버전 충돌, Supply의 공개 카탈로그, Shop의 주문 오류를 실제 소비 사례로 쓴다. 개발 중 별도 Vite 서버와 단일 접속 주소, 배포 시 정적 자산 제공을 구분한다. 단일 프로세스 HMR, Node.js 없는 빌드와 SSR은 앱 요구·도구 지원·운영 비용을 검토한 뒤 지원 범위를 결정한다.

**합류와 완료 기준** · 명세 해석과 타입 생성, React 화면, 개발 서버 연동을 분리한다. 같은 명세의 재생성, 생성물의 타입 검사와 해당 화면의 실제 요청을 대조한다. 쿠키·CSRF와 충돌 후 다시 읽기가 유지되고, React를 선택하지 않은 앱은 프런트엔드 도구 없이 실행돼야 한다.

**적용 결과** · [생성기와 타입 검사](../examples/react/README.md#타입스크립트와-비회원-문의)를 네 앱에 적용했다. React를 선택한 세 화면의 실행 방식과 [개발·배포 구성](WEB.md#프런트엔드-개발과-배포)을 구분했다. [브라우저 실행 결과](RELEASE.md#p32-브라우저-클라이언트)에서 충돌·오류·재전송과 컴포넌트 교체를 확인했다.

### P33 CLI와 개발 환경

현재 [기본 앱](API.md#1-기본-앱)은 `nuages new`로 Board를 만들고 선언 확인, 명세 출력, 이전과 관리 명령을 사용한다. [독립 앱의 편집·빌드 비용](ORM_PERFORMANCE.md#빌드와-편집기)을 기준으로 첫 실행부터 반복 수정까지 점검한다.

- 최소 HTML 앱과 API 전용 시작점, 재사용 모듈 추가와 등록 안내를 제공한다. [Desk Kit](../examples/desk-kit/README.md)처럼 두 앱에서 같은 모듈을 쓰고 기존 사용자 코드와 이력을 덮어쓰지 않도록 한다.
- 명령별 도움말, 잘못된 필드와 등록 위치 진단, 임시 테스트 DB·사용자 준비와 쿼리 관측을 연결한다. 서버 자동 재시작 시 컴파일 실패와 복구, 종료 신호, 포트 반환과 작업 중복을 다룬다. P32를 선택한 앱에서는 Rust 서버 재시작과 프런트엔드 코드 갱신을 구분한다.

**합류와 완료 기준** · 프로젝트 생성, 개발 서버, IDE·테스트 경험을 병렬로 검토한다. 새 작업 공간에서 설치 → 모델 추가 → 이전 → HTML 또는 JSON 요청 → 수정 후 재실행을 확인한다. 잘못된 입력이나 중단 후에도 기존 파일을 보존한다. 첫 빌드와 앱만 수정한 빌드의 시간, 디스크와 재컴파일 범위를 구분한다.

**적용 결과** · 기본 Board 외에 개인 메모의 HTML·API 템플릿과 [재사용 모듈](API.md#재사용-모듈을-두-앱에-추가하기), [개발 서버와 명령별 도움말](LOCAL_DEVELOPMENT.md#서버-자동-재시작과-오류-확인), [기존 행 채우기](DATABASES.md#기존-행을-명령에서-채우기)를 제공한다. [실제 빌드와 재시작 결과](RELEASE.md#p33-프로젝트-생성과-개발-서버)에 앱 소스와 외부 의존성의 비용을 구분했다.

### P34 통합 검증과 릴리스 판단

[소스 묶음과 Git 설치](PACKAGING.md), [호환성 기준](SUPPORT.md)과 [복구 훈련](RECOVERY.md)을 실제 배포 후보로 대조한다. 후보별 기능·환경과 지원할 조합을 먼저 정한다.

- 독립 앱의 빈 설치와 기존 앱 전환을 나눈다. Books의 데이터 이전과 이력 압축, Agenda의 계정·예약·첨부·발송, Shop의 주문 재전송과 재고를 필요한 환경에서 확인한다. 기존 키·권한·감사와 장애 후 재개·복귀 시점을 대조한다.
- 배포 구성에서 정상 종료, 요청·작업 관측, 큐 재시도, 캐시 무효화, 파일 교체와 복구를 확인한다. 로컬 알림과 비동기 작업의 명령·진행 상태·복구 방법을 구별한다. 실제 SMTP·외부 저장소, OS·DB 버전, 성능과 부하 수치는 확인한 환경과 남은 위험을 함께 기록한다.
- 최소 Rust 버전, 의존성·라이선스, 보안 제보, 이전 안내와 유지보수 책임을 검토한다. [레지스트리 발행에 남은 결정](RELEASE.md#발행하기-전에-남은-결정)을 별도로 다룬다.

**합류와 완료 기준** · 패키지와 설치, 데이터와 서비스 복구, 지원 정책과 공개 문서를 병렬로 준비한다. 같은 후보에서 확인한 동작, 알려진 제한과 보류 사유를 구분해 배포 가능 범위를 제시한다. 후보 검토가 끝나도 공개 발행·운영 배포·장기 지원은 각각 별도 결정이다.

**적용 결과** · [후보 e9dac033623a](https://github.com/progresshans/nuages/tree/e9dac033623a3eda3a1730922f15593c3e2294b9)로 세 앱과 공용 모듈을 독립 생성했다. 수리 접수 서비스의 실제 HTTP 요청과 권한, 잠금 실패와 재개, 이전 버전 복귀를 확인했다. [Agenda 전환과 발송 대조](RECOVERY.md#p34-agenda-후보-전환과-복원), [세 DB의 부하](LOAD.md#p34-동시-요청과-보고서), [최소 Rust와 외부 서비스 범위](RELEASE.md#p34-독립-설치와-운영-복구)를 구분했다. 직접 만든 앱에서 재현된 문제와 [Django 대비 남은 차이](RESEARCH.md#실제-앱에서-반복되는-작업과-남은-차이)를 다음 개선의 근거로 사용한다.

## P35부터 P42까지 첫 배포 후보 개발

기준은 [P34의 독립 앱과 세 DB 비교](RESEARCH.md#p34-이후-독립-서비스-비교)다. 새 서비스에서 재고 규칙을 한 번 작성하고 기존 DB의 일부를 읽어 들인 뒤, 서비스 버전이 바뀌어도 공개 API·권한·원본 데이터를 유지한다. [제품 결정](DECISIONS.md#p35부터-p42까지-선택한-범위)과 [개발 분담](DELIVERY.md#p35부터-p42까지-합류-순서)을 함께 본다. 아래는 각 단계에서 확인할 개발 목표다. 결과는 [P35~P39 소비 앱과 데이터](RELEASE.md#p35부터-p39까지-소비-앱과-기존-데이터), [P40~P41 관리자와 운영](RELEASE.md#p40-관리자와-p41-운영-진단), [P42 설치와 복원](RELEASE.md#p42-첫-배포-후보-검증)으로 나눴다.

### P35 권한이 있는 조회와 통계

- Supply의 재고 목록·주문 준비 화면·관리자에서 같은 조건을 사용한다. 저장 전용 모델에 읽기 API를 붙였을 때 기존 보고서를 권한이 적용된 조회로 옮길 수 있게 한다. 요청 안과 기존 트랜잭션 모두에서 등록한 리소스에 접근한다. 반복하는 문자열 이름은 타입으로 묶을 수 있게 한다.
- 허용된 열의 선택·그룹·집계 결과를 타입으로 받는다. 노출하지 않은 열을 조건·집계·정렬로 추론할 수 없게 한다. SQL로 표현할 수 없는 행별 판단은 명시적으로 처리한다. 직접 저장 접근을 열지 않는다.
- 비공개 한 건과 수량이 0인 한 건을 포함한 여섯 상품에서 두 그룹 각각 2건, 합계 5와 11을 얻는다. 단순 범위의 그룹은 SQL 1회다. 기존 보고서, 읽기 API, 직원·조직별 제한과 빈 결과를 대조한다.

### P36 모델 필드와 입력의 수명

- 품번을 대표 사례로 사용한다. HTML과 JSON, 관리자, 직접 저장, 타입이 있는 동등 조건이 같은 표준값을 쓴다. 원문 제약과 변환 후 제약을 구별하고 누락·명시적 NULL·빈 값·부분 수정의 차이를 유지한다.
- 잘못된 입력은 어느 필드에서 거절했는지 알리고 편집 시 원래 입력을 보존한다. 표준값을 다시 읽고 저장해도 값이 바뀌지 않게 한다. 기존 문자열 열을 업무 타입으로 감싸는 일에 불필요한 DDL을 만들지 않는다. 기존 값의 변환과 중복 해결은 별도로 계획한다.

### P37 공개 API와 클라이언트

- Board에서 읽기 리소스를 추가하거나 등록 순서를 바꿔도 기존 작업 여섯 개의 OpenAPI 식별자가 유지되는지 확인한다. 공개 이름 고정, 충돌, 기존 짧은 이름을 보존하는 이전 절차를 제공한다.
- 공백·길이·빈 값·별칭 입력에 대해 서버, 생성 클라이언트, 표준 스키마 검증기의 허용 범위를 대조한다. 표준 도구가 강제할 수 없는 변환은 확장 속성과 실행 시 검사의 차이를 설명한다.
- SQLx의 연결 타입이 앱의 기본 API로 번지지 않게 한다. 공개 오류의 변환, 내부 실행기, DB별 마이그레이션을 구분한다. 변경이 필요한 앱에는 코드 전환 예를 제공한다.

### P38 DB별 목록과 관계 비용

- MySQL에서 적은 계정과 많은 계정, 같은 두 작성자와 재분배된 작성자를 구분한다. 첫 페이지와 200페이지를 비교한다. 먼저 부모를 제한할 수 있는 경우와 관련 열·가변 권한·행 수가 결과에 영향을 주는 경우를 분리한다.
- 검색에 쓰지 않는 메모만 가리는 공지는 제목 검색에서 앞 3,980건을 앱으로 가져오지 않도록 한다. 가릴 수 있는 열을 제한할 수 없는 정책은 기존 판정을 보존한다. ID·순서·다음 페이지·숨김·빈 페이지·동점·필터와 정렬을 대조한다.
- PostgreSQL은 독립 키의 일괄 조회, MySQL은 관계 목록의 계획을 실제 앱으로 검증한다. 필요한 경로만 SQL 수·반환 행·풀 대기·메모리와 지연 분포를 측정한다. 운용 중인 트랜잭션, 세션 확인, 잠금과 기한 보장을 성능 때문에 변경하지 않는다. [드라이버 실험](ORM_PERFORMANCE.md#p34-이후-드라이버와-왕복-비교)

### P39 기존 데이터와 마이그레이션

- Books 등에서 전체 모델 관리에 앞서 필요한 열만 읽는다. 세 DB의 여섯 열 중 두 열을 매핑하고, 미지원 열·누락된 테이블·형식 불확실성을 개별적으로 진단한다. 읽기 전용 연결에 수정·삭제·DDL 권한을 자동으로 주지 않는다.
- 제약의 선언, 엔진에서 설치 가능한 형태, 실제 설치 상태를 구분한다. 다른 두 번째 이력의 체크섬 차이를 설명하고 원본을 덮어쓰지 않는다. 기존 데이터와 키, 이력 보존 및 실패 후 재개를 확인한다.
- 여러 선행 이력이 필요한 별도 배포가 생기면 이미 적용된 두 분기와 빈 DB를 같은 최종 상태로 합치는 설계를 검증한다. 단일 배포 계열에서 쓸 수 있는 현재의 순서 보존 병합은 유지한다.

### P40 관리자와 폼, 직원 계정

- HTML 관리자가 기본이다. 직원별 조회·추가·변경·삭제, 변경 이력과 관계 선택을 작은 앱 설정으로 제공한다. 화면만 바꾸기 위해 저장 로직을 복사하지 않도록 한다.
- 일반 폼, 관리자, API에서 관련 항목의 자격을 같은 조건으로 검사한다. 후보를 선택한 뒤 제출 전 상태나 권한이 바뀐 경우, 일괄 편집 중 오류가 생긴 경우의 입력 보존과 쓰기·감사 결과를 확인한다. 필요한 계정 정보는 기존 프로필과 인증 경계를 활용한다.

### P41 진단과 운영 경험

- 서로 독립적인 선언 오류를 한 번에 찾고 반복 가능한 코드, 위치와 고칠 방법을 제공한다. 사람이 읽는 출력과 기계가 읽는 출력을 구분한다. 잘못된 앱 시작은 계속 차단한다.
- DB 없는 검사, 선택한 DB의 읽기 전용 진단과 배포 설정 점검을 구분한다. 기존 오프라인 이력 검사는 DB 접속에 의존하지 않는다. 앱과 외부 모듈이 자체 검사 결과를 더할 수 있게 한다.
- 테스트 클라이언트·쿼리 관측·복원 예제를 조합해 권한이 다른 사용자와 명령 실패 후 상태를 쉽게 확인한다. 실패 시 소스 버전·빌드 출력·대상 DB를 식별하되 연결 문자열과 입력값을 노출하지 않는다.

### P42 독립 서비스와 배포 후보

- 프로젝트 외부에서 소스와 고정 리비전으로 설치하고 CLI로 앱을 만든다. 모델, 마이그레이션, 일반 화면·API·관리자와 직원 권한을 연결한다. 이전 소스의 기존 값과 키를 새 버전으로 옮기고 빈 설치와 대조한다.
- 실제 요청과 쓰기, 재시작, 이전 중단과 재개, 백업 복원, 이전 앱으로 복귀를 확인한다. DB마다 적용·재개 방식이 다른 부분과 쓰기 결과 불명을 분리한다. 사용자에게 보이는 값과 공개 경로·식별자, 권한·감사를 확인한다.
- 설치 경로, 잠금 파일·의존성, 고지·지원 버전, 확인한 환경과 미확인 범위를 [배포 검토](RELEASE.md)에 구분한다. 배포 후보가 충족하지 못한 조건은 그대로 표시한다. 패키지 이름 선점·crates.io 발행·실제 운영 배포는 수행 범위에서 제외한다.

### 후보에서 확인한 결과와 다음 결정

- **서비스 확장.** Supply에서 권한을 보존하는 보고서와 여러 키 조회, Books에서 실제 기존 DB 읽기, Agenda에서 HTML을 제외한 빌드와 동일한 관계 검사를 확인했다. 설정과 제약 진단, 직원 테스트 계정, 쿼리 횟수 검사와 자동 작업 보류를 추가했다.
- **이전과 복귀.** 독립 수리 접수 서비스가 기존 작업 ID와 응답 명세 20개를 유지했다. 세 DB에서 기존 이력 3개를 보존하고 4번 이력만 더했다. 다른 DB에 이전 백업을 복구한 뒤에도 최신 요청 6건과 감사 13건은 원본에 남았다. [이전 단계별 수치](reference/p42-orchard.csv)
- **다음 결정.** 소스 개발판으로 평가할 수 있다. 정식 계열을 결정할 때 레지스트리에서 사용할 수 있는 인증 의존성, 패키지 접근 권한·지원 기간과 운영 환경을 따로 검토한다. 임의의 분기 합류, 조건부 고유 키와 기존 DB 타입 지원 확대는 실제 사용 사례에 따라 결정한다. SQLx는 [재검토 근거](DATABASES.md#6-드라이버-교체-기준)가 생길 때까지 유지한다.

## P43부터 P50까지 앱을 유지하는 비용

기준은 [P42의 공개 소스](https://github.com/progresshans/nuages/tree/892c9547b1632dff7db654140c49a529dafab347)다. 아래 표에는 구현 결과를, 각 단계에는 판단 기준을 남겼다. 독립된 앱과 공통 API의 변경을 병렬로 진행하고, 합친 소스에서 실제 설치와 전환을 검증했다.

| 단계 | 소비 앱에서 확인한 결과 | 사용 범위 |
| --- | --- | --- |
| P43 | 같은 테스트 28개를 세 번의 빌드에서 한 번으로 묶었다. 두 번째 API 버전과 공존하는 정식 경로 이름, 추가 재시도와 총 시도 횟수를 구분했다. | [실측과 한계](LOCAL_DEVELOPMENT.md#p43-로컬-빌드-비교) · [호환성](UPGRADING.md#p42-앱을-p50으로-옮기기) |
| P44 | Shop과 Agenda에서 `FromQuery`와 `page_as`로 선택한 열과 관계를 이름으로 읽는다. | [선택 관계·다대다](MODELS.md#이름-있는-조회-결과와-관계) |
| P45 | Desk Kit과 Supply는 같은 리소스의 조회와 집계를 공유한다. 공용 모델에 호스트의 직원 정책을 지정한다. | [보고서](API.md#화면과-명령에서-같은-보고서-쓰기) · [호스트 정책](SECURITY.md#공용-모델에-호스트의-직원-정책-적용하기) |
| P46 | Books에서 기존 서버 DB의 열을 읽었다. 조건부 고유 키는 SQLite·PostgreSQL에서 DB가 보장하고 MySQL에서는 적용 전에 거절한다. | [외부 열](EXISTING_DATABASES.md#서버-db의-네이티브-열-읽기) · [제약](DATABASES.md#조건에-맞는-행의-고유-키) |
| P47 | Books와 Orchard에서 선택 열을 추가하고 이전 쓰기 경로를 확인했다. 모델 권한 이전과 삭제 전 참조 조회는 운영자가 명시적으로 실행한다. | [동시 실행](RECOVERY.md#선택-열-추가-중-이전-앱-재기동) · [권한 이전](SECURITY.md#모델-이름을-바꾼-뒤-직원-권한-옮기기) · [삭제 영향](DATABASES.md#한-행을-삭제하기-전에-참조-확인하기) |
| P48 | Shop 요청·응답을 타입으로 선언했다. 지정한 요청 헤더, 변환 후 길어지는 문자열의 편집, 기존 응답에 노출하지 않는 새 입력을 분리했다. | [타입 선언](WEB.md#요청과-응답-타입으로-json-경로-선언하기) · [입력과 저장](WEB.md#모델-문자열의-입력과-저장) |
| P49 | 임시 SQLite 테스트 앱과 직원 준비, 관리자 표시 순서·그룹·작업명, Agenda의 단계별 설정 진단을 추가했다. | [테스트](API.md#테스트-계정과-브라우저-준비) · [관리자](WEB.md#모델별-관리-작업과-표시) · [진단](OPERATIONS.md#앱-선언과-배포-설정-검사) |
| P50 | Orchard의 기존 작업 ID 24개를 유지하며 방문 일정 기능을 추가했다. 세 DB에서 실패 후 재개와 백업 복원을 확인했다. | [검증한 소스와 환경](RELEASE.md#p50-독립-앱과-배포-판단) · [이전과 복구](RECOVERY.md#p50-방문-일정-추가와-이전-시점-복원) |

### P43 개발 비용과 공개 이름

- 같은 커밋·테스트·의존성 준비 상태로 독립 빌드와 통합 실행을 비교한다. Cargo 호출 수, 실제 새로 컴파일한 대상, 테스트 이름, 시간, 장치 쓰기량과 스왑을 함께 기록한다. 서로 다른 앱 버전을 같은 출력 경로에 덮어쓰지 않는다. 무거운 컴파일은 작업자를 통틀어 조율하고 Linux 전체 검증은 후보에만 선택한다.
- 두 번째 버전을 붙여도 기존 경로의 정식 이름과 공개 작업 ID를 유지한다. 짧은 URL 별칭의 모호성, 미들웨어·CORS의 기존 이름을 확인한다. 트랜잭션의 추가 재시도와 큐의 총시도, 읽기 투영과 입력 옵션의 명칭을 구분한다. 이전 코드를 바꿀 예제를 제공한다.

### P44 관계와 이름 있는 결과

- Shop 카탈로그에 선택 관계와 다대다 관계를 함께 붙인다. 반복한 열 목록과 중첩 튜플 해체를 줄이고 관계가 없는 상품, 부모 순서, 한 페이지 경계, 같은 태그의 재사용과 조직 범위를 대조한다. 기존 조건과 타입 검사, 필요한 열만 선택하는 경로와 일괄 SQL을 유지한다.

### P45 권한을 공유하는 조회

- Desk Kit의 CLI·관리 화면과 Supply의 목록·보고서에서 같은 선언을 재사용한다. 요청별 주체와 기존 트랜잭션을 유지하고, 허용된 열의 타입과 집계·정렬을 전달한다. 가려진 필드의 타입 투영을 거절하고 동적 응답은 계속 지원한다.
- 외부 모델의 정책을 호스트에서 바꿀 때 직원 권한과 테스트 도우미도 해당 정책을 선택할 수 있게 한다. 일반 직원의 조회·추가·변경·삭제와 변경 이력은 간단하게 유지한다.

### P46 기존 PostgreSQL과 MySQL

- 기존 데이터에서 네이티브 불리언, UUID, 날짜·시각, 정확한 금액, JSON 처리를 엔진별로 확인한다. 선택한 열의 표현과 해석을 명시한다. 범위를 벗어난 금액, 시간대가 없는 값과 지원하지 않는 타입은 이유를 알린다. Books 등에서 직접 읽고 원본과 이력 보존을 대조한다.
- 조건부 고유 제약을 지원하는 엔진과 지원하지 않는 엔진을 나눈다. 같은 그룹의 활성 레코드만 유일해야 하는 사례로 충돌, 기존 중복, 변경 전 검사와 실제 DB 보장을 대조한다.

### P47 배포 중 데이터 변경

- 추가와 채우기, 전환과 제거를 구분한다. 이전 앱과 새 앱이 공존할 수 있는 경로와 쓰기를 멈춰야 하는 경계를 표시한다. 적용 전 영향, 중단 지점의 이력·재개·복구를 실제 DB에서 확인한다.
- 모델 이름 변경 시 기본 직원 권한과 직접·그룹 부여를 대조한다. 업무 권한과 과거 감사의 의미를 유지한다. 관련 객체 삭제의 영향을 먼저 볼 수 있게 하고, 정책과 감사를 거치지 않는 자동 삭제는 열지 않는다.

### P48 HTTP와 입력·응답 계약

- 일반 경로에서 요청 헤더를 쓰고, 타입이 지정된 JSON 핸들러가 계약과 반환 타입을 공유하게 한다. 기존 Form·직접 명세 경로를 보존한다. 사용자 정의 형식, 실제 응답, 명세와 클라이언트의 정수 표현을 대조한다.
- 입력 원문과 표준값의 단계를 구분해 길이가 늘어나는 변환도 저장·동등 조회·재편집할 수 있는지 검증한다. 새 열을 추가해도 기존 공개 계약이 넓어지지 않아야 한다. 기존 필드 누락과 명시적 null, 권한별 생략 규칙을 유지한다.

### P49 앱 개발과 관리 화면

- 임시 프로젝트·테스트 DB·계정·종료의 반복 코드를 줄인다. 실제 이력 검증에는 기존 프로젝트 API를 유지한다. 관리자 화면의 작업 이름과 표시 구성을 명확히 하고 사용자별 권한 변경·감사를 소비 앱에서 확인한다.
- 프로젝트 설정, CLI 진단과 기존 앱 이전 안내를 보강한다. 앱 개발자가 모델과 관계 이름을 바꿨을 때 수정할 위치를 찾고 다시 실행하는 흐름을 점검한다.

### P50 독립 설치와 공개 판단

- 저장소 밖에서 실제 패키지와 독립 잠금 파일을 사용한다. Orchard의 기존 계정·접수·감사·공개 응답을 유지하며 기능을 하나 더 추가한다. 새 설치와 이전 설치, API·화면·CLI, 권한·충돌·작업 전달·재시작·실패 후 복구를 검증한다.
- 후보 한 곳에서 Linux와 실제 DB를 확인한다. 이전에 별도로 실행한 선택 검사, 이번에 새로 실행한 환경과 미확인 공급자를 구분한다. 패키지 의존성의 출처, 지원할 버전, 업그레이드 및 보안 제보 안내를 검토해 Alpha 적합성을 판단한다. 레지스트리 발행과 운영 배포에는 별도 승인이 필요하다.

## P59부터 P66까지 공개 API와 독립 앱

[기준 소스 e5b567e2](https://github.com/progresshans/nuages/tree/e5b567e238a21264d9f4f820d6cbe4757b80c298)에서 출발한다. 개발판의 Rust 호출 문법은 단순하게 바꿀 수 있다. 이전 데이터, 약속한 HTTP 응답, 명시적 권한·감사와 복구 동작은 소비 앱에서 대조한다. 아래의 각 항목은 사용자가 얻을 결과와 검증 지점이다. 지원 환경과 통과 여부는 [배포 기록](RELEASE.md)에서 구분한다.

### 결합한 구현과 확인할 경계

| 단계 | 실제 공개 API와 소비 앱 | 남은 판단 또는 적용 조건 |
| --- | --- | --- |
| P59 | [검사 선택과 빌드 범위](DELIVERY.md#변경별-검사-고르기), [Shop 명령](../examples/shop/src/commands.rs), [화면·리소스 이전](UPGRADING.md#p59-리소스와-화면-이전) | 개발판 호출 문법을 바꾼 곳이 있다. 장치 전체 쓰기와 프로젝트별 산출물은 따로 본다. |
| P60 | [모델 진입점과 실행](MODELS.md#모델에서-조회하고-실행하기), [공통 조회](MODELS.md#자주-쓰는-조회에-이름-붙이기), [Shop 카탈로그](../examples/shop/src/catalog.rs)와 [Supply 재고](../examples/supply/src/inventory.rs) | 임의 저장 모델로 등록한 리소스를 우회하지 않는다. 조합한 조회, 명시적 명령과 중첩된 업무의 취소를 구분한다. |
| P61 | [Board의 댓글 묶음과 커서](../examples/board/examples/discussion/comments.rs), [필드별 검색](WEB.md#검색과-무관한-열만-행마다-숨기기) | 행별 콜백에서는 공개된 결과를 직접 확인한다. 공개를 보장할 수 없는 정렬 키는 커서에 담지 않는다. |
| P62~63 | [앱별 이력과 부분 적용](DATABASES.md#앱별-의존성과-기존-이력-이어-쓰기), [Books](../examples/books/tests/library/acquisitions.rs), [Supply와 공용 모듈](../examples/supply/tests/restock/movements.rs) | 배포한 번호·지문을 바꾸지 않는다. 의존성 확인이 자동 무중단 변경이나 데이터 병합까지 보장하지 않는다. |
| P64 | [Agenda의 안내와 관리자](API.md#리소스와-응답이-열을-공유할-때), [Books의 세션 설정](../examples/books/examples/preferences/app.rs), [Shop 선택형 승인 조회](../examples/react/shop-api.js) | 입력과 응답이 다른 경우에는 별도로 선택한다. 브라우저 클라이언트는 검토한 작업만 생성한다. |
| P65 | [파일 처리](FILES.md#큰-첨부를-읽고-검증하기), [독립 앱 설치](PACKAGING.md#새-프로젝트에서-시작하기), [후보의 기능 조합](DELIVERY.md#공개-api와-설치-후보) | 전체 바이트를 받는 검증기와 스트리밍을 구분한다. 패키지 설치 연습은 외부 발행과 구분한다. |
| P66 | [독립 수리 접수 앱](../dev/orchard/v0.6/orchard/README.md)에서 기존 화면·역할·승인 이력·부품 대장을 연결한다. | 실제 통과한 소스, 실행 환경, 재개·복원과 제외 항목은 [후보 검증](RELEASE.md)에 기록한다. 공개 발행과 실제 배포는 승인 대상이다. |

### P59 개발 비용과 중복 제거

- 일반 PR은 변경한 모듈의 실제 동작을 고른다. 실행 도구만 바뀌면 해당 도구를 검사한다. DB·공급자·패키지·여러 버전 빌드는 선택한 원격 후보에서만 실행한다. Mac에서는 코드 편집, 명세 대조, 필요한 오류 재현과 브라우저 확인에 집중한다.
- 같은 앱 버전의 빌드와 큰 링크를 한 담당자가 조율한다. 검증 수, 기능 조합, 장치 전체 호스트 쓰기, 스왑과 대기 시간을 구분한다. 임시 작업 트리와 이번 실행의 산출물만 정리한다.
- 읽기 전용 스키마와 게시판 레이아웃의 중복 API를 정리한다. 기존 이름만을 위한 테스트는 새 문법으로 옮기고 노출·버전 충돌·감사 조건을 보존한다. 예제의 운영 명령은 공통 등록을 사용한다.

### P60 QuerySet과 기본 실행

- 일반적인 모델 조회는 `Product::filter(...)`나 `Product::get(id)`로 시작한다. `objects()`와 DB 인자를 매번 요구하지 않는다. 모델 상수·열 묶음·클로저, 모델에 정의한 사용자 조회를 조합하고 직접 조회와 허용된 리소스 조회가 같은 조건을 공유한다.
- 명시적인 정렬은 `order_by`로 교체한다. 동점 기준은 현재 공개 API에서 하나의 튜플로 전달한다. 다중 열, NULL 순서, 기본 키 동점, DISTINCT·윈도·집계·커서와 Supply의 기존 목록 순서를 확인한다.
- 요청, CLI, 워커와 테스트의 실행 문맥을 격리한다. 단일 작업은 자동으로 완료하고 여러 작업은 `atomic`과 중첩 세이브포인트로 묶는다. 취소·실패·별도 비동기 작업에서 잘못된 연결을 사용하지 않는다. Shop의 단건 결과에 한 행짜리 페이지를 만드는 코드가 사라져야 한다.

### P61 권한을 보존하는 조회

- 접근 조건을 SQL로 표현할 수 있는 열은 검색 대상별로 해당 조건을 적용한다. 출력만 가리는 필드는 페이지 선택과 분리한다. 일반 콜백은 사용자가 볼 수 있는 행으로 먼저 페이지를 채운다. 가려진 제목과 공개된 메모를 함께 검색하는 경우를 포함한다.
- 공개 정렬 키에 한해 다음 페이지를 커서로 제공한다. 번호 직접 이동과 순차 탐색을 구분한다. 4,800행·20개씩의 200페이지에서 결과 키·다음 행 유무·SQL·수신 행과 정책 호출을 비교한다. 관계의 일괄 조회와 그룹 통계에도 같은 주체와 연결을 적용한다.

### P62 앱별 마이그레이션 의존성

- 단일 앱에서는 기존의 간단한 작성 흐름을 유지한다. 여러 앱은 앱 이름과 변경 이름으로 노드를 식별한다. 앱 내부 선행 변경, 다른 앱의 참조 대상과 명시적인 업무 의존성을 연결한다. 모델이 없는 선행 작업도 표현한다.
- 오프라인 검토에서 누락·순환·분기와 충돌 원인을 설명한다. 같은 번호를 사용해도 다른 앱이면 독립적이다. 이미 작성한 파일과 설치된 DB의 순번은 변경하지 않는다. Books와 재사용 모듈처럼 배포 순서가 다른 실제 소비자를 사용한다.

### P63 기존 DB 전환과 복구

- 적용한 변경의 집합과 실제 실행 순서를 각 DB에서 대조한다. 필요한 선행 변경만 적용하고 대상 복귀 시 영향을 받는 후속 노드를 먼저 검토한다. 운영 DB끼리 다른 데이터는 자동 병합하지 않는다. 되돌릴 수 없는 작업은 쓰기 전에 거절한다.
- 과거 순차 이력·압축 설치와 공존하고, 백필 중단 후 재개와 지문 변경 거절을 확인한다. 새 설치와 기존 데이터의 제약·계정·행을 비교한다. PostgreSQL과 MySQL의 실제 잠금·부분 적용은 원격에서 확인한다. 운영 중 인덱스·DDL은 엔진이 제공하는 보장에 맞춰 지원 범위를 명확히 한다.

### P64 입력과 출력의 공통 규칙

- 모델의 명시한 열 목록을 읽기 스키마·이름 있는 결과·관리자에서 재사용한다. 수정 가능한 필드와 표시 순서는 따로 선택한다. Form·타입 응답의 정수·금액, 누락·NULL과 오류 위치를 대조한다. 일반 입력은 앱이 허용한 경우 재표시하고 비밀번호·인증 수단과 숨긴 저장값은 다시 표시하지 않는다.
- 관리자·번역·세션과 앱 명령을 일반 CRUD에 맞춰 정리한다. Shop의 202 접수와 304 재검증을 명세·선택형 클라이언트에 연결한다. 앱이 선택하지 않은 작업은 자동 노출하지 않는다.

### P65 공개 개발판과 성능

- 선택형 파일 처리와 큰 응답에서 전체 보관을 줄인다. 중단·충돌·삭제의 기존 보상과 접근 제약은 유지한다. 읽기·업로드·재시작 비용을 분리한다.
- 공개 경로의 안정화 범위, 변경 안내, 설치 튜토리얼과 지원 책임을 확인한다. CLI·매크로·런타임의 잠금·라이선스·기능 조합을 독립 앱에서 대조한다. Git 입력을 쓴 임시 레지스트리와 공개 설치를 구분한다. 공개 발행과 운영 배포는 별도 승인에 맡긴다.

### P66 독립 앱과 출시 평가

- 승인된 범위는 평가 후보의 작성과 검증까지다. 깨끗한 독립 프로젝트에서 설치·가입·검색·편집·권한·감사·작업·정상 종료·재시작을 확인한다. Orchard의 원본, 기존 코드로 새 런타임을 쓰는 전환본, 변경한 앱을 구별한다. 별도 복원본에서 새로 쓰고 원본 보존과 외부 전달 여부를 대조한다.
- 전체 작업 공간, 배포할 기능 조합, 세 DB, 선택 공급자, 대규모 목록·대량 읽기·동시 요청·주문 크기와 네 클라이언트를 관련 후보에서 실행한다. CPU·시간·메모리·디스크·테스트 수는 각각 해석한다. 건너뛴 측정과 실제 운영에 남은 항목을 따로 공개한다.

## P51부터 P58까지 기존 앱과 출시 준비

[출발점 e698d060](https://github.com/progresshans/nuages/tree/e698d0607e82acf3fdf20bbc95579cdc251218c8)의 실행 코드는 P50의 검증 후보와 같다. [후보 검증](RELEASE.md#p58-독립-앱과-배포-판단)은 환경별 실행 근거와 남은 범위를 구분한다. 아래 표는 구현 결과이며 단계별 목표는 표 아래에 유지한다.

| 단계 | 실제 반영과 확인 | 사용할 때 참고할 점 |
| --- | --- | --- |
| P51 | [수동 원격 검사](LOCAL_DEVELOPMENT.md#후보의-linux-전체-검사)와 [같은 서버 경로 54건](LOCAL_DEVELOPMENT.md#p51-서버-db-검사의-실행-위치-비교) | Mac의 호스트 쓰기는 20.192 GB에서 0.579 GB로 줄고 완료 대기는 약 135초 늘었다. 일상 PR은 선택 검사만 한다. |
| P52 | [공통 조회와 이름 있는 결과](API.md#보이는-열을-구조체로-읽기) | Supply의 재고와 발주, Agenda와 Orchard에서 타입과 권한 범위를 재사용한다. 행마다 다른 가림은 동적 응답으로 둔다. |
| P53 | [서버 열 선택](NATIVE_STORAGE.md)과 [날짜 인덱스](ORM_PERFORMANCE.md#p58-네이티브-날짜-조회) | Books의 구입과 견적, Orchard의 금액을 검증했다. 일반 표현, MySQL 문서와 PostgreSQL UUID·JSONB의 제한을 구분한다. |
| P54 | [분기 지문](DATABASES.md#두-이력의-부모와-검토한-결과-고정하기), [배포 영향](RECOVERY.md#배포-전에-대상-db의-작업-확인), [중단 후 복사](NATIVE_STORAGE.md#운영-중인-금액을-새-표현으로-구간-복사하기) | 두 이력의 부모와 파일을 검토한다. Books는 복사·대사·필수 전환을 분리하고 Orchard는 이전 실행 파일로 다시 썼다. |
| P55 | [스키마·폼·DTO 선택](API.md#작업에-맞는-선언-고르기)과 [페이지](WEB.md#목록을-페이지-타입으로-반환하기) | Shop·Agenda·Orchard에서 공통 페이지와 앱 고유 응답을 구분한다. 네 클라이언트의 실제 명세와 생성 결과를 대조했다. |
| P56 | [직원과 그룹](UPGRADING.md#직원-자격과-그룹-권한을-구분하는-명령), [관리자 필드](WEB.md#등록수정-폼의-순서와-묶음), [세션 설정](WEB.md#브라우저별-화면-설정-저장하기) | Board의 표시 역할, Books의 화면 설정, Agenda의 필터와 Shop의 202·조건부 304를 확인했다. 임의 사업 규칙은 앱에서 선택한다. |
| P57 | [모델 접근 경로](OPERATIONS.md#모델에-리소스를-추가하기-전에)와 [구현별 검사](DELIVERY.md#p58의-pr과-원격-후보-검사-비용) | 등록과 실제 호출을 같은 정의로 판단한다. 메뉴와 템플릿 변경에도 기존 테스트 실행 파일을 사용한다. |
| P58 | [설치와 패키지](PACKAGING.md#p58-후보의-식별자), [세 DB 전환](RECOVERY.md#p58-수리비-추가와-복원-후-쓰기), [선택형 서비스](PROVIDER_TESTS.md) | 실제 배포와 공개 레지스트리 발행을 제외한 개발판 평가까지 확인했다. |

### P51 개발 장치와 원격 검사

- PR은 변경 경로만 고른다. PostgreSQL과 MySQL은 선택한 후보에서 같은 실행 파일을 사용하고 각 시나리오의 DB·계정과 TLS를 격리한다. 전체 작업 공간은 최소 Rust에서 한 번만 컴파일한다. 큰 빌드와 여러 VM을 로컬에서 겹치지 않는다.
- 같은 소스, DB 버전, 테스트 이름과 이력 범위를 고정해 로컬 실행과 원격 요청의 완료까지 비교한다. 새로운 로컬 Rust 산출물, 실제 성공 경로, 장치 쓰기, 스왑, 대기 시간과 원격 실패를 분리한다. 개발 캐시를 삭제하거나 테스트를 빼서 이득을 만들지 않는다.

### P52 공통 조회와 결과 타입

- 화면의 Objects와 트랜잭션의 ResourceQuery가 공통 조회 한 곳을 쓰게 한다. 건수, 첫 행, 존재, 중복·누락 키와 그룹 집계를 비교한다. 사용자와 조직, 상위 객체와 권한 범위를 호출자가 만든 연결 위에 유지한다.
- 직접 조회의 이름 있는 결과를 권한이 적용된 고정 열에서도 사용할 수 있게 한다. 행별 숨김 등 결과를 고정할 수 없는 경우는 동적 응답을 유지하고 허용되지 않는 타입 투영을 거절한다. 열 이름에서 Rust 타입을 얻는 간편 선언을 실제 앱에 적용한다. 모델 상수·열 묶음·클로저를 유지한다.

### P53 엔진의 네이티브 저장

- SQLx를 유지한다. 기존 날짜·시각·금액·불리언·UUID와 문서의 의미, 새 네이티브 열의 DDL 및 조회·저장·비교·집계를 함께 검토한다. 선택 선언, 실제 카탈로그와 검증 오류를 Books 등 독립 모델에서 확인한다.
- 기존 이력과 저장값은 보존한다. 표현만 바꿔 기존 정수를 날짜나 금액으로 다시 해석하지 않는다. 정밀도, UTC 해석, NULL, 범위와 인덱스 사용을 엔진별로 확인한다. 손실 없는 일반 문서와 DB가 정규화하는 JSON은 구분한다.

### P54 여러 버전과 마이그레이션

- 두 개발자의 이력과 운영에 이미 설치된 경로를 구별한다. 의존성, 충돌한 변경, 잠금·온라인 적용 가능성과 쓰기 중단 경계를 먼저 보여 준다. 이력 복사로 운영 DB를 맞추지 않는다.
- 명시적 데이터 복사와 확인, 이전 읽기·쓰기 유지, 전환과 정리를 분리한다. 중간 실패 후 재개, 새 DB와 이전 DB의 제약·행 대조와 별도 백업 복원을 포함한다. SQL과 모델 상태가 다른 임의 변경은 검증 가능한 경계에서만 채택한다.

### P55 필드와 JSON 응답

- 기본 경로는 모델과 리소스, 추가 입력은 Form, 특수 요청·응답은 타입이 있는 DTO로 설명한다. 공통 페이지의 실제 JSON, OpenAPI와 클라이언트 명세를 한 계약으로 맞춘다. 별도의 합계나 `days`처럼 기존 응답명이 다르면 그 표현을 유지한다.
- Shop·Agenda와 독립 서비스에서 입력과 공개 필드를 분리하고 오류의 위치, 생략과 NULL, 숫자 문자열, 빈 페이지, 다음 페이지와 기존 작업 ID를 확인한다. 이전 API 이름은 호환하고 새 예제는 권장 문법으로 모은다.

### P56 관리자와 일반 웹 화면

- 개인 직원 등록, 개인 CRUD와 그룹 전체 부여를 구별한다. 관리자 화면에서는 입력·표시 순서와 소속별 권한, 수정 충돌과 감사 이력을 확인한다. 기존 정책을 넘는 노출이나 업무별 승인 엔진을 추가하지 않는다.
- 일반 HTTP 경로에서 조건부 응답이나 비동기 접수 등 필요한 상태를 선언하고 실제 응답과 명세를 함께 검사한다. 화면·템플릿의 앱별 설정은 공통 인증과 응답 제약을 보존한다.

### P57 내부 책임과 호환성

- 등록, 접근 가능 여부와 진단, 실행 준비를 같은 모델 정의에서 판단한다. 리소스 추가로 직접 조회·연관 삭제 규칙이 달라지는 사례를 앱에서 진단한다. 예제만의 표시 규칙과 프레임워크 공통 권한·렌더링을 분리한다.
- 사용자가 기존 앱을 다시 컴파일할 때 바꿔야 하는 지점과 지원 버전을 정리한다. 일상 테스트에서 같은 초기화와 링크를 줄이고 실제 이력·잠금·중단 검사는 독립 환경에 남긴다.

### P58 독립 설치와 공개 판단

- 소스·고정 Git·레지스트리용 경로를 나눠 CLI와 새 앱 의존성을 확인한다. 발행 없이 만들 수 있는 패키지와 격리된 설치를 검증한다. 공개 레지스트리에 없는 입력을 해결된 것으로 표시하지 않는다.
- 기존 Orchard와 새 앱에서 조회·API·관리자·권한·잘못된 입력·감사, 기동·종료, 실제 DB의 실패와 복구를 비교한다. 네트워크 전달은 로컬 시험 환경과 외부 사업자를 구별한다. 지원할 OS·DB·기능과 보류 항목을 명시하고 공개 발행과 실서비스 배포는 별도 승인에 맡긴다.

## P0부터 P5까지 확인한 범위

P0~P5는 게시판·저장 사례와 주문 앱을 중심으로 한 초기 계획이다. [배포 검토](RELEASE.md)는 특정 환경에서 확인한 개발판의 결과를 담는다. 정식 발행·지원 범위와 운영 승인은 별도 결정이다.

| 어디서 확인할까 | 지금 확인할 수 있는 동작 |
| --- | --- |
| [사용자 흐름](../examples/board/tests/flows) | 로그인과 권한 회수, 폼과 API, 게시와 일괄 처리, 두 세션의 충돌, 실패 시 감사·알림 롤백, 복구 메일과 이미지 교체 |
| [저장 사례](../crates/nuages/src/data/tests.rs)와 [앱](../crates/nuages/tests/storage) | 작성자가 없는 Tag의 CRUD와 열 추가 후 데이터 보존, 재적용, 관계 조건과 건수 집계 |
| [상품·주문](../examples/shop/README.md) | 조직별 상품과 재고, 중복 요청과 동시 주문, 첨부·감사·알림 |
| [다른 앱](../crates/nuages/tests/custom_app.rs) | 계정 테이블·타입 표식 교체, 이름이 다른 버전 필드, 읽기 전용 표현, 요청 안의 캐시와 관계 조회 횟수 |
| [React 예제](../examples/react/README.md) | API 명세를 읽어 로그인, 글 목록과 부분 수정, 두 탭에서 충돌한 필드의 선택과 재저장 |

**P1에서 확인한 범위** · PostgreSQL 17과 MySQL 8.4의 인증서와 TLS 연결, 같은 변경 이력 적용 및 재적용, 세 엔진의 [Tag와 Board 사용자 경로](../examples/board/tests/flows/portability), [서버의 충돌·중단·이어 적용](../crates/nuages/src/data/migration/server/tests.rs)을 확인했다. 기존 P0 이력을 읽고 새 파일에는 논리 변경을 기록한다. 다른 엔진으로 이전할 기존 데이터와 운영 환경의 지원 범위는 별도 판단이다. [재현 방법](LOCAL_DEVELOPMENT.md#4-테스트와-마이그레이션)

**P2에서 확인한 범위** · [Shop](../examples/shop/README.md)의 조직 간 참조 차단, 주문 재전송, 마지막 재고 경합, 가격 스냅샷과 첨부, 감사와 알림 롤백을 SQLite·PostgreSQL·MySQL에서 확인했다. [기존 주문과 자식행을 보존하는 이름 변경과 값 채우기](../crates/nuages/src/data/migration/upgrade_tests.rs)는 명시적으로 요청한다.

**P3에서 확인한 범위** · [품목 수에 따른 실측](DELIVERY.md#shop-주문-처리-비교)으로 여러 품목을 새로 주문할 때 쿼리가 증가하는 경로를 확인했다. 조직·행 조건을 유지하면서 잠금, 재고 변경과 항목 삽입을 묶었다. 20품목에서 쿼리 이벤트가 SQLite 69 → 13, PostgreSQL 72 → 16, MySQL 114 → 18로 줄었다. SQLx를 유지한다.

**P4에서 확인한 범위** · [설치한 CLI](../crates/nuages-cli/README.md)로 기본 앱과 API 전용 앱을 각각 만들어 기동하고 가입·세션 갱신·게시를 확인했다. [P0 앱](UPGRADING.md)은 SQLite 기능을 선택한 뒤 기존 이력과 첨부를 유지했다. [다른 크레이트의 게시글 모델](../examples/board/tests/flows/reuse.rs)에는 사이트별 정책과 상세 템플릿을 연결했다.

**P5에서 확인한 범위** · [로컬 패키지와 환경별 검증](RELEASE.md), [서버 종료·인증서 교체·세 DB 복원](OPERATIONS.md), [보안 제보](../SECURITY.md)와 [의존성 검토](DEPENDENCIES.md)를 정리했다. 원격 CI나 외부 배포를 실행하지 않았다.

**이후 범위** · [P6 이후 개발 순서](#p6-이후-개발-순서)에서 각 단계의 구현 범위와 남은 작업을 구분한다. 아래 게시판 사례와 초기 단계표는 기존 기능을 바꿀 때 참고한다.

## P0. 한 게시판으로 첫 풀스택 흐름 완성

### 첫 앱에서 사용한 합류 순서

1. **앱 한 개를 공통 출발점으로 둔다.** 작은 Cargo 작업 공간에서 `nuages` 라이브러리, derive와 `nuages::prelude`를 사용하는 게시판 앱을 만든다. [사용자 코드](API.md)에서 `User`·`Article`, `board.articles`, `board.publish`, [경로와 응답](WEB.md), 오류와 권한 규칙을 골라 실제로 호출할 가장 작은 형태부터 정한다. 이 예제를 위해 또 다른 공통 명세 파일을 만들지 않는다.
2. **서로 다른 결과물을 동시에 개발한다.** 데이터 담당은 같은 모델에서 저장 상태와 쿼리를 만들고, 웹 담당은 생성·응답 타입에 맞춰 HTML 폼과 JSON을 연결한다. 인증 담당은 주체·세션·권한 예시를 준비하고 관리자 담당은 동일한 승인 명령을 호출한다. [분담표](DELIVERY.md)에 따라 파일과 공통 정의의 담당을 구분한다.
3. **가장 먼저 조회 하나를 연결한다.** 같은 SQLite DB의 실제 게시글을 HTML과 JSON으로 읽는다. 두 표현에서 ID, 공개 범위, 숨겨진 필드가 일치하는지 본다. 데이터 작업이 진행 중이면 화면과 바인딩은 예시 입력으로 먼저 만들 수 있다. 합류할 때 같은 리소스와 실제 저장 경로로 전환한다.
4. **작성과 승인으로 이어 간다.** 세션을 가진 작성자의 폼 제출, 직접 작성한 JSON 뷰, 관리자의 승인이 같은 정책과 저장 명령을 통과하도록 한다. 연결이 깨지면 영향을 받은 부분부터 바로 고친다. 다른 담당은 무관한 작업을 계속할 수 있다.

### 첫 데모에서 사용자가 확인할 결과

| 사용자 행동 | 함께 작동하는 기능 | 확인할 결과 |
| --- | --- | --- |
| `nuages new board`로 프로젝트를 만들고 게시판 모델을 등록한 뒤 초기 스키마를 적용한다. | 최소 CLI, 모델, 변경 이력, SQLite, 앱 시작 | 빈 DB에서 계정·글·감사 테이블이 만들어진다. 재적용해도 중복 생성하지 않는다. |
| A가 가입하고 로그인한다. | 입력 스키마, 비밀번호 확인, 세션, CSRF | 잘못된 확인값은 폼에 오류로 표시한다. 성공하면 로그인한 A로 글을 쓸 수 있다. |
| A가 HTML 폼으로 초안을 저장한다. | 라우팅, 폼, ORM, 정책, 감사 | 303 이동 뒤 같은 글을 `/api/mine/`에서 확인한다. 작성자는 서버가 정하며 검토 메모는 응답에 없다. |
| 다른 계정 B가 초안을 조회한다. | JSON 목록·상세, 행 범위와 직접 작성한 뷰 | 목록에서 보이지 않고 상세는 404다. A가 금지 필드를 섞어 보내도 허용 필드까지 함께 저장되지 않는다. |
| 직원 E가 관리자에서 승인한다. | 직원 자격과 게시 권한, 버전 조건, 트랜잭션, 성공 감사 | 승인 이벤트가 한 건 생기고 공개 목록과 상세 화면에 같은 글이 보인다. 오래된 폼은 승인 결과를 덮어쓰지 못한다. |
| 프로젝트를 다시 시작한다. | 설정·DB 연결 수명, 재조회, API 명세 | 기존 데이터와 버전이 유지되고 HTML·JSON에서 다시 읽을 수 있다. 대표 API와 OpenAPI의 형태가 맞는다. |

E는 로컬 관리 명령이나 격리된 테스트 준비 코드로 만든다. 가입 요청에서 직원 자격을 받지 않는다. 첫 데모는 생성한 사용자 앱과 실제 HTTP 요청 처리와 SQLite 저장 경로를 사용한다. 테스트 클라이언트는 앱의 라우터를 그대로 호출할 수 있다. 이 통합 시나리오를 매 편집마다 브라우저·DB·운영체제별로 반복하지 않는다.

### 함께 진행하는 데이터 보존 사례

`Tag`에는 작성자·조직·버전이 없다. 별칭으로 가져온 매크로, 잘못된 필드 선언의 진단 위치, `Key<Tag>`와 다른 모델 키의 구분을 이 사례에서 확인한다.

- **v1** · 모델의 저장 상태와 테이블 생성 이력을 만들고 SQLite에 적용한다. 같은 ORM으로 키 회수, 이름 중복, 조회·수정·삭제를 확인하고 기존 행 하나를 남긴다.
- **v2** · NULL을 허용하는 `slug`를 추가한다. 보관한 v1과 비교해 적용한 뒤 기존 ID·이름과 초기 NULL을 확인한다. 새 ORM으로 값을 저장하고 다시 읽는다. 같은 이력을 재실행해도 중복 적용되지 않으며 표시 문구만 바꿔서는 DDL이 생기지 않는다.

이 사례로 P0의 저장·변경 동작을 확인한다. 첫 풀스택 데모와 같은 기간에 진행하며 한쪽이 다른 쪽의 착수 조건이 되지 않는다. [ORM과 마이그레이션](DATABASES.md)

### 함께 구현한 초기 사례

아래는 P0에서 연결한 대표 사례와 이후의 확장 범위다. 외부 메일·스토리지·큐 서비스가 없어도 기본 앱을 실행할 수 있다.

| 사용처 | 초기 결과 | 이후 확장과 남은 일 |
| --- | --- | --- |
| 게시글 검색과 관리 | 작성자 관계 조회, 검색·필터, 초안 수 집계, 관계 존재 조건, 개별 편집과 선택한 초안의 일괄 승인 | 고급 윈도 함수, 임의의 다중 관계 인라인 편집 |
| 계정과 메일 | 로컬 메일함에서 비밀번호 재설정 링크 확인, 일회 사용과 세션 폐기 | P11 소셜 가입·기존 계정 연결·로그인 수단·계정 복구 키와 직원 MFA 구현. P13에서 SMTP 발송 추가. |
| API와 별도 화면 | 명세를 읽는 작은 React 예제에서 로그인·목록·수정·충돌을 확인. 화면 없는 서버 구성도 실행 | P13에서 Board 호출 코드 생성. 전용 어댑터·SDK 배포·SSR·HMR은 수요에 따라 결정 |
| 사진과 파일 | [대표 이미지 한 장](FILES.md)을 올리고 권한이 있는 사용자가 축소본을 본다. 교체·실패·삭제 후 상태를 확인한다. | P13에서 일반 첨부용 S3 연동. 대표 이미지 추가 포맷과 대용량 전송 재개는 후속 범위 |
| 승인 후 작업 | 커밋한 승인 이벤트로 로컬 알림 생성, 일시 실패 후 재시도와 중복 소비 방지 | P13에서 DB 워커·일일 일정·메일 전송 구현 |
| 캐시와 번역 | 한 요청의 중복 조회를 줄이고 승인 직후 이전 결과를 재사용하지 않는다. 한국어·영어에서 같은 오류 코드를 확인한다. | P13에서 DB의 그룹별 세대 관리, 공유 캐시와 ICU 기반 표시 구현 |
| 개발·운영 | 실제 라우터용 테스트 클라이언트, 로그·요청 ID·종료, 목록의 쿼리 수와 빌드 시간 관찰 | 대규모 부하 시험, 외부 관측 시스템과 IDE 플러그인 |

**진행을 판단하는 단위는 실제 사용자 동작이다.** 첫 데모가 끝나면 해당 흐름만 동작한다고 기록한다. P0의 전체 범위를 완료했다고 말하려면 첫 데모, 데이터 보존, 위 초기 사례가 각자 실제로 동작해야 한다. 한 기능의 PR에 다른 초기 기능의 완료를 요구하지 않는다. 이후 단계의 작업도 필요한 입력이 생기면 먼저 시작할 수 있다.

## 초기 구현 단계

| 단계 | 사용자 결과 | 먼저 발견하려는 문제 |
| --- | --- | --- |
| P0 · 풀스택 게시판 | 첫 데모와 선택 기능을 연결하고 Tag 변경을 통과 | 화면·API별 정책 차이, 데이터 손실, 게시판 전용 모델 제약 |
| P1 · DB 이식성 | 같은 앱의 PostgreSQL·MySQL 첫 TLS 연결, 세 DB의 설치·변경·재개와 공통 저장 동작 | 엔진별 비교·FK·키 발급 이력, 작업 충돌과 중단 뒤 재적용 |
| P2 · 상품과 주문 | 조직·상품·주문·재고·금액과 첨부를 한 업무로 처리 | 다른 조직 참조, 중복 주문, 부분 커밋, 관계 집계 오류 |
| P3 · 심화와 최적화 | 두 앱에서 불편하거나 느린 경로에 필요한 고급 쿼리·작업·저장소를 추가 | 추측에 의한 기능 확대, 처리량 개선 과정에서의 오류·자원 비용 증가 |
| P4 · 안정 API 후보 | 기본 앱과 API 전용 앱의 설치, 사용자 정의 화면·직접 만든 뷰, 업그레이드와 문서 확인 | 공개 타입·DB 이력·HTTP·템플릿·패키지 호환성 파손 |
| P5 · 배포 검토 | 지원 범위, 복구 절차, 보안과 성능 근거가 있는 후보 | 설치 실패·권한 회수·종료·장애 복구. 실제 발행은 별도 결정 |

초기 단계에서도 서버 DB 실험과 두 번째 모델이 API 결정에 영향을 주면 먼저 확인하도록 했다. PR 수, 담당 수, 승인 절차는 단계 수와 독립적이다.

## 영역별 개발 시점

| 영역 | P5에서 쓸 수 있는 범위 | 이후 단계와 범위 |
| --- | --- | --- |
| ORM | 정수 키, CRUD, 동등·IN·부분 검색, FK, 건수·관계 존재, 묶음 처리 | P7 타입과 키, P9 관계·집계·표현식 |
| 마이그레이션 | 설치, nullable 열, 일부 텍스트 변경, 중단 복구 | P8 기존 열·제약·데이터 전환과 역적용 |
| 인증 | 사용자명, 그룹, 서버 세션, 로컬 복구 | P11 이메일·조직·토큰, UUID 전환, 직원 인증과 복구, GitHub·Google·Microsoft 가입·연결과 복구 구현 |
| 관리자 | 단일 검색 열·불리언 필터, 편집과 한 가지 전이 | P6 입력 보존과 P12 복수 작업·관계·이력·목록 편집·전용 화면 구현 |
| API | 모델 기반 JSON, 세션, OpenAPI와 인증된 서비스 | P6 공개 주소, P10 입력·직접 뷰·버전과 P11 작업별 API 토큰 구현 |
| 프런트엔드 | HTML, 기본 CSS와 선택형 React 예제 | P10 폼·자산 구현. P13 번역과 Board 클라이언트 생성 구현 |
| 비동기 | 커밋된 DB 알림 소비·재시도와 개발용 복구 메일함 | P13 작업·일정·메일·캐시 구현 |
| 파일 | JPEG·PNG 대표 이미지와 로컬 저장 | P13 문서·다중 첨부와 저장소 선택 구현 |
| 운영 | 상태 확인, 요청 지표와 종료·복원 기록 | P9 작업 취소, P14 관측·종료 기한·복원 훈련 |
| 성능 | 특정 주문의 쿼리 수와 지연 중앙값 | P9 관계 조회 비용, P14 Agenda 동시 부하와 병목 검토 |
| 오픈소스 | 소스 공개, 이중 라이선스, 제보 안내와 의존성 검토 | P14 비공개 제보·의존성 목록·개발판 지원 정책. 실제 발행은 별도 판단 |
| 개발 경험 | CLI·선언 검사·테스트 클라이언트 | P10 스키마 초안 구현. P14 설치·오류 진단·문서 기반 재사용 |

## 기능을 넓힐 때 다시 볼 위험

아래는 변경에 따라 골라 쓰는 예다. 위의 첫 데모를 재실행해도 발견하기 어려운 결함에 집중한다.

### 게시판

- 가입 실패 뒤 계정이나 성공 감사가 남지 않는가. 로그인과 권한 상승 뒤 이전 세션이 더 강한 권한으로 재사용되지 않는가.
- 작성자의 초안이 타인 목록·검색·페이지·집계에 섞이지 않는가. 기본 목록과 달리 카드 목록은 자기 초안도 노출하지 않는가.
- 허용 필드와 금지 필드를 함께 보낸 요청은 전부 거부되는가. 자동 경로와 직접 만든 수정 뷰의 결과가 같은가.
- 같은 버전에서 시작한 두 요청 중 하나만 저장되는가. [승인 경합](API.md)과 [이미지 교체 실패](FILES.md)는 각각 해당 동작을 바꿀 때 확인한다.
- 감사 저장을 실패시킨 뒤 글·버전·성공 이벤트를 다시 읽으면 변경 전과 같은가. 실패한 승인의 알림이 발송되지 않는가.
- API 접두사와 화면 경로를 바꿔도 입력 형식·폼 제출·관리자 메뉴·역방향 URL이 맞는가. 새 열을 추가해도 기존 공개 응답과 편집 가능한 필드가 유지되는가.

### 상품·주문

| 실제 업무 | 최소 모델과 불변 조건 |
| --- | --- |
| 상품 태그·분류 | Tag에는 계정과 버전이 없다. 분류는 선택 관계이고 태그는 다중 관계다. |
| 조직별 카탈로그 | 동일 상품 코드가 서로 다른 조직에 존재할 수 있다. 같은 조직의 중복은 거부한다. |
| 주문 작성 | Order와 OrderLine은 같은 조직의 상품만 참조한다. 통화, 단가 스냅샷, 수량으로 합계를 재구성할 수 있다. |
| 재고 경쟁 | 두 주문이 마지막 재고를 동시에 확보하지 못한다. 실패하면 주문·항목·재고·필수 감사가 함께 복구된다. 완료 응답 유실 후 재전송해도 주문이 중복되지 않는다. |
| 조회 | 관계가 늘어도 주문 한 건마다 별도 쿼리가 생기지 않는다. 합계와 페이지 결과가 관계 JOIN으로 중복되지 않는다. |
| 업그레이드 | 기존 주문을 보존하면서 새 열 채우기·제약 추가·이름 변경을 적용하고 중간 실패 후 재개한다. |

## 실제 사용자와 운영 관점에서 확인할 시점

| 시점 | 확인할 결과 |
| --- | --- |
| 프로젝트 생성과 첫 실행 | 설정 누락이나 잘못된 매크로는 고칠 위치를 알린다. 선언 검사와 명세 조회는 운영 DB에 접근하지 않는다. |
| 계정과 관리자 도입 | 기본 계정 교체, 세션 회수와 복구, 직접 작성한 뷰의 권한, HTML 폼의 키보드·오류 표시와 언어별 메시지를 해당 기능에서 확인한다. |
| API 전용 사용 | 화면·별도 JS 도구 없이 기동한다. 명세에서 만든 요청과 실제 오류·권한별 응답을 대조한다. |
| 두 번째 앱과 재사용 모듈 | 앱의 다른 크레이트에서 선언한 모델에 프로젝트별 정책과 템플릿을 적용한다. 게시판을 아는 특례가 공통 코드에 남지 않는다. |
| 운영 환경 구성 | 호스트·프록시·비밀값·인증서 교체, 준비 상태, 요청 종료·연결 반환, 로그 비식별화와 접근·보존 정책을 확인한다. |
| 첫 실데이터 이전 | 백업 복원, 신규 키, 데이터 대사, 충돌하는 변경과 실패 복구, 이전 버전으로 돌아갈 수 있는 시점을 확인한다. |
| 파일·작업·캐시 확장 | 초기 로컬 동작을 외부 공급자로 교체할 때 객체 정리, 작업 데이터 버전, 커밋 후 전달과 중복 소비, 권한 변경 시 캐시 무효화를 비교한다. |
| 첫 외부 설치 안내 | 패키지와 derive의 호환 버전, 최소 Rust 버전, 실제 대상 OS와 DB, 설치·업그레이드와 지원 종료 기준을 명시한다. |
| 외부 기여 수용 | [라이선스와 기여](DECISIONS.md#라이선스와-기여)에 따라 외부 코드·자산의 출처와 고지, 별도 조건이 있는 기여의 권한을 확인한다. |
| 첫 패키지 발행 전 | [저장소와 배포 책임](DECISIONS.md#저장소와-배포-책임)에 따라 취약점 제보·의존성 업데이트·배포 권한을 정한다. 실제 패키지명·설치 경로와 [배포 파일](DELIVERY.md#공개-저장소와-패키지)을 확인한다. 발행은 별도 결정이다. |

지원 환경은 실제로 실행한 버전과 동작을 기준으로 적는다. 첫 릴리스 후보에서는 빈 설치·업그레이드·복구와 지원 OS의 실제 실행, 배포 패키지, 보안·호환성과 성능 근거를 확인한다. 공개 버전이 생긴 뒤부터는 데이터와 앱을 함께 이전하는 안내를 유지한다. [Cargo 발행](https://doc.rust-lang.org/cargo/reference/publishing.html) · [Rust 버전 정책](https://doc.rust-lang.org/cargo/reference/rust-version.html)

## 어떤 경우에 설계를 다시 검토할까

모델 하나를 추가할 때 같은 타입·검증·권한을 반복해서 적거나, 업무를 재사용하려면 가짜 HTTP 요청이 필요하거나, 일반 앱이 Axum·SQLx의 내부 타입을 직접 다뤄야 한다면 그 사용 사례를 먼저 고친다. 검증 인프라나 기록이 제품 변경보다 반복해서 더 오래 걸리면 해당 검사의 중복부터 확인한다. 다음 실행 지점이 바뀔 때만 이 문서의 현재 위치를 갱신한다.
