# Nuages

**The full-stack web framework Rust deserves.**

*Inspired by Django. Built for Rust.*

Nuages is an independent, open-source web framework for Rust. Start with a Rust model and use it to build HTML pages, a JSON API, and an admin site that share validation and permissions.

Nuages는 Django의 모델 중심 개발 방식에서 영감을 받은 **Rust 풀스택 웹 프레임워크**다. Rust 구조체에 필드와 관계를 한 번 정의하고, 같은 모델에 폼과 API, 관리 화면을 연결한다. 앱이 커지면 필요한 화면이나 동작만 직접 작성할 수 있도록 설계한다.

**Development preview · 0.1.0-dev** · Run Agenda, Board and Shop on SQLite, PostgreSQL or MySQL. Use a [source bundle or pinned Git revision](docs/PACKAGING.md). The Rust API and migration format are still evolving. No crates.io release is available.

**개발 버전** · Rust와 SQLite로 게시판을 바로 시작할 수 있다. PostgreSQL과 MySQL은 [Cargo 기능으로 선택](docs/LOCAL_DEVELOPMENT.md#서버-db를-사용하는-앱)한다. 운영 서비스에 적용하기 전 API와 변경 이력 형식이 달라질 수 있다.

[첫 앱 실행](#run-your-first-app) · [문의 서비스 만들기](docs/FIRST_APP.md) · [공개 API](docs/API.md) · [설치](docs/PACKAGING.md) · [기존 앱 이전](docs/UPGRADING.md) · [지원 범위](docs/SUPPORT.md) · [검증 결과](docs/RELEASE.md) · [License](#license)

## Run your first app

개발에는 최신 stable Rust와 Cargo를 권장한다. 최소 지원 버전은 1.95다. 이 저장소 루트에서 실행한다. [CLI 설치 안내](crates/nuages-cli/README.md) · [기존 앱 업그레이드](docs/UPGRADING.md)

새 앱은 예제 코드와 로컬 Nuages를 참조하는 `Cargo.toml`을 받는다. `../my-board`에는 아직 없는 디렉터리를 지정한다.

```sh
cargo build --locked -p nuages-cli
export PATH="$PWD/target/debug:$PATH"
nuages new ../my-board
cd ../my-board
nuages migrations make
nuages migrations check
nuages migrations plan
nuages migrations apply
NUAGES_BIND=127.0.0.1:18787 nuages run
```

1. [게시판](http://127.0.0.1:18787/)에서 가입하고 로그인한 뒤 초안을 쓴다. [내 글](http://127.0.0.1:18787/api/mine/)과 [공개 카드](http://127.0.0.1:18787/api/cards/)의 차이를 확인한다.
2. 승인용 계정 `reviewer`를 따로 가입시킨다. 새 터미널에서 생성한 앱 디렉터리로 이동해 `cargo run -- manage staff reviewer --group editors --grant board.publish`를 실행한다. 해당 계정을 직원으로 등록하고 `editors` 그룹 전체에 게시 권한을 준다.
3. `reviewer`로 다시 로그인하고 [관리 홈](http://127.0.0.1:18787/admin/)에서 글 목록을 열고 초안을 승인한다. 글 상세에서 변경 이력을 확인한다. 로그아웃한 뒤 [게시글 API](http://127.0.0.1:18787/api/articles/)를 열면 승인된 글만 보이고 검토 메모는 보이지 않는다.

게시판이 필요 없으면 `nuages new ../my-notes --template minimal`로 개인 메모 앱을, `nuages new ../notes-api --template api`로 HTML이 없는 API를 만들 수 있다. [여러 앱에서 쓰는 모듈](docs/API.md#재사용-모듈을-두-앱에-추가하기)은 별도 디렉터리에 생성한다.

한 번 실행할 때는 앱 디렉터리에서 `nuages run`을 쓴다. macOS와 Linux에서는 [`nuages dev`](docs/LOCAL_DEVELOPMENT.md#서버-자동-재시작과-오류-확인)로 소스가 바뀔 때마다 다시 빌드한다. 기본 주소는 `127.0.0.1:8000`이다. 위 주소를 유지하려면 같은 `NUAGES_BIND`를 사용한다. 원격 DB나 Node.js 없이 실행된다. [CLI와 데이터 변경](docs/API.md) · [선택형 React 예제](examples/react/README.md)

## Start with a model. Build the whole app.

[Board 앱](examples/board/src/lib.rs)은 [Article](examples/board/src/articles.rs) 하나로 글 작성 화면과 공개 카드 목록을 만든다. 먼저 계정과 두 리소스를 등록한다.

```rust
pub fn app() -> App {
    let app = App::new("Board");
    #[cfg(feature = "html")]
    let app = app.admin_site("/admin/");
    app.accounts(accounts()).mount(posts()).mount(cards())
}
```

글은 `board.articles`라는 이름에서 `/api/articles/`, `/articles/`, `/admin/articles/` 경로를 만든다. [전체 예제](docs/API.md#게시판-구성)에서 계정 설정, 읽기 전용 카드, 화면 배치와 관리자 동작을 각각 함수로 정의한다.

```rust
fn posts() -> Resource<Article> {
    let posts = Resource::new()
        .name("board.articles")
        .operation_prefix("articles")
        .default_api()
        .view(Route::list("mine", "/api/mine/", views::mine).query(QueryParam::integer("size")))
        .search(Article::TITLE)
        .filter_by(Article::PUBLISHED)
        .order_by(|row| row.id)
        .page_size(10)
        .action(PUBLISH, "publish", publish)
        .notify(PUBLISH);

    #[cfg(feature = "html")]
    let posts = posts
        .default_pages()
        .editorial(post_layout())
        .admin(admin::posts());
    #[cfg(feature = "images")]
    let posts = posts.model_media();
    posts
}
```

[내 글 뷰](examples/board/src/views.rs)는 자동 목록과 같은 조회 권한을 적용한 뒤 내 글만 고른다. [관리자](examples/board/src/admin.rs)와 JSON API가 호출하는 게시 승인 명령은 글의 변경과 필수 감사 기록을 한 트랜잭션에 저장한다.

## Start with a model

Use a query directly in an application command or an authorized storage service. Add domain methods only where they help. Registered resource views keep their permissions and projections through [scoped queries](docs/API.md#등록한-리소스를-보고서에서-읽기).

```rust
let product = Product::get(id).await?;
let prices = Product::values(|p| p.price).get(&ids).await?;
let offers = Product::filter(|p| p.is_active & p.stock.gt(0))
    .order_by(|p| p.price)
    .limit(20)
    .await?;
```

위 코드는 활성 여부·재고·가격을 가진 일반 상품 모델과 상품 키 목록 `ids`를 가정한다. `prices`는 요청한 순서와 중복을 보존하고 없는 상품 자리에 `None`을 둔다. 조직별 [Shop](examples/shop/src/catalog.rs)은 먼저 회원 자격을 확인한다. [기본 실행과 트랜잭션](docs/MODELS.md#모델에서-조회하고-실행하기) · [사용자 정의 조회](docs/MODELS.md#자주-쓰는-조회에-이름-붙이기) · [앱별 변경 의존성](docs/DATABASES.md#앱별-의존성과-기존-이력-이어-쓰기)

## Build more. Repeat less.

| 개발자가 정할 것 | Nuages가 연결할 것 |
| --- | --- |
| Rust 모델의 [타입과 제약](docs/MODEL_FIELDS.md), 키와 관계 | 타입이 있는 ORM 쿼리와 검토 가능한 마이그레이션. 이식 가능한 필드는 세 DB에서 같은 이력을 쓰고 PostgreSQL 배열·구간은 별도로 선택한다. |
| 공개할 필드와 생성·수정 시의 예외 | HTML 폼, JSON 입력·출력과 OpenAPI. 고정 목록은 새 DB 열을 자동 공개하지 않는다. 동적 읽기는 [명시적으로 선택](docs/MODELS.md#선택을-생략할-때)한다. |
| 계정, 접근 정책과 업무 명령 | 기본 화면, 직접 만든 뷰, 관리자와 관리 명령이 공유하는 권한 검사와 저장 절차 |
| 직원에게 맡길 모델과 작업 | [Books](examples/books/src/admin.rs)처럼 `admin.register::<Author>()`로 편집기를 열거나 `admin.resource(BOOKS)`로 기존 정책을 사용한다. [직원 전용 함수](docs/ADMIN.md#선택한-행에-일반-함수-실행하기)로 선택한 행에 작업을 실행한다. |
| 필요한 사용자 경험 | 서버에서 렌더링하는 HTML과 기본 관리자, JSON 전용 앱 또는 두 방식의 조합. React는 선택 사항이다. |

기본 HTML 앱과 관리자는 Rust 서버에서 렌더링한다. 별도 프런트엔드가 있다면 같은 Nuages 앱에서 JSON API만 열 수 있다. ORM과 마이그레이션은 앱의 설정과 등록 정보를 공유하며 독립 ORM 배포는 지원 범위에서 제외한다. [지원 범위와 이유](docs/DECISIONS.md#어디까지-지원할까)

[Tag 예제](crates/nuages/src/data/tests.rs)는 작성자가 없는 모델의 스키마 변경 뒤 기존 행과 키가 보존되는지 확인한다. Board에서는 대표 이미지, 로컬 복구 메일과 한·영 오류 표시도 사용해 볼 수 있다. [첫 데모와 초기 구현 범위](docs/ROADMAP.md) · [병렬 개발](docs/DELIVERY.md) · [파일과 이미지](docs/FILES.md)

## 행사와 발표 신청 관리하기

[Agenda에서 발표 신청 검토하기](examples/agenda/README.md#발표-신청-검토하기) · [권한과 실패 처리](docs/WEB.md#p12-조직별-관리자)

행사명과 장소를 함께 검색하고 행사와 발표 두 건을 한 화면에서 저장한다. 다른 사람이 발표를 먼저 수정하면 전체 변경이 취소되고 입력값과 충돌한 행이 표시된다. 여러 신청을 승인할 때는 성공한 항목을 유지하고, 일괄 반려할 때는 하나라도 실패하면 선택 전체를 취소한다. 앱이 작업별로 결정한 동작이다.

[Agenda 접수대](examples/agenda/README.md#접수대에서-다음-발표-찾기)는 가격과 발표 ID 순으로 강연을 찾는다. 목록 앞쪽에 새 발표가 등록돼도 커서로 직전 항목에 이어서 조회한다.

[조회 직원](examples/agenda/src/lib.rs)은 행사와 심사 이력, 승인 대기 중인 행사 자료를 볼 수 있다. 편집 권한이 없는 직원은 직접 주소를 호출해도 변경할 수 없다.

- [정수 또는 UUID 계정](docs/SECURITY.md#uuid-계정-식별자) · [기존 앱 이전](docs/UPGRADING.md#계정-전환과-관리-화면)

## 소셜 계정으로 가입하고 로그인하기

GitHub, Google, Microsoft 중 필요한 제공자를 등록하고 [소셜 가입](docs/API.md#소셜-가입과-추가-입력)을 열면 같은 버튼에서 가입과 로그인이 이어진다. 아래 예시는 비밀번호가 없어도 가입할 수 있다.

```rust
let accounts = Accounts::username()
    .social_signup()
    .github(github_id, github_secret)
    .google(google_id, google_secret)
    .microsoft(microsoft_id, microsoft_secret);
```

기존 사용자만 로그인할 수 있게 하려면 `.social_signup()`을 생략한다. 일반 비밀번호 가입은 `.signup()`으로 따로 선택한다. [이메일을 로그인에 쓰는 앱](docs/SECURITY.md#신규-가입과-같은-이메일의-계정-연결)은 동일한 주소를 확인해도 기존 계정으로 로그인하고 연결을 직접 승인해야 한다.

가입 후 [로그인 수단](docs/SECURITY.md#로그인-수단과-복구-키)에서 비밀번호를 등록하거나 다른 제공자를 연결할 수 있다. 복구 키는 발급한 화면에서만 볼 수 있다. [직원 MFA](docs/SECURITY.md#직원-다중-인증과-복구)를 켠 직원은 로컬 비밀번호와 추가 인증을 사용한다.

- [제공자 설정](docs/API.md#소셜-로그인-설정) · [HTML과 JSON 경로](docs/WEB.md#소셜-로그인과-콜백) · [기존 앱에 적용하기](docs/UPGRADING.md#소셜-로그인-제공자-추가)

## 초대로 워크숍 예약하기

[Agenda](examples/agenda/README.md#초대받은-워크숍-예약하기)에서는 공개 일정에 발표자가 동의한 이름만 표시한다. 등록할 때는 초대 코드를 받고, 좌석을 바꿀 때는 변경 사유와 버전을 받는다. [예약 모델과 두 핸들러](examples/agenda/src/workshops/bookings.rs)가 HTML과 JSON에서 함께 쓰인다. 좌석이 이미 찼다면 초대 코드도 사용 전 상태로 돌아간다.

- [필드 선택과 추가 입력](docs/MODELS.md#등록과-수정에서-다른-입력-받기) · [직접 작성한 뷰](docs/API.md#p10-자동-처리를-교체하는-경계) · [앱별 템플릿과 자산](docs/WEB.md#p10-앱별-화면과-api)
- [확인한 이메일로 로그인](docs/SECURITY.md#확인된-이메일로-로그인하기) · [서비스용 토큰](docs/SECURITY.md#독립-클라이언트용-api-토큰) · [조직별 자동 화면](docs/SECURITY.md#조직별-자동-리소스)

## 여러 모델을 함께 저장하기

[Shop](examples/shop/README.md)은 조직별 상품을 조회하고, 한 주문에서 여러 상품의 재고·단가·수량·선택한 사진을 함께 저장하는 API 예제다. 같은 주문을 다시 보내도 이전 영수증을 돌려준다. 주문 뒤 상품 가격을 바꿔도 당시 구매 금액은 유지된다.

[개인 지출 보고서](examples/shop/README.md#개인-지출-보고서)는 주문 금액을 통화별로 집계하고 선택한 주문에 한 번에 확인 표시를 남긴다. [보고서의 조회 비용 비교](docs/LOAD.md#shop-지출-보고서의-조회-비용)

[주문 승인](examples/shop/README.md#조직별-주문-승인)은 JSON과 선택형 HTML을 지원한다. 같은 사용자가 한 조직에서는 승인하고 다른 조직에서는 금액만 조회할 수 있다. 구매자용 영수증과 사진은 승인자에게 공개되지 않는다.

[조직별 모델](examples/shop/src/models.rs) · [주문 처리](examples/shop/src/orders.rs) · [HTTP와 OpenAPI](examples/shop/src/routes.rs) · [재고 경합 검사](examples/shop/tests/commerce/concurrency.rs)

## 이름의 유래

[Django](https://docs.djangoproject.com/en/6.1/faq/general/)는 재즈 기타리스트 장고 라인하르트의 이름을 땄다. Nuages는 그가 연주한 곡 [*Nuages*](https://catalogue.bnf.fr/ark:/12148/cb38072431s)에서 이름을 가져왔다. 프랑스어로 [구름들](https://www.larousse.fr/dictionnaires/francais-anglais/nuage/54792)이라는 뜻이다. Django에서 익숙한 개발 경험을 Rust의 타입, 컴파일 진단과 비동기 실행 방식에 맞게 설계하는 독립 프로젝트다.

## DB 환경과 이식성 확인

`./db test`는 기본 SQL을 점검하고 `./db verify`는 실제 Nuages 앱과 마이그레이션을 확인한다. Board의 SQLite 파일과 마이그레이션은 앱의 `nuages` 명령으로 관리한다. Nuages 저장소 루트에서 실행한다. 서버 DB가 필요한 경우에만 OrbStack에서 해당 버전을 켠다. 기존 PostgreSQL `5432`와 MySQL `3306`은 사용하지 않는다.

```sh
./db test sqlite          # 서버 없이 바로 확인

./db up pg               # PostgreSQL 17만 시작
./db verify sqlite pg    # 한 번 빌드한 앱을 두 임시 DB에서 확인
./db status
./db stop pg             # 개발 데이터 보존
```

MySQL 8.4는 `pg` 대신 `mysql`을 사용한다. 둘 다 필요하면 `./db up pg mysql`로 시작하고 `./db stop all`로 이 프로젝트의 서버만 종료한다. [버전 선택·접속·격리 테스트](docs/LOCAL_DEVELOPMENT.md)

조회 경로만 바꿨다면 `./db verify pg mysql --queries`, 기존 인덱스 변경은 `./db verify mysql --migrations=keys`처럼 [검사 대상을 선택](docs/LOCAL_DEVELOPMENT.md#마이그레이션-검사-선택)한다. 필요한 묶음을 한 명령에 넣으면 같은 Cargo 실행에서 준비한다. 비가역 변경에 대비한 [별도 DB 복원 연습](docs/OPERATIONS.md#이전-버전으로-복원하는-연습)은 `./db rehearse sqlite`부터 실행할 수 있다.

## 계정과 운영

새 계정의 기본 저장 방식은 Argon2id 7 MiB·5회다. 19 MiB·2회와 PBKDF2-HMAC-SHA256도 선택할 수 있다. P66 앱은 [기존 계정을 읽는 버전부터 전환](docs/UPGRADING.md#p66-앱을-현행-개발판으로-옮기기)한다. [인증 설정](docs/SECURITY.md#비밀번호-저장-정책-전환) · [로그인과 일반 API 측정](docs/LOAD.md#동시-로그인과-일반-api) · [작업과 종료](docs/RUNTIME.md) · [복구](docs/RECOVERY.md)

일반 비밀번호 로그인 실패 횟수는 선택 사항이다. Board는 `.login_failure_limit(10, 300)`을 명시하고, 기본 계정 설정은 일반 실패를 세지 않는다. 외부에 공개하기 전 [실패 정책](docs/SECURITY.md#로그인-실패와-서버-과부하)을 정한다. [이전 기본값을 유지하는 방법](docs/UPGRADING.md#로그인-실패-제한과-용량-설정-옮기기)도 확인한다.

`nuages check --deploy`로 [HTTP 수용량](docs/RUNTIME.md#서버-전체의-요청-수용량)과 [계산 동시성·메모리](docs/OPERATIONS.md#비밀번호-계산-수용량-확인하기)를 확인한다. 앱 수용량을 정할 때는 로그인 성공 수와 일반 API의 지연을 함께 측정한다.

[Lantern](docs/FIRST_APP.md)은 개인 문의와 담당 직원의 수정 이력을 처음부터 만든다. [Orchard](dev/orchard/README.md)는 기존 접수·부품·계정과 대기 작업을 보존하며 새 버전으로 옮긴다. [앱별 이력](docs/DATABASES.md#앱별-의존성과-기존-이력-이어-쓰기) · [서버 DB의 날짜와 금액](docs/NATIVE_STORAGE.md)

## 어디서 시작할까

| 목적 | 읽을 문서 |
| --- | --- |
| 앱에서 시작하기 | [Board](examples/board) · [Shop](examples/shop/README.md) · [Agenda](examples/agenda/README.md) · [Books](examples/books/README.md) · [Supply](examples/supply/README.md) |
| 한 모델을 폼·API·관리자로 연결하기 | [튜토리얼](docs/FIRST_APP.md) · [업무별 선언 고르기](docs/API.md#작업에-맞는-선언-고르기) · [키가 있는 링크](docs/WEB.md#같은-키로-링크와-조회-경로를-정의하기) |
| 지원 환경과 후보 검토 결과 | [버전과 호환성](docs/SUPPORT.md) · [배포 검토](docs/RELEASE.md) · [기동과 복구](docs/OPERATIONS.md) |
| 보안 문제와 의존성 | [비공개 제보 안내](SECURITY.md) · [의존성 공지와 라이선스](docs/DEPENDENCIES.md) |
| 현재 범위와 범용 풀스택의 완성 기준 | [제품 결정](docs/DECISIONS.md) |
| 개발 준비와 서버 DB 선택, 테스트 명령 | [로컬 개발 환경](docs/LOCAL_DEVELOPMENT.md) |
| ORM 조회와 성능 | [읽기 전용 열 선택](docs/MODELS.md#저장-모델과-조회-결과) · [검색 200페이지 전후 비교](docs/LOAD.md#p17-검색-페이지-비교) |
| 기존 앱의 설정·DB·API 전환 | [업그레이드](docs/UPGRADING.md) |
| 다음 개발 세션의 출발점 | [구현 순서와 완료 기준](docs/ROADMAP.md) · [AI 병렬 분담](docs/DELIVERY.md#전면-리팩토링의-병렬-개발) |
| Django와 비교한 지원 범위 | [독립 앱의 SQL과 개발 비용](docs/RESEARCH.md#독립-앱-lantern과-django-비교) · [행사와 예약](docs/RESEARCH.md#django와-비교한-업무) |
| 생성한 앱에 모델과 화면 추가 | [도서 목록·개인 서재·관리자 실습](examples/books/README.md) |
| 사용자 코드와 패키지 경계 | [공개 API](docs/API.md) · [아키텍처](docs/ARCHITECTURE.md) |
| 모델·ORM·스키마·폼 | [모델과 데이터 표현](docs/MODELS.md) |
| PostgreSQL·MySQL·SQLite, 트랜잭션과 마이그레이션 | [다중 DB 설계](docs/DATABASES.md) |
| 라우팅·뷰·HTML·API·관리자·React | [웹 인터페이스](docs/WEB.md) |
| 첨부 권한·저장·이미지 변환과 정리 | [파일과 이미지](docs/FILES.md) · [다중 첨부와 S3](docs/FILES.md#p13-파일과-외부-저장소) |
| 백그라운드 작업과 조회 성능 | [워커와 일정](docs/TASKS.md) · [메일](docs/MAIL.md) · [캐시 무효화](docs/CACHE.md) |
| 추가 언어와 별도 클라이언트 | [현지화](docs/WEB.md#p13-현지화와-클라이언트) · [OpenAPI와 React](examples/react/README.md) |
| 인증·권한·조직·감사 | [접근 제어와 무결성](docs/SECURITY.md) |
| 병렬 작업, 변경별 검사와 CI 비용 | [개발과 CI](docs/DELIVERY.md) |
| 이전 실험 결과, 한계와 원자료 | [연구 근거](docs/RESEARCH.md) |

<details>
<summary>기능별 코드와 실험 찾아보기</summary>

**기존 앱에 기능 추가** · [관계를 이름으로 읽기](docs/MODELS.md#이름-있는-조회-결과와-관계) · [화면과 관리 명령의 공통 조회](docs/API.md#화면과-명령에서-같은-보고서-쓰기) · [타입으로 JSON 경로 선언](docs/WEB.md#요청과-응답-타입으로-json-경로-선언하기) · [관리자 화면 구성](docs/WEB.md#모델별-관리-작업과-표시) · [테스트 앱 시작](docs/API.md#테스트-계정과-브라우저-준비) · [빌드 중복 줄이기](docs/LOCAL_DEVELOPMENT.md#같은-소스에서-검사를-묶는-방법)

**기존 서비스 확장** · [권한이 적용된 재고 집계](docs/MODELS.md#권한을-적용한-열-선택과-집계) · [품번 입력과 저장](docs/WEB.md#모델-문자열의-입력과-저장) · [기존 API 이름 유지](docs/API.md#공개-작업-id) · [외부 테이블 일부만 읽기](docs/EXISTING_DATABASES.md#외부-테이블의-일부-열만-읽기) · [배포 전 진단](docs/OPERATIONS.md#앱-선언과-배포-설정-검사)

**폼과 API** · [여러 행 입력](docs/MODELS.md#여러-행을-받는-formset) · [부모·자식 편집](docs/WEB.md#일반-폼과-api의-자식-저장) · [모델의 입력 규칙 재사용](docs/MODELS.md#p27-모델의-입력-규칙을-폼에서-좁히기) · [요청과 응답 구조체](docs/API.md#p27-폼과-api-선언-선택하기) · [오류 위치와 OpenAPI](docs/WEB.md#p27-입력-오류와-스키마-참조) · [P27~P34 개발 계획](docs/ROADMAP.md#p27부터-p34까지-풀스택-개발)

**ORM** · [선택 열을 벡터로 받기](docs/MODELS.md#필요한-열을-벡터로-받기) · [SQL 횟수와 실행 계획](docs/MODELS.md#sql-실행-횟수와-계획-확인하기) · [앱별 메모리와 빌드 비용](docs/ORM_PERFORMANCE.md) · [데이터 API 안정화 범위](docs/SUPPORT.md#p26-데이터-api-안정화-범위)

**기존 프로젝트** · [기존 DB에서 모델 생성과 조회](docs/EXISTING_DATABASES.md) · [분기와 병합](docs/DATABASES.md#이력-분기와-순서를-보존하는-병합) · [새 설치 압축](docs/DATABASES.md#빈-db에-압축-이력-적용하기) · [Books 저자와 대출](examples/books/README.md#9-저자와-대출을-분리해서-추가하기) · [공용 모듈](examples/desk-kit/README.md#기존-공지에-읽음-확인-추가하기)

**모델 조회** · [조건과 정렬을 클로저로 작성하기](docs/MODELS.md#모델에서-조건과-정렬-선택하기) · [지정한 행 수만 읽기](docs/MODELS.md#정해진-행-수와-페이지-구분하기) · [현재 사용자의 목록 좁히기](docs/API.md#5-orm-자동-처리와-직접-작성한-뷰)

**쓰기와 동시성** · [고유 키와 일괄 변경](docs/MODELS.md#고유-키로-생성과-갱신-구분하기) · [잠금과 재시도](docs/DATABASES.md#행-잠금과-재시도) · [목표 버전 이동](docs/DATABASES.md#목표-버전까지-적용하거나-되돌리기) · [주문·재고 경합 결과](docs/RELEASE.md#실제-http-서버의-동시-쓰기)

**대량 조회와 이전** · [서브쿼리·윈도·집합](docs/MODELS.md#대량-조회와-sql-조합) · [Supply 재고 이동](examples/supply/README.md#상품별-재고-이동-읽기) · [Agenda 접수대](examples/agenda/README.md#접수대에서-다음-발표-찾기) · [100만 행까지 읽기](docs/LOAD.md#p23-대량-조회와-메모리) · [백필 중단과 재개](docs/RECOVERY.md#p23-구간-복사-중단과-재개)

**값과 DB 함수** · [현지 날짜로 공연 조회](examples/agenda/README.md#현지-날짜로-공연-찾기) · [승인 월별 매출](examples/shop/README.md#승인-시각-기준-월별-매출) · [문자열·금액·JSON 경로](docs/MODELS.md#값과-db-함수) · [기존 데이터 변환과 복구](docs/RECOVERY.md#p22-범위-검사와-값-변환-복구)

**계산과 집계** · [계산 열과 정렬](docs/MODELS.md#한-행에서-값을-계산하고-결과별로-정렬하기) · [조건부 집계](docs/MODELS.md#조건부-집계와-상위-그룹) · [Shop 통화별 상위 구매자](docs/API.md#통화별로-상위-구매자-조회하기) · [과거 모델로 데이터 이전](docs/DATABASES.md#과거-모델로-데이터-옮기기) · [Books 출판사 분리](examples/books/README.md#8-실행-예제에서-출판사-연결하기)

**관계와 기존 데이터** · [상품과 태그를 함께 조회](docs/MODELS.md#한-페이지에-관계를-연결하기) · [게시글별 댓글과 태그](examples/board/README.md#토론-모아보기의-조회-방식) · [관계 추가·제거·교체](docs/API.md#중간-모델로-관계-집합-바꾸기) · [기존 발주를 유지하며 품번 변경](examples/supply/README.md#기존-상품의-고유-품번-옮기기) · [모델과 테이블 이름 변경](docs/DATABASES.md#모델과-테이블-이름-변경)

**조회와 변경 미리보기** · [조회 조건 재사용과 SQL 확인](docs/MODELS.md#조회-분기와-sql-미리보기) · [검색과 정렬](docs/WEB.md#여러-열에서-검색하고-정렬하기) · [페이지와 링크](docs/API.md#직접-작성한-목록에서-페이지-사용하기) · [이력 파일 작성 전 비교](docs/DATABASES.md#기록-전에-변경-내용-미리-보기)

**직원 권한과 변경 이력** · [기본 CRUD 설정](docs/API.md#직원-전용-crud로-시작하기)으로 조회·추가·수정·삭제를 따로 허용하고 [관리 홈](docs/WEB.md#여러-모델을-묶는-관리-홈)에서 업무별 화면을 연결한다. [Desk Kit](examples/desk-kit/README.md)는 Board 댓글 앱과 Supply가 공유하는 직원 공지 예제다. 같은 모듈이 관리자와 JSON API, 공지 현황, 프랑스어 번역과 집계 명령을 등록한다.

**같은 모델을 여러 화면에서 사용하기** · [폼과 API에 모델 필드 재사용](docs/MODELS.md#모델-필드를-폼과-직접-만든-api에서-재사용하기) · [관계의 ID 입력과 중첩 응답](docs/MODELS.md#관계-키를-입력하고-중첩-객체로-읽기) · [이름 있는 경로와 목록 필터](docs/WEB.md#자동-목록의-링크와-필터-이름) · [권한을 적용한 보고서 조회](docs/API.md#등록한-리소스를-보고서에서-읽기)

**게시판에 댓글 추가하기** · [Discussion 실행 안내](examples/board/README.md)에서는 기본 Board를 가져와 게시된 글에 대한 댓글, 검색, 내 댓글 수정과 관리자 숨김·복원을 추가한다. 기존 앱과 CLI가 생성하는 게시판은 그대로 사용할 수 있다.

**공개 상품부터 발주까지** · [Supply 실행 안내](examples/supply/README.md)에서 상품을 등록하고 재고가 기준 이하인 상품을 확인한 뒤 발주를 신청한다. [직원용 현황](examples/supply/src/restock.rs)은 페이지와 건수를 같은 시점에 읽고 [상품](examples/supply/src/inventory.rs)은 공개 카탈로그와 내부 재고 화면을 분리한다. 재고 기준과 승인 규칙은 이 SQLite 예제에만 있다.

**행사 등록부터 예약 확정까지** · [Agenda](examples/agenda/README.md)에서 편집자가 공연을 등록하고 좌석을 예약하고 티켓을 발급한다. 같은 [예약 모델](examples/agenda/src/reservations.rs)에서 일반 폼, JSON API, 관리 화면, 권한과 감사를 연결한다. 비회원은 [공개 안내](docs/WEB.md#p6-공개-경로와-입력-선언)를 볼 수 있다. [날짜·금액·JSON·UUID](docs/DATABASES.md#p7-타입별-왕복과-호환) · [기존 테이블 변경과 복구](docs/DATABASES.md#p8-기존-테이블-변경)

**예약을 확정하고 안내문 보내기** · [Agenda의 첨부와 확정 메일](examples/agenda/README.md#첨부와-확정-메일)에서는 수령 안내와 직원용 기록을 구분한다. 예약 확정과 함께 발송 요청을 저장하고 워커가 담당자의 현재 권한을 확인해 안내문만 보낸다. 로컬에서 시작하고 SMTP와 S3 호환 저장소를 따로 선택할 수 있다.

**ORM과 마이그레이션 사용하기** · [조건·단건·목록](docs/MODELS.md#모델에서-조회하고-실행하기) · [키 묶음과 권한](docs/MODELS.md#여러-키를-한-번에-조회하기) · [이전 초안 검토](docs/DATABASES.md#자동-변경과-결정할-사항) · [독립 앱과 DB별 검증 범위](docs/ORM_CHECKLIST.md#검증-결과)

**기존 서비스를 이전하기** · `nuages migrations check`로 DB 연결 없이 선언과 변경 파일을 비교한다. [Agenda 전환 연습](docs/RECOVERY.md#p18-agenda-실행-파일-교체와-복귀)은 예약을 유지한 채 열을 추가하고 중단된 이전을 재개한다. [운영자용 작업 조회](docs/TASKS.md#상태와-요청별-작업-조회)로 발송 상태를 확인한다.

**두 접수대와 한 자리** · [발표 입장과 보고서](examples/agenda/README.md#발표-입장과-행사별-보고서)에서는 두 직원이 같은 발표의 마지막 자리를 접수해도 한 건만 확정된다. 같은 배지는 기존 영수증을 돌려준다. 보고서는 고유 참석자 수, 매출과 트랙별 가격 순위를 한 시점에서 읽는다. [실제 핸들러](examples/agenda/src/talks.rs) · [ORM 사용법](docs/MODELS.md#p9-복합-조회와-집계) · [저장점과 읽기 전용 스냅샷](docs/DATABASES.md#p9-트랜잭션과-취소)

</details>

## 개발 원칙

- 한 앱의 실제 사용 흐름을 작게 연결한다. 독립된 작업은 병행하고 공유하는 타입·권한·저장 의미의 담당은 한 곳으로 정한다. Board·Shop·Agenda 중 영향받는 경로를 확인한다.
- 작은 변경은 작은 검사로 끝낸다. 수정할 때마다 모든 DB·운영체제·빌드 모드를 실행하지 않는다. 권한 우회, 데이터 손상, 롤백 실패 위험은 해당 실제 환경에서 확인한다.
- 앱 코드, HTTP 동작, 저장 데이터와 운영 방식의 호환성을 함께 본다. 내부 구현은 근거가 있으면 바꾼다.
- 문서상 채택, 실험에서 확인한 동작, 이 저장소에서 구현한 기능, 배포를 서로 구분한다.

## License

Nuages is dual-licensed under the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).

Nuages 프로젝트의 코드·문서·예제는 두 라이선스 중 하나를 선택해 사용할 수 있다. 제3자 자료에는 해당 자료의 라이선스와 고지가 적용된다. [적용 범위와 패키지 배포](docs/DECISIONS.md#라이선스와-기여)

## Contributing

Unless you explicitly specify different terms, contributions you intentionally submit for inclusion in Nuages are offered under both licenses so users can choose either one. Please identify any third-party material and its terms in your pull request.

다른 조건을 명시하지 않는 한 프로젝트에 포함할 목적으로 제출하는 기여에도 위의 두 라이선스를 적용한다. 외부 코드나 자료를 포함하면 출처와 이용 조건을 함께 적는다. PR에는 변경 이유, 직접 확인한 동작과 남은 한계를 간단히 적으면 된다. [개발과 검증](docs/DELIVERY.md) · [로컬 환경과 공개 파일](docs/LOCAL_DEVELOPMENT.md#공개-파일과-로컬-설정)
