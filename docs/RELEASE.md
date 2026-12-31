# Nuages 0.1.0-dev 배포 검토

**개발판을 소스 묶음과 Git으로 설치할 수 있다.** 공개 레지스트리 발행과 운영 지원 선언은 보류한다. [설치와 파일 확인](PACKAGING.md) · [기존 앱 이전](UPGRADING.md#모델과-서비스-호출-이전) · [지원과 호환성](SUPPORT.md) · [보안 제보](../SECURITY.md)

## 모델 필드와 직원 작업 통합 검증

[A–E 동작과 소비 앱](ROADMAP.md#지금) · [기존 앱 이관](UPGRADING.md#모델과-서비스-호출-이전) · [검토·일반 병합과 실행 비용](DELIVERY.md#ae-병렬-작업과-검사-비용) · [관리자 메모리 비교](ORM_PERFORMANCE.md#키-목록-조회와-관리자-전체-선택)

[첫 통합 후보](https://github.com/progresshans/nuages/tree/a4ae36ef9e168111ff31fd5fbb15fd1cec3414b3)에서는 [수동 후보 검사](https://github.com/progresshans/nuages/actions/runs/52959311315)의 `release` 범위를 사용했다. 일반 PR은 경량 검사만 실행한다. 패키지 검사는 격리된 로컬 레지스트리에서 수행한다.

**첫 실행의 전체 상태는 실패다.** [워크스페이스](https://github.com/progresshans/nuages/actions/runs/52959311315/job/163967979599)와 [Orchard](https://github.com/progresshans/nuages/actions/runs/52959311315/job/163967979907)에서 `i18n`을 함께 켰을 때 번역 키를 모으는 중 공유 참조에서 폼 설정을 꺼내려다 컴파일이 중단됐다. 두 실행은 DB 동작의 근거로 사용하지 않는다. [수정 PR](https://github.com/progresshans/nuages/pull/656)은 폼과 리소스가 설정을 빌려 주도록 했고, 파일 선택 목록의 경로를 번역 키에 노출하지 않는 검사와 관련 변경에서 기존 storage 실행에 `i18n`을 켜는 규칙을 추가했다.

첫 소스에서 완료한 세 작업의 결과는 아래와 같다. 변경 후 소스와 구별한다.

- [독립 설치](https://github.com/progresshans/nuages/actions/runs/52959311315/job/163967980042)는 macOS와 Rust 1.101.0에서 소스 묶음 세 개와 커밋에 고정한 Git 앱 한 개를 실행했다. 네 앱 모두 기존 설치에 덮어쓰기를 거부하고 소유권 검사를 통과했다. 최소 앱과 모듈을 붙인 API는 최초 이전 1회, 재적용 0회, 생성 201, 접근할 수 없는 상세 404, 오래된 변경 409와 정상 종료·재시작을 확인했다. Lantern은 재시작 후 비공개 상세와 알림 1건을 대조했다.
- [격리된 패키지 설치](https://github.com/progresshans/nuages/actions/runs/52959311315/job/163967979999)에서 소스·CLI·매크로 파일의 체크섬과 의존성을 확인하고, 로컬 시험 레지스트리에서 CLI를 설치한 뒤 모듈이 있는 API를 빌드했다. 공개 배포는 실행하지 않았다.
- [인터페이스](https://github.com/progresshans/nuages/actions/runs/52959311315/job/163967980093)에서 Board, Shop, Agenda, Supply와 주문 요청용으로 선택한 다섯 클라이언트를 재생성해 비교했다. 브라우저 계약 테스트 60개, 타입 검사, 번들 빌드와 전체 기능을 켠 Rust 문서 링크 검사가 통과했다.

[번역 기능 PR 검사](https://github.com/progresshans/nuages/actions/runs/52959864145/job/163969801788)는 폼과 리소스에 공통으로 쓰는 파일 선택 입력을 포함한 144개 검사와 Agenda의 SQLite 검사 1개를 통과했다. [수정 병합본](https://github.com/progresshans/nuages/tree/83b0e8828a07c63fda2e897a173f0525718ea1ad)에서는 실패했던 두 작업을 각각 `release-workspace`와 `orchard`로 선택했다.

[수정 후 워크스페이스](https://github.com/progresshans/nuages/actions/runs/52960685710/job/163972573356)는 Rust 1.95.0에서 전체 기능과 문서 예제를 한 번 빌드했다. 기본 803건 통과, 별도 실행 40건이었다. PostgreSQL에서 격리된 검사 44회와 MySQL에서 21회가 통과했다. MySQL 열 변경 중단 시나리오에서 복구를 거부해 실행 전체는 실패로 남았다. 이 단계에서 실행되지 않은 나머지 검사와 외부 서비스 대역, 단일 드라이버 앱은 통과 수에 포함하지 않았다.

[MySQL 8.4.13 격리 재현](https://github.com/progresshans/nuages/actions/runs/52963060438/job/163980405861)은 임시 진단 브랜치에서 합성 테이블의 열 이름을 바꾼 후 `information_schema.check_constraints`를 읽었다. 반환된 120바이트의 식에는 두 리터럴의 따옴표 네 곳이 각각 `5C 27`로 기록됐다. [복구 수정](https://github.com/progresshans/nuages/pull/657)은 기대한 식과 이 표기를 사용한 같은 식만 대조한다. DDL과 이력 지문을 변경하지 않는다. [열 이름·범위·연산자·부분 이스케이프 변경 검사](../crates/nuages/src/data/migration/server/mysql.rs)와 실제 중단 검사를 구별한다. 진단용 워크플로는 main에 포함하지 않는다.

[MySQL 복구 PR의 경량 검사](https://github.com/progresshans/nuages/actions/runs/52963381920)는 MySQL 기능을 켜고 실제 카탈로그 표기를 대조했다. 마이그레이션 단위 검사 136건, SQLite 저장 검사 29건을 통과했다. 실서버 연결이 필요한 1건은 이 단계의 실행 대상에서 제외됐다.

### 최종 코드의 워크스페이스와 서버 DB

[최종 코드 352fe64c](https://github.com/progresshans/nuages/tree/352fe64c9ef8c6d46966803b9b4d105819734a87)의 [워크스페이스 재실행](https://github.com/progresshans/nuages/actions/runs/52964005486/job/163983526608)은 통과했다. Linux에서 Rust 1.95.0, 전체 기능, 잠금 파일과 `verify` 프로필을 사용했다. 최초 Cargo 빌드는 5분 5초였다. 기본 검사와 문서 예제 **804건 통과, 실패 0건**이다. 서버, 외부 서비스 대역과 부하 검사는 같은 실행 파일을 사용했다.

- [기본 실행에서 빠진 40건](reference/ae-manual-selection.csv) 중 26건을 PostgreSQL 17과 MySQL 8.4에서 각각 실행했다. 서로 다른 이력과 조건으로 반복한 횟수까지 세면 **DB별 44회**였다. 두 엔진 모두 열 변경·이름 변경 후 복구, 기존 DB 검사, 과거 값 변환·구간 복사, 앱별 이력과 소비 앱 경로가 통과했다. SQLite에서도 데이터 복사 도중 프로세스를 중단하고 재개했다.
- 나머지는 메일·캐시·객체 저장소 대역 5건, 세 DB의 백업·복원 1건, 업무별 측정 7건이다. 로그인 해시 비교 `load::comparison::product_logins` 1건은 실행하지 않았다. 별도 실행을 804건에 다시 더하지 않았다.
- Agenda와 Supply에서 SQLite 10만 행의 ID 합계는 읽기 방식마다 5,000,050,000으로 일치했다. 전체 보관과 스트리밍의 프로세스 최고 RSS는 각각 Agenda 89.55·67.16 MiB, Supply 66.69·62.20 MiB였다. 이 값은 [직원 화면의 확인 요청](ORM_PERFORMANCE.md#키-목록-조회와-관리자-전체-선택)과 측정 대상이 다르다.
- PostgreSQL만 켠 앱과 MySQL만 켠 앱은 생성한 독립 API 프로젝트에서 따로 빌드했다. 양쪽 모두 이전 1회·재적용 0회, 생성 201, 접근할 수 없는 상세 404, 오래된 수정 409, 정상 종료와 재시작 후 데이터 보존을 확인했다.

앞서 통과한 소스 설치·패키지·클라이언트는 첫 후보, Orchard는 번역 수정본의 실행이다. [이후 변경](https://github.com/progresshans/nuages/compare/83b0e8828a07c63fda2e897a173f0525718ea1ad...352fe64c9ef8c6d46966803b9b4d105819734a87)은 MySQL 열 변경 복구와 그 검사 범위에 한정했다. 공개 패키지 발행과 운영 배포는 보류한다.

### 독립 앱의 중단·재개·복원

[Orchard 재실행](https://github.com/progresshans/nuages/actions/runs/52960695687/job/163972577448)은 SQLite 3.45.1, PostgreSQL 17.12, MySQL 8.4.13에서 이전 버전과 수정 병합본으로 각각 같은 업무를 실행했다. 이 검사는 격리된 시험 DB를 사용했다.

- 구버전 응답을 보존하고 수리비 조회를 추가했다. 각 DB의 쓰기 또는 이전 잠금이 이미 있는 상태에서는 적용이 중단되고 기존 이력이 유지됐다. 잠금 해제 후 한 건을 적용하고 다시 실행하면 적용 건수는 0이었다.
- 구버전과 신버전이 함께 쓰는 동안 보류한 알림은 2건, 재개 후 실제 전달은 2건, 중복 전달은 0건이었다. 이전 완료 시점의 감사 기록 14건을 요청과 대조했다.
- 별도 DB로 복원한 시점의 티켓은 3건, 알림은 대기 1건이었다. 복원본에서 새 티켓을 등록해 4건이 된 후 원본이 바뀌지 않았음을 확인했다.
- P66에서 넘어오는 별도 경로는 HTTP 작업 28개와 이력 8건, 기존 세션 2개와 감사 5건을 확인했다. 호환할 수 있는 롤백은 허용하고 되돌릴 수 없는 변경은 거절했다. 중단한 이전은 한 번만 반영됐다.

### 데이터와 API에서 확인한 경계

- [기존 Agenda 입장권](../examples/agenda/tests/types/talk_upgrade.rs)은 유효 범위 밖의 정원이 남아 있으면 이전을 거절한다. 기존 행과 결제 12.34·19.99, 최초 이력 파일을 대조하고 원본 열을 수정한 후 같은 변경을 재개한다. 기존 배지를 다시 제시하면 같은 영수증을 받고 참석 횟수와 합계 32.33은 그대로였다.
- [Shop](../examples/shop/tests/commerce/upgrade.rs)의 기존 태그 연결·단가·수량, [생성 열 오류](../crates/nuages/tests/storage/resource_reads/generated.rs)와 [Books](../examples/books/examples/legacy_codes.rs)의 외부 복합 키 순서를 확인한다. 복합 키는 저장 전용 경로를 사용한다.
- [이전 도중 한 단위 차이](../crates/nuages/src/data/migration/catalog/tests/managed/wide.rs)는 `WideDecimal<38, 30>`의 양 끝에서 확인한다. 일치하지 않는 값을 덮어쓰지 않고 구간을 되돌린다. 같은 정밀도와 스케일에서 기본 표현과 서버 표현을 바꿀 수 있다. 임의의 정밀도 축소는 지원하지 않는다.
- PostgreSQL 배열과 구간은 해당 엔진에서만 지원한다. MySQL의 암시적 커밋 직후에는 [열 설명과 생성 식](../crates/nuages/src/data/migration/server/tests/created.rs), [이름 변경 후 제약](../crates/nuages/src/data/migration/default_tests.rs)을 대조한다.
- [직원 액션](ADMIN.md#선택한-행에-일반-함수-실행하기)은 실행 시점의 권한과 대상을 다시 확인한다. 전체 선택 미리보기의 메모리 개선은 확정 후 콜백이 받는 전체 행의 메모리까지 제한하지 않는다.

## 모델과 관리자 통합 검증

[A–D 사용자 동작 36개](ROADMAP.md#지금) · [기존 앱 이전](UPGRADING.md#모델과-직원-화면을-분리할-때) · [일반 병합·검토 내역](reference/ad-pr.csv) · [관계 조회 비용](ORM_PERFORMANCE.md#실험-결과와-선택)

[첫 통합 후보](https://github.com/progresshans/nuages/actions/runs/52913926906)는 [c409e925](https://github.com/progresshans/nuages/tree/c409e925af6df8948861e63558e5fcd60c4565dc)다. 워크스페이스·설치·패키지·복구와 브라우저 검사가 통과했다. **Rust 문서의 링크 한 곳 때문에 첫 실행의 전체 상태는 실패로 남아 있다.** 문서 수정 후 [해당 검사를 다시 실행해 통과했다](https://github.com/progresshans/nuages/actions/runs/52915396915/job/163822561180). 첫 후보와 [수정 병합본](https://github.com/progresshans/nuages/compare/c409e925af6df8948861e63558e5fcd60c4565dc...abbc5d3d31397d63c78d8b67e65f32960b42e6ca)의 차이는 Rust 문서 주석, 검증 워크플로와 실행 안내다. 이 수정으로 앱 실행 코드는 바뀌지 않았다.

### 하나의 워크스페이스 빌드로 확인한 범위

[Linux 워크스페이스](https://github.com/progresshans/nuages/actions/runs/52913926906/job/163817708191)에서 Rust 1.95.0, `--workspace --all-features --locked`와 `verify` 프로필로 한 번 빌드했다. 최초 빌드는 5분 3초, Cargo 산출물은 462개였다. 기본 실행과 문서 예제 합계는 **746개 통과, 실패 0개, 별도 실행 대상 40개**다.

- [기본 실행에서 제외된 40개 대조](reference/ad-manual-selection.csv) 중 26개를 PostgreSQL 17과 MySQL 8.4에서 각각 별도 DB에 실행했다. 이전 시나리오별로 반복한 실행을 합치면 서버별 44회였다. SQLite와 두 서버에서 중단한 백필을 재개했다.
- 나머지 14개 중 메일·캐시·객체 저장소 시험 5개, 백업과 복원 1개, 업무별 비용·부하 측정 7개를 같은 빌드의 실행 파일로 확인했다. 로그인 해시 간 선택 비교 `load::comparison::product_logins` 1개는 이번에 실행하지 않았다. 별도 실행이나 DB별 반복은 기본 통과 수에 더하지 않았다.
- [직원 검색 200페이지](ORM_PERFORMANCE.md#관리자-200페이지-검색-비용)에서는 인증과 서버 렌더링을 포함해 세 DB에서 같은 20건을 확인했다. SQLite에서 10만 행의 읽기 방식별 ID 합계는 5,000,050,000으로 일치했다. 전체 행을 보관할 때와 스트리밍할 때의 프로세스 최고 RSS는 Agenda 87.83·65.57 MiB, Supply 65.94·61.55 MiB였다. [두 단계 관계의 문법 실험](ORM_PERFORMANCE.md#실험-결과와-선택)은 같은 표에 합치지 않고 별도 최적화 실행으로 비교했다.
- PostgreSQL만 켠 API와 MySQL만 켠 API는 독립 프로젝트로 따로 빌드했다. 두 앱 모두 최초 이력 1건, 재적용 0건, 생성 201, 볼 수 없는 상세 404, 오래된 변경 409 및 재시작 후 데이터 보존을 확인했다.

### 독립 프로젝트에서 시작하기

[macOS의 소스 및 고정 Git 설치](https://github.com/progresshans/nuages/actions/runs/52913926906/job/163817707894)에서 네 앱 모두 기존 프로젝트 덮어쓰기를 거부했고, 별도 프로젝트에서 생성 코드로 실행한 소유권 검사가 통과했다. 같은 컴퓨터의 Cargo 대상을 공유했다. 빌드 시간에는 앱 설치와 HTTP 실행 시간이 들어가지 않는다.

| 앱 | 설치 원본 | 빌드 시간(초) | 새 산출물 | 재사용 |
|---|---|---:|---:|---:|
| Notes | 소스 묶음 | 87.879 | 224 | 10 |
| Lantern | 소스 묶음 | 5.948 | 3 | 231 |
| API와 visits 모듈 | 고정 Git | 37.859 | 6 | 227 |
| Board | 소스 묶음 | 61.067 | 81 | 192 |

- Notes와 API는 첫 이력 1건, 재실행 0건, 생성 201, 다른 소유자의 상세 404, 오래된 수정 409와 정상 종료 후 재시작을 확인했다. Lantern은 접근할 수 없는 질문 404, 이전 버전 충돌 409, 생성 권한이 없는 직원의 추가 거절 403과 생성·편집 이력의 작업자를 비교했다. 알림 작업을 두 번 실행해 1건과 0건을 확인하고 다시 시작해 수정한 질문을 대조했다. Board의 검증에는 생성 프로젝트의 소유권 검사와 경로 설명이 포함된다.
- [Linux 패키지 검사](https://github.com/progresshans/nuages/actions/runs/52913926906/job/163817708062)에서 소스·CLI·매크로·설명 파일의 체크섬을 대조했다. 격리한 레지스트리에서 설치한 CLI로 API와 모듈을 함께 빌드하고 이력 적용 1건, 재실행 0건을 확인했다. 공개 패키지 발행과 운영 배포는 수행하지 않았다.
- [웹 계약 작업](https://github.com/progresshans/nuages/actions/runs/52913926906/job/163817707667)에서 Board, Shop, Agenda, Supply, 주문 요청의 실제 명세와 생성 파일 5쌍이 일치했다. Supply 스캐너의 실제 명세를 포함한 Node 테스트 60개, TypeScript 검사와 Vite 빌드가 통과했다. Books의 중간 경로 키는 예제 명세로 검사했다. 여러 경로 키를 임의로 조합하는 클라이언트는 지원 범위에 포함하지 않는다.
- 웹 검사 다음 단계에서 `atomic` 함수와 속성 매크로를 구분하지 않은 Rust 문서 링크가 실패했다. [첫 수정](https://github.com/progresshans/nuages/pull/622)에서 함수와 매크로를 분리했으나 [같은 도구의 재검사](https://github.com/progresshans/nuages/actions/runs/52915124865/job/163821665360)에서 컴파일러가 제시한 `attribute@` 표기를 인식하지 못했다. [후속 수정](https://github.com/progresshans/nuages/pull/623)에서 함수에만 링크를 걸고 속성 매크로는 실제 호출 표기로 설명했다. [0b1311c5의 전체 기능 문서 검사](https://github.com/progresshans/nuages/actions/runs/52915396915/job/163822561180)는 통과했다. 이 재검사에서 제외한 앱·DB·패키지의 결과는 첫 후보의 기록이다.

### 기존 앱 이전과 복구

[Orchard의 격리 실행](https://github.com/progresshans/nuages/actions/runs/52913926906/job/163817707979)은 이전 버전과 후보 버전의 앱을 각각 빌드하고 같은 실행 파일을 세 DB에 연결해 서비스 재시작까지 시험했다. SQLite 3.45.1은 쓰기 잠금, PostgreSQL 17.12는 테이블 잠금, MySQL 8.4.13은 마이그레이션 잠금으로 중간 실패를 만들었다.

- 복구를 포함한 이전에서는 실패 시 기존 상태를 유지하고 재개 시 적용 수가 차례로 1·1·0이었다. 영수증과 재고가 함께 롤백됐고 새 제약을 확인했다.
- P66에서 넘어가는 경로는 HTTP 작업 28개와 기존 이력 8건을 보존했다. 중단 후 대기 중인 변경이 유지됐고 재개 시 적용 수는 1·0이었다. 호환되는 롤백은 허용하고 되돌릴 수 없는 작업은 거부했다. 세션 2개, 감사 5건, 알림 전달 1건과 예약 2건을 대조했다.
- 따로 복원한 DB에서 추가 쓰기를 하고 원본이 바뀌지 않았음을 확인했다. 이번에는 시험용 스냅샷만 사용했다.

## QuerySet 공개 API 통합 검사

[변경안과 사용 예](QUERYSET.md) · [이전 안내](UPGRADING.md#공개-queryset으로-이전할-때) · [검수표](ORM_CHECKLIST.md) · [관계 전략 비교](ORM_PERFORMANCE.md)

**[워크스페이스 재검증](https://github.com/progresshans/nuages/actions/runs/52768071987/job/163325503453)**은 [52b3f4f4](https://github.com/progresshans/nuages/tree/52b3f4f43c523bb6735aedb94386553fcdbe5a34)에서 통과했다. Rust 1.95의 `verify` 프로필과 모든 기능으로 한 번 빌드한 실행 파일을 기본 테스트, 서버 DB와 수동 워크로드에서 재사용했다. 첫 빌드는 3분 52초, Cargo 산출물 462개였다. 워크스페이스 기본 실행에서 **701개 통과, 실패 0개, 별도 실행 40개**를 기록했다.

- [별도 실행 40개 대조](reference/queryset-manual-selection.csv)에서 격리 DB 26개, 시험 제공자 5개, 백업 복원 1개와 비용·부하 측정 7개를 확인했다. 로그인 해시를 직접 비교하는 선택 실험 `load::comparison::product_logins` 한 개는 수행하지 않았다. 기본 통과 수에 별도 실행이나 DB별 반복을 더하지 않는다.
- SQLite·PostgreSQL·MySQL에서 중단한 백필을 다시 실행하고, 복원한 사본과 기존 원본을 대조했다. [관계 접근 48개 조건](ORM_PERFORMANCE.md#실제-queryset에서-관계를-읽는-비용)의 해시가 기대한 결과와 일치했다. PostgreSQL 또는 MySQL만 활성화한 독립 앱에서도 최초 적용 1회·재적용 0회, 생성 201, 가린 상세 404, 오래된 변경 409와 재시작을 확인했다.
- 첫 실행에서 통과한 나머지 네 작업은 아래 커밋 기준이다. 이후 매크로와 계측 수정에 필요한 워크스페이스만 다시 실행했다. 마지막 커밋에서 다섯 작업을 모두 반복한 결과로 해석하지 않는다.

[공개 API 통합 커밋](https://github.com/progresshans/nuages/tree/3801e88317471cc972f6ec20a48c01776d148873)으로 [후보 검사](https://github.com/progresshans/nuages/actions/runs/52737649313)를 실행했다. 공개 `Query` 이름을 `QuerySet`으로 옮겼다. 앱 코드는 [조건·정렬·페이지](UPGRADING.md#공개-queryset으로-이전할-때)의 인자를 바꿔야 한다. 이전 개발판과 비교해 마이그레이션 파일과 Cargo 의존성·잠금 파일에는 변경이 없다.

| 실행 | 확인한 내용 |
| --- | --- |
| [패키지](https://github.com/progresshans/nuages/actions/runs/52737649313/job/163222681639) | 소스와 세 크레이트의 체크섬, 격리 레지스트리에서 CLI 설치와 매크로·런타임을 사용하는 앱 실행 |
| [독립 프로젝트](https://github.com/progresshans/nuages/actions/runs/52737649313/job/163222682205) | macOS에서 Minimal, Lantern, API, Board를 생성하고 소유권 테스트를 각각 실행했다. 소스 묶음과 고정 Git 커밋, 생성 명령 재실행 거절을 확인했다. |
| [웹 인터페이스](https://github.com/progresshans/nuages/actions/runs/52737649313/job/163222682059) | Board·Shop·Agenda·Supply·주문 요청의 생성 클라이언트 5개 일치, 테스트 53개, 타입 검사와 배포용 프런트엔드 빌드 |
| [DB 이전·중단·복구](RECOVERY.md#queryset-이전-이후-orchard-검증) | Orchard의 0.4~0.7 전환, 세 엔진에서 잠금 실패 뒤 재개·재실행, 비가역 변경의 거절, 복원본에 쓰고 원본 대조 |
| [Rust 문서 재확인](https://github.com/progresshans/nuages/actions/runs/52738478433/job/163225459175) | 첫 검사에서 경고 4개를 발견해 [예제를 실제 QuerySet 선언으로 이동](https://github.com/progresshans/nuages/pull/579)하고 블록을 닫았다. `7c13b511`에서 문서 생성 경고 0개, 클라이언트 5개와 웹 테스트 53개를 재확인했다. |

[외부 앱의 제목 추천](../dev/lantern/src/desk.rs)은 등록된 리소스의 권한을 유지하면서 이름을 붙인 조건과 정렬, 열 선택, 최대 5건 제한을 조합했다. [소유권 검사](../dev/lantern/tests/ownership.rs)에서 같은 검색어로 다른 사용자의 행을 가져오거나 유효한 ID로 타인의 제목을 읽을 수 없었다. 생성된 실행 파일에서는 소유자 저장, 접근할 수 없는 상세의 404, 오래된 수정의 409, 재시작과 알림 한 건을 확인했다.

| 외부 앱 | 설치한 코드 | 빌드 시간(초) | 새로 만든 산출물 | 재사용 |
| --- | --- | ---: | ---: | ---: |
| Minimal | 소스 묶음 | 94.899 | 224 | 10 |
| Lantern | 소스 묶음 | 5.741 | 3 | 231 |
| API + 모듈 | 고정 Git 커밋 | 36.201 | 6 | 227 |
| Board | 소스 묶음 | 70.471 | 81 | 192 |

[설치 도구](../dev/standalone.py)는 각 앱의 실행 파일과 테스트를 한 Cargo 호출에서 만들었다. 순서대로 같은 빌드 디렉터리를 사용했으므로 첫 앱 외에는 이전 결과를 재사용한다. 표는 해당 머신에서 관측한 빌드 시간이며 앱의 실행 속도나 서로 독립적인 최초 설치 시간 순위를 나타내지 않는다. 이 검사는 공개 발행이나 서비스 배포를 수행하지 않는다.

### 첫 실행에서 중단된 범위

[첫 워크스페이스 작업](https://github.com/progresshans/nuages/actions/runs/52737649313/job/163222682104)은 Rust 1.95에서 전체 기능을 켰을 때 매크로 검사 한 건과 SQLite 쿼리 흐름에서 실패했다. 이 작업은 서버 DB 검사와 수동 워크로드에 도달하지 않았다.

- `distinct`가 값 조회의 공개 메서드가 됐는데 기존 테스트가 같은 사용자 메서드 이름을 허용했다. [선언 검사](https://github.com/progresshans/nuages/pull/580)는 충돌과 대체 이름을 모두 확인한다. 선언부 변경 시 같은 Cargo 호출에서 매크로 테스트도 선택한다.
- [기본 스택에서 비교](https://github.com/progresshans/nuages/actions/runs/52740273599/job/163231480770)한 결과, 관련 열 정렬을 확인하던 `assert_queries`에서 스택 오버플로가 발생했다. [측정 대상의 Future를 한 번만 고정](https://github.com/progresshans/nuages/pull/581)하고 같은 컴파일러·프로필·드라이버·테스트로 확인했다. 관계 시나리오 Future가 32,888바이트에서 12,152바이트로 줄었고 SQLite 쿼리 흐름이 끝까지 실행됐다. 이는 Future 자체의 크기다. 최대 스택 사용량은 별도로 측정하지 않았다. 일반 조회에는 측정용 할당을 추가하지 않았다.
- [로컬 메모리와 쓰기](LOCAL_DEVELOPMENT.md#queryset-재설계-때의-로컬-메모리와-쓰기)는 원격 작업과 구분한다. 독립 프로젝트 설치와 패키지, 이전·복구, 웹 인터페이스는 별도 실행 결과다.

## ORM과 마이그레이션 통합 검사

**[e4d01029](https://github.com/progresshans/nuages/tree/e4d01029edde83111df147d4a00024ef5b67fe19)의 ORM과 마이그레이션을 확인했다.** [검수표 34개](ORM_CHECKLIST.md#검증-결과) · [기존 앱 이전](UPGRADING.md#orm과-마이그레이션-변경-적용하기) · [실행 비용](ORM_PERFORMANCE.md#권한-조회와-묶음-쓰기-실측) · [PR별 CI와 검토](reference/orm-pr.csv)

| 소스와 실행 | 확인한 범위 |
| --- | --- |
| [e0bbda53](https://github.com/progresshans/nuages/tree/e0bbda53426cafc86d30afbe184fd34cd7bdaa8b) · [첫 워크스페이스](https://github.com/progresshans/nuages/actions/runs/52443309111/job/162231441051) | Rust 1.95.0에서 일반 644개와 문서 예제 33개가 통과했다. SQLite와 각 서버에서 통합 검사를 실행하고 MySQL 갱신 비용을 확인했다. |
| [e4d01029](https://github.com/progresshans/nuages/tree/e4d01029edde83111df147d4a00024ef5b67fe19) · [수정 후 워크스페이스](https://github.com/progresshans/nuages/actions/runs/52446320877/job/162241310215) | Linux x86_64, Rust 1.95.0, 전체 Cargo 기능과 `verify` 프로필에서 일반 648개와 문서 예제 33개가 통과했다. PostgreSQL 17.12와 MySQL 8.4.13에서 [각 41개 경로](reference/orm-server-cases.csv)를 실행했다. 두 드라이버를 각각 단독으로 사용하는 생성 앱에서도 이력 적용·권한·버전 충돌·재시작을 확인했다. |
| [e4d01029](https://github.com/progresshans/nuages/tree/e4d01029edde83111df147d4a00024ef5b67fe19) · [별도 실행 구분](reference/orm-manual-selection.csv) | 기본 실행에서 제외된 39개를 통과 수에 합산하지 않았다. 격리 DB 26개, 시험용 제공자 5개, 복원 1개, 부하·대량 읽기 6개를 따로 실행했다. 최적화한 로그인 알고리즘 전용 비교 1개는 이번에 실행하지 않았다. |
| [e4d01029](https://github.com/progresshans/nuages/tree/e4d01029edde83111df147d4a00024ef5b67fe19) · [외부 소비자](RESEARCH.md#조회와-변경-초안의-재검증) | macOS Apple Silicon, Rust 1.100.1. 바이너리 15개, 호출식 569개, 공개 경로와 서명, 명명 충돌, 187개 SQLite 결과를 대조했다. 조직이 없는 사용자가 관련 행을 조회할 때 실제 참조와 NULL인 참조를 구분한 회귀 검사도 실행했다. |
| [e0bbda53](https://github.com/progresshans/nuages/tree/e0bbda53426cafc86d30afbe184fd34cd7bdaa8b) · [독립 앱](https://github.com/progresshans/nuages/actions/runs/52443309111/job/162231441090) | macOS Apple Silicon, Rust 1.101.0. 소스 묶음으로 minimal·Lantern·Board를 설치하고 고정 Git 커밋으로 API와 별도 모듈을 생성했다. 네 앱의 권한 검사가 통과했다. Lantern에서 비공개 접근 404와 충돌 409, 전달 1건과 재시작을 확인했다. |
| [e0bbda53](https://github.com/progresshans/nuages/tree/e0bbda53426cafc86d30afbe184fd34cd7bdaa8b) · [Orchard 이전과 복원](https://github.com/progresshans/nuages/actions/runs/52443309111/job/162231440918) | SQLite 3.45.1, PostgreSQL 17.12, MySQL 8.4.13. 업그레이드 중 잠금 실패 시 원본을 보존했다. [재개 및 복원](reference/orm-recovery.csv)에서 각 구간의 재실행은 0건, 기존 이력 8개의 지문과 세션 두 개는 유지됐다. 복사한 DB에 새 글을 쓴 뒤 원본이 그대로인지 대조했다. |
| [e0bbda53](https://github.com/progresshans/nuages/tree/e0bbda53426cafc86d30afbe184fd34cd7bdaa8b) · [설치 묶음](https://github.com/progresshans/nuages/actions/runs/52443309111/job/162231444832)과 [인터페이스](https://github.com/progresshans/nuages/actions/runs/52443309111/job/162231440634) | 격리한 로컬 레지스트리에만 패키지를 올려 CLI와 앱을 설치했다. 클라이언트 5종과 JavaScript 테스트 53개, 타입·브라우저 빌드·Rust 문서 링크를 확인했다. |

### 첫 측정 뒤 수정한 부분

- [앱별 이전 안내](https://github.com/progresshans/nuages/pull/539)는 검토 명령을 다시 실행할 수 있도록 앱 이름·작업 이름·명시한 선행 이력을 유지한다. [점유된 물리 이름](https://github.com/progresshans/nuages/pull/540)은 새로 만들 테이블이나 열로 제안하지 않는다. 기존 테이블의 단순한 모델명 변경은 계속 검토 후보로 제시한다.
- [지연된 자식 권한 검사](https://github.com/progresshans/nuages/pull/541)는 참조가 비었을 때 불필요한 자식의 조직 조건으로 부모를 거절하던 문제를 고쳤다. [첫 소비 앱의 구현](https://github.com/progresshans/nuages/tree/72b0cd6598480b659776b59b815fa9c0c7c3bebd)에서 `Forbidden`을 재현한 뒤, 같은 검사로 누락·NULL·실제 권한 오류를 구별했다.
- [MySQL 충돌 처리](https://github.com/progresshans/nuages/pull/542)는 조건이 맞으면 현재 조직의 키만 잠그고 일괄 처리한다. 복수 고유 제약 등 행별 확인이 필요한 상황과 새 행 삽입 중의 추가 충돌은 따로 처리한다.

[두 번째 실행](https://github.com/progresshans/nuages/actions/runs/52446320877)은 `release-workspace`만 선택했다. 독립 앱, Orchard 전체 전환, 패키지 및 클라이언트 생성은 위 첫 소스에서의 결과다. 이번 검증은 격리된 설치의 동작과 비용을 다룬다. 정식 발행, 실제 운영 트래픽과 장기 장애 복구는 포함하지 않는다.

## 서버 요청 관리와 로그인 정책

**[로그인 변경 검증 소스 5f115c68](https://github.com/progresshans/nuages/tree/5f115c68716d233d3b7357c149bd293fefe7e26f)**. [계정별 실패 제한](SECURITY.md#로그인-실패와-서버-과부하)을 선택하고 [서비스 전체 대기](RUNTIME.md#서버-전체의-요청-수용량)를 조정할 수 있다. 이전 개발판에서 설정을 생략했다면 [이전 안내](UPGRADING.md#서버-요청-관리로-이전하기)를 먼저 확인한다. 소스와 실행한 검사를 다음과 같이 구분한다.

| 소스와 검사 | 확인한 범위 |
| --- | --- |
| [5f115c68](https://github.com/progresshans/nuages/tree/5f115c68716d233d3b7357c149bd293fefe7e26f) · [최종 작업 공간](https://github.com/progresshans/nuages/actions/runs/52421588580/job/162164933387) | Linux에서 Rust 1.95.0으로 전체 기능을 활성화한 검사 633건과 문서 예제 30건 통과. 기본 검사에서 제외된 39건은 이 수에 포함하지 않았다. 요청 취소·종료, 계정 정책, 계산 시작 기한, 같은 작업의 HTML·JSON 제출과 독립 POST의 진행을 확인했다. |
| [5f115c68](https://github.com/progresshans/nuages/tree/5f115c68716d233d3b7357c149bd293fefe7e26f) · [격리 DB와 독립 드라이버](https://github.com/progresshans/nuages/actions/runs/52421588580) | PostgreSQL 17·MySQL 8.4 각각 41개 실행 경로와 SQLite 중단 지점 재개를 확인했다. 별도 API 앱의 서버 드라이버 단독 설치와 외부 연동 모의 검사 5건도 통과했다. |
| [5f115c68](https://github.com/progresshans/nuages/tree/5f115c68716d233d3b7357c149bd293fefe7e26f) · 세 DB의 소규모 부하 | SQLite·PostgreSQL·MySQL에서 동시 2명과 12명 각각 24건 모두 성공했다. 동시 12명의 로그인 성공 p95는 SQLite 1,261.3 ms · PostgreSQL 17 1,278.9 ms · MySQL 8.4 1,262.8 ms였다. 최적화하지 않은 `verify`의 동작 확인용이다. |
| [5f115c68](https://github.com/progresshans/nuages/tree/5f115c68716d233d3b7357c149bd293fefe7e26f) · [로컬 HTTP와 라우터](LOAD.md#동시-로그인과-일반-api) | 최적화한 Agenda에서 격리 SQLite로 1,000·2,000·3,000명과 5,000명 초과 부하를 측정했다. 익명 조회와 직원의 행사 등록·재조회, 세션 상태와 부하 후 로그인도 확인했다. [개발판 묶음](PACKAGING.md#서버-요청-관리-변경-소스)의 파일도 대조했다. |

**[첫 통합 검사](https://github.com/progresshans/nuages/actions/runs/52412325992)**는 다른 쓰기를 위한 예약을 추가하기 전의 [11974d55](https://github.com/progresshans/nuages/tree/11974d558df39b569afff3809f9ba7712904d4f0)에서 실행했다. [작업 공간](https://github.com/progresshans/nuages/actions/runs/52412325992/job/162127188685) 외에 [macOS 독립 앱](https://github.com/progresshans/nuages/actions/runs/52412325992/job/162127188751)에서 minimal·Lantern·모듈이 있는 API·Board를 설치했고 [Orchard](https://github.com/progresshans/nuages/actions/runs/52412325992/job/162127188837)에서 세 DB의 HTTP 동작 28개와 이력 8건, 기존 세션 2건, 복귀와 복원을 확인했다. [클라이언트 검사](https://github.com/progresshans/nuages/actions/runs/52412325992/job/162127188903)는 Node 53건, 타입 확인과 Vite 빌드를 포함한다. [설치 패키지](https://github.com/progresshans/nuages/actions/runs/52412325992/job/162127188479)는 임시 레지스트리에서 검증했다.

그 뒤 로그인 중 다른 쓰기가 대기하는 문제를 [공통 동작](https://github.com/progresshans/nuages/pull/516)과 [Agenda 적용](https://github.com/progresshans/nuages/pull/517)으로 수정했다. 이 두 변경을 합친 소스로 작업 공간과 실제 서버 DB를 다시 확인했다. 앞선 네 개의 독립 작업을 최종 소스에서 반복하지 않았다. 실제 운영망의 대규모 부하와 다중 서버, 공개 패키지 발행과 배포는 이번 검증 범위에서 제외했다.

## 로그인과 앱 구성 통합 검증

**[소스 190f2a0c](https://github.com/progresshans/nuages/tree/190f2a0cde8a36f24b589f64cdd02a634bc7b153)**에서 계정 처리와 소비 앱을 함께 검증했다. [통합 실행](https://github.com/progresshans/nuages/actions/runs/52339659755)은 2026-12-28 UTC에 15분 39초 동안 5개 작업이 모두 통과했다. 변경 전은 [c4bf372e](https://github.com/progresshans/nuages/tree/c4bf372ee30cc1a2181d1beb3dd3bf6d10222f89)다. 아래 수치와 CSV를 추가한 문서는 이 실행의 입력에 포함되지 않는다.

| 검사 | 결과와 범위 |
| --- | --- |
| [작업 공간과 서버 DB](https://github.com/progresshans/nuages/actions/runs/52339659755/job/161879446804) | Linux x86_64, Rust 1.95.0, 전체 기능의 `verify` 빌드 3분 42초. 일반 619개와 문서 예제 30개가 통과했다. 기본 실행에서 제외한 39개는 이 수에 합산하지 않았다. PostgreSQL·MySQL 각각 41개 경로와 SQLite 재개, 시험 제공자 5개, 서버 드라이버별 API 앱의 생성·권한·충돌·재시작을 별도로 확인했다. |
| [서버 DB의 Agenda 로그인](reference/login-server-checks.csv) | SQLite, PostgreSQL 17.12와 MySQL 8.4.13에서 동시 2명과 12명 각각 24건이 모두 성공했다. 비최적화 러너의 동시 12명 성공 p95는 각각 1.641초, 1.643초, 1.650초다. 1,000건 비교는 아래 별도 환경에서 실행했다. |
| [Agenda 최적화 빌드](LOAD.md#로그인-수용량-변경-전후) | Mac의 SQLite에서 1,000건씩 기본값을 바꿔 각 6회 비교했다. 이전 863/6,000건, 변경 후 6,000/6,000건이 성공했다. 실제 루프백 서버도 1,000건씩 3회 별도로 대조했다. 고정 작업자 대조군, 명시적 과부하, 메모리 비용과 작은 작업자 수의 한계를 함께 남겼다. |
| [독립 앱 설치](https://github.com/progresshans/nuages/actions/runs/52339659755/job/161879446992) | macOS에서 새 minimal, Lantern, 공용 모듈이 있는 API 앱과 Board를 설치해 각 소유권 검사를 실행했다. 모듈로 나눈 Lantern의 경로 8개, 타인 조회 404, 오래된 수정 409, 알림 1건과 재시작을 확인했다. |
| [기존 Orchard 이전](https://github.com/progresshans/nuages/actions/runs/52339659755/job/161879446818) | SQLite 3.45.1, PostgreSQL 17.12, MySQL 8.4.13에서 기존 28개 HTTP 작업의 계약, 이력 8개, 세션 2개를 보존했다. 적용을 잠금으로 막은 뒤 1회 적용, 재시도 시 0회를 확인했다. 복귀 호환 버전과 혼합 비밀번호를 확인하고 별도 복원본에 쓴 뒤 원본을 대조했다. |
| [명세와 클라이언트](https://github.com/progresshans/nuages/actions/runs/52339659755/job/161879446780) | 실제 명세 5개의 선택형 생성물 대조, Node 검사 53개, TypeScript 검사, Vite 빌드와 Rust 문서 링크 검사가 통과했다. 클라이언트는 서버가 제공한 429·503 재시도 헤더를 전달한다. |
| [설치 원본](PACKAGING.md#로그인과-앱-구성-변경-소스) | 소스 묶음, CLI·매크로 지문과 임시 레지스트리 설치를 대조했다. 공개 발행과 운영 배포는 실행하지 않았다. |

기존 앱은 [계정 설정 이전](UPGRADING.md#로그인-실패-제한과-용량-설정-옮기기), [배포 도구](OPERATIONS.md#비밀번호-계산-수용량-확인하기)와 [운영 지원 경계](SUPPORT.md#현행-개발판에서-평가할-범위)를 확인한다. 새 주소와 읽기 기능은 기존 API 계약을 점검한 후 선택한다. TLS·프록시·장기 혼합 트래픽과 다중 호스트의 용량은 서비스별로 확인한다. [공개 OIDC 출처](DEPENDENCIES.md#현재-소스에서-다시-확인한-의존성)와 정식 지원 기간은 여전히 발행 전 조건이다.

## 전면 리팩토링 통합 검증

**2026-12-28 UTC · 소스 기반 평가용 개발판**. [검증 커밋 `b72c8dca96d58dba5eb39964427e0395cc57b7a7`](https://github.com/progresshans/nuages/tree/b72c8dca96d58dba5eb39964427e0395cc57b7a7)에서 [병렬 작업 다섯 개](https://github.com/progresshans/nuages/actions/runs/52306959327)가 모두 통과했다. 실행 시작부터 완료까지 20분 22초였다. 뒤에 합친 문서와 측정 표는 아래 실행의 입력에 포함되지 않는다.

| 검증 | 관측 결과 |
| --- | --- |
| [작업 공간 및 DB](https://github.com/progresshans/nuages/actions/runs/52306959327/job/161767659919) | Linux x86_64, 최소 Rust 1.95.0. `cargo test --workspace --all-features --profile verify --locked` 한 번으로 빌드 4분 59초, 일반 검사 611개와 문서 예제 30개가 통과했다. |
| [격리 DB 실행 목록](reference/refactor-cases.csv) | PostgreSQL 17과 MySQL 8.4 각 41개, SQLite 중단·재개 1개다. 백필의 하위 프로세스가 같은 이름으로 실행된 횟수는 합치지 않았다. API 전용 새 앱은 서버 드라이버 하나만 켜서 DB마다 생성·조회·충돌·재시작을 확인했다. |
| [별도 실행 대응표](reference/refactor-coverage.csv) | 기본 실행에서 무시된 39개를 기본 통과 수에서 뺐다. 26개는 격리 DB, 5개는 시험 제공자, 1개는 Gallery 복원, 6개는 Linux 부하·대량 조회, 1개는 같은 소스의 macOS release 로그인 실험에 대응한다. |
| [파일과 외부 연동](../dev/providers.py) | SMTP 3통, Redis, S3 호환 객체와 충돌 처리 등 격리 검사 5개를 실행했다. 시험용 제공자를 제거하고 세 DB의 Gallery 복원·추가 쓰기를 확인했다. |
| [독립 앱 설치](https://github.com/progresshans/nuages/actions/runs/52306959327/job/161767659484) | macOS ARM64 Rust 1.101.0. 소스와 고정 Git으로 최소 앱, [Lantern](FIRST_APP.md), 공용 모듈을 붙인 API 앱, Board를 설치했다. 각 앱의 소유권 테스트가 실제로 실행됐다. |
| [기존 앱 이전](https://github.com/progresshans/nuages/actions/runs/52306959327/job/161767659893) | 기존 실행 파일과 호환 판독 버전을 포함한 8개를 검증했다. [0.6에서 0.7로 바꾸는 과정](RECOVERY.md#orchard-06에서-07로-전환하고-p66-백업-복원하기)에서 28개 작업의 계약, 세션 둘, 이력 여덟 개와 기존 행을 보존하고 별도 복원본 쓰기를 확인했다. |
| [명세와 화면 계약](https://github.com/progresshans/nuages/actions/runs/52306959327/job/161767659876) | 실제 명세 5개와 JS·TypeScript 생성물 대조, Node 검사 52개, TypeScript 검사, Vite 번들 및 Rust 문서 링크가 통과했다. |
| [설치 파일과 레지스트리 연습](https://github.com/progresshans/nuages/actions/runs/52306959327/job/161767659968) | [소스·CLI·매크로 지문과 앱별 컴파일 수](PACKAGING.md#전면-리팩토링-개발판-소스)를 남겼다. 공개 레지스트리에 업로드하지 않았다. |

### 처음 실패한 검사와 수정

[첫 후보](https://github.com/progresshans/nuages/actions/runs/52289146507/job/161708089497)에서는 두 실행 대상이 실패했다. 그 뒤에 실행되지 않은 서버 검사나 부하 결과를 첫 후보의 통과 근거로 쓰지 않는다.

- [로그 분류 수정](https://github.com/progresshans/nuages/pull/489)으로 런타임을 파일에서 분리하면서 달라진 분류명을 `nuages::app`으로 유지했다. 기존 운영 필터를 유지하고 정상 종료·시간 초과 검사에서 각각 시작과 결과 두 기록을 확인했다.
- [트랜잭션 작업의 스택 사용](https://github.com/progresshans/nuages/pull/492)을 줄였다. 호출자의 Future를 한 번 고정하고 중첩 조회 검사를 같은 트랜잭션 안에서 나눴다. 로컬 ARM64에서 관계 조회 시나리오의 비동기 상태는 46,456바이트에서 11,160바이트로, 실행기에서 SQL 직전까지 임시 측정한 최대 스택 간격은 942,720바이트에서 454,432바이트로 줄었다. 해당 수치는 Linux의 스택 측정치가 아니다. Linux의 원래 검사도 스택 설정을 바꾸지 않고 통과했다.
- [Lantern의 담당자](https://github.com/progresshans/nuages/pull/490)가 회원용 추가 조건을 상속하던 부분을 앱 안에서 구분했다. 390px 브라우저에서 등록, 입력값 유지, 담당자 수정과 권한 없는 추가 거절, 변경 항목별 처리자 ID를 확인했다. 결과 페이지에서 현재 로그인 이름만 찾던 검사를 실제 항목 검사로 바꿨다.
- [Orchard 경로 고정](https://github.com/progresshans/nuages/pull/491)으로 네 후보 앱이 같은 의존성 경로를 사용한다. 0.5·0.6·0.7마다 이전에 다섯 항목을 컴파일했으나 새 후보에서는 앱 두 항목만 컴파일하고 284개를 재사용했다. 공유 대상 세 개의 Cargo ID·기능·산출물과 `fresh`를 검사했다.

### 수치의 적용 범위와 발행 판단

[통합 측정](LOAD.md#전면-리팩토링-후의-통합-측정)은 14개 부하 묶음의 조회·동시성·거절·메모리·전송 결과를 구분한다. 기존 12명 동시 로그인에서 나타난 503은 세 DB 모두 이번 24건에서 없었다. 별도 최적화 실험에서는 한 프로세스에 1,000명이 몰릴 때 기본 대기열이 860건을 거절했다. 운영자는 각 서비스의 동시 요청 분포와 지연 예산을 측정해야 한다.

[실제 앱과 Django 비교](RESEARCH.md#독립-앱-lantern과-django-비교)로 작성량과 코드 변경 비용을 함께 기록했다. 검증 범위는 격리된 데이터와 시험용 제공자다. 장시간의 실제 트래픽이나 실제 메일·로그인 업체·객체 저장소, 다중 호스트의 장애 복구는 별도다. [고정 Git OIDC 의존성](DEPENDENCIES.md#현재-소스에서-다시-확인한-의존성), [유지보수 범위](SUPPORT.md#현행-개발판에서-평가할-범위)와 [발행 전 조건](#발행하기-전에-남은-결정)을 확인하기 전까지 소스 기반 개발판으로 유지한다.

## P66 통합 후보와 배포 판단

**2026-12-28 UTC · 평가용 개발판 `0.1.0-dev`** · [통합 실행](https://github.com/progresshans/nuages/actions/runs/52245791196) · [설치 파일의 지문](PACKAGING.md#p66-개발판-패키지) · [이전 안내](UPGRADING.md#p58-앱을-p66으로-옮기기) · [지원 경계](SUPPORT.md#p66을-평가할-때의-지원-경계)

다섯 작업의 입력은 모두 [`29cf0945c759`](https://github.com/progresshans/nuages/tree/29cf0945c7595afa8d891ede0469893fb46a715d)다. [제품 머지](https://github.com/progresshans/nuages/tree/b252e74691801c87226062bd46f150e1f14e6de6)의 트리는 시험한 후보와 같다. 검증 내용을 남기는 후속 문서에는 다른 커밋 ID가 부여된다. 공개 발행과 실제 서비스 배포는 하지 않았다.

### 통과한 범위

| 작업 | 결과 |
| --- | --- |
| [최소 Rust와 서버 DB](https://github.com/progresshans/nuages/actions/runs/52245791196/job/161565439249) | Rust 1.95.0, Linux x86_64에서 전체 기능을 켜고 잠금 파일을 고정했다. 작업 공간 빌드는 3분 29초였고 일반 580개, 문서 예제 27개가 통과했다. 별도 환경이 필요한 기본 제외 38개는 모두 해당 실행에서 다시 확인했다. |
| [엔진별 시나리오](reference/p66-cases.csv) | PostgreSQL 17.12와 MySQL 8.4.13 각각 40경로에 SQLite 프로세스 중단·재개를 더했다. 하위 프로세스가 같은 이름으로 재실행된 로그는 한 경로로 센다. 세 DB의 Gallery 복원과 다섯 공급자 검사, 14개 부하 측정 묶음은 따로 확인했다. |
| [외부 앱 설치](https://github.com/progresshans/nuages/actions/runs/52245791196/job/161565438574) | macOS ARM64에서 Rust 1.101.0으로 패키지 CLI, 소스와 고정 Git 앱·모듈을 확인했다. Linux는 API 전용 앱을 각 서버 드라이버 하나만 켜고 생성·충돌·재시작까지 실행했다. |
| [패키지 연습](https://github.com/progresshans/nuages/actions/runs/52245791196/job/161565439056) | 로컬 레지스트리에 한정해 패키지와 버전을 대조했다. 입력된 템플릿 세 종류에서 잠금 파일을 만들고 독립 API와 모듈의 이력을 적용했다. |
| [HTTP 계약과 문서](https://github.com/progresshans/nuages/actions/runs/52245791196/job/161565439067) | 실제 앱 다섯 조합의 JS와 TypeScript 생성물, Node 테스트 49개와 타입 검사, Vite 번들, 전체 기능의 Rust 공개 문서 링크를 확인했다. |
| [실제 소비 앱](https://github.com/progresshans/nuages/actions/runs/52245791196/job/161565439398) | 이전 두 소스와 후보에서 총 다섯 실행 파일을 사용했다. 0.5의 28개 작업을 0.6까지 유지하고 [잠금 실패·재개·복원 후 쓰기](RECOVERY.md#p66-앱별-변경과-기존-서비스-복구)를 확인했다. |

### 병합 전에 바로잡은 동작

- [순번이 다른 DB의 권한 이름 변경](https://github.com/progresshans/nuages/pull/422), [PostgreSQL 제약 이름 복원](https://github.com/progresshans/nuages/pull/429), [SQLite 잠금 사이의 이력 변경](https://github.com/progresshans/nuages/pull/445), [마지막 독립 작업과 계정 UUID 대사](https://github.com/progresshans/nuages/pull/450)를 확인했다.
- [감사 이력의 상세 링크](https://github.com/progresshans/nuages/pull/427)와 [인라인의 오류 재표시](https://github.com/progresshans/nuages/pull/430), [자식 번역과 언어 등록](https://github.com/progresshans/nuages/pull/439), [취소된 파일 작업의 처리 자리](https://github.com/progresshans/nuages/pull/448)를 실제 사용 경로에 맞췄다.
- [현재 앱의 트랜잭션](https://github.com/progresshans/nuages/pull/440) 안에서 별도 연결이 열리는 경로를 차단했다. [단건 결과 중복](https://github.com/progresshans/nuages/pull/441)은 자식 컬렉션을 읽기 전에 거절한다. [최소 Rust에서의 스택 초과](https://github.com/progresshans/nuages/pull/452)는 스택 크기와 기존 검사를 그대로 유지하고 엔진별 실행기와 백필 구간의 대기 상태를 분리했다.
- [이전 통합 빌드](https://github.com/progresshans/nuages/actions/runs/52244213548)에서 실패했던 백필 검사가 후보에서 통과했다. macOS의 동일한 SQLite 앱과 Rust 1.100.1로 별도 측정한 재개 `Future`의 호출 전 크기는 3,952바이트에서 2,664바이트가 됐다. 실제 스택의 최대 사용량과 별개다.

### 브라우저와 운영 한계

Chrome 159에서 [Shop 주문 진행](https://github.com/progresshans/nuages/pull/436)의 202·200·304·승인 후 200을 확인했다. 304 본문이 0바이트 스트림으로 노출될 때도 기존 응답을 재사용한다. 브라우저 실험에는 [선택형 서버](https://github.com/progresshans/nuages/tree/d387e1da7b0a8f8933c49ee1f03b6416f7d09e91)와 [수정한 화면](https://github.com/progresshans/nuages/tree/e3913e10dc86440f850e4871b114243df85c538c)을 사용했다. 후보의 `examples/react` 파일이 이 실험과 동일한지 별도로 대조했다.

macOS의 독립 Orchard 0.6에서 음수 금액을 거절한 422 뒤 입력 보존, 저장 시 비공개 값 생략, 다른 창의 최신 수정을 보존한 409, 비용 조회 403과 담당자 200을 확인했다. 390px에서 입력·비용·이력 화면이 가로로 넘치지 않았다. [이전 시험본](https://github.com/progresshans/nuages/tree/c1d5d82137925a811316216056417dbf5eb643cc)으로 저장한 DB를 후보에서 다시 열고, 두 프로세스가 마지막 부품 한 개를 예약했을 때 한 건만 확정됐다. 브라우저에서 긴급 지정과 처리를 완료한 뒤 생성부터 완료까지 감사 4건, 작업자 전달 1건과 재실행 0건을 확인했다. 예제에는 브라우저가 자동으로 요청한 `/favicon.ico`가 없어 404가 기록됐다.

[성능과 거절률](LOAD.md#p66에서-측정한-조회와-동시성)은 격리된 기본 검증 빌드의 결과다. 로그인 동시성 12에서 엔진별 4건의 503이 있었다. 실서비스 처리량이나 상위 1% 성능을 입증하지 않는다. 실제 메일 수신자·외부 객체 저장소·OAuth 제공자와의 운영 계약, 장기 부하와 다중 서버 중단은 여기서 확인하지 않았다. [공개 발행 전 결정](#발행하기-전에-남은-결정)이 남아 있다.

## P58 독립 앱과 배포 판단

2026-12-27 UTC의 [검증 소스 `0739850f6add`](https://github.com/progresshans/nuages/tree/0739850f6add23b4ef46013508f06d4286f271b8)는 **소스 또는 고정 Git으로 평가할 수 있는 Alpha 개발판**이다. [일반 머지](https://github.com/progresshans/nuages/pull/412)의 두 번째 부모에서 빌드했다. 다른 소스의 결과와 구분하기 위해 같은 버전 문자열을 사용하는 경우에도 커밋을 보관한다. [설치 파일과 지문](PACKAGING.md#p58-후보의-식별자) · [P50에서 이전](UPGRADING.md#p50-앱을-p58로-옮기기) · [발행 전 남은 결정](#발행하기-전에-남은-결정)

### 독립 설치와 소비 앱

- 독립 CLI로 소스 묶음의 HTML 앱과 고정 Git의 API 앱·공용 모듈을 만들었다. 두 앱의 마이그레이션을 한 번 적용한 뒤 재적용 0건을 확인했다. 두 사용자로 생성·수정·비공개 상세·충돌을 확인하고 서버를 정상 종료한 뒤 저장값을 다시 읽었다. Board 생성과 세 템플릿의 격리 레지스트리 설치 경로도 확인했다.
- [수리 접수 앱](../dev/orchard/README.md)에서 이전 27개 API의 응답과 명세를 보존했다. 수리비 선택 입력과 직원 대장 한 경로를 추가했다. 일반 사용자의 대장 조회는 403, 직원의 금액 조회는 성공했다. 접수·권한·감사·미처리 알림을 대조하고 [이전 앱으로 백업을 복원해 새로 쓰기](RECOVERY.md#p58-수리비-추가와-복원-후-쓰기)까지 확인했다.
- macOS ARM64, Rust 1.100.1, SQLite 3.54.0에서 같은 소스 묶음과 이전 실행 파일을 사용했다. Chrome 159로 예상 수리비의 음수 422와 한국어 오류, 175.2 입력 후 대장의 175.20, 미입력과 0의 구별을 확인했다. 두 탭에서 편집할 때 이전 버전은 409였고 먼저 저장한 위치와 담당자의 긴급 지정이 유지됐다. 작성·긴급 지정·수정 세 건만 이력에 남았다. 390px에서 접수 폼과 관리자 대장의 가로 넘침이 없었다.
- Board·Shop·Agenda·Supply 실행 파일의 `describe` 결과를 [클라이언트 생성기](../examples/react/README.md)로 대조했다. Node 24.11.1에서 42건, TypeScript 7.1.2 엄격 검사와 Vite 빌드를 통과했다. React나 Node.js는 기본 HTML 앱의 실행 요건에 포함되지 않는다.

### 원격 통합 결과

[수동 후보 52161393861](https://github.com/progresshans/nuages/actions/runs/52161393861)의 두 작업이 모두 성공했다. 실행 환경은 Ubuntu 24.04 x86_64다.

| 구간 | 실제 결과 |
| --- | --- |
| [작업 공간](https://github.com/progresshans/nuages/actions/runs/52161393861/job/161294924784) | Rust 1.95.0, `--workspace --all-features --locked --profile verify`. 일반 테스트 562건과 문서 예제 21건. 한 번의 Cargo 호출에서 대상 462개를 빌드했다. |
| PostgreSQL 17.12와 MySQL 8.4.13 | 엔진마다 격리된 경로 39개. 앱·작업·계정·공용 모듈·파일·캐시, 서버 마이그레이션과 구간 복사를 같은 실행 파일에서 확인했다. [날짜 열의 실행 계획](ORM_PERFORMANCE.md#p58-네이티브-날짜-조회)도 기록했다. |
| 별도 복구 | SQLite에서 백필 프로세스 중단·재개, SQLite·PostgreSQL·MySQL에서 Gallery의 DB와 파일 복원 후 원본 보존을 확인했다. |
| [선택형 공급자](PROVIDER_TESTS.md) | 5개 테스트로 SMTP 수신기에서 메일 3통의 본문과 첨부, Valkey의 권한별 캐시, RustFS의 문서 수명과 키 충돌을 확인했다. 메일은 러너 안에서 수신했다. |
| [독립 Orchard](https://github.com/progresshans/nuages/actions/runs/52161393861/job/161294925244) | Rust 1.100.1. 0.4 원본·전환본·0.5의 잠금 파일을 유지하고 SQLite 3.45.1, PostgreSQL 17.12, MySQL 8.4.13에서 [잠금 실패와 복구](reference/p58-orchard.csv)를 확인했다. |

일반 실행에서 제외한 37개 이름 중 32개를 별도 실행했다. 같은 테스트 함수가 엔진·이력마다 다른 DB를 사용하므로 39개 경로와 합산하지 않는다. 하위 프로세스도 중복 집계하지 않았다. Agenda의 대규모 목록·대량 읽기·동시 부하, Shop 주문 규모별 측정, Supply 대량 읽기 등 성능 측정 5건은 이 후보에서 실행하지 않았다. [과거 측정](LOAD.md)은 당시 환경에 한정한다.

### 검증 중 수정한 문제와 한계

- [서버 DB 전환](LOCAL_DEVELOPMENT.md#p51-서버-db-검사의-실행-위치-비교)에서 PostgreSQL의 열 타입을 바꾼 뒤 이전 실행 계획이 남을 수 있었다. 마이그레이션 전용 풀의 문장 캐시만 조정했다.
- [UUID와 구조화 문서](https://github.com/progresshans/nuages/pull/398)에서 PostgreSQL이 정규화한 `1e2`와 `100`이 충돌할 수 있었다. JSONB 대상의 일치를 같은 조회에서 DB가 비교한다. 정밀도가 큰 값과 다른 값, 지원 범위 밖의 입력도 확인했다. 기본 스택에서 Linux 테스트가 중단된 경우는 각 시나리오의 Future를 실행 시점에 분리했다.
- [열 복사](https://github.com/progresshans/nuages/pull/412)는 Rust 호출과 CLI 호출의 메모리 내부 타입 표현이 다르다. 저장한 계획 지문과 실제 이어 쓰기를 확인했다. 이력과 원본 값의 대사가 끝나야 필수 열 전환으로 이동한다.

검증한 범위는 합성 데이터와 격리된 서버다. 실제 업체의 전달, 장시간 부하와 다중 서버 장애 복구에는 별도의 운영 근거가 필요하다. [임시 레지스트리](PACKAGING.md#로컬-레지스트리에서-새-앱-설치-검토)에서는 매크로와 고정 Git 입력만 시험용 경로로 연결했다. 원래 매니페스트로 공개 설치하는 절차, 소유권·지원 기간과 운영 배포는 보류한다.

## P50 독립 앱과 배포 판단

2026-12-27 UTC 기준 [`4244ba81652a`](https://github.com/progresshans/nuages/tree/4244ba81652acfc84429de2ea001197af87b52d3)는 **소스 기반 Alpha 평가에 적합한 `0.1.0-dev`**다. 독립 프로젝트에 직접 설치해 새 앱 개발과 기존 앱 이전을 평가할 수 있다. 공개 릴리스, 장기 호환성 보장과 운영 환경의 지원은 보류했다. [소스 식별자](PACKAGING.md#p50-후보의-식별자) · [앱별 변경](ROADMAP.md#p43부터-p50까지-앱을-유지하는-비용) · [호환성 경계](SUPPORT.md#p50을-평가할-때의-지원-경계)

### 독립 설치와 전환

1. macOS ARM64와 Rust 1.100.1에서 [CLI 아카이브](PACKAGING.md#p50-후보의-식별자)를 설치했다. Board와 모듈을 새로 만들고 중복 생성을 거절하는지 확인했다. 최소 HTML 앱과 API 전용 앱은 실제 HTTP에서 생성 201, 다른 사용자 조회 404, 이전 버전 수정 409와 종료·재시작 후 기존 값을 확인했다. API 앱의 일반 의존성에는 MiniJinja가 없었다.
2. 저장소 외부 Orchard 0.3을 P42로 실행한 뒤 **앱과 잠금 파일을 유지**해 P50으로 전환했다. 0.4에 선택 입력과 일정 조회를 추가했다. 기존 24개 작업 ID와 응답 구성을 유지한 채 27개가 됐다. SQLite 3.54.0, PostgreSQL 17.12와 MySQL 8.4.13에서 잠금에 의한 실패, 한 건 재개, 재적용 0건, 신·구 동시 쓰기, 작업 재개·재시작과 별도 백업 복원을 대조했다. [전환과 복구](RECOVERY.md#p50-방문-일정-추가와-이전-시점-복원)
3. Chrome에서 관리자 등록과 오류 후 정정을 확인했다. 너비 390px에서 잘못된 장비 번호로 받은 422의 오류 링크는 해당 입력으로 이동했다. 제목·위치·설명은 유지됐다. 번호와 윤년 날짜를 다시 입력해 저장하고 긴급 처리한 뒤, 버전 2의 감사와 일별 집계 1건을 확인했다. 예제에 없는 `/favicon.ico` 요청은 404였다.

### 통합 검증과 제외한 범위

| 환경 | 확인 결과 |
| --- | --- |
| [GitHub Actions Linux x86_64](https://github.com/progresshans/nuages/actions/runs/52131048241), Rust 1.95.0 | `cargo test --profile verify --workspace --all-features --locked --no-fail-fast`에서 일반 534건과 문서 예제 17건이 통과했다. 실패 0건, 기본 제외 37건이다. |
| macOS ARM64, PostgreSQL 17.12·MySQL 8.4.13 | 아래 범위를 한 번 빌드해 엔진별 격리 DB 24개에서 실행했다. Cargo 대상 133개를 빌드하고 252개를 재사용했다. 인증 제공자는 시험용 응답을 사용했다. |
| 추가 DB 검사 | 같은 실행 파일로 엔진별 Books 전환·Desk Kit 기본 권한 이전·강제 종료 후 백필 재개를 확인했다. 중단 후 재개는 SQLite에서도 확인했다. |

```sh
./db verify pg mysql --board --shop --supply --books --desk --types --queries --tasks \
  --migrations=identity --migrations=keys --migrations=foreign --migrations=inspect --accounts --social
```

서버 DB용 빌드는 위 옵션으로 격리한 빌드 경로와 기존 로컬 DB 설정을 사용했다. 여러 마이그레이션 범위가 동일한 테스트 이름을 사용한다. 테스트 이름 기준으로 Linux 기본 제외 37건 중 **24건**을 별도 환경에서 실행했다. 남은 13개는 부하·대량 조회, 외부 저장소·메일·캐시와 첨부·복원 등 별도 조건을 요구한다. Orchard의 복원과 Gallery의 파일 포함 복원은 별개다. macOS의 `storage` 테스트 링크에서 `__eh_frame`이 16 MiB를 넘어 예외 처리 성능에 영향을 줄 수 있다는 경고가 있었다. 위 검사는 정상 종료했다.

### 통합 중 고친 문제와 남은 일

- [이전 앱 쓰기](https://github.com/progresshans/nuages/pull/373)에서 SQLite가 새 열까지 반환해 기존 모델의 너비와 맞지 않았다. 모델에 선언된 열을 반환하고, 이전 앱이 새 앱의 날짜를 덮어쓰지 않는지 확인했다.
- [관리자 입력](https://github.com/progresshans/nuages/pull/379)에서 응답에서 제외한 일반 값도 비밀번호처럼 가려졌다. 일반 입력의 응답 제외와 비밀값의 입력 처리를 구분했다. [기존 앱 안내](UPGRADING.md#p42-앱을-p50으로-옮기기)
- [진단 검사 선택](https://github.com/progresshans/nuages/pull/377)에서 구현 파일만 변경한 경우도 포함했다. 첫 통합 검사에서는 Supply의 선택 기능이 요구하는 캐시 모듈을 테스트만 빠뜨렸다. [실제 앱과 같은 등록 경로](https://github.com/progresshans/nuages/pull/380)로 고친 뒤 최종 후보에서 다시 확인했다.
- [발행 전 결정](#발행하기-전에-남은-결정)에는 고정 Git 의존성, 배포 권한과 지원 기간, 실제 외부 서비스와 운영 부하가 남는다. 개별 PR에는 [변경별 검사](DELIVERY.md#변경별-검사-고르기)를 적용하고 이 통합 절차를 반복하지 않는다.

## P42 첫 배포 후보 검증

2026-12-27의 [후보 69202e7cdb57](https://github.com/progresshans/nuages/tree/69202e7cdb577806a8de1c1a632d92a80f3f880f)는 `0.1.0-dev`다. 런타임·매크로·CLI와 앱을 함께 검증했다. [전환 방법](UPGRADING.md#p42-후보로-옮기기) · [복원 결과](RECOVERY.md#p42-수리-접수-서비스의-복원) · [소스와 발행 조건](PACKAGING.md#p42-후보의-식별자)

### 독립 프로젝트에서 확인한 동작

1. CLI를 패키지에서 별도 경로에 설치하고 소스 묶음 바깥에 `minimal`·`api` 앱을 각각 만들었다. 새 앱에서 `check --format json`, 이력 생성·확인·적용, 재적용 0건, `check --database`, `describe`를 실행했다. 실제 HTTP 프로세스에서 가입과 로그인, 생성 201, 다른 계정 조회 404, 이전 버전 수정 409, 재조회와 SIGINT 종료를 확인했다. API 전용 앱의 일반 의존성에는 MiniJinja가 없었다. Board와 재사용 모듈은 생성 결과와 기존 경로 거절을 확인했다.
2. 저장소 밖의 수리 접수 앱 Orchard 0.2를 0.3으로 변경했다. 기존 계정·개인 메모·공용 모듈과 새 수리 기능이 한 호스트에서 실행됐다. 등록된 조회로 상태와 우선순위별 합계를 계산했다. 신청자·다른 사용자·담당자·권한 없는 직원의 목록과 그룹을 대조했다. 새 화면과 엔드포인트가 기존 정책, 버전과 감사 이력을 공유했다.
3. 이전 명세의 작업 20개를 경로·메서드별로 대조했다. 응답 스키마가 추가 속성을 허용하지 않아 자산 태그를 기존 응답에 넣지 않았다. 기존 생성 요청에만 선택 입력을 더하고 읽기는 별도 투영으로 제공했다. 추가한 작업은 자산 목록과 상세, 긴급 처리, 권한별 요약이다. 기존 20개 ID와 응답 명세, 나머지 요청 명세가 같았다. 새 명세는 총 24개 작업이다.
4. 실제 브라우저에서 잘못된 태그를 제출했다. 원래 예제의 기계용 오류 코드가 그대로 표시돼 앱에 한국어·영어 문구를 등록했다. 고친 화면에서 오류 링크가 해당 입력으로 이동하고 제목·위치·설명은 유지됐다. 쓰기 전용 태그를 다시 입력해 ` pr-209 `가 `PR-209`로 표시되는지, 담당자가 긴급으로 변경한 뒤 버전 2의 이력에 사용자와 변경 열이 맞는지, 내려받은 집계가 네 건과 일치하는지 확인했다. 모바일 화면은 390×844 브라우저 뷰포트에서 확인했다.

### 검사한 환경

| 환경 | 결과와 제한 |
| --- | --- |
| macOS ARM64, Rust 1.100.1 | 소스와 독립 CLI 설치, Orchard의 SQLite·PostgreSQL 17.12·MySQL 8.4.13 전환, 실제 HTTP·관리자·복원과 신규 설치를 확인했다. 서버 DB는 로컬 OrbStack의 격리 DB와 검증된 TLS 연결을 사용했다. [전환별 집계](reference/p42-orchard.csv) |
| Debian Bookworm ARM64, Rust 1.95.0 | 외부 네트워크를 끈 환경에서 `--workspace --all-features --locked --profile verify`로 일반 테스트 513건과 문서 예제 13건을 통과했다. 기본 제외 35건은 통과 수에 넣지 않았다. 실행 전후 후보의 파일 744개를 대조했다. |
| 같은 Linux, 저장소 밖의 Orchard 0.3 | 독립 Cargo 잠금 파일과 SQLite로 빌드했다. 네 건 설치와 재적용 0건, 제약 확인, `run --no-workers`로 기동·준비 204, 로그인 화면·세션 200과 SIGTERM 종료를 확인했다. |
| 선택형 웹 클라이언트 | [운영 진단 통합본](https://github.com/progresshans/nuages/commit/0d40241f94da8e4369ee4442fbbb75dbbfaea204)에서 Board·Agenda·Supply·Shop의 실제 명세로 만든 JS와 TS 선언 8개를 비교했다. Node 24.11.1의 42건과 TypeScript 7.1.2 엄격 검사, Vite 8.4.4 빌드와 세 화면의 자산 참조·고지를 확인했다. 이 시점의 검사와 후보의 Orchard 브라우저 검사는 별도다. |

**서버 DB의 통합 경로.** 후보 커밋에서 PostgreSQL과 MySQL의 실행 파일을 한 번의 빌드로 준비하고 각각 임시 DB 16개 경로를 확인했다. Board, Shop, Supply, Agenda 모델, Books 기존·신규·압축, 조회, 작업, 마이그레이션 병합·기존 DB 발견·키 변경, 공용 Desk Kit을 쓰는 두 앱의 갱신·압축이다. 이 수치는 Linux에서 제외한 테스트의 개수와 단위가 다르다. 같은 DB 실습을 모든 PR에 붙이지 않는다.

```sh
./db verify pg mysql --queries --board --shop --supply --types --books --desk --migrations=keys --migrations=inspect --migrations=merge --tasks
```

### 통합 검사가 찾은 문제

- [단건 조회](https://github.com/progresshans/nuages/pull/354)에서 행별로 ID를 숨긴 항목을 직접 찾으면 일괄 조회·필터와 결과가 달랐다. 키 입력을 공통 검사하고 저장 직후 허용한 값의 반환은 별도로 보존했다. Rust 1.95에서 캐시된 조회에 전체 조회 Future를 중첩하자 사용자 앱의 타입 계산 한도를 넘었다. 기존 직접 호출을 유지하면서 키 검사만 공유해 같은 앱을 기본 설정으로 실행했다.
- [모델 매크로](https://github.com/progresshans/nuages/pull/355)가 rustdoc의 별도 루트에서 런타임을 찾지 못했다. 같은 패키지는 절대 경로로 해석하고 별칭을 통일했다. 다른 이름으로 가져온 의존성과 명시한 경로도 대조했다. 의도적으로 컴파일되지 않는 예제 8개는 실제 오류 원인도 확인했다.
- [조회 시나리오](https://github.com/progresshans/nuages/pull/356)는 최적화하지 않은 Linux 테스트에서 여러 Future의 저장 공간이 누적돼 스택 한도를 넘었다. 같은 런타임에서 각 단계를 실행할 때 해당 Future를 만들도록 바꿨다. 스택 크기·컴파일러 한도와 기존 판정 조건은 변경하지 않았다.

**범위.** 이 결과는 특정 소스와 예제의 검증이다. 독립 앱을 장기간 운영하거나 공개 레지스트리의 설치, 실서비스의 외부 메일·결제·스토리지 전달, 장애 조치나 전체 OS·CPU 지원을 확인하지 않았다. [발행 전 결정](#발행하기-전에-남은-결정)은 남아 있다.

## P40 관리자와 P41 운영 진단

- [Agenda 관계 선택](https://github.com/progresshans/nuages/pull/349)은 SQLite에서 직원별 후보, 권한을 바꾼 뒤 제출, 인라인 자식과 이름 있는 동작 실패, 버전과 감사 이력의 롤백을 확인했다. HTML 기능을 끈 빌드에서도 비활성·존재하지 않는 대상을 거절했다. PostgreSQL과 MySQL에서 Agenda의 모델 값과 조회 시나리오를 실행했다. 모든 브라우저 상호작용을 각 엔진에서 재현한 것은 아니다.
- [앱 검사](https://github.com/progresshans/nuages/pull/350)는 서로 독립적인 경로와 모듈 진단, 잘못된 설정의 민감한 값 생략, CLI 인수 전달과 일반·배포 검사의 차이를 확인했다. 실제 Agenda에서 없는 SQLite 파일을 만들지 않았고, 준비된 DB를 대조한 뒤 인덱스 하나를 제거한 별도 시험에서는 원인을 점검할 명령을 안내했다. 각 읽기 검사 전후에 DB 파일 내용이 같았다.
- [직원용 테스트 도구](https://github.com/progresshans/nuages/pull/351)는 직접 권한 저장 중 실패했을 때 기존 계정을 변경하지 않고 신규 계정·권한·감사를 함께 취소했다. Board와 Supply의 공용 공지에서 사용자별 응답과 편집 거절 뒤 기존 상태를 확인했다. [선택한 조회의 SQL 횟수](API.md#테스트-계정과-브라우저-준비)는 확인하고 결과와 오류를 그대로 사용했다.
- [자동 작업 보류](https://github.com/progresshans/nuages/pull/353)는 로컬 알림, 실행 대기 작업과 예약 작업을 HTTP와 별도로 확인했다. 명시적인 작업 명령과 기본 서버 동작은 유지한다. [복원본의 처리 기록](RECOVERY.md#p42-수리-접수-서비스의-복원)
- 운영자가 확인할 [기존 앱 전환 방법](UPGRADING.md#p40과-p41의-관리자와-운영-명령)과 [진단 출력 형식](OPERATIONS.md#앱-선언과-배포-설정-검사)을 제공한다. 정상 진단 결과가 배포를 승인하거나 장애 복구 성공을 보증하지는 않는다.

## P35부터 P39까지 소비 앱과 기존 데이터

[P34 비교](RESEARCH.md#p34-이후-독립-서비스-비교)에서 확인한 문제를 실제 앱과 격리한 DB에 적용했다. 아래 결과는 기능별 브랜치에서 확인한 범위다. [후보 전체의 설치](PACKAGING.md)와 운영 지원은 별도로 판단한다.

| 변경 | 실행한 경로와 관측 |
| --- | --- |
| [P35 권한 적용 보고서](https://github.com/progresshans/nuages/pull/340) | SQLite·PostgreSQL 17.12·MySQL 8.4.13에서 6개 상품 중 허용한 4개를 두 그룹으로 집계했다. 한 SQL의 합계가 5와 11이었다. Supply에서 재고 부족과 발주 기준별 합계를 직원 권한으로 확인했다. |
| [P36 필드](https://github.com/progresshans/nuages/pull/342)와 [Supply](https://github.com/progresshans/nuages/pull/348) | Books 저자 코드와 품번을 저장하고 다시 편집했다. HTML·관리자·JSON·직접 저장과 동등 조건은 SQLite에서, 공백이 있는 품번과 재고 변경은 세 DB에서 확인했다. 기존에 서로 다른 키를 자동으로 합치지 않았다. |
| [P37 명세](https://github.com/progresshans/nuages/pull/341) | 읽기 리소스를 추가하고 순서를 바꿔도 기존 작업 6개의 ID를 유지했다. Board와 Agenda의 생성 코드와 타입을 실제 출력에 대조하고 원문 입력 11개, 공백 제거와 사용자 정의 변환에 대한 클라이언트 처리를 확인했다. |
| [P38 열별 권한](https://github.com/progresshans/nuages/pull/343) | 세 DB에서 같은 200페이지의 ID·순서·숨김·다음 페이지를 대조했다. 전체 행 규칙에서는 SQL 1회, 반환 4,001행과 판단 4,001회였다. 제목과 무관한 열만 제한한다고 선언하면 1회, 21행, 20회였다. 제한 대상 검색·필터·정렬은 판정을 유지했다. |
| [P38 일괄 키](https://github.com/progresshans/nuages/pull/347) | 같은 6개 위치를 개별 조회하면 SQL 6회와 5행, 일괄 조회하면 1회와 4행이었다. 세 DB에서 중복과 누락, 조직별 UUID 범위, 2,002개 입력과 관계 확장을 검사했다. Supply의 직원 재고 조회에도 적용했다. |
| [P38 MySQL 목록](https://github.com/progresshans/nuages/pull/345) | Board의 이전·재시작과 세 DB의 계정 열, 서버 DB의 복수·선택 참조를 확인했다. [독립 서비스의 네 번 측정](ORM_PERFORMANCE.md#mysql에서-작성자를-표시하는-페이지)은 작성자가 적은 사례에서 큰 비용을 줄였으나 일부 검색에서는 비용이 증가했다. |
| [P39 기존 DB](https://github.com/progresshans/nuages/pull/344) | 세 DB에서 필요한 두 열을 읽고 키 검사와 쓰기 금지를 확인했다. Books의 실제 예제는 SQLite 원본 파일 바이트가 그대로였다. P34의 SQLite 20개 표본을 다시 조사하니 완전한 초안 6개, 일부 지원 2개, 건너뜀 12개로 원인을 구분할 수 있었다. |
| [P39 무결성](https://github.com/progresshans/nuages/pull/346) | Books의 실제 CLI로 세 DB마다 모델 6개의 선언을 조회했다. 적용 전 검증은 거절되고 적용 후 통과했다. 검증 전후 이력이 같고 재적용은 0건이었다. 서버 DB의 기존·신규·압축 설치와 키 추가·제거, SQLite의 분기 충돌과 부분 인덱스 거절을 확인했다. |

SQL 한 번은 외부 네트워크 왕복 한 번을 보장하지 않는다. 운영 데이터의 분포, 원격 네트워크와 연결 경합은 [성능 자료](ORM_PERFORMANCE.md)의 한계와 함께 판단한다. P39 당시에는 PostgreSQL 네이티브 불리언, 임의의 복합 기본 키, 조건부 고유 선언과 이미 각각 배포한 임의 이력의 자동 합류를 다루지 않았다. 이후 추가한 범위는 [P50 지원 경계](SUPPORT.md#p50을-평가할-때의-지원-경계)에 따른다.

## P34 독립 설치와 운영 복구

2026-12-27 UTC에 [후보 `e9dac033623a`](https://github.com/progresshans/nuages/tree/e9dac033623a3eda3a1730922f15593c3e2294b9)를 **소스와 고정 Git 커밋으로 설치해 평가할 수 있는 개발판**으로 판단했다. 독립 서비스에서 신규 설치, 기존 데이터 이전과 장애 복귀를 확인했다. [P30 이후의 Django 비교](RESEARCH.md#p30-이후-django와-공개-api-재검토)에서 남은 장기 운용·확장 생태계·지원 정책의 차이는 유지된다.

### 설치부터 수리 접수 서비스까지

1. [패키지 도구](PACKAGING.md)로 소스 묶음, CLI와 매크로 아카이브, 의존성 목록을 만들고 네 파일의 SHA-256을 확인했다. macOS 27.2.1 ARM64와 Rust 1.100.1에서 아카이브를 푼 CLI를 의존성 캐시로 오프라인 설치했다. 새 디렉터리에 기본 Board, 최소 HTML 앱, API 전용 앱과 모듈을 만들고 같은 이름으로 다시 생성해 기존 파일이 그대로 남는지 확인했다.
2. HTML 앱과 Board는 압축을 푼 소스, API 앱은 `--rev`로 지정한 위 커밋을 사용했다. 앱별 `Cargo.lock`과 `cargo metadata --locked`로 런타임·매크로의 출처를 확인했다. API 앱의 일반 의존성에는 MiniJinja·이미지·객체 저장소가 없었다. 세 앱 모두 명세 생성, 빈 SQLite 설치와 재적용을 거쳤다. 실제 HTTP로 Board와 API 앱의 소유자 수정, 권한 밖 조회 404, 오래된 수정 409와 재시작 후 버전 2를 확인했다.
3. 최소 HTML 앱에 독립 모듈과 수리 접수 모델을 추가했다. 일반 신청자는 자기 요청만 보고 완료 전까지만 수정할 수 있다. 직원 자격과 처리 권한이 있는 담당자만 전체 목록을 보고 요청을 완료할 수 있다. 승인되지 않은 완료는 403이었고 관리자가 처리한 뒤 버전은 3이었다. 생성·수정·완료의 요청 ID와 감사를 대조하고 `jobs`를 두 번 실행해 로컬 알림이 하나만 남음을 확인했다.
4. 두 번째 버전에서 우선순위 열을 추가했다. 유효하지 않은 채움값은 미리보기에서 거절됐다. 별도 쓰기 연결로 잠금을 유지한 채 적용하면 오류가 났고, 열이나 적용 이력·감사가 일부만 저장되지 않았다. 잠금을 해제한 뒤 한 건을 적용했다. 기존 행은 1, 새 행은 2였다. 이전 백업과 코드를 별도 경로로 복원해 접근 권한과 기존 감사 네 건을 대조했다. `jobs`는 알림을 다시 발송하지 않았다. 새 버전의 두 요청과 감사 다섯 건도 보존됐다.
5. Cargo가 없는 실행 환경을 확인하기 위해 바이너리와 이력만 복사하고 `PATH`에서 도구를 제외했다. 비어 있는 DB에 이력 세 건을 적용하고 다시 실행할 때는 0건이었다. 루프백 리스너에 HTTPS 공개 출처와 해당 Host를 지정했다. 기동·준비 204, 가입 화면·세션 200, 보안 쿠키와 정상 종료를 확인했다. 실제 TLS 종료 프록시를 배포하지 않았다.

### 환경별 결과와 범위

| 환경 | 확인한 내용 |
| --- | --- |
| Debian Bookworm ARM64, Rust 1.95.0 | 외부 네트워크를 끈 상태에서 독립 수리 접수 앱을 자체 잠금 파일로 빌드했다. 이전 세 건, 재적용 0건, 실제 HTTP 상태와 SIGINT 종료를 확인했다. |
| 같은 Linux 환경의 저장소 검사 | `--locked --profile verify --all-features`로 일반 검사 498건, 문서 예제 11건을 확인했다. 일반 실행에서 제외한 35건은 이 수치에 넣지 않았다. 별도 환경에서 실행한 경로는 아래에 구분했다. |
| macOS ARM64, SQLite 3.54.1, PostgreSQL 17.12, MySQL 8.4.13 | [격리 DB](LOCAL_DEVELOPMENT.md)별 22개 경로를 확인했다. Board·Shop·Supply·Agenda, Books의 기존·신규·압축 이력, 공용 모듈을 쓰는 두 앱의 전환·압축 이력, 조회·캐시·첨부·작업, UUID 계정과 이전·직원 인증·소셜 로그인·가입을 포함한다. 인증 제공자는 시험용 응답을 썼다. |
| DB와 파일, 작업 복구 | 세 DB마다 백업·별도 복원과 변경 후 원본 보존을 대조했다. [P30 Agenda에서 후보로 전환](RECOVERY.md#p34-agenda-후보-전환과-복원)할 때 문의 테이블만 추가됐다. 계정·프로필·예약·비공개 첨부·감사와 대기 작업을 보존했다. SMTP 451 이후 같은 작업의 발송을 한 번 수락했다. 이전 백업에 남은 작업은 영수증과 대조하고 중지해 중복 발송을 막았다. |
| 부가 서비스 및 종료 | 격리한 Valkey와 RustFS에서 캐시와 S3 호환 첨부·충돌 처리 세 건을 확인했다. HTTP 종료와 발송 중단·재조정 등 운영 검사 네 건, 철회·롤백·응답 유실을 다룬 Agenda 발송 검사 세 건을 실행했다. [운영 중 관측](RUNTIME.md) · [동시 요청 측정](LOAD.md#p34-동시-요청과-보고서) |

[첫 후보와의 차이](https://github.com/progresshans/nuages/compare/97ce6265e5b7f11b622ea4b7865727ee6945cf90...e9dac033623a3eda3a1730922f15593c3e2294b9)는 저장 계층 **테스트 실행 방식**과 문서·측정 자료다. Linux에서 조회와 작업 큐 검사의 큰 비동기 호출이 기본 스택을 초과했다. 각각 같은 런타임에서 상위 시나리오를 차례로 실행하도록 바꾸고 중첩된 동시성 검사를 유지했다. 변경한 테스트 대상 150건을 다시 실행해 앞서 통과한 다른 대상 348건과 합산했다. 격리 DB에서도 바뀐 두 경로를 다시 확인했다. 앱·라이브러리와 잠금 파일이 같은 이전 검사는 재사용했다. macOS의 최적화하지 않은 `storage` 테스트 링크에서는 큰 `__eh_frame`으로 예외 처리 성능에 영향을 줄 수 있다는 경고가 남았다.

후보의 [Rust 외부 패키지 454개와 React 잠금 항목 68개](DEPENDENCIES.md#p34-후보의-소스와-고지)의 라이선스 선언을 확인했다. GitHub 비공개 취약점 제보 설정은 활성화돼 있었다. 새 보안 감사, 모든 재배포물의 법적 검토 또는 제보 처리 시간의 검증까지 수행한 것은 아니다.

**운영과 발행은 보류한다.** 동시 로그인 12건의 시험에서 엔진별 24건 중 4건이 비밀번호 처리 한도로 503을 받았다. 배포 대상에서 부하와 지연을 다시 측정해야 한다. SMTP는 로컬 수신기로, S3와 공유 캐시는 로컬 서비스로 확인했다. 외부 업체의 전달 보장, 실서비스 트래픽과 장기 복구 목표는 검증하지 않았다. [의존성과 고지](DEPENDENCIES.md#p34-후보의-소스와-고지), [비공개 제보](../SECURITY.md), [지원 범위](SUPPORT.md#p34-후보별-지원-범위), [발행 전 결정](#발행하기-전에-남은-결정)을 함께 본다.

## P33 프로젝트 생성과 개발 서버

macOS ARM64, Rust 1.100.1에서 로컬 소스를 참조하는 독립 HTML 앱과 API 전용 앱을 생성했다. 두 호스트에 같은 모듈을 설치하고 다른 사용자의 접근 404, 부분 수정 200, 오래된 버전 409와 HTML 사용 여부를 확인했다. API 전용 일반 의존 그래프에 MiniJinja·이미지·객체 저장소가 없었다.

| 개발 빌드 | 경과 시간 | 새로 컴파일한 Cargo 대상 | 누적 debug 사용량 |
| --- | ---: | ---: | ---: |
| 비어 있는 출력 폴더에서 최소 HTML 앱 | 20.70초 | 230 | 710,524 KiB |
| 같은 출력 폴더에서 API 앱과 공용 모듈 | 6.22초 | 4 | 878,888 KiB |
| HTML 호스트에 모듈과 필드 추가 | 1.27초 | 3 | 949,780 KiB |
| HTML 앱만 수정 | 0.97초 | 2 | 949,780 KiB |

패키지 캐시는 그대로 사용했다. 동시 빌드 작업 6개, 증분 컴파일과 디버그 정보는 이 측정에서 껐다. 생성 앱의 일상 기본값과 다르며 한 번의 관측이다. Cargo의 `compiler-artifact`에서 `fresh=false`인 대상 수와 `du -sk`의 할당량이다. 앱만 수정했을 때는 앱 라이브러리와 실행 파일만 다시 컴파일했다.

- `nuages dev`에서 컴파일 실패 후 기존 HTTP 응답을 세 번 확인했다. 수정부터 새 응답까지 감시·빌드·종료·시작을 포함해 2.89초가 걸렸다. 잘못된 Cargo 설정도 이전 서버를 유지했다. SIGINT와 SIGTERM 후 포트를 다시 열 수 있었다. macOS에서 이미 종료된 프로세스 그룹의 신호 오류를 재현해 수정했다.
- 잘못된 필드와 리터럴, 미리보기에서는 이력을 바꾸지 않았다. 적용 후 기존 메모의 순위 -6, 새 메모의 기본값 42와 재적용 시 변경 없음, 첫 파일 보존을 확인했다.
- `nuages check`는 중복 등록 두 곳의 파일명과 줄을 표시했다. 경로·리소스 검사 22개, CLI 생성·모듈·단위 검사 19개와 프레임워크 명령 검사 8개를 실행했다. 테스트 도움말의 임시 SQLite 예제를 메모 앱에 넣어 실제 사용자 목록 요청과 SQL 관측을 확인했다.

## P32 브라우저 클라이언트

- 네 앱의 실제 OpenAPI에서 JS와 타입 선언을 각각 생성하고 `--check`로 대조했다. Node.js 24.11.1에서 39개 테스트, TypeScript 7.1.2 엄격 검사와 Vite 8.4.4 정적 빌드를 실행했다. 의존성·프로젝트 고지 파일을 확인했다.
- 로컬 Chrome에서 Board 두 탭은 같은 글을 수정해 200·409를 받았다. 최신 버전 2에서 수정할 값을 선택하고 200으로 버전 3을 저장했다. Supply는 상품명 검색 결과에 품번을 함께 표시하는 v2에서 상품명만 표시하는 v1으로 전환했다.
- Shop은 두 번째 행 수량 합산 오류 422를 해당 행에 표시했다. 수정 후 201과 재전송 200이 같은 영수증을 반환했다. 실제 클릭에서 발견한 감소 버튼의 정수 연산 오류를 수정하고 2→1→2→1을 확인했다. 컴포넌트 수정과 원복 뒤에도 장바구니 수량 3·2가 유지됐고 주문 총액은 16,800원이었다.
- Agenda의 프레임워크 독립 호출로 비회원 문의를 두 번 제출해 200 두 번과 DB 한 행을 확인했다. 이 결과는 로컬 개발 및 정적 빌드 미리보기다. 운영 배포와 별도 SSR 런타임은 포함하지 않는다.

## P31 요청과 외부 입력

- SQLite에서 미들웨어·정적 자산·문의·웹훅 검사 17개와 서버 종료·본문 시간 초과 검사 두 개를 실행했다. 조기 응답·오류·실제 응답 없이 취소한 경우의 정리 순서를 확인했다. HTML을 끈 Shop과 Agenda에서도 JSON 경로를 실행했다.
- SQLite·PostgreSQL 17·MySQL 8.4에서 [Agenda](../examples/agenda/tests/types/inquiries.rs)와 [Shop](../examples/shop/tests/commerce/delivery.rs)의 동시 중복 요청과 소유자·직원 권한을 확인했다. 기존 접수 한 건에 작업 한 건, 처리 후 구매자 알림 한 건과 해당 감사만 남았다. 권한 회수로 멈춘 작업은 원인을 고치고 명시적으로 재개했다.
- 기존 SQLite 앱 두 개를 로컬 HTTP로 전환했다. Agenda에 같은 문의를 두 번 전송해 한 건만 저장했다. Shop에 독립적으로 서명한 알림을 동시에 전송해 204 두 건과 접수 한 건을 확인했다. 키를 제거한 작업자로 두 번 실행해 알림 한 건을 확인한 뒤 다시 띄워 기존 주문·입장과 새 데이터를 대조했다. 모의 배송사만 사용했다.

## P30 가입과 직원 권한

[P30 재검토](RESEARCH.md#p30-이후-django와-공개-api-재검토)에서 일반·관리 목록 설정과 프로필·반복 입력의 차이를 정리했다. SQLite에서 입력·목록 관련 31개와 리소스 조회 7개 검사를 실행하고, Agenda의 명찰과 조회 동작은 두 격리 서버 DB에서도 확인했다.

- [Agenda](../examples/agenda/tests/types/profile_signup.rs)와 [Supply](../examples/supply/tests/restock/rights.rs)에서 SQLite·PostgreSQL 17·MySQL 8.4로 이전 프로필과 계정 권한, 새 가입, 소유자 제한, 권한 변경 전 열린 화면과 감사 이력을 점검했다. HTML을 끈 SQLite Agenda에서도 같은 가입 설정을 사용했다.
- 별도 P27 SQLite 앱을 `signup-profile`이 켜진 Agenda 실행 파일로 전환했다. 추가 DDL은 없었다. 기존 프로필 유지, 프로필이 없는 기존 계정의 첫 작성, 필수 명찰 누락과 수정 후 생성 및 재제출(422·201·409), 타인 조회 404, 프로세스 재시작 뒤 한 행 유지를 실제 HTTP에서 확인했다.
- [프로필 저장 실패](../crates/nuages/tests/storage/signup_profile.rs), [이메일 확인 충돌](../crates/nuages/tests/storage/login/profile.rs), 소셜 가입과 기존 로그인·연결 및 복구 검사는 로컬 시험 계정과 모의 제공자로 수행했다. [OIDC 가입과 연결](../crates/nuages/src/auth/social/oidc_tests/enrollment.rs)은 두 격리 서버 DB에서도 실행했다. 실제 외부 계정과 메일 발송은 사용하지 않았다.

## P29 관리자 화면과 권한

- [Supply 관리 업무](../examples/supply/tests/restock/desk.rs)와 [Agenda 발표 심사](../examples/agenda/tests/types/presentations.rs)를 SQLite, PostgreSQL 17, MySQL 8.4에서 실행했다. 발주 승인 일부 실패와 재고 목록 편집의 전체 취소를 구분하고, 직접 변경·읽기 전용 표시·발주 이력·심사 후 재편집을 확인했다.
- SQLite의 [계산 열 검사](../crates/nuages/tests/storage/admin/computed.rs)는 1행과 4행에서 각각 조회 3회였다. 실제 Agenda 심사 목록은 발표 신청 한 건과 여러 행사에 속한 여섯 건에서 각각 조회 4회였다. 세션 갱신 쓰기와 구분해 `measure_queries`의 `fetches`를 비교했다. 이 측정은 해당 화면에 행별 추가 조회가 없음을 확인하며 다른 앱의 조회 비용을 보장하지 않는다.
- 템플릿 교체 후 예전 이미지 첨부 컨트롤의 표시 문제를 수정했다. UI 단위 검사 17개와 관리자·목록·인라인·번역 관련 저장소 검사 32개가 통과했다. [전환 안내](UPGRADING.md#p29-관리자-화면과-권한)

## P28 반복 입력과 자식 저장

[폼셋](MODELS.md#여러-행을-받는-formset) · [부모·자식 편집](WEB.md#일반-폼과-api의-자식-저장) · [전환 안내](UPGRADING.md#p28-반복-입력과-자식-저장)

- SQLite와 격리된 PostgreSQL 17, MySQL 8.4에서 [Shop](../examples/shop/tests/commerce/checkout/browser.rs)의 부분 입력과 합산 오류, 주문 저장과 JSON 재전송을 확인했다. 재고 12개에서 같은 상품 2개와 1개를 주문해 재고 9개, 주문과 항목 및 주문 감사 각 한 건이 남았다. [Agenda](../examples/agenda/tests/types/event_submissions.rs)에서 다른 행사·권한·중간 행 오류와 오래된 버전을 거부한 뒤 정상 편집과 감사 요청 ID를 대조했다.
- SQLite에서 [인라인 검사](../crates/nuages/tests/storage/inline/children.rs)는 삭제 권한만 있는 행도 선택을 해제한 상태에서 소속과 버전을 확인했다. 두 앱의 HTML 기능을 끈 구성에서도 기존 JSON 흐름을 실행했다.
- P27 `bfcd99d`에서 만든 별도 SQLite 앱 두 개를 로컬 HTTP로 전환했다. 추가 DDL 없이 기존 주문과 입장 영수증을 재사용했다. Shop에서 중간 줄을 비우고 합산 오류를 고친 후 API로 다시 제출했다. Agenda에서 기존 자식 삭제와 뒤 행의 버전 충돌을 함께 보낸 경우 409로 전체 변경을 취소했다. 버전을 바로잡아 저장한 다음 두 앱을 종료하고 다시 띄워 결과를 확인했다.

이후의 독립 설치·운영·복원은 [P34](#p34-독립-설치와-운영-복구)에서 확인했다.

## P27 모델, 폼과 API

[폼과 전송 구조체 선택](API.md#p27-폼과-api-선언-선택하기) · [모델 기반 입력](MODELS.md#p27-모델의-입력-규칙을-폼에서-좁히기) · [업그레이드](UPGRADING.md#p27-모델-폼과-api) · [P28 이후 계획](ROADMAP.md#p27부터-p34까지-풀스택-개발)

2026-12-27 UTC에 macOS ARM64, Rust 1.100.1에서 [P26](https://github.com/progresshans/nuages/tree/75f1e15fe5ea463bab199a46f5f07b11086f1f46)과 [P27 기능 병합본](https://github.com/progresshans/nuages/tree/bb6ab54eef352f2569a4fc2ad058d55d20adf152)을 비교했다. 실제 실행한 통합 소스의 Git 트리가 기능 병합본과 일치했다. [CI 선택](DELIVERY.md#4-pr의-가벼운-ci)과 아래의 로컬 검사를 구분한다.

### 앱 전환과 선언 비교

Shop과 Agenda의 HTML·SQLite·PostgreSQL·MySQL 기능을 켜고 Agenda 디렉터리도 등록했다. 각 버전의 `describe` 결과에서 경로, 메서드, 작업 이름, 매개변수 이름·위치, 인증 방식과 응답 상태 집합을 대조했다. 이 항목들은 그대로였다. 숫자 ID의 경로 매개변수에는 실제 상한이 추가됐다. 두 앱 모두 기존 SQLite 이력 파일은 바이트 단위로 유지됐고 적용할 추가 단계는 0건이었다.

| 앱 | 경로 / 작업 | 명세가 바뀐 작업 | `describe` 출력 크기 |
| --- | ---: | ---: | ---: |
| Shop | 17 / 19 | 18 | 86,920 → 112,159바이트 |
| Agenda | 32 / 60 | 55 | 269,009 → 316,899바이트 |

크기는 들여쓰기를 포함한 CLI 출력이다. 같은 키가 여러 곳에 쓰여 상한과 텍스트 제약을 명시하면 문서가 커진다. 실행 중 한 응답의 크기나 실제 전송량으로 해석하지 않는다.

### 실제 HTTP와 데이터 보존

각 앱에 새 SQLite 파일을 준비하고 P26 서버에서 두 사용자를 가입시켰다. Shop은 주문, Agenda는 행사와 발표·입장 영수증을 만들었다. 같은 DB와 원래 이력 디렉터리에서 P27 서버를 다시 시작했다. 실제 로컬 포트에 세션·Origin·CSRF가 있는 요청을 보냈다. 두 앱 모두 이전 요청의 재전송에서 기존 영수증이 돌아왔다. 권한이 없는 계정의 실행도 거부됐다.

| 대상 | 시도한 잘못된 입력 | 서버에서 거부 | 독립 스키마 검사에서 거부 |
| --- | --- | ---: | ---: |
| Shop 주문 | 문자열 수량 12개 사례와 상품 키 4개 사례. 부호·선행 0·숫자 타입·범위 초과 등을 포함한다. | 16 / 16 | 16 / 16 |
| Agenda 발표 | 발표명 6개, 트랙 3개, 금액 7개, 정원 7개와 서버 전용 잔여 좌석 입력 | 24 / 24 | 23 / 24 |

- 독립 검사에는 Python jsonschema 4.25.1의 Draft 2020-12 검증기를 썼다. 유일한 차이는 정원 `1.0`이었다. 수학적으로 정수지만 기존 Rust 입력은 JSON 정수 토큰을 요구한다. `x-integer-token`으로 그 의미를 문서화했다. 이 표는 선정한 사례의 결과다. 임의의 스키마와 모든 업무 규칙이 일치한다고 보장하지 않는다.
- 잘못된 요청은 422와 해당 필드·배열 위치를 돌려줬다. 별도로 배지 오류 3건을 거부했다. 독립 SQL로 Shop의 상품별 재고·주문 및 항목 수, Agenda의 발표·요금·정원·잔여 좌석과 입장 건수가 그대로임을 확인했다.
- 같은 키로 올바른 주문을 다시 보내 새 주문을 한 건만 만들고, 한 번 더 보내도 재고가 추가 차감되지 않았다. Agenda에서는 120자 한글 제목, 48자 코드, 최대 `u32` 정원과 소수 둘째 자리의 최대 금액으로 등록했다. 공백을 포함한 제목을 유지했고 `"0"`은 `"0.00"`으로 응답했다.
- 별도 Cargo 프로젝트에서 문서의 `talk_form`과 `preview_route`를 컴파일하고 실행했다. HTML 인코딩과 JSON의 숫자 변환, 로그인 후 유효한 윤일과 기본값 적용, 잘못된 날짜와 알 수 없는 키의 오류 위치, 객체가 아닌 요청의 400을 확인했다.

### 환경별 통합 검사

- [Shop 주문과 승인](../examples/shop/tests/commerce/checkout.rs), [주문·재전송과 지출 보고서](../examples/shop/tests/commerce/workload.rs), [Agenda 발표와 입장](../examples/agenda/tests/types/talks.rs)을 각각 격리한 SQLite·PostgreSQL 17.12·MySQL 8.4.13에서 실행했다. 9개 실행이 모두 통과했다. Shop의 이미지 주문과 일반 JSON은 같은 잘못된 수량에 같은 항목 위치를 보고했다.
- 로컬에서 입력 파싱 단위 검사 3개와 저장·폼·DTO·HTTP 관련 검사 40개를 실행했다. [요청과 응답별 재귀 참조](../crates/nuages/tests/storage/dto/references.rs)와 중첩 필드의 역직렬화 오류, 동적 이름을 노출하지 않는 동작을 포함한다.
- Board와 Supply는 실제 앱 명세로 [선택형 클라이언트](../examples/react/README.md)를 다시 생성하고 `--check`로 대조했다. 기존 명세는 이전과 바이트 단위로 같은 코드를 만들었다. 생성기와 클라이언트의 Node 테스트 23개를 실행했다. React 브라우저 렌더링과 P32의 타입스크립트 생성은 이 검사에 포함하지 않았다.

## P26 성능과 공개 API

[ORM과 실행 계획](ORM_PERFORMANCE.md) · [공개 조회 API](MODELS.md#필요한-열을-벡터로-받기) · [변경 안내](UPGRADING.md#p26-성능과-공개-api) · [안정화 범위](SUPPORT.md#p26-데이터-api-안정화-범위)

2026-12-27 UTC에 [P25](https://github.com/progresshans/nuages/tree/48e9b0d83b298e17559481ebc871f9f601b1dcf1)에서 [P26](https://github.com/progresshans/nuages/tree/c15849127cecf46acc4d994478b5b26513e79c6b)까지 실제 소비 코드의 동작을 확인했다. macOS 27.2.1 ARM64, Rust 1.100.1, SQLite와 OrbStack의 PostgreSQL 17.12·MySQL 8.4.13을 사용했다. 서버 DB의 쓰기와 DDL은 `./db test`와 동일한 임시 DB 생성기로 격리했다.

### 독립 앱으로 버전을 올리는 과정

`nuages new fieldnotes`로 저장소 워크스페이스 밖에 별도 게시판을 만들었다. 공개 API와 앱 자체 Cargo.lock을 사용했다. 기본 기능의 빌드·언어 서버 검증과 별도로 PostgreSQL·MySQL 기능도 켜서 두 버전의 릴리스 실행 파일을 준비했다.

1. 기존 앱의 첫 이력을 적용했다. 실제 로컬 HTTP 서버에서 두 사용자가 가입하고 로그인했다. 작성자가 작은따옴표와 한글을 포함한 초안을 만들었고 다른 사용자에게는 같은 글이 404였다.
2. 새 앱에 선택적 `subtitle`과 독립 상품 모델을 추가했다. 2번 이력을 작성하고 `migrations check`를 통과한 뒤 격리 DB에 이름이 같은 별도 테이블과 식별용 행을 만들었다. 실제 `apply`가 세 DB 모두에서 구조 충돌을 보고했다. 첫 이력만 적용된 상태에서 글 ID 1, 작성자, 내용·버전·공개 상태와 충돌 테이블의 행을 SQL로 대조했다.
3. 충돌 테이블을 새 이름으로 보존한 뒤 같은 이력으로 `plan`과 `apply`를 다시 실행했다. 1·2번 원본 이력 파일은 바이트 단위로 그대로였고 두 번째 적용은 변경 0건이었다. 새 부제는 NULL, 이전 글의 내용은 그대로였다. 재로그인 후 다른 사용자는 계속 404를 받았다. 작성자가 부제를 수정하자 버전이 1 → 2로 올랐고 다음 글은 ID 2를 받았다.
4. 상품 관리 명령에서 [실제 조회와 할당](ORM_PERFORMANCE.md#조회와-json-할당)을 확인했다. 게시판 리소스를 일반 저장 모델처럼 조회하는 시도는 거부됐다.
5. `squash 2` 미리보기와 저장한 명세가 일치했다. 기존 설치에서는 `--squashed` 전환을 거부하고, 같은 파일을 가진 별도 빈 DB에서는 2번 한 건으로 설치했다. 관리 명령으로 채운 상품 보고서가 같고 기존 글은 원래 DB에만 남았다.

복구 검사는 이력 적용 전 실물 테이블 충돌을 대상으로 했다. DB 내부 작업 도중 전원이 끊어지는 모든 경우를 포함하지 않는다. 일부 DDL이나 데이터 이전이 끝난 경우에는 [단계별 복구 안내](RECOVERY.md#p25-기존-db와-이력-복구)를 따른다.

### 검사와 비용의 경계

- 세 DB에서 [조회 계획](../crates/nuages/tests/storage/reports/explain.rs), [선택 열과 집합](../crates/nuages/tests/storage/reports/projections.rs), 권한과 조직 경계를 확인했다. SQLite에서 [중첩·동시 측정과 잘못된 행](../crates/nuages/tests/storage/resource_reads/measurement.rs)을 검사했다. 잘못된 키를 포함한 777행 조회는 오류를 반환했고, 같은 스냅샷의 후속 조회로 나머지 465행의 값을 검증했다.
- [기능별 PR 검사](DELIVERY.md#4-pr의-가벼운-ci)와 위 로컬 앱·서버 DB 실행을 구분한다. 상시 CI에 빌드 시간·메모리 수치와 부하 실험을 추가하지 않았다.
- SQLx·풀 교체, 운영 환경의 처리량 및 p99, 다른 OS에서의 성능과 crates.io 배포는 이번 결과에 포함되지 않는다.

## P25 기존 프로젝트와 장기 유지

2026-12-26 UTC에 macOS ARM64와 Rust 1.100.1에서 SQLite, OrbStack의 PostgreSQL 17.12와 MySQL 8.4.13을 사용했다. 모두 격리된 임시 DB였다. [기능 병합본](https://github.com/progresshans/nuages/tree/6a8e00ac4376b233e8e50750dce662b35c8e88ed)과 같은 Git 트리에서 아래 모델 초안과 Books의 실제 실행 파일을 확인했다. 같은 소스에서 `./db verify sqlite pg mysql --books --desk --migrations=data --migrations=squash`의 29개 실행 묶음이 통과했다. 결과는 이 데이터와 버전에 한정한다.

### 기존 DB에서 생성한 모델로 읽기

세 엔진에 각각 SQL로 [예제와 같은 두 테이블](EXISTING_DATABASES.md#모델-초안-생성)을 만들었다. SQL에 직접 기록한 책 세 권 중 두 권은 한 출판사를 참조하고 나머지 한 권에는 출판사와 메모가 없다. DB 기본값은 `stock DEFAULT 0`이다.

1. Books의 `inspectdb legacy_book legacy_publisher`를 실행했다. 테이블 인자 순서를 바꿔도 세 엔진 모두 같은 742바이트의 Rust 소스를 생성했다. 외래키와 삭제 규칙, 문자열 길이, 복합 고유 제약과 인덱스가 들어갔다. 실제 행 값은 들어가지 않았고 기본값을 생략했다는 경고는 표준 오류로 나왔다.
2. 초안을 수정 없이 `include!`로 가져온 별도 실행 파일을 컴파일했다. 구조 비교 후 [읽기 전용 모델](../crates/nuages/src/data/migration/catalog/existing/tests.rs)로 세 행과 같은 출판사의 두 권을 조회했다. 한글 `새벽의 책`, 작은따옴표, NULL, -17과 9,007,199,254,740,993이 그대로였다. 직접 SELECT에서 0 이상으로 거른 결과는 ID 1과 3이었다.
3. 삭제 시도는 거부됐다. 조회 전후에 별도로 실행한 SQL의 전체 행이 같았고 SQLite는 파일 바이트도 같았다. 이력 디렉터리가 생기지 않았다. 이후 외부 SQL로 `shelf` 열을 추가하자 구조 불일치를 보고하고 읽기 콜백 진입을 막았다.

첫 MySQL 시험에서 로컬 명령줄 클라이언트가 한글을 잘못 저장했다. 실제 저장 바이트로 원인을 확인하고 [테스트 클라이언트](../dev/db/client.sh)의 문자 집합을 `utf8mb4`로 고정했다. 새 임시 DB에서 `./db test mysql`과 위 절차를 다시 확인했다. 이미 변환되어 저장된 값을 자동 복원하지 않는다.

### Books의 두 분기와 두 가지 설치

각 엔진에서 [기존 서재의 전환](../examples/books/README.md#기존-db-유지와-이력-병합)과 압축 설치를 별도의 DB에서 실행했다. 실제 앱 프로세스를 로컬 포트로 띄워 가입·로그인하고 HTTP 요청을 보냈다.

| 단계 | 확인한 결과 |
| --- | --- |
| 출판사 이전 | 기존 서재에 도서 `산책`과 앞뒤 공백이 있는 `Day's Press`를 등록했다. 분리보다 대사 파일을 먼저 만들면 [선행 조건](../crates/nuages/src/data/migration/data_step_tests.rs) 오류가 났고 이력은 그대로였다. 정상 순서로 이전해 도서 ID 1과 공백을 정리한 출판사 ID 1을 유지했다. |
| [분기와 병합](../examples/books/tests/library/branches.rs) | 5번에서 나눈 두 분기가 각각 저자와 대출을 6번에 기록했다. 저자까지 적용한 DB에서 대출만 7번으로 추가했다. 병합을 반복해도 추가 파일이 없었고 두 분기의 파일 6개씩 총 12개가 각각 병합 전과 바이트 단위로 일치했다. |
| [압축 설치](DATABASES.md#빈-db에-압축-이력-적용하기) | 기존 DB에 압축 적용을 시도하면 중단했다. 기존 방식의 적용 기록은 1~7번 일곱 건, 별도 빈 DB의 압축 설치는 7번 한 건이었다. 빈 DB에는 책과 출판사를 별도 등록했다. 최종 저장 정의는 최신 선언으로 직접 설치하는 경우와 같았다. |
| 대출과 반납 | 두 경로 모두 저자를 연결한 뒤 두 독자가 같은 책을 동시에 대출했다. 매번 한 요청은 201, 다른 요청은 409였다. 반납 재전송에서 같은 결과를 받았다. 별도 SQL로 책·출판사·저자 연결·저자·대출을 조인하고 반납 상태를 확인했다. 재시작 뒤 저자와 대출 가능 상태가 유지됐다. |

### 공용 모듈과 이력 검증

- [Desk Kit](../examples/desk-kit/tests/support/history.rs)을 Board 토론 앱과 Supply에 설치했다. 엔진마다 두 호스트의 기존 설치와 압축 설치를 네 DB로 분리했다. 적용 번호는 각각 `[1, 2]`와 `[2]`였다. 공지 ID 1의 버전 2와 감사 두 건, 읽은 사용자와 읽음 확인 한 건이 재시작 후 유지됐다. 이전 버전은 409, 같은 버전 재전송은 200이었다. 두 번째 공지를 지웠을 때 그 공지의 확인도 삭제됐는지 [별도 SQL](../db)로 대조했다.
- 통합 중 세 엔진의 [기준점 등록](../crates/nuages/src/data/migration/baseline/tests.rs)에서 ID 1의 재고 3개와 창고 참조를 보존했다. ID 2를 삭제한 뒤 후속 이력 적용과 삽입으로 ID 3이 발급됐다. 구조·값·참조가 맞지 않는 DB의 등록은 중단했다.
- [순서 병합](../crates/nuages/src/data/migration/merge/tests/ordered.rs)에서 열·고유 키·검사식 세 파일 중 첫 파일만 기록된 상태로 다시 시작해도 같은 이력이 만들어졌다. 기존 행을 보존하고 중복 번호와 음수 수량을 거부했다. [압축 설치와 원래 이력](../crates/nuages/src/data/migration/squash/tests.rs)의 후속 변경과 되돌리기, MySQL의 DDL 중단 후 재개도 확인했다.
- 문서의 정상 Rust 예제 네 개를 컴파일했고 일반 정수 열에 문자열을 전달하거나 [사용자 정의 필드](MODELS.md#사용자-정의-필드와-조회-조건)에 원시 정수를 전달한 두 경우는 컴파일러가 거부했다. [검사 선택](LOCAL_DEVELOPMENT.md#기존-db와-공용-모듈-검사-선택) · [복구 절차](RECOVERY.md#p25-기존-db와-이력-복구)

이력 병합은 별도 배포된 두 DB의 업무 데이터를 합치지 않는다. 압축은 새 설치의 실행 경로를 줄인다. 기존 이력과 등록한 변환 코드는 계속 보관한다.

## P24 쓰기와 동시성

2026-12-26 UTC에 macOS ARM64, Rust 1.100.1에서 SQLite와 OrbStack의 PostgreSQL 17.12·MySQL 8.4.13을 사용했다. [기능 병합본](https://github.com/progresshans/nuages/tree/da453e128bf9a25d96c600472466a9fb5fd6bdce)의 Git 트리가 실제 HTTP 서버와 Books CLI 검증에 쓴 소스와 일치한다. 기능별 검사는 통합 중에 해당 실행 파일을 공유하고 변경한 경로와 실패한 시나리오를 다시 확인했다.

### 실제 HTTP 서버의 동시 쓰기

앱별로 `./db test`가 만든 임시 DB를 사용했다. `verify` 프로필로 빌드한 Shop과 Supply를 각각 빈 작업 디렉터리에서 `NUAGES_BIND=127.0.0.1:0`으로 실행했다. 두 사용자가 가입하고 로그인한 뒤 세션별 Origin과 CSRF 토큰을 사용했다. 회차별로 클라이언트 스레드가 모두 준비되면 동시에 요청을 시작했다. 아래는 **엔진 한 개당 결과**이며 세 DB에서 같았다.

| 경로 | 동시 요청 | HTTP 응답 | 커밋 후 상태 |
| --- | --- | --- | --- |
| [Shop 주문](../examples/shop/src/orders.rs) | 구매자마다 6개 주문 키. 키마다 노트·펜 하나씩을 순서만 바꿔 두 번 주문해 총 24건 | 201 생성 8건, 200 동일 영수증 8건, 409 재고 부족 8건 | 서로 다른 영수증 8개, 각각 항목 2개와 합계 6,000원. 노트 8 → 0, 펜 12 → 4 |
| [Supply 재고](../examples/supply/src/inventory/movements.rs) | 직원 두 명이 같은 버전으로 16건씩 두 차례 수정. 첫 회는 서로 다른 전표·수량, 둘째는 같은 전표로 시작 수량 복원 | 회차마다 200 한 건과 409 버전 충돌 15건. 성공 전표를 최신 버전으로 한 번씩 다시 보내면 모두 409 전표 중복 | 수량 10 → 변경 → 10, 버전 1 → 2 → 3, 이동 2건, 누적 증감 0 |

두 앱 모두 프로세스를 정상 종료한 뒤 다시 띄우고 로그인했다. Shop은 데모 설치를 다시 실행해도 재고와 주문 ID 전체가 유지됐다. Supply는 현재 버전과 이동 목록 전체가 재시작 전과 일치했다. 이 실험은 저장 결과의 정합성을 확인했다. 운영 환경의 처리량과 지연 분포는 측정하지 않았다.

### 잠금과 데이터 이전

| 경로 | 확인한 동작 |
| --- | --- |
| [잠금](../crates/nuages/tests/storage/nested/locks.rs) | 서버 DB에서 첫 연결이 A를 잠그면 둘째는 NOWAIT 충돌 후 저장점으로 복구하고 B만 잠갔다. 셋째는 두 행을 건너뛰고 앞선 잠금이 풀린 뒤 해당 행을 읽었다. SQLite에서는 미지원 모드와 읽기 전용 제한을 확인했다. |
| [교착과 재시도](../crates/nuages/tests/storage/nested/retry.rs) | 서버 DB에서 두 연결이 반대 순서로 두 행을 수정했다. 재시도가 없으면 성공과 콜백이 각 한 번이었다. 한 번 허용하면 각 작업은 1회·2회 실행했고 두 행에 두 번씩 반영됐다. 콜백은 총 두 번이었다. 세 엔진에서 앱 오류, 커밋 결과 불명 오류를 반환한 작업과 취소는 재시도하지 않았다. |
| [일괄 처리](../crates/nuages/tests/storage/expr_update/batch.rs) | 같은 버전의 동시 수정, 조건부 쓰기, 삭제 제한·참조 해제와 연쇄 삭제를 확인했다. 부모와 자식을 함께 삭제하는 2건과 여러 SQL로 나누는 901건에서 요청한 행만 한 번씩 셌다. |
| [소비 앱](LOCAL_DEVELOPMENT.md#동시-쓰기만-확인하기) | 별도 통합 검사에서 Shop의 마지막 한 개를 두 구매자가 각 두 세션으로 주문해 감사·알림이 각 한 건이었다. Supply 전표·이동·감사 롤백, Agenda 초대 두 건의 동일 좌석 예약과 변경, 패자 재시도와 이전 버전 거부도 확인했다. |
| [목표 이동](../crates/nuages/src/data/migration/target_tests.rs) | 4번에서 1번으로 세 파일을 역순으로 적용했다. 비가역 구간을 포함한 0번 요청은 시작 전에 거부했다. 기존 값과 다음 키, 파일 내용을 보존하고 검사식에 맞지 않는 값을 고쳐 다시 진행했다. |
| [삭제와 복구](RECOVERY.md#p24-쓰기-충돌과-스키마-변경-복구) | 열·참조·테이블 제거, 제약 교체와 실패 복구, MySQL DDL 중단 후 재개와 다른 구조 변경 거부, PostgreSQL에서 열 번호가 달라지는 복원 상태를 확인했다. |
| [Books](../examples/books/tests/library.rs) | 각 엔진의 별도 DB에서 이전 서재 업그레이드와 새 설치를 비교했다. 세 실행 파일로 만든 이력을 CLI에서 2·4·5번으로 나눠 적용했다. 잘못된 방향과 비가역 복귀가 거부됐고 다섯 파일은 그대로였다. |

[검사 선택](LOCAL_DEVELOPMENT.md#마이그레이션-검사-선택)에서 `--queries`, `--shop`, `--supply`, `--types`, `--books`와 필요한 범위를 고른다. 이전 검사는 `./db verify sqlite pg mysql --migrations=targets --migrations=keys --migrations=checks --migrations=foreign --migrations=data --migrations=columns`의 한 빌드에서 18개 묶음을 실행했다. [기존 앱 전환](UPGRADING.md#p24-쓰기와-동시성) · [로드맵](ROADMAP.md#p24-쓰기와-동시성-결과)

## P23 대량 조회와 이전

2026-12-26 UTC에 macOS ARM64, Rust 1.100.1에서 `./db verify sqlite pg mysql --queries --types --supply --migrations=backfill`을 실행했다. 한 번 빌드한 실행 파일로 SQLite와 OrbStack의 PostgreSQL 17.12·MySQL 8.4.13에서 각각 네 묶음을 확인했다. 엔진과 묶음마다 임시 DB를 나눴다. [기능 병합본](https://github.com/progresshans/nuages/tree/5247933551173ef5b6bfae0c50d3263eb8ce0f2f)과 통합 검사에 사용한 소스의 차이는 대량 측정용 테스트뿐이다.

| 경로 | 확인한 동작 |
| --- | --- |
| [ORM](MODELS.md#대량-조회와-sql-조합) | 모델별 접근 범위, 상관 조건과 첫 값, 집합 연산과 중복, 윈도 프레임과 동점, 선택 열 커서와 스트림 중단을 확인했다. 문서의 Rust 예제 다섯 개를 컴파일하고 잘못 연결한 모델 키와 서로 다른 출력 타입의 결합이 거부됨을 확인했다. |
| [Supply와 Agenda](API.md#재고-이동과-입장-여부) | 재고 변경과 이동 저장, 조회 권한, 페이지를 가로지르는 누계·이동평균·이웃 행, 중복 입장 기록과 발표 필터, 다른 조건에 대한 커서 재사용 거부를 확인했다. |
| [구간 복사](RECOVERY.md#p23-구간-복사-중단과-재개) | 각 DB에서 [별도 프로세스](LOCAL_DEVELOPMENT.md#백필-프로세스-중단-검사)를 두 번 강제 종료했다. 위치 저장 직후와 다음 구간 커밋 후 위치 저장 전의 재시작, 이미 채운 값 보존, 늦게 들어온 행과 불일치 대사, 명시적 복구 후 재실행을 확인했다. |
| [대량 조회](LOAD.md#p23-대량-조회와-메모리) | [측정 도구 병합본](https://github.com/progresshans/nuages/tree/3c54013c9e4c0e27f57598aa7a2b32cd358f3b44)의 두 앱에서 SQLite 1만·10만 행을 세 번씩 읽었다. 100만 행은 전체 수집을 제외하고 한 번씩 읽었다. 순서·값·행 수와 프로세스 최대 상주 메모리를 확인했다. |

SQLite에서 리소스 조회, 쓰기 전 값과 취소 시 롤백, 재고 변경 시계 역행, 백필 CLI도 별도로 확인했다. 운영 부하와 서버 DB의 메모리, SQL 실행 중 DB 서버 자체의 장애는 이번 측정 범위에서 제외했다. [기존 앱 전환](UPGRADING.md#p23-대량-조회와-이전) · [설계와 다음 단계](ROADMAP.md#p23-대량-조회와-이전-결과)

## P22 값과 DB 함수

2026-12-26 UTC에 macOS ARM64와 Rust 1.100.1에서 `./db verify sqlite pg mysql --queries --types --shop --migrations=columns --migrations=data`를 실행했다. SQLite와 OrbStack의 PostgreSQL 17.12·MySQL 8.4.13에서 각각 임시 DB를 사용했다. 통합 실행에서는 한 번 빌드한 테스트를 세 엔진에서 공유했다. 이후 JSON 숫자와 키 경계, PostgreSQL 정수 변환과 문자열 정렬을 보완한 뒤 같은 구성으로 세 DB의 조회 묶음을 다시 실행했다. [기능 병합본](https://github.com/progresshans/nuages/tree/5d659307ebd79ed2beb07be8ad706017c1dcc02f)의 Git 트리가 마지막 조회 검사에 사용한 소스와 일치한다.

| 경로 | 직접 확인한 동작 |
| --- | --- |
| [문자열](../crates/nuages/tests/storage/expr_update/scalar/text.rs)과 [수치](../crates/nuages/tests/storage/expr_update/number.rs) | 유니코드 글자·바이트, 검색·치환·추출과 NULL, 비공개 열 접근, 반올림 동점, 큰 값, 오버플로와 버전 조건이 있는 수정 |
| [JSON 조회](../crates/nuages/tests/storage/expr_update/json_edit/lookups.rs)와 [수정](../crates/nuages/tests/storage/expr_update/json_edit.rs) | 키와 배열 인덱스, 없는 경로와 두 종류의 null, NUL 문자가 있는 문서의 다른 키 조회, 이진 문자열 순서, 부호 있는 정수 범위, 일부 값 변경 후 다른 숫자의 정밀도, 동시 수정과 이전 버전 거부 |
| [정렬과 커서](../crates/nuages/tests/storage/seek/ordering.rs) | 두 방향의 NULL 경계와 보조 키, 정렬 변경 시 이전 커서 거부, 그룹과 순위의 순서 |
| [Agenda](../examples/agenda/tests/types/performance_day.rs) | 서버와 독립된 시간대 규칙, 두 번 나타나는 현지 시각, 자정 전후 1마이크로초 경계, 필수 인자·로그인·사용자 정책과 OpenAPI |
| [Shop](../examples/shop/tests/commerce/approval/monthly_sales.rs) | 조직별 승인 권한, 승인 시각과 재시도, 월 경계, 통화별 정확한 합계, [업그레이드 후 승인 시각 미상 주문](../examples/shop/tests/commerce/upgrade.rs) |
| [열 변경](../crates/nuages/src/data/migration/units/tests/size.rs)과 [값 변환](../crates/nuages/src/data/migration/data_step_tests/conversions.rs) | NULL·후행 공백·정밀도 위반 전 진단, 원본 값·이력 보존, 두 번째 구간에서 실패한 변환의 롤백, 수정 후 재시도와 기존 이력 재생 |

[달력의 독립 경계 검사](../examples/agenda/tests/types/calendar_sql.rs), SQLite 리소스 조회, 문서 형식과 NULL 변경 회귀 사례도 확인했다. [모델](MODELS.md#값과-db-함수)과 [이전](DATABASES.md#p22-기존-열의-범위와-값-변환)의 Rust 예제를 통합 라이브러리로 타입 검사했다. 이 검사는 운영 데이터 이전이나 대용량 온라인 전환, 최소 Rust 버전과 모든 DB 버전 조합의 검증을 포함하지 않는다.

## P21 이후 ORM 공개 API

2026-12-26 UTC에 macOS ARM64, Rust 1.100.1에서 `./db verify sqlite pg mysql --queries --shop --books`로 한 통합 빌드의 실행 파일을 세 엔진에 적용했다. SQLite, OrbStack PostgreSQL 17.12와 MySQL 8.4.13에서 각각 독립된 DB를 사용했다. [병합한 소스](https://github.com/progresshans/nuages/tree/f5ed11238cc084a1109c6735792ad8373025c68d)의 Git 트리가 이 통합본과 일치한다.

| 실행 경로 | 확인한 결과 |
| --- | --- |
| [직접 조회](../crates/nuages/tests/storage/reports.rs) | 세 DB에서 모델 정렬 후 0개·1개 제한, 시작 위치만 지정한 스트림, 바인딩과 미리보기, 조직 전환, 관계 접근 거부를 확인했다. |
| [Shop](../examples/shop/tests/commerce/main.rs) | 세 DB에서 상품 목록과 상세, 구매자의 주문 처리, 승인된 구매자별 집계가 통과했다. |
| [Books](../examples/books/tests/library.rs) | 세 DB에서 도서 이전과 복구, 다른 독자의 공개 도서와 내 서재 분리, 사서 권한을 확인했다. |
| [열과 리소스](../crates/nuages/tests/storage/resource_reads.rs) | 같은 빌드로 SQLite에서 네 사례가 통과했다. 기존 상수·열 묶음·클로저의 SQL과 결과, 기본 정렬 교체, 앱에 이미 정의한 `cols`, 비공개 필드와 관리자 제한을 확인했다. |

[기본 조회 예제](MODELS.md#모델에서-조건과-정렬-선택하기)를 컴파일했다. 다른 모델의 조건, 필드명 오타, 잘못된 값 타입, `Option<bool>` 열의 암묵적 조건 사용과 제한된 쿼리의 일괄 변경을 컴파일러가 거부했다. [Books 실습 파일](../examples/books/books.rs)도 HTML 코드 포함 여부에 따라 두 경우 모두 타입 검사를 통과했다. 표기별 실행 시간, IDE 동작과 최소 Rust 버전은 이번 검사의 대상에서 제외했다.

## P21 표현식과 데이터 이전

2026-12-26 UTC에 macOS ARM64, Rust/Cargo 1.100.1, SQLite와 OrbStack의 PostgreSQL 17.12·MySQL 8.4.13에서 기능별로 확인했다. [기능 통합본](https://github.com/progresshans/nuages/tree/8660c58314e8cb307c80c49a6b466b8a2c56cd05)은 마지막 세 DB 조회 검사에 사용한 소스와 일치한다. 이력과 HTTP는 각 기능을 통합할 때 검사했다. [앱 전환](UPGRADING.md#p21-표현식과-데이터-이전) · [구현과 다음 단계](ROADMAP.md#p21-표현식과-데이터-이전-결과)

| 경로 | 확인한 동작 |
| --- | --- |
| 표현식 | [계산과 조건](../crates/nuages/tests/storage/expr_update/scalar.rs)에서 NULL, CASE, 정수·텍스트 변환, 별칭, 조건부 갱신, DISTINCT와 페이지를 확인했다. SQLite가 큰 중간 계산을 실수로 바꿔 정밀도를 잃을 때 오류로 처리한다. MySQL에서는 중첩된 몫·나머지와 64비트 정수 최솟값을 1로 나눈 결과를 확인했다. |
| 집계 | [그룹 조회](../crates/nuages/tests/storage/reports/aggregates.rs)에서 계산 결과와 여러 열, HAVING, 조건부 합계·평균, 같은 값 제거와 정렬 동점을 확인했다. [평균의 정밀도와 한계](MODELS.md#평균의-정밀도)를 참고한다. |
| Shop | [두 통화의 상위 10명씩](LOAD.md#p21-통화별-상위-구매자)을 DB에서 반환했다. 별도 HTTP 검사에서는 세 엔진 각각 구매자 11명과 원화 주문 13건을 사용했다. 대기 주문 제외, 동점, 동일 세션의 권한 변경, 승인 충돌과 재시작 뒤 추가 승인에 따른 1위 변경을 확인했다. |
| Books | 이전 실행 파일로 6권을 등록하고 같은 DB에서 신버전으로 교체했다. 세 DB에서 원본 4권을 출판사 3건에 연결하고, 공백과 NULL인 두 권은 연결 없이 유지했다. 사용자·직원 화면과 API, 비공개 책의 출판사, 직원 메모, 원본 버전, 새 책 등록과 재시작을 확인했다. 별도로 HTML과 이미지가 없는 서버 DB 구성은 컴파일을 확인했다. |
| 이력과 재개 | [과거 모델과 UUID 참조](../crates/nuages/src/data/migration/data_step_tests.rs), 다중 테이블 계산, 버전·소스 불일치 거부, 적용·역적용 도중 오류와 재시도를 확인했다. [130번째 책에 실패를 넣은 실험](RECOVERY.md#p21-데이터-이전-실패와-복구)은 세 DB의 스키마 적용 상태와 재개 결과를 비교했다. |

[가벼운 CI](DELIVERY.md#4-pr의-가벼운-ci)는 Linux에서 변경별 SQLite·앱·CLI 경로를 확인했다. 서버 DB와 실제 HTTP 검사는 별도 로컬 실행이다. P21에서는 장기 온라인 데이터 변환, 운영 배포, 최소 지원 Rust 버전·모든 OS 조합 또는 레지스트리 발행을 검증하지 않았다.

## P20 관계와 기존 데이터

2026-12-26 UTC에 macOS ARM64, Rust/Cargo 1.100.1에서 로컬 SQLite와 OrbStack의 PostgreSQL 17.12·MySQL 8.4.13을 사용했다. [기능 통합본](https://github.com/progresshans/nuages/tree/add29de5ba82e99d4955253bfec544d61cfa437f)에서 이력과 조회를 확인했고, 소비 앱의 실행은 해당 기능을 합친 시점에 진행했다. [기존 앱 적용](UPGRADING.md#p20-관계와-이름-변경) · [구현 범위](ROADMAP.md#p20-관계와-기존-데이터-결과)

| 경로 | 확인한 결과 |
| --- | --- |
| 관계 조회와 저장 | 세 DB에서 선택·자기 참조, 같은 모델을 가리키는 두 외래키, 조직 내 고유 역참조와 조건부 묶음 조회를 확인했다. MySQL의 자기 참조 수정이 네 행에 적용되던 사례에서 대상 키를 먼저 고정해 의도한 두 행만 수정됐다. [1·20·905개 부모와 연결 909개의 SQL 횟수](LOAD.md#p20-관계-조회와-연결-추가) |
| Board | [기존 게시판 업그레이드](../examples/board/tests/flows/discussion.rs)는 SQLite에서 확인했다. 별도 HTTP 실행으로 세 DB에서 가입과 로그인, 게시글·댓글·태그, 중복 연결 거부, 숨김·복원, 빈 페이지와 중복 없는 목록, 서버 재시작 후 감사와 연결 해제를 확인했다. |
| Shop과 Supply | 세 DB에서 [Shop 주문 항목](../examples/shop/tests/commerce/upgrade.rs)의 생성·인덱스 추가·수량 채우기와 당시 가격을 확인했다. [Supply CLI 이전](../examples/supply/tests/restock/rename.rs)은 Linux SQLite에서 기존 발주가 두 번째 상품을 가리키는 상태로 SKU와 고유성·삭제 제한·승인 이력을 확인했다. |
| 이력과 복구 | 세 DB에서 기존 이력 검사와 [모델·테이블 전환](../crates/nuages/src/data/migration/identity_tests.rs)을 실행했다. 기존 ID, 인덱스 열 순서, 조직별 참조, 대표 이미지와 첨부파일의 소유 행을 대조했다. 별도 임시 검사로 빈 DB에 최종 모델을 직접 설치한 경우와 전체 이름 변경 이력을 재생한 경우에 삽입·참조·중복 거부를 비교했다. |
| 중단 | SQLite는 외부 뷰로 재작성 실패를 유도했고 PostgreSQL에서는 DDL 후 롤백했다. MySQL은 테이블 이동과 제약 변경 각각의 암묵 커밋 후 진행 기록 전에 연결을 닫았다. 중단 중 다음 발급 번호를 낮춘 상태에서 재개가 거부되고 복원 후 성공했다. [판정과 대응](RECOVERY.md#p20-이름과-외래키-변경-중단) |

[가벼운 Linux PR 검사](DELIVERY.md#4-pr의-가벼운-ci)는 관련 SQLite·소비 앱과 CLI를 선별했다. 서버 DB의 SQL과 중단 복구는 로컬에서 확인했다. 이 단계의 파일 검사는 DB 소유 연결을 대상으로 하며 외부 저장소의 객체 복원 훈련, 장시간 부하, 전체 운영체제 조합, 레지스트리 발행과 운영 배포는 포함하지 않았다.

## P19 조회와 마이그레이션

2026-12-26 UTC에 macOS ARM64, Rust/Cargo 1.100.1, 임시 SQLite 파일과 OrbStack의 PostgreSQL 17.12·MySQL 8.4.13에서 확인했다. [기능 통합본](https://github.com/progresshans/nuages/tree/3a032b3be5dbd8130f2323965fa491d72d3fd694)과 [마지막 존재 검사 변경](https://github.com/progresshans/nuages/tree/5df9805f4b20ad5d1cd9a8cbeee5cd0e646a7d27)의 확인 범위를 구분한다. [기존 앱 전환](UPGRADING.md#p19-조회와-열-이름-변경) · [다음 단계](ROADMAP.md#p19부터-p26까지-orm과-마이그레이션)

| 경로 | 실제 관찰 |
| --- | --- |
| 조회와 권한 | 세 DB에서 [공통 조회](../crates/nuages/tests/storage/query_flow.rs)의 범위·바인딩·필터·복수 정렬·중첩 관계와 200페이지 결과를 확인했다. 계정 권한과 통계의 동시 변경, 정수와 별도 UUID 계정의 읽기 스냅샷도 대조했다. Board의 공개 글에 달린 댓글을 조회하는 중첩 관계는 부모 키까지 확인하며 별도 SQLite 앱 테스트에서 게시 전후와 숨김·복원을 확인했다. |
| 실제 Supply HTTP | 세 DB 각각의 빈 앱에서 쓰기 없는 미리보기, 이력 생성·적용, 회원가입·직원 권한 설정 후 같은 상품명의 품번 21개를 역순으로 등록했다. 비회원은 이름과 품번으로 정렬된 20건과 다음 1건을 읽었고 재고 열은 없었다. 직원의 수량과 발주 기준을 결합한 필터는 7건이었다. 직원용 이동 링크와 공지 합계(전체 2·게시 1·초안 1)를 화면과 관리 명령에서 대조했다. 재적용 후 서버를 다시 시작해 두 번째 페이지가 일치했다. |
| 앱 연동 | SQLite에서 Board·Shop·Agenda·Supply·Desk Kit의 변경 경로와 HTML을 끈 별도 테스트 구성을 확인했다. 잘못된 목록 응답은 거부됐다. Board와 Supply의 실제 명세에서 생성한 React 호출기는 기존 파일과 일치했다. 세 DB별로 Board 저장·재시작, Shop 주문, Agenda 타입, 캐시와 작업 처리를 관련 변경과 함께 확인했다. |
| 이력과 운영 | [Agenda CLI](../examples/agenda/tests/types/rename.rs)로 SQLite의 장소와 승인 상태를 옮겨 ID·참/거짓/NULL·버전과 공개/직원 응답을 대조했다. [일반 열 전환](../crates/nuages/src/data/migration/upgrade_tests/rename.rs)은 세 DB에서 원본 이력 파일, 음수 금액·시각, 큰 JSON 정수와 SQL NULL·JSON null 구분, 기본값과 후속 삽입을 확인했다. 이력 두 건을 빈 DB에 재생하는 경우와 새 정의로 직접 설치하는 경우도 별도 DB에서 같은 기대값과 비교했다. |
| 중단·재개 | SQLite의 미등록 뷰 때문에 재작성이 거부된 뒤 원래 값을 확인하고 재시도했다. PostgreSQL은 DDL을 실행한 뒤 명시적으로 롤백했다. MySQL은 DDL 반영과 진행 기록 사이에 연결을 닫았다. 각각 원래 계획으로 재개하고 다시 적용해 이력 보존을 확인했다. 이는 [P18의 실제 프로세스 중단](RECOVERY.md#직접-확인한-중단-지점)과 별도 실험이다. |
| 존재 여부 | 처음부터 일치하는 행이 보이는 경우 페이지의 다음 행까지 찾으면서 정책을 두 번 호출하는 현상을 SQLite에서 재현했다. 수정 후 1회, 첫 행의 입력 열이 가려지면 2회였다. 마지막 변경에서 [조직별 목록](../crates/nuages/tests/storage/admin_listing.rs)을 포함한 세 DB 조회 검사를 실행했다. |

기능별 로컬 실행과 통합 실행은 중복 합산하지 않는다. 일반 개발 설정은 유지하고 [별도 검증 프로필](LOCAL_DEVELOPMENT.md#반복-개발과-여러-db-검증의-캐시)을 적용했다. P19에서 Hosted CI, 최소 Rust·다른 OS 조합, 운영 배포·장기 부하·외부 서비스와 레지스트리 발행은 수행하지 않았다. 기존 열을 바꾸는 v3 작업은 쓰기 중지와 별도 백업이 필요하다.

## P18 기존 앱 이전과 운영

2026-12-26 UTC에 macOS ARM64의 Rust 1.100.1과 Linux ARM64의 Rust 1.95.0에서 아래 경계를 확인했다. [P18 통합 소스](https://github.com/progresshans/nuages/tree/8bc9f1f616993a4b253f34e464ad67d43bc5c0d4)와 기능별로 시험한 시점을 구분한다.

| 검증 | 실행 결과 |
| --- | --- |
| 실제 버전 교체 | [전환 도구와 실행 방법](RECOVERY.md#p18-agenda-실행-파일-교체와-복귀)에서 P17 `a6aaa19`와 P18 `31e1eeb`을 사용했다. SQLite, PostgreSQL 17.12, MySQL 8.4.13에서 예약·티켓·첨부·작업 이력, 새 설치, 별도 백업 복귀와 기존 파일을 대조했다. 각 DB에서 두 메일의 실제 로컬 수신은 합계 두 건이었다. |
| 실패와 재개 | [작업 모듈 검사](../crates/nuages/src/data/migration/module_tests.rs)는 SQLite 커밋 거부, PostgreSQL 첫 DDL 롤백, MySQL 첫 DDL 직후의 진행 기록 유실을 다룬다. 별도 CLI 시험은 쓰기 잠금과 프로세스 중단을 재현했다. MySQL은 기록 2단계와 실물 3단계를 구분해 마무리했다. 세 엔진 모두 재적용 0건을 확인했다. |
| 조회와 운영 | 세 DB에서 이전 입력 버전, 작업 상태·생성 기간·페이지·최초 요청 ID와 캐시 무효화를 대조했다. SQLite에서 캐시 세대 저장 실패나 쓰기 무시가 업무 커밋을 막는지 확인했다. Supply는 기본 앱·보고서 공유·다른 목적으로만 캐시를 쓰는 호스트를 나눠 실행했다. 적체 CLI와 서버·워커 종료, 계정 메일과 외부 전달 불명의 처리를 해당 경로에서 확인했다. |
| 파일 | `./db rehearse sqlite pg mysql`로 [원본과 별도 복원본](RECOVERY.md#시점별-대조)의 이미지 표시본·축소본, 공개 미리보기와 비공개 파일의 URL·권한·바이트를 대조했다. DB와 맞지 않는 첨부 저장소도 거부됐다. |
| 독립된 프로젝트 | [서재 실습 소스](https://github.com/progresshans/nuages/tree/30b308742aceb40094ed90f3cb023b3db9b889a2)의 소스 묶음에서 CLI를 설치했다. 새 프로젝트의 독립 잠금 파일, 템플릿 고지와 라이선스를 확인했다. 실제 HTTP로 독자 두 명과 담당자 한 명을 사용해 도서 두 권의 공개 범위와 직원 메모를 확인했다. 출판사 추가 전후 ID·버전·소유자와 기존 값을 대조하고 폼으로 출판사를 저장했다. API 전용으로 재시작해 같은 DB에서 JSON과 HTML 경계를 확인했다. |
| 최소 Rust | 로컬 Debian Bookworm ARM64 컨테이너에서 네트워크를 끈 채 Rust 1.95.0으로 위 실습 소스의 SQLite 검사 23개를 실행했다. 이후 통합 소스에서 모듈·모델 인덱스 분리, 캐시 오류와 두 Supply 경로를 다루는 5개를 별도로 실행했다. 겹치는 검사가 있어 두 수치를 합산하지 않는다. |

과거 SQL 문자열을 새 형식으로 다시 쓰지 않는다. [전환 안내](UPGRADING.md#적용-순서와-복귀-시점)에 따라 워커가 포함된 앱은 쓰기 중단과 별도 복원본을 준비한다. 위 결과는 개발 환경의 기능별 검증이다. GitHub Actions, 실서비스 배포, 외부 SMTP·객체 저장소, 장기 부하, 독립 개발자 대상의 사용성 시험이나 레지스트리 발행은 포함하지 않았다.

## P17 조회와 소비 앱

2026-12-26 UTC, macOS 27.2.1 ARM64와 Rust 1.100.1을 사용했다. [기능 통합 소스](https://github.com/progresshans/nuages/tree/e90779abde2b23397a1e1d652aac2c211de91b73)의 공개 변경은 [행별 권한 규칙](UPGRADING.md#p17-행별-필드-규칙)과 [예제 앱 전환](UPGRADING.md#p17-예제-앱을-쓰는-경우)을 참고한다.

| 대상 | 직접 확인한 결과 |
| --- | --- |
| 최종 조회 경로 | `./db verify sqlite pg mysql --queries`로 임시 SQLite, PostgreSQL 17.12, MySQL 8.4.13에서 검색 200페이지, 필터 집계, 조직별 숨김·정렬·다음 페이지, 중첩 열과 계정 조인을 확인했다. SQLite의 목록 편집·관리자·필드·보고서·관계 선택기 사례 11개도 통과했다. |
| 앱별 통합 | [Board와 조회 코드](https://github.com/progresshans/nuages/tree/a48aea5caac291225f5ac6086b18f39f2da82017)에서 세 엔진의 이전·발행·재시작과 SQLite의 카드 응답, Supply의 계정별 공개 범위를 확인했다. [Agenda와 Shop](https://github.com/progresshans/nuages/tree/d138c25e5aa8c067dbd0f84a4cce53031084deda)은 같은 빌드의 `--types --shop --workload`로 세 엔진에서 발표 커서, 기존 주문 보존, 복합 보고서, 일괄 확인을 검증했다. |
| 실제 HTTP | 네 앱을 함께 빌드해 앱마다 독립된 SQLite와 루프백 서버에서 가입·로그인과 CLI 권한 설정 또는 초기 상품 등록을 실행했다. Board는 초안 2,001개에서 관리자 HTML과 API의 200페이지가 일치했고, 비회원에게는 발행한 글의 카드만 보였다. Supply는 v1·v2와 상세의 필드, Agenda는 21건 도중 더 비싼 발표를 추가한 뒤의 다음 페이지, Shop은 16,800원 주문의 확인 재전송과 원본 영수증을 확인했다. |
| 비용 | [목록 전후 비교](LOAD.md#p17-검색-페이지-비교)와 [지출 보고서](LOAD.md#shop-지출-보고서의-조회-비용)에 측정 프로필, 소스와 차이를 기록했다. 행 규칙이 있는 SQLite 검색은 p95가 늘었다. |

로컬 기능별 결과와 실제 서버 DB 관측이다. GitHub Actions 전체 실행, 장시간 동시 부하, 운영 배포와 패키지 발행은 포함하지 않았다.

## P16 관리자와 소비 앱

[기능 통합 소스 4da77fe](https://github.com/progresshans/nuages/commit/4da77fe954a30a5e0bbad7c271dcdf32cef28a8d)의 결과와 기능별 검사를 구분한다. Rust 1.100.1, macOS, 로컬 개발 환경에서 실행했다. [공통 관리자 사용법](../examples/desk-kit/README.md)과 [기존 앱 전환](UPGRADING.md#p16-관리자를-추가하는-앱)을 먼저 확인한다.

| 확인 대상 | 실행 경로와 관찰 결과 |
| --- | --- |
| 통합한 앱 | SQLite에서 Nuages 22개, Board 3개, Agenda 3개, Supply 1개를 선택했다. 프랑스어를 켠 두 호스트와 프로필, 템플릿·위젯, 헤더·스트리밍, 권한과 이력이 통과했다. HTML을 끈 별도 SQLite 구성에서는 입력·목록·다운로드 등 14개를 확인했다. |
| 실제 서버 DB | 이력의 계정 이름 조회와 권한 변경을 포함한 `./db verify sqlite pg mysql --queries`는 같은 실행 파일로 별도 SQLite, PostgreSQL 17, MySQL 8.4 DB에서 통과했다. 조직을 옮긴 직원, 다른 계정의 권한, 이전 선택의 충돌, 권한을 바꾼 뒤 다시 로그인하는 과정이 포함된다. |
| 브라우저와 명령 | 각 앱의 가입 API로 별도 계정을 만들고 CLI에서 직원 자격을 설정했다. 로컬 Chromium으로 로그인해 권한을 편집했다. Supply에서는 공지 CRUD와 재고 조회를 따로 부여했다. 공지를 수정하고 변경한 필드와 처리자를 확인했다. 삭제하자 합계가 줄고 작업 기록은 남았다. 두 앱의 프랑스어 현황과 `desk.summary` 결과를 대조했다. Agenda에서는 본인 프로필을 생성하고 다시 열었다. |
| 화면과 클라이언트 | 기본 구성에서 두 앱이 내보낸 명세와 생성물이 일치했다. 별도 React 화면에서 v1·v2 전환과 검색, 추가 언어가 있는 서버 연결을 확인했다. 기능 개발 중 Node 검사 20개와 두 진입점의 Vite 빌드를 실행했다. |
| 선택 기능 | 공통 폼과 메일 경로의 변경에 맞춰 GitHub 연동의 로컬 가입·주소 확인과 화면 검사 12개를 실행했다. 외부 제공자와 실제 메일 수신함을 사용하지 않았다. |

검사 수에는 서로 다른 구성에서 같은 사례가 포함될 수 있다. 합산한 수를 기능 수로 해석하지 않는다. GitHub Actions 워크플로를 새로 만들지 않았다. 장기 부하와 전면 복구 훈련, 실제 운영 배포나 패키지 발행은 이번 변경의 검증 범위에 포함하지 않았다.

## P15 소비 앱과 공개 API

2026-12-26 UTC의 [개발판 6265ce6](https://github.com/progresshans/nuages/commit/6265ce6350d4f18468c46a4baab389d24d2761ef)은 [P14에서 확인한 조합 문제](RESEARCH.md#p14-소비-앱으로-확인한-조합-문제)를 개선했다. [기존 앱에서 확인할 변경](UPGRADING.md#p15-화면을-추가하는-앱)에는 라우트 명명, 관계 키와 수동 JSON 경로의 검사가 포함된다. 기존 사용자에게 호환성이 보장되는 정식 버전으로 지정하지 않았다.

| 조건 | 확인한 결과 |
| --- | --- |
| 로컬 Rust 1.100.1과 SQLite | 통합한 소스에서 프레임워크 19개, Board 3개, Supply·Shop·Agenda 각 1개를 선별 실행했다. API 전용 빌드에서도 HTML 기능을 끄고 관련 7개를 확인했다. 두 구성의 중복 사례를 별도 기능으로 세지 않는다. |
| [폼과 API](../crates/nuages/tests/storage/json_contracts.rs) | 네 경로와 6종 입력의 24가지 조합이 기대 결과와 일치했다. 이전에 허용되던 수동 입력 5건이 거부되고 명세와 다른 성공 응답 본문은 전달되지 않았다. |
| [Board 댓글](../examples/board/tests/flows/discussion.rs) | 기존 Board 데이터에 댓글 테이블을 추가했다. 기본 API를 보존하고 게시 전 댓글을 막는다. 작성자 수정과 관리자 숨김·복원이 일반 사용자 조회에도 반영된다. |
| [Supply](../examples/supply/tests/restock.rs) | 외부에 상품명과 품번을 공개하고 직원의 부족 목록과 발주를 구분했다. 권한 회수 후 직원 현황과 내려받기를 거부한다. |
| 기능별 실제 경로 | 각 소비 앱을 개발할 때 로컬 Chromium에서 가입·로그인 후 댓글 게시·숨김·복원과 상품 등록·발주 승인·입고를 확인했다. [다중 계정 조회 변경](https://github.com/progresshans/nuages/pull/130)에서 SQLite 및 별도 PostgreSQL 17·MySQL 8.4 DB로 선택적 참조와 검색에 대한 쿼리 시나리오를 실행했다. |

이 결과는 변경 경로의 로컬 검증이다. 새 소비 앱은 SQLite를 기준으로 한다. 모든 PR에서 세 DB 조합이나 전체 복원 훈련을 반복하지 않았다. [P14 운영 검토](#p14-개발판-검토)의 수치와 환경을 현재 코드에 그대로 적용하지 않는다. [목록의 깊은 페이지 비용](LOAD.md#목록의-필터-비용)과 통합 관리자·기본 번역, 장기 업그레이드는 [후속 범위](ROADMAP.md#p16-범용-앱과-관리자-경험)다.

## P14 개발판 검토

2026-12-25 UTC에 [P13 기준](https://github.com/progresshans/nuages/commit/568a35aa8762c6fd3378fef8de42eca9a003d830)에서 [운영 기능](https://github.com/progresshans/nuages/pull/124), [소비 앱](https://github.com/progresshans/nuages/pull/125), [최소 Rust 버전의 워커 검사](https://github.com/progresshans/nuages/pull/126)와 [모델 진단](https://github.com/progresshans/nuages/pull/127)까지 확인했다. 같은 개발판 버전의 묶음은 `source.json`에 기록한 전체 커밋으로 구분한다.

### 새 프로젝트와 기존 앱

- 원본 체크아웃 바깥에서 실제 CLI 패키지를 설치했다. [소스 묶음](PACKAGING.md)에 들어 있는 매크로와 런타임 경로를 Cargo로 대조했다. 새 프로젝트에 [도서 모델과 상세 페이지](../examples/books/README.md)를 추가했다. 최초 구현은 프레임워크 내부 코드를 보지 않은 별도 AI 작업자가 공개 문서와 생성 앱만 보고 작성했다. 외부 개발자를 모집한 사용성 평가까지 진행하지는 않았다.
- 도서 앱의 HTML·JSON 구성은 OpenAPI 경로 18개, SQLite API 전용 구성은 13개였다. 두 앱에서 비공개 소유권, 담당자 메모, 검색, 비어 있는 날짜와 윤년 오류, 버전 충돌을 확인했다. API 전용 의존성 트리에서 MiniJinja·image·object_store·multer를 제외했다. 375px 브라우저에서 가입·등록·공개·로그아웃 후 수정 링크 제거와 제목 이스케이프를 확인했다.
- 앱 선언을 잘못 입력하면 [지원 옵션과 필드 이름](MODELS.md#모델-선언-오류를-고칠-때)을 오류 위치에 표시한다. 두 필드 오타를 한 번에 표시하고 수정한 뒤 원래 명세와 일치했다.
- 기존 앱은 `nuages new library --rev 568a35aa8762c6fd3378fef8de42eca9a003d830`으로 생성했다. P13의 게시판·사용자·직원 권한·비공개 글·대표 이미지와 축소본을 유지하고 의존성 출처를 새 소스 묶음으로 전환했다. 앱 코드와 적용 이력을 변경하지 않았다. 추가 DDL이 없었고 15개 경로가 있는 OpenAPI 문서가 바이트 단위로 같았다.
- 격리된 Apache HTTP Server 2.4.67에서 HTTPS를 종료하고 두 앱을 같은 SQLite DB와 미디어에 연결했다. 양쪽 인증기관을 신뢰하도록 준비하고 프록시 인증서와 백엔드를 함께 전환했다. 매번 새 연결에서 대상 인증기관과 호스트를 검증했다. 로그인 상태, 직원 화면, 익명 공개 범위와 파일 해시를 확인했다. 새 앱에서 수정하고 이전 버전의 요청은 409로 거부했다. 구버전으로 되돌려도 수정한 글이 유지됐고 다시 신버전으로 전환해 승인한 뒤 익명으로 글과 이미지 두 개를 조회했다. 두 프로세스는 종료 신호 후 정상 종료했다. 저장 형식이 다른 모든 버전의 병행을 보장하는 실험은 아니다.

### 검증 환경과 운영 결과

| 대상 | 확인한 범위 |
| --- | --- |
| macOS 27.2.1 ARM64, Rust 1.100.1 | 선택 기능을 모두 켜고 런타임·파생 매크로·저장·세 예제의 관련 대상 339건 통과. 별도 환경용 23건은 기본 실행에서 제외했다. CLI 8건과 이후 변경의 비밀번호 처리·종료·매크로 진단은 해당 경로에서 확인했다. |
| Linux ARM64, Rust 1.95.0 | 네트워크를 끈 Debian Bookworm 컨테이너에서 소스 묶음과 SQLite로 CLI·런타임·저장·Agenda 관련 320건을 확인했다. 기본 스택에서 넘치던 워커 시나리오는 동시 선점·일정·독립 배치로 분리하고 원래 검증을 유지했다. |
| SQLite, PostgreSQL 17.12, MySQL 8.4.13 | 서버 DB는 OrbStack의 격리된 TLS 연결이다. 파일·캐시·작업·Agenda 검사 8건을 두 서버에서 실행했다. 워커 검사 분리 후 세 엔진에서 같은 실행 파일로 재확인했다. [DB·파일·외부 기록 복원](RECOVERY.md#개발판-복원-기록)은 세 엔진 모두 성공했다. |
| 프로세스와 공급자 | [풀 고갈·완료·취소·재시작](../crates/nuages/src/operations/tests.rs)과 [정리 실패·외부 응답 미확정](RUNTIME.md)을 구분했다. 실제 루프백 SMTP 수신기 Mailpit에서 계정 메일과 예약 메일을 확인하고 좌석·두 첨부의 바이트를 대조했다. |
| 부하 | [최적화한 Agenda의 측정 결과](LOAD.md#p14-측정-결과)에 2,304건의 응답 분포, DB 대기, 쿼리와 프로세스 자원 사용량을 기록했다. 동시 로그인 12건 조건에서 엔진별 24건 중 4건이 처리 용량에 도달해 거절됐다. |

숫자는 각 실행의 범위다. 로컬 대상과 컨테이너 대상의 중복, 기본 실행과 후속 검사에 겹친 사례를 합쳐 고유 기능 수로 계산하지 않는다. GitHub Actions 워크플로는 추가하지 않았다.

### 운영 적용 전 남은 확인

개발판은 새 소스 설치와 기존 예제 업그레이드에 사용할 수 있다. [지원 대상과 변경 경계](SUPPORT.md)는 공개했다. 실제 사용 중인 스키마·작업 버전·프록시·메일·버킷·캐시로 전환·복원·경보 수신과 장기 부하를 검토하고 팀의 복구 시간과 데이터 손실 목표를 정한다. [발행 전 결정](#발행하기-전에-남은-결정)은 별도로 진행한다.

## 검토 이후 확인한 제약

아래 설치·실행 기록은 **P5 당시**의 패키지 검토다. [이후의 독립 앱 검토](RESEARCH.md#p5-범용성-검토)에서 선택 정수를 비운 HTML 폼이 거부되고 미결정 승인 값이 거짓으로 변할 수 있음을 확인했다. 공개 서비스 URL, 일반 관계의 중첩 출력, 조직별 자동 관리와 기존 테이블 변경에도 제약이 있다. 아래 검사 수와 아카이브 지문은 해당 소스의 결과만 나타낸다. [P6 소스에서 해결한 입력·경로와 확인 범위](ROADMAP.md#p6-입력-보존과-공개-url)는 따로 기록한다.

이후 변경은 [P6 이후 로드맵](ROADMAP.md#p6-이후-개발-순서)과 [P18 기존 앱 이전과 운영](#p18-기존-앱-이전과-운영)을 기준으로 읽는다. 과거 성공으로 미구현 기능이나 변경된 코드의 동작을 보장하지 않는다.

## 검토 기준과 실행 결과

2026-12-19 UTC에 검토한 P5 패키지는 영문 커밋으로 이력을 정리하기 전에 만들었다. 당시 원격 CI, 외부 서비스 배포와 레지스트리 발행은 수행하지 않았다. 새 이력에서 아래 두 시점의 파일 트리는 각각 원본과 동일하다.

| 검토 대상 | 기존 커밋 | 동일한 소스의 현재 커밋 |
| --- | --- | --- |
| 세 DB와 주문 측정 | `df4be4eb596ff5ebf9901dd76045a31964f70eee` | [`b138b91`](https://github.com/progresshans/nuages/tree/b138b911c7123b9a89d01167a45b7f974a2543bf) |
| 최종 소스 패키지 | `1fe8e4f882008076defa55ac5bccf7932b54122c` | [`0753d0c`](https://github.com/progresshans/nuages/tree/0753d0c57abc522042c2f9be3d8c6807747e2026) |

아래 SHA-256은 원본 아카이브의 값이다. Cargo가 패키지의 `.cargo_vcs_info.json`에 기록하는 커밋 ID가 달라지므로 현재 이력에서 같은 소스를 다시 묶어도 아카이브 지문은 달라질 수 있다.

| 대상 | 확인한 동작 | 적용 범위 |
| --- | --- | --- |
| macOS 27.2.1 ARM64, Rust 1.100.1 | 전체 기능의 워크스페이스 일반 검사 96개, 포맷과 Clippy, Rust API 문서 | 네이티브 Mac에서 변경 경로 76개와 나머지 20개를 나눠 실행 |
| Linux ARM64, Rust 1.95.0 | 전체 기능의 일반 검사 96개 | 네트워크를 끈 Debian Bookworm 컨테이너. 로컬 SQLite 사용 |
| SQLite | Board·Shop, 기존 이력과 데이터 보존, 관계·인덱스·키·롤백, 이미지와 DB 복원 | 잠금 파일이 선택한 번들에서 확인. 기능상 `unixepoch()`를 제공하는 3.38 이상 필요 |
| PostgreSQL 17.12, MySQL 8.4.13 InnoDB | TLS, 잘못된 CA와 TLS 비활성 설정 거부, 인증서 교체, 단독 드라이버 빌드, Board·Shop 및 [변경 이력 복구](DATABASES.md#중단과-재개) | Mac의 앱이 OrbStack의 격리된 Linux 서버에 접속 |
| React 예제 | Node.js 24.11.1, npm 11.6.2에서 요청 경로와 충돌 처리 5건, Vite 빌드 | 별도 프런트엔드의 선택 사례. 기본 서버에는 Node.js가 필요 없다. |

일반 검사에서 제외하는 네 항목은 [Board 이식성](../examples/board/tests/flows/portability/mod.rs), [Shop 이식성](../examples/shop/tests/commerce/main.rs), [서버 변경 이력](../crates/nuages/src/data/migration/server/tests.rs), [업무별 측정](../examples/shop/tests/commerce/workload.rs)이다. P5의 DB 검토 시점에 `./db verify sqlite pg mysql --board --shop --migrations --workload`로 따로 확인했다. 이후 [관리 화면의 작업 이름과 필터, 폼 주소](WEB.md#모델별-관리-작업과-표시)를 수정했다. 저장·마이그레이션과 Shop 주문 경로는 그대로여서 별도 DB 검사를 반복하지 않았다. 일반 검사 수에 더하거나 두 운영체제의 같은 검사를 합쳐 고유 기능 수로 세지 않는다. [검사 선택과 재현 방법](DELIVERY.md)

### 실제 앱과 장애 대응

- 최종 압축 파일에서 CLI를 설치하고 새 앱 두 개를 만들었다. 기본 앱은 OpenAPI 경로 15개, HTML과 이미지가 없는 SQLite 앱은 10개가 등록됐다. 두 앱의 실제 HTTP에서 가입, 로그인과 세션 교체, 초안 격리, 관리자 경로 활성 여부, 승인과 공개 조회를 확인했다. API 전용 의존성 그래프에서 MiniJinja·image·object_store·multer를 제외했다.
- 최종 패키지로 생성한 게시판을 브라우저에서 열어 공개 글과 첨부 표시, 한국어·영어 전환을 확인했다. 키보드로 서로 다른 비밀번호를 제출했을 때 확인란의 오류가 요약되고 두 비밀번호는 비워졌다. 오류 링크에 Enter를 누르면 확인란으로 이동했다.
- [P0에서 만든 앱](UPGRADING.md#p0에서-만든-앱)은 P4 전환 시 Cargo 기능과 소스 경로만 바꿨다. 기존 v1 이력, 게시물, 이미지와 API를 유지했고 추가 DDL이 발생하지 않았다. [별도 크레이트](../examples/board/tests/flows/reuse.rs)에서 모델을 가져와 다른 사이트 정책과 상세 템플릿도 적용했다.
- Shop에서는 주문 키의 재시도와 입력 변경, 마지막 재고 경쟁, 반대 순서로 담은 장바구니, 다른 조직의 관계 차단, 주문 가격 보존, 첨부와 감사·알림의 동시 처리를 확인했다. 실제 결제·배송 연동은 예제에 포함하지 않는다.
- [세 엔진의 별도 대상 복원](OPERATIONS.md#백업과-복원)에서 변경 이력, 게시물과 첨부 바이트, 감사, 로그인과 다음 키 발급을 확인했다. 서버 DB에서는 알림 중복 여부도 대조했다. PostgreSQL이 복원한 세 가지 이미지 제약의 동등한 캐스트 표기만 인식하도록 수정했고 제약 삭제와 새 허용값 추가는 계속 감지했다.
- [상태 확인](OPERATIONS.md#상태-확인과-경보)에서 연결 풀을 점유한 동안 생존 확인은 204, 준비 상태는 503이었다. 연결을 돌려주면 204로 회복됐다. 실제 SIGTERM에서 새 연결 수락이 중지됐고, 이미 본문을 받기 시작한 가입 요청은 201과 계정 한 건으로 완료됐다. 프로세스 종료 코드는 0이었다.
- HTTPS 공개 출처를 지정한 로컬 HTTP 리스너에서 신뢰할 Host와 보안 쿠키, 잘못된 Host 거부, 요청 ID와 로그 비식별화를 확인했다. 운영 프록시 자체나 공인 웹 인증서의 검증은 포함하지 않는다. DB 서버에서는 별도 시험 환경에서 실제 인증서를 교체하고 이전 CA 거부와 새 CA 연결을 확인했다.

### 성능 판단

[측정 자료](DELIVERY.md#shop-주문-처리-비교)는 P3에서 저장 경로를 결정할 때 수집했다. 20품목 주문의 SQLx 쿼리 이벤트가 SQLite 69 → 13, PostgreSQL 72 → 16, MySQL 114 → 18로 줄었다. 한 품목 주문과 목록에서 일관된 지연 감소는 확인하지 못했다. 현재는 SQLx를 유지한다. 이 수치는 후보 전체의 처리량, p99 지연이나 운영 순위를 보장하지 않는다.

P5에서 [주문 경로를 측정](reference/shop-candidate.csv)했을 때 20품목 주문의 쿼리 이벤트 중앙값은 SQLite 12회, PostgreSQL 15회, MySQL 17회였다. 목록이 1건에서 20건으로 늘어도 각각 5회·6회·7회였다. 같은 초의 세션 만료 갱신을 생략하고 읽기용 명령이 쓰기 잠금을 요구하지 않도록 바뀌었다. 이 측정은 DB별로 병렬 실행했다. 여러 엔진의 수치를 직접 비교해 순위를 정하거나 P3의 순차 측정과 섞지 않는다.

## 설치 파일과 재현

버전은 세 패키지 모두 `0.1.0-dev`다. `publish = false`로 두었다. 각 소스 패키지의 VCS 정보, 원본 파일, 두 라이선스와 CLI의 Board 템플릿을 대조했다. 외부 패키지의 원문이나 실행 파일·JS 번들은 이 세 아카이브에 포함되지 않는다.

| 소스 패키지 | 파일 수 | SHA-256 |
| --- | ---: | --- |
| `nuages-derive` | 9 | `2c0f102a79223beb12a3e7c716d07fde12f766b55d5ea5e3e3241dfaa14c3ad2` |
| `nuages` | 86 | `da2c970dab61961e96de91203c62cdfbd51052b3674d74b1b9011fb13357bc46` |
| `nuages-cli` | 14 | `d3ec6f4b657d3b212f8d66d2a394db78e534ba3115d970d21a83d7c3caa160d6` |

일반 개발은 [체크아웃에서 설치](../crates/nuages-cli/README.md)한다. 검토한 소스와 같은 내용으로 패키지를 만들려면 `0753d0c`의 깨끗한 작업 트리에서 다음을 실행한다. 파일 지문은 소스 커밋, Cargo 버전, 패키지 메타데이터에 따라 달라질 수 있다.

```sh
cargo fetch --locked
cargo package --offline --locked --no-verify -p nuages-derive -p nuages-cli
cargo package --offline --locked --no-verify -p nuages \
  --config "patch.crates-io.nuages-derive.path=\"$PWD/crates/nuages-derive\""
```

`--no-verify`로 패키지별 자동 빌드를 생략하고 실제 소비 앱을 별도 디렉터리에서 검증했다. 아직 발행하지 않은 derive는 검증용 앱의 [Cargo 패치](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html#the-patch-section)로 압축을 푼 버전에 연결했다. 앱이 다른 디렉터리의 Nuages 버전을 사용하지 않는지 의존성 그래프도 확인했다. 이 절차로 crates.io에서 바로 설치할 수 있게 되는 것은 아니다.

## 발행하기 전에 남은 결정

1. **현재 지원 범위**는 [개발판의 지원과 호환성](SUPPORT.md)에 따른다. 위 P5 기록은 당시 환경의 결과다. 정식 발행 전에 지원 계열과 종료일, 전환 기간을 확정한다.
2. **소스 저장소**는 개인 계정에서 관리한다. 2026-12-28 UTC에 crates.io API에서 `nuages`·`nuages-cli`·`nuages-derive`는 각각 HTTP 404였다. 이름을 예약하지 않았으며 발행 가능성을 보장하지 않는다. 발행 시점의 소유 권한, 배포 담당자와 복구 방법을 확인하고 매크로 → 런타임 → CLI 순으로 실제 의존성 해석을 확인한다. [OpenID Connect](DEPENDENCIES.md#openid-connect-의존성)의 수정 버전이 레지스트리에 있는지 다시 확인하고 런타임의 Git 의존성을 대체한다. 임시 레지스트리에서 확인한 CLI의 버전 선택을 공개 레지스트리에서도 확인한다.
3. **GitHub 비공개 제보 기능**은 2026-12-28 UTC에 저장소 설정에서 활성 상태를 다시 확인했다. [신고 경로와 담당](../SECURITY.md)을 유지하고 발행 전 알림 수신과 인수인계 절차를 확인한다. 이번에 제보를 보내지는 않았다. [P5 공지 점검과 P18 잠금 파일 대조](DEPENDENCIES.md)는 시점과 대상이 다르다. 발행 후보의 최신 보안 공지와 실제 배포할 실행 파일·JS 번들·네이티브 코드의 고지는 발행 전에 다시 확인한다.
4. **운영 환경의 지원 범위**와 OS·CPU·서버 버전, 인증서와 프록시 구성, 백업 주기와 복구 목표를 확정한다. Windows와 Linux x86_64의 실제 서비스 운영, 다른 DB 주 버전, 실서비스의 외부 메일·객체 저장소·분산 큐, 운영 부하와 장시간 장애는 검증 범위에 포함되지 않는다.

위 항목은 실제 발행과 운영 범위를 정할 때 다시 확인한다. 문구 수정이나 일상 PR에서 이 검토를 반복하지 않는다.
