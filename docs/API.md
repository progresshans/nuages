# Nuages 공개 API와 게시판 예제

## 하나의 API에서 작업별 응답 선택하기

[Agenda의 공연 목록](../examples/agenda/src/performances.rs)은 목록에서 큰 좌석 문서를 빼고 상세와 편집에는 그대로 제공한다. 리소스의 허용 필드와 입력 검증을 바꾸지 않고, 허용된 결과를 더 작게 만드는 설정이다.

```rust
schema!(Card for Story, fields(id, title), read_only);
schema!(Detail for Story, fields(id, title, body, version), read_only);
schema!(Receipt for Story, fields(id, version), read_only);

let stories = Resource::<Story>::new()
    .api("/stories/")
    .list_as::<Card>()
    .detail_as::<Detail>()
    .create_as::<Receipt>()
    .update_as::<Receipt>();
```

- 목록과 상세는 각각 독립적이다. 생성과 수정은 별도 지정이 없으면 상세 설정을 따른다. 명명한 전이도 상세 설정을 따른다. 지정하지 않은 출력은 기존 리소스 응답을 유지한다. 삭제는 본문 없이 응답한다.
- 모델의 읽을 수 있는 필드 중 id를 포함해 선택한다. 응답에는 기존 별칭과 관계 표현을 사용하며 선택에 없는 계산 필드는 제외한다. 사용자나 행 정책은 여기서도 추가로 필드를 가릴 수 있다. 변경 후 조회 범위에서 벗어나면 기존의 빈 응답 규칙을 유지한다.
- 열을 선택해도 생성·수정 폼, PATCH의 버전 검사, HTML·관리자, 별도 뷰나 보고서의 계약은 그대로다. `read_as`나 `read_only`가 막은 쓰기는 열리지 않는다. 외부에 제공하면 안 되는 열은 정책이나 스키마에서 제한한다. 출력 설정만으로 검색·정렬 권한을 제한하지 않는다.
- 응답에서 뺀 관계는 결과를 만들 때 조회하지 않는다. 예를 들어 생성 후 `Receipt`만 반환해도 제출한 관계 키의 대상과 할당 권한은 저장 전에 검사한다. 행별 권한 판정에 필요한 원본 열은 계속 읽는다.
- [실행과 OpenAPI 검사](../crates/nuages/tests/storage/resource_reads/responses.rs)는 별칭·계정별 필드 가림과 작업별 결과, 그대로 유지한 입력과 오래된 수정 거절을 대조한다.

[공개 QuerySet 재설계 목표와 예시](QUERYSET.md) · [진행 단계](ROADMAP.md#지금) · [이전 안내](UPGRADING.md)

[Board](../examples/board/src)는 `nuages new`로 만드는 기본 앱이다. SQLite로 시작하거나 [서버 DB](DATABASES.md)를 선택한다. [Press](#다른-크레이트의-모델에-프로젝트-정책-적용하기)는 Board의 모델에 다른 정책과 화면을 연결하고, [Shop](#7-주문과-재고를-함께-저장할-때)은 여러 모델을 한 명령에서 처리한다. 현재 지원 범위는 [로드맵](ROADMAP.md)을 참고한다.

처음에는 [작업에 맞는 선언](#작업에-맞는-선언-고르기)과 [모델 조회 예제](MODELS.md#모델에서-조회하고-실행하기)를 본다. 기존 앱을 옮길 때는 [P66과 현재 호출 비교](#전면-리팩토링에서-검토할-호출)에서 그대로 쓸 수 있는 호출과 새로 조합할 수 있는 호출을 확인한다.

## 작업에 맞는 선언 고르기

[Board](../examples/board/src/lib.rs)에서 글을 작성하고 수정하려면 `Article`에 저장할 열과 공개할 필드를 정하고, `Policy`로 작성자와 편집자가 할 수 있는 일을 구분한다. 이 모델의 `Resource`에 `default_pages()`, `default_api()`, `admin(...)`을 붙이면 일반 화면과 JSON API, 관리자에서 같은 규칙을 적용한다. 기본 CRUD에 별도 폼이나 전송 구조체를 작성할 필요는 없다.

| 필요한 동작 | 먼저 쓸 API | 사용 예 |
| --- | --- | --- |
| 모델을 업무 코드에서만 사용한다 | `App::model::<Product>()`를 등록하고 `Product::get(id)`, `Product::get(&ids)`로 조회한다. | [Shop의 상품 조회](../examples/shop/src/catalog.rs) |
| 기존 모델에 직원 편집기를 붙인다 | `App::admin`에 넘긴 함수에서 `admin.register::<Book>();`을 호출하고 직원에게 모델 권한을 부여한다. | [직원 편집기](ADMIN.md#한-줄로-직원용-편집기-등록) |
| 기존 모델 조회를 유지하며 API를 추가한다 | `App::resource`로 사용자 정책과 입출력 범위를 등록한다. 일반 ORM은 서버의 신뢰된 업무 코드에서만 쓴다. | [일반 저장 조회와 API의 공존](ADMIN.md#모델을-유지하면서-http-경로-추가) |
| 일반 저장 접근을 막고 같은 정책으로 편집한다 | `#[derive(Model)]`과 `#[schema(fields(...))]`로 저장 타입과 입출력 범위를 정하고, `App::mount`로 `Resource`를 등록한다. | [게시글과 승인 권한](#3-일반-모델과-게시글) |
| 같은 데이터에서 읽기 전용 목록을 만든다 | 응답만 선언하면 `schema!`, Rust 구조체도 공유하면 [`projection!`](#리소스와-응답이-열을-공유할-때)로 고르고 `.read_as::<Card>()`를 적용한다. 행 조건은 `.narrow(...)`로 더한다. | [게시한 글의 카드](#스키마가-더-필요할-때) |
| 같은 API에서 목록만 가볍게 반환한다 | `.list_as::<Card>()`로 출력에 필요한 열을 지정한다. 생성·수정용 입력과 상세의 관계 필드는 유지된다. | [목록과 상세 응답](#하나의-api에서-작업별-응답-선택하기) |
| 한 화면에서 이름, 표시나 쓰기 조건을 바꾼다 | `.with_schema(Schema::new()...)`에 `FieldOptions`와 생성·수정별 추가 입력을 지정한다. | [생성할 때만 초대 코드 받기](MODELS.md#등록과-수정에서-다른-입력-받기) |
| HTML과 JSON에 같은 신청 절차를 제공한다 | `Form`에 필요한 입력만 고른다. 독립된 화면은 `FormView`에, 직접 만든 JSON 명령은 `Route::post` 등에 연결한다. | [Shop의 여러 상품 주문](../examples/shop/src/routes/checkout.rs) |
| 여러 모델을 묶거나 별도 JSON 형식을 제공한다 | `dto` 기능을 켜고 `Route::get_typed`·`post_typed`에 핸들러를 등록한다. 요청과 응답 타입으로 OpenAPI를 만들고 실제 전송값도 검사한다. | [지출 확인 요청과 응답](WEB.md#요청과-응답-타입으로-json-경로-선언하기) |

직접 조회할 때는 **누구의 권한으로 읽는지**를 먼저 정한다.

- 리소스 목록은 `view.objects()`로 읽는다. 독립적으로 보고서를 만들 수 있는 리소스라면 트랜잭션에서도 `tx.resource::<M>(name)?`로 읽는다. 두 곳에서 같은 함수를 호출하려면 [`impl ReadScope<M>`](#화면과-명령에서-같은-보고서-쓰기)를 인자로 받는다. 행마다 필드를 숨기거나 중첩 객체를 보여 주면 `.page(n)`으로 등록된 표현을 유지한다.
- `App::model`로 등록한 저장 전용 모델은 [`QuerySet<M>`](MODELS.md#모델에서-조건과-정렬-선택하기)를 사용한다. 예를 들어 [Agenda 문의함](../examples/agenda/src/inquiries.rs)은 직원 자격을 확인한 뒤 `Inquiry::query()`로 시작한다. 보호 등록 `App::mount`와 필수 감사는 일반 직접 조회를 막는다. [독립 API](ADMIN.md#모델을-유지하면서-http-경로-추가)는 `App::resource`로 등록한다.
- 고정된 열을 Rust 구조체로 받으려면 [`projection!`](#보이는-열을-구조체로-읽기)로 모델에서 타입을 가져온다. 타입을 직접 쓰거나 여러 모델이 같은 결과를 쓰면 [`#[derive(FromQuery)]`](MODELS.md#이름-있는-조회-결과와-관계)를 선택한다. 두 선언 모두 `select::<T>()` 뒤에 조건·정렬을 붙이고 결과를 읽을 수 있다. 저장 조회는 `page(n, size)`, 등록한 리소스는 `page(n)`으로 실행한다. 리소스가 허용하는 고정 열과 동적 표현의 차이는 [조회 경로별 선택](MODELS.md#이름-있는-조회-결과와-관계)에서 확인한다.

## 읽기와 재시도 이름 선택

- 읽기 전용 응답 필드는 [Supply](../examples/supply/tests/restock/rename.rs)처럼 `.read_as::<Card>()`로 고른다. 입력과 표시 규칙은 `.with_schema(...)`로 지정한다. [이전 호출을 옮기는 방법](UPGRADING.md#p59-리소스와-화면-이전)을 참고한다.
- [주문 트랜잭션](../examples/shop/src/routes/checkout.rs)의 `TransactionRetry::max_retries(2)`는 최초 실행 후 최대 두 번 더 허용한다. [알림](../examples/shop/src/delivery.rs)의 `TaskRetry::max_attempts(2, first, ceiling)`는 최초 실행을 포함해 총 두 번까지다. 각각 기존 `nuages::Retry::new`와 `nuages::tasks::Retry::new`의 횟수와 실패 처리 규칙을 유지한다.

## 1. 기본 앱

[처음 실행하기](../README.md#run-your-first-app)에 따라 앱을 만든다. [CLI](../crates/nuages-cli/src/main.rs)는 프로젝트와 모듈 생성, 자체 도움말과 개발 서버를 담당한다. 일반 실행과 DB 명령은 앱의 [main 함수](../examples/board/src/main.rs)로 전달한다. 앱 디렉터리에서 `nuages check`와 `cargo run -- check`는 같은 선언을 검사한다.

### 첫 프로젝트에서 사용할 명령

| 작업 | 명령 | 결과 |
| --- | --- | --- |
| 기존 DB에서 Rust 모델 작성 | `nuages inspectdb legacy_book legacy_publisher` | [물리 테이블에서 초안 생성](EXISTING_DATABASES.md#모델-초안-생성). 경고를 검토한 뒤 읽기 전용 연결 또는 모델 등록 여부를 결정한다. |
| 초기 이력 등록 | `nuages migrations baseline` | [기준점](EXISTING_DATABASES.md#기존-구조를-첫-이력으로-등록하기)을 확인한다. 실제 등록은 `--write`를 명시한다. |
| 선언과 계약 확인 | `nuages check`, `nuages describe` | `check`는 앱 선언과 설정을 검사하고 `describe`는 등록한 API의 OpenAPI 문서를 출력한다. 둘 다 DB에 접속하지 않는다. |
| 읽기 스키마 초안 | `nuages schema init Article` | [저장 전용 모델](MODELS.md#p10-스키마-확장)은 명시적 필드 선언을, 공개 모델은 읽기 전용 선택을 제안한다. 기존 코드를 수정하지 않는다. |
| 저장 변경 미리보기 | `nuages migrations make --dry-run` | [다음 파일의 연산](DATABASES.md#기록-전에-변경-내용-미리-보기)을 JSON으로 출력한다. 새 파일이 없으면 `null`이다. |
| 선언과 이력 비교 | `nuages migrations check` | [로컬 이력과 저장 선언](DATABASES.md#선언과-이력의-차이만-확인하기)이 다르면 실패한다. DB의 설치 상태는 확인하지 않는다. |
| 변경 기록 | `nuages migrations make` | 모델과 기록된 저장 상태에 차이가 있으면 `migrations/`에 JSON 이력을 추가한다. |
| 앱별 변경 기록 | `nuages migrations make --app supplies --name 0001_stock --depends orchard.0007_open_visits` | [기존 순번 위에 앱별 노드](DATABASES.md#앱별-의존성과-기존-이력-이어-쓰기)를 기록한다. 번호 이력의 분기·압축 명령을 앱별 파일에 그대로 쓰지 않는다. |
| 앱별 실행 대상 검토 | `nuages migrations graph --target supplies.0001_stock` | 선행 변경을 확인한다. 실제 DB에 대해서는 `migrations plan --target supplies.0001_stock`을 쓴다. |
| 목표 앱까지 실행 | `nuages migrations apply --target supplies.0001_stock` | [이력과 부분 복귀](DATABASES.md#설치한-앱의-일부만-적용하거나-되돌리기)에서 이름을 지정한 경우와 번호를 지정한 경우의 차이를 확인한다. |
| 손실이 있는 변경 | `nuages migrations make --dry-run --drop-column library.Book publisher` | [기존 열이나 테이블 제거](DATABASES.md#열과-테이블을-명시적으로-제거하기)를 명시한다. 백업과 실제 데이터 대사를 먼저 마친다. |
| 목표 파일까지 이동 | `nuages migrations apply --target 3`, `nuages migrations revert --target 1` | [실행할 번호의 범위](DATABASES.md#목표-버전까지-적용하거나-되돌리기)를 각각 정방향·역방향으로 선택한다. |
| 온라인 데이터 이전 | `nuages migrations backfill plan`, `step`, [`resume`](DATABASES.md#체크포인트로-구간-복사-재개하기), `status` | [선택 열 복사](DATABASES.md#온라인-구간별-복사와-대사)와 [두 열의 합·곱](DATABASES.md#두-열로-금액-계산하기)을 구간별로 적용한 뒤 대사한다. |
| 앱의 데이터 이전 | `nuages migrations make --dry-run --data library.split_publishers 1` | [이름·버전과 과거 입력 모델](DATABASES.md#과거-모델로-데이터-옮기기)을 검토한다. 저장 정의를 기록한 뒤 `--dry-run`을 빼고 별도 이력 파일을 만든다. |
| 새 이력 분기 | `nuages migrations branch ../other/migrations --at 5` | 5번까지의 원본과 적용 가능한 압축 명세를 새 디렉터리에 복사한다. |
| 순서를 보존하는 병합 | `nuages migrations merge ../other/migrations --ordered` | [독립 변경](DATABASES.md#이력-분기와-순서를-보존하는-병합)을 파일별로 미리 본다. 검토 후 `--write`로 누락된 단계만 추가한다. |
| 압축 설치 | `nuages migrations squash 7` | [압축 명세](DATABASES.md#빈-db에-압축-이력-적용하기)를 검토한다. `--write`로 명세를 저장하고 빈 DB에서만 `apply --squashed`를 선택한다. |
| 분기한 이력 | `nuages migrations merge ../other/migrations` | [독립적인 추가](DATABASES.md#분기한-추가-이력-병합) 또는 [키·검사식 변경 한 파일](DATABASES.md#분기한-제약-변경-병합)을 검토한다. `--write`로 누락된 작업만 새 파일에 기록한다. |
| 반영 전 확인 | `nuages migrations plan` | 선택한 DB에서 적용할 SQL과 등록된 데이터 이전 순서를 검토한다. SQLite 파일이 아직 없으면 메모리에서 계획을 확인한다. |
| 적용과 조회 | `nuages migrations apply`, `nuages migrations status` | 선택한 DB에 적용하고 이력을 확인한다. 기본은 `.local/nuages.sqlite3`다. |
| 가역 변경 복귀 | `nuages migrations plan --reverse`, `nuages migrations revert` | [검증된 역연산](DATABASES.md#되돌리기와-재개) 또는 [등록한 역방향 함수](DATABASES.md#과거-모델로-데이터-옮기기)가 있는 마지막 적용 파일 한 건을 확인하고 되돌린다. |
| HTTP 시작 | `nuages run` | 기본 포트는 8000이다. `NUAGES_BIND=127.0.0.1:0 nuages run`은 빈 포트를 고르고 실제 주소를 출력한다. |
| 공개 정적 파일 수집 | `nuages collectstatic release-01` | 등록한 자산을 [새 디렉터리에 수집](WEB.md#p10-앱별-화면과-api)한다. |
| 등록한 작업 실행 | `nuages tasks run`, `nuages tasks worker` | 한 번 처리하거나 계속 대기한다. HTTP 서버도 등록된 작업을 처리한다. |
| 작업 대조 | `nuages tasks list`, `nuages tasks history <id>` | 대기·실행·중단 상태와 변경 이력을 확인한다. [중단·재처리·전달 확인](TASKS.md#운영자-복구) |
| 로컬 유지 관리 | `nuages jobs`, `nuages cleanup` | 준비된 로컬 알림을 처리하거나 미참조 파일을 정리한다. |

이미 적용한 이력은 그대로 두고 새 변경을 별도 파일에 기록한다. [`nuages new`](../crates/nuages-cli/README.md#nuages-소스-선택)에 `--rev`와 전체 커밋 ID를 넘기면 그 커밋의 Git 의존성을 사용한다. 로컬 소스를 쓸 때는 `NUAGES_SOURCE`로 지정한 디렉터리를 사용한다. 지정하지 않으면 CLI를 빌드한 저장소, 현재 디렉터리와 그 상위 디렉터리 순으로 찾는다. 로컬 방식은 `Cargo.toml`의 상대 경로로 프레임워크를 참조한다. 앱이나 저장소를 옮기면 이 경로를 확인한다.

기본 Board의 Cargo 기능은 `sqlite`, `html`, `images`다. [메모 템플릿](../crates/nuages-cli/README.md#시작-앱-선택하기)은 SQLite에 서버 HTML을 포함한 `minimal`과 JSON 전용 `api`로 나뉜다. PostgreSQL이나 MySQL을 쓰려면 해당 기능을 켜고 검증된 TLS 연결용 `DATABASE_URL`을 설정한다. 예를 들어 PostgreSQL은 앱 루트에서 `cargo run --features postgres -- migrations plan`으로 확인하고 `apply`와 `run`에도 같은 기능을 사용한다. Rust 코드에서 직접 프로젝트를 구성할 때는 `App::database_url`이나 `App::database`로 대상을 지정한다.

### 게시판 구성

```rust
//! A user application. All framework imports come from the public facade.
mod articles;
mod views;

pub use articles::Article;
use articles::{PUBLISH, publish};
use nuages::prelude::*;

schema!(ArticleCard for Article, fields(id, title, author), read_only);

pub fn app() -> App {
    let app = App::new("Board");
    #[cfg(feature = "html")]
    let app = app.admin_site("/admin/");
    app.accounts(accounts()).mount(posts()).mount(cards())
}

fn accounts() -> Accounts {
    Accounts::username()
        .signup()
        .password_confirmation()
        .login_failure_limit(10, 300)
        .local_mailbox()
}

fn posts() -> Resource<Article> {
    let posts = Resource::new()
        .name("board.articles")
        .operation_prefix("articles")
        .default_api()
        .view(Route::list("mine", "/api/mine/", views::mine))
        .search(Article::TITLE)
        .filter_by(Article::PUBLISHED)
        .order_by(|a| a.id)
        .page_size(10)
        .action(PUBLISH, "publish", publish)
        .notify(PUBLISH);

    #[cfg(feature = "html")]
    let posts = posts
        .default_pages()
        .editorial(post_layout())
        .admin(post_admin());
    #[cfg(feature = "images")]
    let posts = posts.cover(ImageOptions::default());
    posts
}

fn cards() -> Resource<Article> {
    Resource::new()
        .name("board.cards")
        .operation_prefix("cards")
        .read_as::<ArticleCard>()
        .narrow(|_| Article::PUBLISHED.eq(true))
        .default_api()
}

#[cfg(feature = "html")]
fn post_layout() -> nuages::Editorial<Article> {
    nuages::Editorial::new(Article::TITLE, Article::CONTENT)
        .byline(Article::AUTHOR)
        .aside(Article::REVIEW_NOTE)
        .publication(Article::PUBLISHED, PUBLISH)
}

#[cfg(feature = "html")]
fn post_admin() -> Admin<Article> {
    Admin::default()
        .group("Board")
        .history_with_names()
        .column(Article::TITLE)
        .column(Article::AUTHOR)
        .column(Article::PUBLISHED)
        .action(PUBLISH)
        .bulk_action(PUBLISH)
}
```

[등록 코드](../examples/board/src/lib.rs)의 `app()`에서 계정과 두 리소스를 연결한다. `posts()`는 글 작성과 게시 승인을 처리하고 `cards()`는 게시된 글의 일부 필드만 보여 준다. 두 리소스 모두 [Article의 권한 규칙](../examples/board/src/articles.rs)을 적용한다.

| 리소스 이름 | JSON | HTML | 관리자 |
| --- | --- | --- | --- |
| `board.articles` | `/api/articles/` | `/articles/` | `/admin/articles/` |
| `board.cards` | `/api/cards/` | 미등록 | 미등록 |

`default_api()`, `default_pages()`, `Admin::default()`는 각각 등록한 이름의 마지막 부분으로 경로를 만든다. 직접 작성한 [내 글](../examples/board/src/views.rs)은 `/api/mine/`을 그대로 쓴다. `operation_prefix`는 경로와 별개로 기존 클라이언트의 [작업 ID](#공개-작업-id)를 유지한다.

실제 Board는 [관리자 설정](../examples/board/src/admin.rs)을 별도 모듈에 두고 `admin::posts()`로 호출한다. 위의 단일 파일 예제에서는 `post_layout()`에서 [게시물의 표시 역할](WEB.md#게시물의-표시-역할-선택하기)을 정하고 `post_admin()`에서 관리자 열, 이력, 개별 작업과 일괄 작업을 선택한다. 같은 앱의 다른 모델은 각자의 기본 HTML이나 별도 화면을 쓸 수 있다.

`app().api_only()`는 화면과 관리 경로를 닫고 같은 저장 이력과 API를 쓴다. HTML과 이미지 의존성까지 빼려면 새 프로젝트에서 첫 이력 생성부터 일관되게 `cargo run --no-default-features --features sqlite -- migrations make`처럼 실행한다. 기존 이미지 테이블을 삭제해 기능 구성을 맞추지 않는다. 전용 클라이언트는 [React 예제](../examples/react/README.md)를 참고한다.

### 공개 작업 ID

OpenAPI의 `operationId`로 SDK의 메서드를 찾는 앱이 있다. 이제 자동 생성하는 작업은 리소스 전체 이름과 작업을 `_`로 연결한다. `desk.posts`의 목록은 `desk.posts_list`다. `reader.posts`를 별도로 마운트하거나 등록 순서를 바꿔도 기존 식별자를 유지한다. 직접 등록한 `Route::list` 등의 경로는 개발자가 지정한 이름을 쓴다. [경로 별칭](WEB.md#리소스의-이름-공간과-api-버전)은 계속 URL을 만들 때 쓸 수 있다.

**이전 앱을 갱신할 때**는 갱신 전 `nuages describe`에서 경로·메서드별 공개 ID를 확인한다. 이전 버전은 작업의 짧은 이름이 유일하면 그 이름을 내보냈다. [Board](../examples/board/src/lib.rs)처럼 `.operation_prefix("articles")`를 지정하면 `articles_list`, `articles_detail`, `articles_publish` 등 기존 접두사를 보존한다. 이름 공간이 없는 리소스와 이미 전체 이름만 사용한 리소스는 설정을 추가할 필요가 없다.

```rust
// 기존 앱에서 목록과 상세만 다른 리소스와 이름이 겹쳤던 경우
let posts = Resource::<Post>::new()
    .name("desk.posts")
    .api("/api/posts/")
    .operation_prefix("posts")
    .operation_id("list", "desk.posts_list")
    .operation_id("detail", "desk.posts_detail");
```

이 경우 쓰기는 `posts_create`, `posts_update`, `posts_delete`를 유지한다. `operation_id`에는 생성되는 작업의 접미사나 등록한 작업의 URL 슬러그를 준다. 목록에 없는 작업, 같은 작업의 중복 지정, 두 작업에 같은 공개 ID를 부여한 경우 `nuages check`에서 오류를 낸다. 이름에는 영문자·숫자·`_`·`-`를 쓰고 `.`로 비어 있지 않은 단위를 나눌 수 있다. 공개 ID를 지정해도 경로 이름, CORS 설정이나 URL은 바뀌지 않는다. [구현](../crates/nuages/src/resource/operation_ids.rs) · [확인 예](../crates/nuages/tests/storage/routes.rs)

### 재사용 모듈을 두 앱에 추가하기

`nuages new notes --template minimal`과 `nuages new notes-api --template api`로 두 앱을 만들고, 같은 상위 디렉터리에서 `nuages new-module stock-notes`를 한 번 실행한다. 생성기는 앱 소스와 이미 존재하는 디렉터리를 덮어쓰지 않는다. 로컬 소스를 쓰거나 앱과 모듈에 같은 전체 Git 커밋을 `--rev`로 지정한다.

두 앱의 `Cargo.toml`에서 `[dependencies]`에 아래 한 줄을 추가한다. API 전용 앱에는 `features = ["html"]` 부분을 생략한다.

```toml
stock-notes = { path = "../stock-notes", default-features = false, features = ["html"] }
```

각 앱의 `src/lib.rs`에서 `app()`의 기존 `.mount(...)` 뒤에 `.module("stock_notes", stock_notes::install)`을 추가한다. 두 앱에서 차례로 `nuages check`, `nuages migrations make --dry-run`, `nuages migrations make`, `nuages migrations plan`, `nuages migrations apply`를 실행한다. 모듈은 모델과 등록 함수를 제공하고 각 호스트가 DB와 이력을 소유한다.

[모듈 모델](../crates/nuages-cli/templates/module/lib.rs)은 로그인한 사용자가 소유한다. 같은 출처의 세션으로 `POST /api/stock-notes/`에 `{"title":"첫 기록","body":"입고 확인"}`을 보낸다. 다음 변경에는 `version`도 넣는다. HTML 호스트는 `/stock-notes/`에서 같은 데이터를 편집한다. [임시 DB와 테스트 계정](#테스트-계정과-브라우저-준비) · [기존 데이터에 새 필드 추가](DATABASES.md#기존-행을-명령에서-채우기)

### 모듈과 관리 명령

[모듈](../crates/nuages/src/commands/extensions.rs)은 앱을 받아 앱을 돌려주는 Rust 함수나 클로저다. 한 기능에 필요한 모델, 경로, 관리자, 템플릿, 정적 자산, 번역과 관리 명령을 묶을 수 있다. 선언한 순서대로 실행한다. 모듈 이름은 앱 안에서 고유하며 경로나 리소스 이름을 자동으로 바꾸지 않는다.

```rust
use nuages::prelude::*;

fn install_directory(app: App) -> App {
    app.management(
        "directory.check",
        &["username"],
        "Check that the local account exists",
        async |app, args| {
            app.auth()?.find_user(args[0]).await?;
            println!("Account found.");
            Ok(())
        },
    )
}

let app = App::new("Directory")
    .accounts(Accounts::username())
    .module("directory", install_directory);
```

- 앱 실행 파일에서 `app --help`, `app directory.check --help`, `app directory.check alice`를 사용한다. 설치한 [CLI](../crates/nuages-cli/README.md#앱-명령)에서는 앞에 `nuages`를 붙인다. 실행 파일은 `directory.check alice`도 직접 받는다.
- 명령은 앱 전체에서 고유하다. 내장 명령과 같은 이름, 중복된 인자 이름이나 여러 줄 설명을 거부한다. 도움말은 선언된 명령·인자 이름과 한 줄 설명에서 만든다. 필요한 위치 인자가 맞지 않으면 DB 연결 전에 사용법을 알려 준다. 값의 타입과 업무 제약은 핸들러에서 확인한다.
- 명령에는 `&Application`과 위치별 `&[&str]`이 전달된다. 런타임, `DATABASE_URL`과 `NUAGES_ORIGIN` 처리, 정상·오류 종료 시 연결 반납은 앱 실행기가 맡는다. 임의 명령의 자동 재시도는 없다. `App::management`만으로 모델, 감사 테이블, 계정 권한이나 웹 경로가 추가되지 않는다.
- 실행 주체는 로컬 운영자다. 명령을 HTTP 요청에 직접 연결하거나 외부에서 받은 임의의 계정 키로 실행하지 않는다. 계정이 수행하는 업무는 `App::commands()`와 `Application::command`를 사용해 현재 권한과 감사를 적용한다. 비밀값은 명령 인자, 도움말, 오류에 넣지 않는다.
- [Agenda의 일정과 발표](../examples/agenda/src/lib.rs), [워크숍](../examples/agenda/src/workshops.rs)은 같은 앱에 설치한 모듈이다. `viewer`는 기존 계정에 조회 권한을 설정하고 `invite`는 워크숍 초대를 발급한다. [실행 예](../examples/agenda/README.md#앱-명령-확인하기)

### 운영자 명의의 읽기 전용 보고서

신뢰하는 관리 명령이 한 계정으로 여러 수치를 읽을 때는 [Desk Kit](../examples/desk-kit/src/lib.rs)처럼 같은 읽기 시점을 사용한다.

```rust
let operator = app.auth()?.find_user(username).await?
    .key_for::<User>().ok_or(Error::Forbidden)?;
let mut report = app.snapshot_for(operator).await?;
if !report.actor().can_model::<Notice>(Permission::View) {
    return Err(Error::Forbidden);
}
let total = report.resource::<Notice>("desk.notices")?.count().await?;
let posted = report.resource::<Notice>("desk.notices")?
    .filter(|n| n.published).count().await?;
report.commit().await?;
let drafts = total - posted;
```

`snapshot_for`는 등록한 계정 타입의 `Key<M>` 또는 `UuidKey<M>`를 받는다. 활성 상태·공개 키와 권한을 같은 연결에서 확인한다. 기한이 있으면 `snapshot_for_with(key, &deadline)`을 쓴다. 보고서에 필요한 추가 권한은 앱에서 확인한다. 같은 보고서 안에서는 조회를 시작한 시점의 값이 보인다. 다음 실행은 권한과 데이터를 다시 읽는다. [두 조회 사이의 변경](../crates/nuages/tests/storage/snapshot.rs) · [UUID 계정](../crates/nuages/tests/storage/account_identity.rs)

사용자가 보낸 계정 ID로 이 경로를 열지 않는다. HTTP에서는 현재 요청에 연결된 `ctx.read_with(async |db| …)`로 읽는다. 수동으로 종료할 때는 `ctx.snapshot()`을 사용한다. 로그인 계정 없는 로컬 조회에는 `app.snapshot()`, 쓰기 작업에는 `command`를 사용한다.

## 2. 회원가입

`Accounts::username().signup().password_confirmation()`으로 가입과 비밀번호 확인을 켠다. `username`, `password`, `password_confirm`을 같은 검증 경로에서 처리한다. 확인용 값은 저장하지 않는다. 가입이 끝나면 로그인해야 한다. 회원가입 요청에 직원 자격이나 권한을 추가하면 요청 전체를 거부한다.

- HTML은 `/auth/signup/`와 `/auth/login/`의 폼을 사용한다. JSON은 먼저 `GET /api/session/`으로 쿠키와 `csrf`를 받는다. 변경 요청에는 같은 출처, 쿠키와 `X-CSRF-Token`이 필요하다. 로그인 후 세션이 교체된다.
- 앱 디렉터리에서 `nuages manage staff reviewer --group editors --grant board.publish`를 실행하면 기존 사용자 `reviewer`를 직원과 `editors` 그룹에 추가하고 그 그룹에 게시 권한을 부여한다. 영향을 받은 계정은 다시 로그인한다.
- `.local_mailbox()`를 켠 개발용 앱에서 `nuages manage verify reviewer reviewer@example.test`로 해당 계정의 복구 주소를 설정한다. 재설정 링크는 `.local/mail/`에 저장한다. API 전용 구성에 별도의 확인 화면이 없으면 복구 경로를 열지 않는다.
- 사용자 정의 계정은 정수 키와 사용자명 계약 안에서 `Accounts::username().user_model::<Member>()`로 선언할 수 있다. [사용자 정의 앱](../crates/nuages/tests/custom_app.rs)과 [계정의 현재 범위](SECURITY.md)를 참고한다.

- 앱과 외부 응답에는 `actor.public_id()`를 사용한다. [UUID 계정](SECURITY.md#uuid-계정-식별자)을 선택하면 `UuidRef<Person>`과 `actor.uuid_key_for::<Person>()`을 쓰고 인증 관리용 내부 번호는 유지한다. [직원 인증기](SECURITY.md#직원-다중-인증과-복구)와 소셜 로그인은 앱에서 각각 선택한다.

[이메일 로그인](SECURITY.md#확인된-이메일로-로그인하기)을 선택한 앱은 가입 처리 직후 202를 반환한다. 주소 확인 전에는 계정을 발급하지 않는다. `/api/auth/login/`과 복구 요청의 식별자는 `email`이다. 기본 사용자명 방식과 각 모드의 OpenAPI 입력을 구분한다.

### 신규 가입과 프로필을 함께 저장하기

[Agenda](../examples/agenda/src/profile.rs)는 기본적으로 가입 후 프로필을 작성한다. 가입할 때 명찰 이름을 받아야 하는 앱은 일반 폼으로 입력을 선택하고 등록한 프로필 리소스를 연결한다.

```rust
let signup = Form::new()
    .field(Input::for_create(Profile::BADGE_NAME).trim().non_blank())
    .field(Input::for_create(Profile::INTRODUCTION));
let accounts = Accounts::username()
    .signup()
    .password_confirmation()
    .signup_profile::<Profile>("agenda.profiles", signup);

let app = App::new("Agenda")
    .accounts(accounts)
    .mount(Resource::<Profile>::new().name("agenda.profiles").api("/api/profiles/"));
```

`Profile` 모델에는 계정을 가리키는 필수 고유 참조 `#[column(from_actor, unique, on_delete = Restrict)]`가 있다. 소유자는 새 계정으로 고정된다. 폼 필드에는 리소스의 입력 이름을 사용한다. 리소스의 생성 정책과 저장 규칙, 감사와 후속 작업도 적용한다. 기본 가입·로그인 응답에 프로필 필드를 추가하지 않는다.

| 흐름 | 프로필 값을 받는 시점 |
| --- | --- |
| 사용자명과 비밀번호 | `/api/auth/signup/` 요청에서 `badge_name` 등을 사용자명과 같은 JSON 객체에 넣는다. HTML에서도 같은 항목을 입력한다. |
| 이메일 확인 후 가입 | 처음에는 가입 메일만 요청한다. 확인 단계에서 프로필을 받으므로 대기 중인 프로필 데이터가 남지 않는다. 기존 계정의 이메일 변경에는 프로필을 보낼 수 없다. |
| 소셜 신규 가입 | `action=signup`으로 확정할 때 받는다. `social_signup_form`의 약관·초대 조건은 검증만 하고 프로필에는 저장하지 않는다. |
| 이미 존재하는 계정 | 재로그인, 기존 계정 연결과 복구로 프로필을 새로 만들거나 덮어쓰지 않는다. 해당 사용자가 별도 편집 경로에서 필요한 값을 입력한다. |

프로필 생성이 실패하면 계정과 같은 요청의 변경을 모두 취소한다. 프로필 고유 값 충돌은 `409 duplicate_profile`로 알린다. 유효 기간 안이면 같은 확인을 다시 시도할 수 있다. 커밋 결과 불명은 저장 여부를 먼저 확인한다. [등록·재시도 조건](SECURITY.md#가입-프로필의-소유자와-재시도) · [Agenda 예제](../examples/agenda/README.md#내-프로필)

### 로그인한 계정의 표시와 프로필

```rust
let app = App::new("Directory")
    .accounts(Accounts::username())
    .account_display(|_, username| format!("@{username}"))
    .profile_route("directory.me")
    .route(Route::page("directory.me", "/me/", |ctx| async move {
        let account = ctx.account_display().ok_or(Error::LoginRequired)?;
        ctx.template("me.html", account)
    }));
```

예제의 `me.html`은 앱이 등록한 템플릿이다. 표시 함수와 링크는 서로 독립적이다. 표시 함수는 현재 계정의 공개 `ObjectId`와 사용자 이름만 받는다. 빈 표시명은 사용자 이름으로 대체한다. 기본 상단 메뉴와 `ctx.account_display()`가 같은 이름과 링크를 쓴다. 템플릿에서는 `user.display_name`, `user.profile_url`을 참조할 수 있다. 비회원의 표시 정보는 없다. 로그인·세션 JSON과 일반 계정 관계의 필드는 그대로 유지한다. [정수와 UUID 계정의 표시](../crates/nuages/src/web/profile.rs)

`profile_route`는 필수 경로·조회 인자가 없는 인증된 HTML GET 이름을 받는다. API 전용 앱에서는 HTML 경로와 링크를 함께 생략한다. [Agenda 프로필](../examples/agenda/src/profile.rs)은 본인의 명찰 이름과 자기소개를 앱 테이블에 둔다. 추가 개인정보는 권한을 확인하는 전용 화면에서만 조회한다. 표시 함수에 DB 접근이나 권한 판정을 넣지 않는다.

### 예약과 티켓

[Agenda 모델](../examples/agenda/src/reservations.rs)에는 정수 키를 쓰는 공연과 UUID 키를 쓰는 예약·티켓이 함께 있다. `UuidRef::new(reservation.id)`로 예약을 가리킨다. `price_usd: Decimal<18, 2>`와 `booked_at: UtcDateTime`은 각각 `"42.50"`, `"2027-01-01T12:05:15.000001Z"` 같은 문자열로 응답한다. [좌석 예약 따라 하기](../examples/agenda/README.md#좌석-하나를-예약하고-확인하기) · [저장 형식](DATABASES.md#p7-타입별-왕복과-호환)

서비스 경로에서는 `.uuid("reservation")`을 선언하고 `ctx.path_uuid::<Reservation>("reservation")?`로 키를 읽는다. 계정 권한을 확인한 서비스 명령의 [첨부·감사 예제](../crates/nuages/tests/storage/uuid_service.rs)는 같은 키를 이미지, 이력과 알림까지 전달한다.

[기한과 스트리밍](DATABASES.md#서비스의-기한과-결과-스트리밍)이 필요한 핸들러는 `ctx.command_with(&deadline)`으로 시작한다. 서비스는 [저장점과 커밋 후 처리](DATABASES.md#p9-트랜잭션과-취소)를 사용해 선택 작업을 분리할 수 있다. `cmd.savepoint(async |inner| …)` 안에서 등록한 `inner.after_commit(…)`은 최상위 커밋이 확인됐을 때만 실행된다.

### 소셜 로그인 설정

앱의 `nuages` 의존성에 사용할 제공자의 기능을 선택한다. 예를 들어 SQLite와 기본 화면을 쓰는 앱은 기존 의존성에 `features = ["github", "google", "microsoft"]`를 추가할 수 있다. 제공자를 빼면 그 메서드 호출과 해당 환경 변수도 함께 뺀다.

```rust
use nuages::prelude::*;
use std::env::{var, VarError};

fn accounts() -> std::result::Result<Accounts, VarError> {
    Ok(Accounts::username()
        .github(var("GITHUB_CLIENT_ID")?, var("GITHUB_CLIENT_SECRET")?)
        .google(var("GOOGLE_CLIENT_ID")?, var("GOOGLE_CLIENT_SECRET")?)
        .microsoft(var("MICROSOFT_CLIENT_ID")?, var("MICROSOFT_CLIENT_SECRET")?))
}
```

`App::accounts`에 이 설정을 전달하고 `App::origin`을 외부에서 접속하는 출처로 설정한다. 여기서 환경 변수 이름은 예시다. 로컬 가입은 `.signup()`, 소셜 가입은 `.social_signup()`으로 각각 켠다. 서로 독립적이므로 로그인만 제공하던 앱이 업그레이드로 가입을 열지 않는다. `Accounts::email()`로 시작해도 같은 세 메서드를 사용할 수 있다.

- **Microsoft**는 기본으로 앱 등록에서 허용한 개인·회사·학교 계정을 받는다. `.microsoft_tenant(tenant_guid)`로 한 디렉터리만 허용할 수 있다. 테넌트 가입이 Nuages 조직의 회원 자격을 부여하지 않는다.
- **API 전용 앱**은 `.api_only()`를 유지한다. 제공자별 `.google_return_path("/account/continue/google/")` 같은 설정으로 브라우저를 같은 출처의 화면에 돌려보낼 수 있다. 이 화면에서 [확인 대기와 제출](SECURITY.md#소셜-로그인-연결과-확인)을 처리한다.
- **기존 앱**은 [업그레이드 안내](UPGRADING.md#인증-기능을-추가하는-앱)에서 저장 모듈을 추가하는 순서를 먼저 확인한다. `oidc`는 공통 라이브러리를 선택하는 내부 기능이다. 이 기능만 켜도 별도의 로그인 제공자가 등록되지는 않는다.

### 소셜 가입과 추가 입력

기존 로그인 버튼을 통해 가입까지 허용하려면 제공자를 등록하고 아래처럼 설정한다. 이메일이 필요 없다면 `Accounts::username().social_signup()`으로 시작한다. 이때는 메일함이 없어도 가입할 수 있다. 이메일 로그인 앱은 제공자가 주소를 보내지 않아도 확인할 수 있도록 메일함을 구성한다.

```rust
use nuages::prelude::*;
use std::env::{var, VarError};

fn member_accounts() -> std::result::Result<Accounts, VarError> {
    Ok(Accounts::email()
        .google(var("GOOGLE_CLIENT_ID")?, var("GOOGLE_CLIENT_SECRET")?)
        .social_signup()
        .local_mailbox()
        .verification_url("/account/verify/")
        .reset_url("/account/reset/"))
}
```

위 예는 별도 프런트엔드가 메일의 두 경로를 처리한다. `local_mailbox`는 개발용이다. 실제 메일이 외부로 발송되지는 않는다. [주소 검증과 연결 순서](SECURITY.md#신규-가입과-같은-이메일의-계정-연결)를 따른다.

추가 입력이 필요하면 `.social_signup()` 대신 `.social_signup_form(form)`을 사용한다. 예를 들어 동의 여부를 검사할 수 있다.

```rust
use nuages::{Error, Form, Input};

let form = Form::new()
    .field(Input::boolean("terms").required())
    .validate_with(|values| {
        if values.boolean("terms")? {
            Ok(())
        } else {
            Err(Error::field("terms", "required"))
        }
    });
```

[Form](../crates/nuages/src/forms.rs) 검증은 신규 가입에만 적용된다. 검증값은 계정에 자동 저장하지 않는다. 별도 동의 이력 보관이나 초대권 소진을 대신하지 않는다. 계정 식별자와 인증값, 직원·그룹·권한 필드는 추가 입력으로 쓸 수 없다. 가입 후에는 [인증 수단 관리와 복구](SECURITY.md#로그인-수단과-복구-키)를 제공한다.

## 3. 일반 모델과 게시글

작성자·버전·감사가 필요 없는 모델은 [저장 전용 Tag](MODELS.md#앱에-저장-전용-tag-등록하기)처럼 `App::model`로 등록한다. 웹에서 사용할 모델은 `Resource`를 통해 등록한다. 두 예제 모두 매크로가 읽은 필드와 키를 ORM 및 마이그레이션에 사용한다.

```rust
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "board.Article", table = "board_article", audit = Required)]
#[schema(fields(
    id,
    title,
    content,
    author(fields(id, username)),
    published(read_only),
    review_note,
    version
))]
pub struct Article {
    pub id: Key<Article>,
    #[column(label = "제목", max_len = 120)]
    pub title: String,
    #[column(label = "본문", multiline)]
    pub content: String,
    #[column(on_delete = Restrict, from_actor)]
    pub author: Ref<User>,
    #[column(default = false)]
    pub published: bool,
    #[column(multiline)]
    pub review_note: Option<String>,
    pub version: Revision,
}
```

- `author`는 서버가 현재 사용자로 설정한다. 저장 키는 `author_id`, 읽기 결과는 `author.id`와 `author.username`이다. 연관 사용자 전체를 자동 직렬화하지 않는다.
- 일반 수정은 `published`를 받지 않는다. 별도 승인 작업만 게시 상태를 바꾼다.
- `review_note`는 입력 가능한 후보이지만 정책에 따라 읽기와 쓰기를 함께 제거한다.
- `version`은 변경을 허가하기 위한 기대 버전이다. 사용자가 다음 버전을 정하지 않는다.
- `audit = Required`는 이 앱에서 게시글 변경과 성공 감사를 한 트랜잭션으로 처리한다는 선택이다. 일반 모델 전체에 강제하지 않는다.
- 120자는 이 게시판의 제목 제약이다. 모든 문자열이나 DB 함수에 적용하는 한도가 아니다.

### 스키마가 더 필요할 때

등록 예제의 `schema!(ArticleCard for Article, fields(id, title, author), read_only);`는 기존 필드 정의를 참조한다. `.read_as::<ArticleCard>()`와 `.narrow(...)`를 함께 사용하면 작성자 본인에게도 게시된 글의 선택한 필드만 반환한다. 원래 리소스의 쓰기 권한은 상속하지 않는다.

`nuages schema init Article`의 출력을 검토해 필요한 필드만 남기고 앱에 명시적으로 추가한다. 새 모델 열이 기존 응답에 자동으로 포함되지 않는다. [입력과 출력의 예외](MODELS.md)에서 `read_only`·`write_only`·`create_only`·`update_only`의 범위를 설명한다.

## 4. 권한

### 직원 전용 CRUD로 시작하기

```rust
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Book", table = "library_book")]
#[schema(fields(id, title, version))]
struct Book {
    id: Key<Self>,
    title: String,
    version: Revision,
}

impl Policy for Book {
    const STAFF_PERMISSIONS: bool = true;
}

fn app() -> App {
    App::new("Library")
        .accounts(Accounts::username())
        .admin_site("/admin/")
        .mount(Resource::<Book>::new()
            .admin(Admin::at("/admin/books/").label("도서"))
            .api("/api/books/"))
}
```

`.api(...)`는 JSON이 필요할 때만 붙인다. 모델을 등록한 것만으로는 직원에게 권한이 생기지 않는다. 기존 계정을 직원으로 등록하고 [직원별 권한](SECURITY.md#직원별-권한을-지정하는-방법)에서 맡길 작업을 선택한다. [도서 사례](../crates/nuages/tests/storage/admin/staff.rs)는 조회·추가·수정·삭제 담당자가 같은 모델의 서로 다른 동작을 수행한다. 작업별 권한을 직접 확인하려면 `actor.can_model::<Book>(Permission::Change)`를 사용한다.

### 공개 게시판의 업무 규칙

[Board](../examples/board/src/articles.rs)는 게시를 앱 작업으로 정의한다. `board.publish`가 있으면 글을 검토하고 API에서 게시할 수 있다. 관리자와 변경 이력을 보려면 직원 자격도 필요하다. 같은 앱의 공지에는 모델별 CRUD 권한을 따로 부여한다. [게시 정책 검사](../examples/board/tests/flows/policy.rs) · [공지 권한 검사](../examples/board/tests/flows/discussion.rs)

```rust
pub const PUBLISH: Action = Action::named("board.publish");

impl Policy for Article {
    fn scope(user: Option<&Actor>) -> Filter<Self> {
        let public = Self::PUBLISHED.eq(true);
        match user {
            Some(editor) if editor.can(PUBLISH.name()) => Filter::all(),
            Some(writer) => match writer.key_for::<User>() {
                Some(id) => public.or(Self::AUTHOR.belongs_to(id)),
                None => Filter::none(),
            },
            None => public,
        }
    }

    fn can_create(_user: &Actor) -> bool {
        true
    }

    fn allows(&self, user: &Actor, action: Action) -> bool {
        let editor = user.can(PUBLISH.name());
        match action {
            Action::Edit | Action::Delete => {
                editor || (Some(self.author.id()) == user.key_for() && !self.published)
            }
            PUBLISH => editor && !self.published,
            _ => false,
        }
    }

    fn fields(user: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !user.is_some_and(|a| a.can(PUBLISH.name())) {
            fields.hide(Self::REVIEW_NOTE);
        }
        fields
    }

    fn can_view_history(&self, user: &Actor) -> bool {
        Self::can_admin(user)
    }

    fn can_admin(user: &Actor) -> bool {
        user.is_staff() && user.can(PUBLISH.name())
    }
}
```

`scope`는 조회할 수 있는 행을 정한다. `allows`는 현재 행에 대해 수행할 수 있는 작업, `fields`는 공개하고 받을 필드를 결정한다. 행마다 특정 열을 숨길 때는 [FIELD_MASKS](WEB.md#검색과-무관한-열만-행마다-숨기기)를, 입력만 거부하는 등 복합적인 제한에는 `ROW_ACCESS`를 쓸 수 있다. 관리 화면은 직원 자격과 `can_admin`을 확인하고 실제 변경 시 같은 정책을 다시 검사한다.

### 다른 크레이트의 모델에 프로젝트 정책 적용하기

[Press 통합 예제](../examples/board/tests/flows/reuse.rs)는 별도 크레이트에서 [Board가 공개한 `Article`](../examples/board/src/lib.rs)을 가져온다. 모델과 `Policy`가 모두 외부 크레이트에 있으므로 프로젝트에서 `MySite`를 선언하고 `impl Policy<MySite> for Article`로 연결한다. 이 로컬 타입 인수가 [Rust의 트레이트 구현 규칙](https://doc.rust-lang.org/reference/items/implementations.html#orphan-rules)을 충족한다. 모델과 테이블은 한 번만 정의한다.

다음 코드에서 `MySite`는 사용할 정책을 고르는 타입이다. 요청마다 달라지는 권한은 서버가 확인한 `Actor`로 판단한다. 예제 앱에서 `html` 기능을 켜면 `/news/`와 상세 템플릿을 함께 사용한다.

```rust
use board_app::Article;
use nuages::prelude::*;

struct MySite;
const RELEASE: Action = Action::named("press.release");

impl Policy<MySite> for Article {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(|user| user.can(RELEASE.name())) {
            Filter::all()
        } else {
            Self::PUBLISHED.eq(true)
        }
    }

    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.hide(Self::AUTHOR);
        fields
    }

    const FIELD_MASKS: &'static [FieldMask<Self>] = &[
        Self::REVIEW_NOTE.hide_if(|row, _| row.published),
        Self::PUBLISHED.hide_if(|row, _| row.title == "Sky draft"),
    ];

    fn can_create(actor: &Actor) -> bool {
        actor.can(RELEASE.name())
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        action == RELEASE && actor.can(RELEASE.name()) && !self.published
    }
}

async fn released(ctx: ListView<Article, MySite>) -> Result<Response> {
    let posts = ctx
        .objects()
        .filter(|a| a.published)
        .page(ctx.page()?)
        .await?;
    ctx.json(posts)
}

fn press() -> App {
    let articles = Resource::<Article, MySite>::new()
        .name("press.stories")
        .api("/stories/")
        .search(Article::TITLE)
        .filter_by(Article::PUBLISHED)
        .view(Route::list("press.released", "/released/", released))
        .action(RELEASE, "release", |_| {
            Ok(vec![Article::PUBLISHED.set(true)])
        });
    #[cfg(feature = "html")]
    let articles = articles
        .pages("/news/")
        .detail_template("press/detail.html");

    App::new("Press")
        .accounts(Accounts::username())
        .mount(articles)
        .mount(
            Resource::<Article, MySite>::new()
                .name("press.archive")
                .narrow(|_| Article::PUBLISHED.eq(true))
                .narrow(|_| Article::TITLE.contains("Sky"))
                .read_only()
                .api("/archive/"),
        )
        .template(
            "press/detail.html",
            r#"{% extends "base.html" %}
{% block main %}<article>Press · {{ record.title }}</article>
{% endblock %}"#,
        )
}
```

- `Resource::<Article, MySite>`와 직접 작성한 `ListView<Article, MySite>`는 Press 정책을 사용한다. `press.release` 권한을 가진 사용자는 초안을 생성하고 `POST /stories/{id}/release/`로 게시할 수 있다. 일반 수정과 삭제는 작성자에게도 허용하지 않는다. 다른 사용자는 게시된 글만 읽을 수 있다.
- `fields`는 작성자 정보를 항상 숨긴다. `FIELD_MASKS`는 게시된 글의 검토 메모와 예제의 특정 초안에서 게시 상태를 숨긴다. `/stories/?q=Sky`는 제목으로 페이지를 정하고, `/stories/?published=false`는 상태가 보이는 초안만 센다. HTML 상세 화면 `/news/{id}/`와 JSON `/stories/{id}/`에는 같은 제한이 적용된다. `detail_template`으로 선택한 이름에 `App::template`으로 프로젝트의 HTML을 등록한다.
- `narrow`를 여러 번 호출하면 정책의 조회 범위와 각 조건을 모두 AND로 묶는다. 따라서 `/archive/`에는 게시 권한이 있는 사용자에게도 제목에 `Sky`가 들어간 게시글만 보인다. `read_only()`는 이 리소스의 쓰기 경로를 만들지 않는다.
- `App::model::<Article>()`도 명시하면 `nuages.model.restricted` 진단에서 사용할 수 있는 보고서 이름과 정책 타입을 지정하는 호출을 안내한다. Press에서는 `tx.resource_for::<Article, MySite>("press.stories")?`로 조회한다. `tx.resource::<Article>("press.stories")`는 Board의 기본 정책을 선택하므로 `Forbidden`을 반환한다.

정책을 선택할 때는 컴파일 오류와 앱 구성 오류를 구분한다.

| 선언 | 결과 |
| --- | --- |
| `Resource::<Article>::new()` | Board의 `impl Policy for Article`을 선택한다. 생략한 타입 인수는 `()`이다. |
| `Resource::<Article, MySite>::new()` | `Policy<MySite>`만 선택한다. 기본 정책의 권한을 상속하지 않으며, 모델에 `Policy<()>` 구현이 없어도 된다. |
| `struct OtherSite;` 선언 후 `Resource::<Article, OtherSite>::new()` 호출 | `Policy<OtherSite>`를 구현하지 않았다면 컴파일할 수 없다. `read_only()`를 붙여도 조회 정책은 필요하다. |
| `press().mount(Resource::<Article>::new().name("other.catalog").api("/other/").read_only())` | 같은 앱에서 `Article`에 두 정책을 선택했다. URL과 이름이 달라도 `App::project`가 `Error::Schema`를 반환한다. |

## P27 폼과 API 선언 선택하기

| 하고 싶은 일 | 먼저 선택할 선언 |
| --- | --- |
| 모델 한 건의 기본 생성·수정과 조회 | `#[schema(fields(...))]`와 `Resource`. 이름·표시·입력만 바꾸면 `FieldOptions`나 `with_schema`를 쓴다. |
| HTML과 JSON에서 한 업무를 제출 | [`Form`과 `FormView`](MODELS.md#p27-모델의-입력-규칙을-폼에서-좁히기). 추가 입력·확인값·선택지를 같은 곳에서 검사한다. |
| 직접 작성한 JSON 명령에서 모델 필드를 재사용 | `Route::post` 또는 `patch`에 `Form`을 그대로 전달한다. `ctx.input()`에서 정리된 입력을 받는다. |
| 여러 모델을 합친 요청이나 계산한 보고서 | [타입이 있는 JSON 경로](WEB.md#요청과-응답-타입으로-json-경로-선언하기)에서 입력과 반환 타입을 선언한다. 항목과 페이지 정보만 있으면 `Page<T>`를 돌려준다. 합계나 별도 응답 키가 필요하면 기존 보고서 구조체를 쓴다. |
| 입력은 폼으로 검사하고 결과는 구조체로 반환 | [Shop 주문](../examples/shop/src/routes/checkout.rs)처럼 `Route::post`에 `Form`과 `dto::response::<Receipt>`를 조합한다. `dto::request`와 직접 작성한 JSON Schema 함수도 사용할 수 있다. |

### 공백 제거와 요청 명세

`Input::trim()`이나 `FieldOptions::trim()`을 선택한 JSON 입력은 Rust의 `str::trim`으로 양끝 공백을 제거한 값에 최대 길이·패턴·고정 선택지 검사를 적용한다. 별도 옵션이 없는 일반 텍스트와 비밀번호는 그대로 둔다. 누락·`null`·빈 문자열의 구분과 응답 스키마도 유지한다.

예를 들어 `Input::text("title").trim().max_len(32).required()`로 정한 제목은 양끝에 공백이 있는 한글 32자를 받아 32자로 저장할 수 있다. OpenAPI 3.1 요청 속성의 `x-trim: true`가 이 순서를 표시한다. 자료형, NUL 금지와 비어 있지 않아야 하는 문자열의 공백 검사는 원문에도 적용한다. `if`는 양끝 공백을 찾고, `else`는 이미 정리된 입력에 `maxLength` 등 표준 제약을 적용한다.

| 원문 | 원문만 표준 검사 | 정리한 뒤 재검사 및 서버 |
|---|---|---|
| 전각 공백만 | 거부 | 거부 |
| 한글 32자와 양끝 공백 | 허용 | 허용 |
| 한글 33자 | 거부 | 거부 |
| 한글 33자와 양끝 공백 | 허용 | 거부 |

범용 검증기는 공백 제거를 실행하지 않는다. `x-trim`을 지원하는 클라이언트는 원문 검사 후 정리된 문자열에 같은 제약을 다시 적용한다. 동적 선택지, 권한과 업무 규칙의 최종 판정은 서버가 한다. [표준 검사와 폼 비교](../crates/nuages/tests/storage/forms/contracts.rs) · [브라우저의 전송 전 검사](../examples/react/wire.test.js)

### 전송 구조체에서 요청과 응답 만들기

생성한 앱의 기존 `nuages` 의존성에 `dto` 기능을 추가한다. 기존의 소스·버전·DB 기능은 유지한다. 앱에서 derive를 직접 쓰려면 `serde`와 `schemars`도 선언한다.

```toml
[dependencies]
nuages = { path = "../nuages/crates/nuages", default-features = false, features = ["sqlite", "dto"] }
serde = { version = "1", features = ["derive"] }
schemars = "1"
```

한 구조체가 양방향으로 쓰일 때도 입력·출력의 필드 이름과 필수 여부가 다를 수 있다. 아래 코드는 일정 입력을 확인하는 경로다. 앱의 경로 등록에 `.route(preview_route())`를 추가한다.

```rust
use nuages::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Schedule {
    #[serde(rename(deserialize = "requested", serialize = "day"))]
    day: Date,
    #[serde(default)]
    notify: bool,
}

pub fn preview_route() -> Route {
    Route::post_typed(
        "schedule.preview",
        "/api/schedule/preview/",
        |_ctx, schedule: Schedule| async move { Ok(schedule) },
    )
}
```

`{"requested":"2028-02-29"}`를 제출하면 `{"day":"2028-02-29","notify":false}`를 받는다. `notify`의 기본값은 Serde가 적용한다. `deny_unknown_fields`를 선언하면 알 수 없는 키도 거부한다. 다른 모양의 응답이 필요하면 [Shop](../examples/shop/src/routes.rs)처럼 요청과 성공 응답에 다른 타입을 지정한다. 한 쪽에만 필요한 항목은 Serde의 `skip_serializing` 또는 `skip_deserializing`으로 구분한다.

- `Key<M>`·`Ref<M>`·`UuidKey<M>`·`UuidRef<M>`·`ObjectId`·`Revision`·`Date`·`LocalTime`·`UtcDateTime`·`Decimal<P, S>`는 [기본 스칼라 명세](../crates/nuages/src/dto.rs)를 사용한다. 직접 선언한 DTO의 `Ref<M>`는 양의 정수 문자열, `UuidRef<M>`는 UUID 문자열로 키만 전달한다. 대상 모델을 조회하거나 권한을 부여하지 않는다. 등록한 리소스의 중첩 응답과 필드 정책은 그대로 유지한다. 날짜 형식 표시만으로 실제 달력 값까지 검증되지는 않는다.
- 사용자 정의 DTO도 `WideDecimal<P, S>`, `Email`, `Slug`, `UnicodeSlug`, `Url`, `FilePath`, `Uuid`, `Binary`, `TimeDelta`, `OneToOne<T>`, `PgArray<T>`, `PgRange<T>`를 그대로 선언할 수 있다. [요청·응답 양방향 검사](../crates/nuages/tests/storage/dto.rs)는 금액의 소수점 자릿수, 64비트 정수 원소의 문자열 표현, 일대일 대상의 키와 16진수 바이트를 대조한다. 형식 정보만 전달하므로 모델에 설정한 선택 목록, 검증 함수, 참조 대상의 존재와 권한은 업무 처리 시 따로 확인한다.
- 집계 결과를 문자열로 보내려면 응답 필드의 타입을 `nuages::dto::Count` 또는 `nuages::dto::PositiveCount`로 선언한다. `Count::new(updated)?`는 0 이상을, `PositiveCount::new(rank)?`는 1 이상을 검사한다. 두 타입 모두 JSON 문자열로 직렬화되고 기존 문자열 스키마를 유지한다. `"9007199254740993"`처럼 큰 정수도 자릿수가 보존된다. [Shop의 지출 보고서](../examples/shop/src/spending.rs)와 [승인 집계](../examples/shop/src/approval.rs)에서는 별도 `#[schemars(with = ...)]` 없이 이 타입을 쓴다.
- `new`에는 `i64`·`u64` 등 `i128`로 변환할 수 있는 정수를 넣는다. 더 큰 값은 정규 십진 문자열을 `parse`하거나 역직렬화한다. 부호·공백·선행 0과 JSON 숫자는 허용하지 않는다. 누락된 집계는 `Option<Count>`로 표현하면 값 없음과 0을 구별할 수 있다. 음수도 유효한 증감량에는 기존 부호 있는 형식을 유지한다.
- 양의 `i64`를 문자열로 보내는 응답에는 `#[schemars(with = "nuages::dto::PositiveI64")]`를 쓸 수 있다. [주문 영수증](../examples/shop/src/orders.rs)이 여기에 해당한다. 범위가 더 큰 집계에는 `PositiveInteger` 또는 `NonNegativeInteger`를 쓴다. 두 표기는 각각 양수와 0 이상의 정규 십진 문자열로, 64비트 저장 한도를 추가하지 않는다.
- 요청은 객체로 감싼다. `{"lines":[...]}` 같은 중첩 배열과 최상위 배열 응답을 사용할 수 있다. 요청 명세의 최상위 타입으로 배열만 지정하면 앱 구성 단계에서 오류가 난다.
- 위 `post_typed`에서는 변환된 입력을 두 번째 인자로 받는다. 일반 `Route::post`에 `dto::request::<T>`를 직접 지정한다면 핸들러의 `ctx.input::<T>()`에도 같은 타입을 사용한다. 수동 선언과 Rust 처리기 사이의 타입 일치를 컴파일러가 전부 확인할 수는 없다. [오류 경로와 응답 검사](WEB.md#p27-입력-오류와-스키마-참조) 및 [변경 안내](UPGRADING.md#p27-모델-폼과-api)를 참고한다.

## 5. ORM, 자동 처리와 직접 작성한 뷰

[열 선택과 벡터](MODELS.md#필요한-열을-벡터로-받기) · [SQL 미리보기와 실행 계획](MODELS.md#sql-실행-횟수와-계획-확인하기) · [실제 비용과 개발 도구](ORM_PERFORMANCE.md)

`Item::filter(|i| i.stock.gt(0)).order_by(|i| i.stock.asc())`으로 조회를 선언하고 `query.project_with(|i| (i.id, i.sku)).limit(20).all(&mut tx).await?`로 필요한 값만 가져온다. 기존 상수, `cols()`와 클로저가 같은 열을 가리킨다. 모델 필드를 추가해도 API의 공개 필드와 쓰기 권한은 그대로 유지한다.

저장 전용 모델에서 새로 시작할 때는 [조건과 정렬](MODELS.md#모델에서-조건과-정렬-선택하기)을 지정한다. 이미 등록된 뷰는 현재 사용자의 `ctx.objects()`에서 이어 간다. 실패할 수 있는 사용자 키 조회는 조건을 만들기 전에 처리한다.

```rust
use crate::articles::Article;
use nuages::prelude::*;

pub async fn mine(ctx: ListView<Article>) -> Result<Response> {
    let me = ctx.require_user()?;
    let requested = PageRequest {
        number: ctx.page()?,
        size: ctx.query::<u32>("size")?,
    };
    let page = ctx
        .objects()
        .filter_expr(Article::AUTHOR.belongs_to(me.key_for().ok_or(Error::Forbidden)?))
        .page(requested)
        .await?;
    ctx.json(page)
}
```

[Board에서 등록할 때](../examples/board/src/lib.rs) `Route::list("mine", "/api/mine/", views::mine).query(QueryParam::integer("size"))`로 앱이 선택한 입력을 선언한다. `/api/mine/?page=2&size=5`는 내 글을 다섯 건씩 나눈 두 번째 페이지다. 크기를 받지 않는 화면은 그대로 `.page(ctx.page()?)`를 쓴다. [등록한 기본값과 상한](MODELS.md#등록한-크기-안에서-페이지-선택하기)

[직접 만든 뷰](../examples/board/src/views.rs)에는 등록한 리소스의 `ListView<Article>`이 전달된다. `Route::list`는 기본적으로 로그인한 사용자의 GET 요청을 받는다. `ctx.objects()`는 등록한 정책과 추가 제한을 적용하고, 위 코드는 여기에 작성자 조건을 더한다. `page`와 `ctx.get`이 허용된 필드만 골라 반환한다. `ctx.json`은 인자로 받은 값을 직렬화하므로 직접 만든 응답에는 앱이 허용한 정보만 넣어야 한다. 같은 대상을 `ctx.get`으로 다시 읽을 때는 해당 요청에서만 결과를 재사용한다.

입력용 타입, `Filter::related`와 [열 선택·JOIN·묶음 조회](MODELS.md#관계별-읽기와-페이지), 저장 전용 트랜잭션은 [모델과 쿼리](MODELS.md) 및 [Tag 예제](../crates/nuages/tests/storage/tag_app.rs)를 참고한다. 웹에 등록했거나 필수 감사가 있는 모델은 저장 전용 트랜잭션의 대상에서 제외한다.

### 등록한 리소스를 보고서에서 읽기

`view.objects().first().await?`와 `cmd.resource::<Item>("catalog.items")?.first().await?`는 현재 정렬과 공개 범위에서 첫 번째로 허용된 행을 읽는다. 결과는 `Option<serde_json::Value>`다. 다음 페이지를 확인하기 위해 한 행을 더 읽지 않는다. 행별 정책이 있으면 허용될 때까지 추가 후보를 읽을 수 있다. [Agenda 프로필](../examples/agenda/src/profile.rs) · [조회 측정](../crates/nuages/tests/storage/resource_reads/first.rs)

모델에 API나 관리자 화면을 붙인 뒤에도 같은 DB에서 조회할 수 있다. 기존 `ListView`는 `ctx.objects()`를 계속 쓴다. 다른 업무와 같은 트랜잭션에서 읽을 때는 [등록된 리소스](../crates/nuages/src/resource/report.rs)를 **앱 코드가 고른다**. 경로 이름인 `items_list`와 리소스 이름인 `catalog.items`를 구분한다.

```rust
// 공개 목록을 읽는 로컬 보고서. 기존 Application을 사용한다.
let mut tx = app.snapshot().await?;
let mut items = tx.resource::<Item>("catalog.items")?;
let total = items.count().await?;
let first = items.first().await?;
tx.commit().await?;

// App::commands()와 계정을 등록한 앱의 인증된 핸들러 안에서 실행한다.
let (urgent, count, first) = ctx.read_with(async |db| {
    let low = Item::STOCK.compare_column(Compare::Lt, Item::TARGET);
    let mut items = db.resource::<Item>("inventory.items")?
        .filter_expr(low)
        .order_by(|i| (i.stock.asc(), i.id.asc()));
    let urgent = items.refine(Item::STOCK.eq(0)).exists().await?;
    let count = items.count().await?;
    Ok((urgent, count, items.page(1).await?))
}).await?;
let next = first.next_number();
```

- `one()`은 일치하는 행이 정확히 하나여야 하는 조회다. `first()`는 없을 수 있는 첫 항목을 읽는다. `get(&ids)`는 키 순서대로 누락 자리를 남긴다. [모델과 권한 조회 비교](MODELS.md#여러-키를-한-번에-조회하기)
- `page(1)`은 다음 페이지가 있는지 확인한다. `offset(2).limit(3).all()`은 허용된 두 행을 지나 세 행까지만 요청한다. 보이는 필드가 행마다 달라질 수 있는 JSON과 고정 결과 모두 [실행 전에 크기를 확인](MODELS.md#권한이-적용된-정확한-범위)한다.
- `get(id)`는 필터까지 일치하는 상세 JSON, `page(n)`는 `Page<serde_json::Value>`, `count()`는 허용된 행 수, `exists()`는 보이는 결과가 있는지를 반환한다. 페이지의 각 행은 권한이 적용된 값이다. 원본 모델이나 임의 열을 반환하지 않는다. 별도 정책 표식은 `resource_for::<Item, MySite>(name)`으로 지정한다.
- `ResourceQuery`는 트랜잭션을 가변으로 빌린다. 같은 조건으로 여러 번 읽을 때는 `let mut`에 담는다. `refine`은 부모를 잠시 빌려 조건을 추가하고 끝나면 부모를 다시 쓸 수 있다. 조회마다 같은 트랜잭션의 범위를 확인한다. 결과를 캐시하거나 다른 조직으로 바꾸지 않는다.
- `order_by`는 호출할 때마다 정렬을 교체한다. 동점 기준도 함께 지정한다. 방향 없는 열은 내림차순이다. `clear_ordering()`으로 등록된 기본 순서를 복원한다. 필터와 명시한 정렬 열은 공개된 열이어야 하며, 추가 정렬 열을 특정 행에서 가리면 그 행은 건수와 페이지에서도 제외한다. HTTP에서 요청자가 지정하는 `sort`는 관리자와 일반 목록에 각각 선언한 허용 목록을 따른다.
- 조건은 리소스에 이미 있는 `scope`와 `narrow`에 추가된다. 같은 모델의 공개 열끼리 비교할 수 있다. 숨긴 열·중첩 대상·선택기·관계 서브쿼리는 보고서의 추가 조건으로 쓸 수 없다. 행별 권한으로 필터 열을 볼 수 없으면 동적 페이지와 건수 계산에서 해당 행을 제외한다. 사용자가 볼 수 있는 열을 행마다 Rust 코드로 판단해야 한다면 고정된 타입의 집계는 거절한다. 비공개 업무 조건은 앱이 등록 단계에서 정한다.
- [기존 저장소를 API와 함께 쓰는 사례](../crates/nuages/tests/storage/resource_reads.rs)는 이력 변경 없이 옮긴다. 앱이 받는 요청과 로컬 조회의 주체 구분은 [서비스 권한](SECURITY.md#서비스의-읽기와-쓰기)을 따른다.

부모 키를 이미 가지고 있다면 `comments.prefetch(Comment::POST, &ids, 2).await?`로 글마다 최근 댓글 두 개와 다음 댓글이 있는지 확인한다. `aggregate_for`로는 같은 조건에서 전체 개수를 읽을 수 있다. 부모 목록을 이제 읽는 경우에는 [아래 예시](#부모별-미리보기와-전체-통계)처럼 `load_page`로 키를 함께 보관한다.

- `Resource::nested` 또는 [`nested_with_picker`](MODELS.md#관계-키를-입력하고-중첩-객체로-읽기)로 등록한 부모 참조가 필요하다. 참조를 제외한 자식 스키마나 허용하지 않은 필터·정렬은 거부한다. 없는 부모와 가려진 부모는 같은 빈 결과를 갖는다. 자식의 행별 규칙이 참조를 숨기면 해당 행을 표시 수나 다음 페이지 판정에 포함하지 않는다.
- [묶음 조회](../crates/nuages/src/resource/report/prefetch.rs)는 중복 키를 합치고 각 키의 첫 페이지를 반환한다. 크기는 양수로 정한다. 키를 SQL 매개변수 한도에 맞춰 나누고 관계별로 조회한다. 일반적인 경우 SQL 창 함수로 부모마다 한 행을 더 읽는다. Rust 행 규칙을 먼저 적용해야 할 때는 조건에 맞는 행을 순서대로 읽으며 부모별 표시 범위와 확인용 한 행만 보관한다. 이때 DB에서 읽는 행 수는 더 많을 수 있다.

### 부모별 미리보기와 전체 통계

[Board의 토론 화면](../examples/board/examples/discussion/tags.rs)은 글마다 최근 댓글 두 개와 보이는 댓글 수, 태그를 함께 표시한다. 아래는 그중 댓글 부분이다.

```rust
let mut report = ctx.snapshot().await?;
let posts = report.resource::<Article>("board.cards")?
    .order_by(|a| a.id).load_page(ctx.page()?).await?;
let comments = report.resource::<Comment>("board.comments")?
    .order_by(|c| c.id);
let threads = posts
    .prefetch_with(comments, Comment::POST, 2, Comment::ID.count())
    .await?
    .into_page();
report.commit().await?;

for (id, (article, (preview, count))) in threads.items {
    let newest = preview.items;
    let total = count.unwrap_or(0);
}
```

`load_page`는 현재 페이지에 표시할 부모의 `Key<M>` 또는 `UuidKey<M>`를 보관한다. 부모의 키를 공개할 수 없으면 거절한다. 키가 없어도 되는 일반 목록에는 `page`를 쓴다. `prefetch_with`는 미리보기와 전체 통계를 각각 계산해 원래 행에 붙인다. 두 계산이 한 SQL로 합쳐지지는 않는다. [태그도 함께 읽는 예](MODELS.md#리소스-페이지에-자식과-집계-연결하기)처럼 `into_page` 전에 다른 묶음을 이어 붙일 수 있다.

`Objects`, `ResourceQuery`와 `impl ReadScope<M>`에서 같은 연산을 사용한다. 키와 결과만 보관한 페이지에는 연결이나 권한이 없다. 모든 결과를 한 시점에 맞춰야 할 때는 같은 스냅샷에서 각 리소스를 연다.

- `aggregate_for`는 등록한 중첩 관계의 부모 키를 권한에 따라 묶음 확인하고 SQL에서 부모별로 집계한다. 지표 하나 또는 지표 튜플을 받는다. 같은 부모 키를 반복해도 그룹은 하나다.
- 부모가 없거나 키가 보이지 않거나 조건에 맞는 자식이 없으면 미리보기는 빈 페이지, 집계는 `None`이다. 자식이 있지만 지표만 NULL인 그룹은 `Some(None)`으로 구분할 수 있다.
- 부모 키와 자식의 참조 열에 대한 집계 제한, 지표 및 지표 안의 조건에 대한 공개·집계 제한을 지킨다. 자식의 검색 조건이나 참조를 Rust 콜백으로 판정해야 하면 집계를 거절한다. 이때 `prefetch`는 보이는 자식만 골라 미리보기를 만든다. [권한과 SQL 횟수 검사](../crates/nuages/tests/storage/nested_reads/batches.rs)

### 화면과 명령에서 같은 보고서 쓰기

[Desk Kit의 공지 현황](../examples/desk-kit/src/lib.rs)은 관리자 페이지와 관리 명령에서 전체·게시·초안 건수를 함께 표시한다. 보고서에는 조회할 수 있는 범위가 이미 정해진 `impl ReadScope<Notice>`를 넘긴다.

```rust
use nuages::prelude::*;

async fn counts(mut notices: impl ReadScope<Notice>) -> Result<(i64, i64, i64)> {
    let (total, published) = notices.aggregate(|n| {
        (n.published.count(), n.published.count().filter(n.published.eq(true)))
    }).await?;
    Ok((total, published, total - published))
}

// 관리자 화면
let totals = counts(view.objects()).await?;
// 같은 공지 리소스를 읽을 권한을 확인한 관리 명령
let totals = counts(report.resource::<Notice>(NOTICES)?).await?;
```

두 호출은 각각 현재 범위에서 한 번 집계한다. `count()`는 NULL을 세지 않으므로 두 화면 모두에 공개되고 항상 값이 있는 게시 여부 열을 골랐다. [두 앱의 공지 검사](../examples/desk-kit/tests/support/receipts.rs)는 특정 공지만 골라 집계 SQL 한 번으로 세 건수를 확인한다. 로그인·조직 확인·부모 조회는 별도의 SQL을 쓸 수 있다.

- `ReadScope`의 `get(id)`, `get(&ids)`, `first()`, `count()`, `exists()`는 두 입력 모두에서 같은 호출법을 쓴다. `get(id)`는 숨겨진 키를 찾으면 `NotFound`를, `get(&ids)`는 같은 위치에 `None`을 돌려준다. 키를 공개하지 않는 리소스에서는 두 연산을 모두 거절한다. `first`는 조회에 지정한 정렬과 필터를 유지한다.
- `let mut subset = notices.refine(Notice::PUBLISHED.eq(false));`처럼 현재 조건을 좁혀 읽고 나면 다시 원래 범위를 사용할 수 있다. 분기를 쓰는 동안 원본을 함께 사용할 수 없다. 반복한 조회를 같은 시점으로 고정하려면 호출자가 스냅샷을 연다.
- [Supply의 승인 대기 발주](../examples/supply/src/purchasing.rs)는 `pending_queue(orders)`에서 현재 범위에 대기 조건을 추가해 건수와 조건을 적용한 조회를 함께 반환한다. 재고 현황은 건수만 사용하고 관리자 내려받기는 같은 스냅샷에서 공급처별로 묶는다. 관리자에 표시하지 않는 열은 사용하지 않는다.
- `ReadScope`는 `nuages::prelude::*`에 포함된다. `Objects`와 `ResourceQuery` 모두 `aggregate(|p| p.on_hand.sum())`으로 한 번에 집계한다. 미리 구성한 지표는 `aggregate_expr(total)`에 넘긴다. 그룹별 결과는 `group_by(|p| p.reorder_at).annotate(|p| p.id.count())` 뒤에 `all()` 또는 `page(page)`를 붙인다.
- [Supply 재고 목록](../examples/supply/src/inventory.rs)처럼 조건만 공유할 때는 [이름을 붙인 조회](MODELS.md#자주-쓰는-조회에-이름-붙이기)를 쓸 수 있다. `ProductQueries`를 가져오면 `view.objects().low_inventory()`와 `STOCK.read(report)?.low_inventory()`가 같은 재고 기준을 사용한다. 호출자는 반환된 조회에 정렬과 열 선택을 더하거나 [같은 스냅샷에서 집계 후 페이지를 읽는다](../examples/supply/src/restock.rs).
- 요청의 부모·관리자 열, 기존 조건, 사용자의 권한과 조직, 호출자의 연결을 유지한다. 일반 화면의 여러 독립 호출에는 공통 스냅샷이 생기지 않는다. [접근할 수 없는 열](../crates/nuages/tests/storage/reports/resource.rs)이나 [행마다 가릴 수 있는 값](../crates/nuages/tests/storage/resource_reads.rs)을 타입이 고정된 결과로 읽을 수 없다. 행별로 달라지는 출력은 `page`로 받는다.

#### 보이는 열을 구조체로 읽기

[Supply의 재고 CSV](../examples/supply/src/inventory.rs)는 직원에게 허용된 상품 열 다섯 개를 선택한다. `projection!`이 열의 Rust 타입을 가져와 `FromQuery`를 구현한 구조체를 만든다. 품번은 앱에서 정의한 `Sku` 타입을 유지한다.

```rust
projection! {
    #[projection(read)]
    StockLine for Product { name, id, sku, on_hand, reorder_at }
}

async fn stock_lines(products: impl ReadScope<Product>, page: u32)
    -> Result<Page<StockLine>>
{
    products.select::<StockLine>().low_inventory().page(page).await
}
```

`low_inventory()`는 [Supply에서 선언한 조건](../examples/supply/src/inventory.rs)이다. 이 예제는 `ProductQueries`를 가져온 모듈에서 사용한다. 등록한 페이지 크기와 기존 조건·정렬을 유지하며 `low_inventory().select::<StockLine>()` 순서로도 쓸 수 있다. `scope.branch().select::<StockLine>().page(page)`로 기존 조건과 권한을 빌려 실행하면 원래 범위를 계속 쓸 수 있다. 재고 열이 빠진 공개 카탈로그로 같은 함수를 호출하면 거부된다. 별칭이 필요한 일반 `projection!`에서 `name as label`로 결과 이름을 바꿔도 원본 열의 권한을 검사한다. 행에 따라 보이지 않는 필드와 중첩 관계는 `scope.page(page)`로 읽어 열 생략과 null의 차이를 유지한다.

[직접 조회](MODELS.md#이름-있는-조회-결과와-관계)에서는 `query.select::<Message>().page((page, size))`로 읽는다. 트랜잭션을 직접 전달할 때는 `query.page_as::<Message>(&mut tx, page, size)`를 사용한다. 이 경로는 참여하는 모든 모델에 직접 접근할 수 있을 때만 쓴다. [Agenda 문의함](../examples/agenda/src/inquiries.rs)은 `Message`에 `Serialize`와 `JsonSchema`도 구현해 같은 `Page<Message>`를 HTML과 JSON에 사용한다. 별도의 응답 구조체로 같은 필드를 다시 선언할 필요가 없다.

#### 리소스와 응답이 열을 공유할 때

[Agenda의 공개 안내](../examples/agenda/src/lib.rs)는 같은 행사에서 허용한 네 필드를 읽기 전용 리소스와 Rust 응답에 사용한다. `dto` 기능을 켠 앱에서 다음처럼 작성한다.

```rust
projection! {
    #[projection(read, dto)]
    Program for Event { id, title, room, seats }
}

let guide = Resource::<Event>::new().read_as::<Program>().narrow(published);

async fn schedule(mut rows: impl ReadScope<Event>, page: u32) -> Result<Page<Program>> {
    rows.select::<Program>().page(page).await
}
```

- `read`를 선택하면 `read_as::<Program>()`과 [관리자 열·배치](WEB.md#등록수정-폼의-순서와-묶음)에 사용할 수 있다. 이 선언만으로 리소스나 경로를 만들지 않는다. 일반 모델에 다른 열을 추가해도 네 필드만 선택한다.
- `dto`를 선택하면 응답용 `Serialize`와 `JsonSchema`를 생성한다. 두 트레이트를 다시 derive할 필요가 없다. Rust의 `Option<i64>`는 유지하면서 JSON의 좌석 수는 `"9007199254740993"` 또는 `null`이 된다. 금액은 소수 자릿수를 보존한다. [큰 수와 빈 값 대조](../crates/nuages/tests/storage/resource_reads/columns.rs)
- 각 옵션은 따로 쓸 수 있다. `read`만 쓰는 [Supply](../examples/supply/src/inventory.rs)는 `dto` 의존성 없이 `Admin::at("/admin/inventory/").columns::<StockLine>()`과 CSV에서 열을 공유한다. `dto`만 선택하면 직접 작성한 응답을 만들 수 있고 리소스의 읽기 스키마는 생성하지 않는다.
- 이 조합은 모델이 공개한 로컬 필드 이름을 그대로 사용한다. 관계·별칭·`display` 변환은 [개별 선언](MODELS.md#이름-있는-조회-결과와-관계)으로 분리한다. `cfg`는 선언 전체에 적용한다. 리소스에만 지정한 별칭·계산 필드와 사용자의 행별 가림은 리소스의 `page`를 사용한다. [읽기 제한](MODELS.md#공통-열-선택과-권한)을 그대로 적용한다.

### 값 하나와 여러 열을 같은 조건에서 읽기

`values`는 단일 열이면 그 열의 Rust 타입을, 여러 열이면 같은 순서의 튜플을 반환한다. 고객에게 정해진 응답을 반복해서 보내는 경우에는 [이름 있는 결과](MODELS.md#이름-있는-조회-결과와-관계)를 쓰면 응답 이름과 변환을 한 곳에 둘 수 있다.

```rust
let active = Product::filter(|p| p.is_active);
let price = active.clone().values(|p| p.price).get(id).await?;
let per_item = active.clone().values(|p| p.price).get(&ids).await?;
let prices = active.order_by(|p| (p.price, p.id.asc()))
    .values(|p| (p.id, p.price)).limit(20).await?;
```

- `get(id)`는 앞선 조건 안에서 찾는다. `first()`의 바깥 Option은 행의 유무다. 선택한 값이 NULL이면 `Some(None)`이고 행을 찾지 못하면 `None`이다. `one()`은 결과 없음과 복수를 별도로 보고한다.
- [`get(&ids)`](MODELS.md#여러-키를-한-번에-조회하기)는 조건과 일치하는 값을 입력 순서대로 반환한다. 같은 키의 중복과 누락된 위치를 보존한다. `distinct()`도 키마다 적용한다.
- 목록에서는 `distinct()`로 실제로 선택한 값의 조합을 기준으로 개수를 센다. 숨은 키로 중복을 나누지 않는다. 이 형태에는 번호 페이지를 쓴다.
- 리소스에서 시작하면 `view.objects().values(|p| (p.id, p.title))`처럼 공개한 로컬 열을 선택한다. 키가 숨겨진 조회에서 `get`을 통해 해당 키를 검사할 수 없다. 행에 따라 필드가 생략되는 화면은 원래 동적 결과의 `page`를 유지한다.
- 직접 저장 조회에서는 `values(|p| p.category.name)`처럼 단일 관계를 따라갈 수 있다. 선택 관계 또는 선택 열을 하나라도 통과하면 결과는 한 겹의 Option이다. 부모 관계의 누락과 대상 열의 NULL을 구분하려면 대상 자체를 [중첩 결과](RELATION_PATHS.md)로 선언한다.

### 직접 작성한 목록에서 페이지 사용하기

`ListView::objects()`도 같은 필터·정렬·분기와 조회 연산을 제공한다. 필터를 적용한 `objects.get(id)`와 요청 단위로 원본 리소스의 공개 결과를 보관하는 `view.get(id)`를 구분한다.

- `view.objects().filter(...)`는 현재 출력에 포함한 로컬 열을 쓴다. [Agenda](../examples/agenda/src/lib.rs)의 분야별 안내처럼 공개 카드에서 뺀 경로 기준이 있으면 `narrow(Event::TRACK.eq(track))`으로 범위를 좁힌다. 앱이 정한 로컬 조건만 사용하며 모델·주체·행·관리자 열 제한은 유지한다.
- [Board 댓글](../examples/board/examples/discussion/comments.rs)은 `view.objects().for_parent(Comment::POST, view.path_key::<Article>("id")?)?`로 중첩 관계의 부모를 지정한다. 부모가 없거나 대상 규칙과 공개 스키마로 키를 확인할 수 없으면 자식이 매치되지 않는다. 부모 확인과 자식 조회는 같은 스냅샷을 쓴다. 일반 보고서에 임의의 관계 조건을 허용하지 않는다.
- 여러 값을 같은 시점으로 묶는 업무는 보고서 스냅샷을 사용한다. 관리자·조직별 뷰는 입장 시 연 연결을 공유한다. 일반 뷰의 독립 호출 사이에는 데이터가 바뀔 수 있다.

```rust
let posts = view.objects().filter(|a| a.published);
let page = posts.page(view.page()?).await?;
let links = view.page_links(&page, "recent", &[], &[])?;
view.template("recent.html", serde_json::json!({
    "items": page.items, "number": page.page, "prev": links.prev, "next": links.next
}))
```

`page_links`는 유지할 경로 인자와 검색 조건만 받는다. 원하는 페이지 하나는 `page_url(n, name, path, query)`으로 만든다. 페이지 번호는 한 곳에서 넣으므로 조회 인자에 `page`를 중복해서 전달하지 않는다. [재고 목록과 내려받기](../examples/supply/src/restock.rs) · [권한과 페이지 검증](../crates/nuages/tests/storage/resource_reads.rs)

### 권한이 적용된 목록을 커서로 이어 읽기

[Board 댓글 피드](../examples/board/examples/discussion/comments.rs)는 `Route::cursor_list`로 경로를 선언한다. 선택 인자 `after`와 응답의 `items`, `next`를 OpenAPI와 런타임 검증에 함께 등록한다. 기존 번호 기반 화면은 별도의 `Route::list`로 유지한다.

```rust
let replies = view.objects()
    .for_parent(Comment::POST, view.path_key::<Article>("id")?)?;
let page = replies.cursor_page(&key, view.query("after")?).await?;
view.json(page)
```

- 첫 요청에는 `after`를 생략한다. 다음 요청에는 직전 응답의 `next`를 그대로 전달한다. `next: null`이면 마지막 페이지다. `Objects`, `ResourceQuery`, `impl ReadScope<M>` 모두 같은 `cursor_page(&key, after)`와 리소스의 `page_size`를 쓴다.
- [커서 키 관리](MODELS.md#커서로-다음-페이지-읽기)는 저장소 직접 조회와 같다. 리소스는 등록 이름과 조회 주체도 서명에 포함한다. 조건·정렬·조직·부모·주체가 바뀌면 첫 화면부터 다시 읽는다. 다음 페이지에서도 현재 접근 범위와 출력 규칙을 적용한다.
- 토큰을 받은 사람은 정렬값을 볼 수 있다. 자동으로 붙는 기본 키까지 모두 공개된 로컬 스칼라 열이어야 한다. 정렬 열의 행별 가림과 임의의 `ROW_ACCESS`는 거절한다. `ROW_ACCESS`는 기본 키까지 숨길 수 있어 모든 행에서 공개되는 정렬값을 보장할 수 없다. 해당 목록에는 번호 페이지를 사용하거나 가림 대상을 `FIELD_MASKS`로 좁힌다.
- 그 밖의 열에 가림 콜백이 있으면 필요한 만큼 다음 후보 묶음을 읽는다. 실제로 보이는 다음 행을 확인한 경우에만 마지막 표시 행의 위치를 돌려준다. [커서와 번호 페이지의 200번째 결과 비교](../crates/nuages/tests/storage/listing/cursor.rs)는 앞선 199개 커서를 순서대로 따라간 후 200번째 조회만 따로 측정한다.

### 등록된 모델로 공개 안내 만들기

[Agenda 앱](../examples/agenda/src/lib.rs)은 `Resource::view`로 `Route::list`와 `Route::list_page`를 등록한다. 두 핸들러 모두 `ListView<Event>`를 받는다. `ctx.param("slug")?`와 `ctx.query::<&str>("q")?`를 읽어 `ctx.objects()`에 조건을 추가한다. [공개 경로 선언](WEB.md#p6-공개-경로와-입력-선언)은 로그인 필요 여부만 바꾸며 행·필드 조건을 제거하지 않는다.

직원용 편집과 방문자용 프로그램은 같은 모델을 쓴다. 프로그램은 [`#[projection(read, dto)]`를 붙인 Program](#리소스와-응답이-열을-공유할-때)의 네 열을 `read_as::<Program>()`과 `select::<Program>()`에서 함께 쓴다. `narrow`로 승인된 항목을 제한한다. 로그인한 편집자가 공개 안내를 봐도 내부 메모는 없다. 별도 자동 목록·상세 주소를 등록하지 않는다. [실행 방법](../examples/agenda/README.md)

### 행사와 발표 신청 함께 저장하기

`Resource::children`이 선택된 경우에만 요청에 자식 배열을 추가할 수 있다. [Agenda](../examples/agenda/README.md)의 `PATCH /api/events/{id}/`에서 기존 신청 한 건을 변경하고 한 건을 취소한 뒤 새 신청을 넣는 예다.

```json
{
  "version": 3,
  "talks": [
    {"id": "11", "version": 1, "speaker": "Kim"},
    {"id": "15", "version": 2, "delete": true},
    {"title": "Rust for web teams", "speaker": "Lee"}
  ]
}
```

`talks`는 이 요청에서 `Presentation` 신청을 뜻한다. 별도의 유료 발표와 입장 처리 경로에는 영향을 주지 않는다. 실제 키와 버전은 조회한 값으로 바꾼다. 다른 모델은 선언한 버전 필드명을 쓴다. 생성 요청에는 새 자식만 전달한다. 수정에서 기존 행의 생략이나 빈 배열로는 삭제되지 않는다. 삭제 항목은 키와 버전, `delete: true`로 한정한다. 부모나 조직을 지정하거나 다른 부모의 항목을 재사용할 수 없다. 응답은 부모 표현을 유지하며 필요한 자식은 허용된 목록에서 다시 읽는다.

유효하지 않은 두 번째 연사의 오류 경로는 `["talks", "1", "speaker"]`다. 정상적인 나머지 행도 함께 취소된다. 변경할 수 있는 필드와 동작은 현재 사용자와 데이터에 따라 다시 판단한다. [버전 충돌과 감사 검사](../examples/agenda/tests/types/event_submissions.rs) · [관리자와 일반 폼](WEB.md#일반-폼과-api의-자식-저장) · [저장하지 않는 반복 입력](MODELS.md#여러-행을-받는-formset)

### 저장 모델이 필요 없는 폼

[독립 폼](MODELS.md#모델-없는-입력-폼)은 `FormView`에 페이지와 JSON 주소를 붙여 한 핸들러로 처리한다. 새 테이블을 만들 필요가 없다. `Form::schema()`를 통해 JSON 요청 명세를 만들고, 반환할 필드는 핸들러가 출력 명세와 함께 명시한다. HTML을 사용하지 않는 앱은 `.api(...)`만 지정하거나 `App::api_only()`로 모든 페이지를 닫을 수 있다.

[Agenda 문의](../examples/agenda/src/inquiries.rs)는 폼에 명시한 생성용 모델 열을 한 번만 적는다.

```rust
let mut fields = values.create_assignments::<Inquiry>()?;
fields.push(Inquiry::RECEIVED_AT.set(UtcDateTime::now()?));
ctx.insert_once(Inquiry::SUBMISSION, fields).await?;
```

- `Input::for_create`와 `Input::for_update`의 원래 모델과 용도가 각각 `create_assignments`, `update_assignments`의 범위다. 별칭은 원래 열로 연결한다. 보낸 두 값이 같은 열을 가리키거나 해당 모델·용도의 선언 자체가 없으면 오류다.
- 같은 이름의 별도 입력, `for_value`, 비밀·확인·반복 입력은 대입하지 않는다. 생략한 값은 대입 목록에 없고 명시한 `null`은 남는다. nullable 텍스트에 `.trim().empty_as_null()`을 선택하면 JSON 공백과 HTML 빈칸을 모두 NULL로 처리한다.
- 이 메서드는 DB를 열지 않는다. 서버 시각, 작성자, 권한 검사와 변경 충돌 처리는 저장 경로가 맡는다. 일반 CRUD라면 [리소스](MODELS.md#p10-스키마-확장)의 입력과 권한 검사를 그대로 사용한다.


### 재고 이동과 입장 여부

| 사용 사례 | 요청과 동작 |
| --- | --- |
| [Supply 입출고 전표](../examples/supply/README.md#같은-입출고-전표를-두-번-반영하지-않기) | `PATCH /api/inventory/{id}/`에 `{"version":1,"on_hand":"18","operation_ref":"IN-42"}`를 보낸다. 같은 상품에서 버전이 오래됐으면 `409 stale_version`, 현재 버전으로 이미 쓴 번호를 다시 제출하면 `409 stock_operation_reused`다. |
| [Supply 재고 이동](../examples/supply/README.md#상품별-재고-이동-읽기) | `GET /api/inventory/{id}/movements/?page=2`에서 현재 수량과 이동 20건을 조회한다. 담당자의 조회 권한을 확인하고 한 스냅샷에서 구간 누계와 직전·직후 수량까지 읽는다. |
| [Agenda 접수대](../examples/agenda/README.md#접수대에서-다음-발표-찾기) | `GET /api/events/{event}/talks/?track=main&admitted=false`는 해당 트랙에서 입장 기록이 없는 발표만 반환한다. `true`는 한 번 이상 입장한 발표, 생략하면 전체 발표다. 다음 요청은 응답의 `next`를 사용한다. |

[Supply 수량 변경](../examples/supply/src/inventory/movements.rs)은 `on_update`에서 `view.previous().integer("on_hand")?`와 `view.input().integer("on_hand")?`를 비교한다. `previous()`는 잠근 행에서 읽고, 입력에 바인딩되고 읽을 수 있는 일반 열만 입력에 사용한 이름으로 제공한다. 생성할 때는 비어 있다. 생략한 값, 참조, 쓰기 전용 열과 폼의 추가 입력은 제외한다. 저장 실패 시 먼저 기록한 이동도 같은 트랜잭션에서 롤백한다.

[Agenda 발표 목록](../examples/agenda/src/talks.rs)은 현재 행사와 발표를 비교하는 EXISTS로 입장 여부를 판단한다. 배지가 여러 개여도 발표당 한 행만 반환한다. 요청마다 권한과 필터를 적용하고 [선택 열 커서](MODELS.md#선택-열-스트리밍과-커서)로 다음 위치를 확인한다.

### 직원용 보고서와 입장 처리

[Agenda의 보고서](../examples/agenda/src/talks.rs)는 읽기 명령을 연 뒤 앱의 `management` 함수에서 직원 자격과 `agenda.manage`를 함께 확인한다. 다음은 해당 핸들러에서 세 가지 수치를 구하는 부분이다.

```rust
let mut cmd = management(ctx.snapshot().await?)?;
let event = ctx.path_key::<Event>("event")?;
let (attendees, admissions, total) = cmd
    .aggregate(
        &QuerySet::new(Admission::EVENT.belongs_to(event)),
        (
            Admission::BADGE.count_distinct(),
            Admission::ID.count(),
            Admission::PAID_USD.sum(),
        ),
    )
    .await?;
```

같은 명령으로 최고가 발표와 [트랙별 순위](MODELS.md#그룹별-순위)도 읽고 `cmd.commit().await?`로 마친다. 입장이 없을 때 `total`은 `None`이므로 JSON에는 `"0.00"`으로 표시한다. 페이지를 넘길 때는 수치를 새로 구한다.

입장 POST는 `management(ctx.command().await?)?`로 쓰기 명령을 얻는다. [조건부 좌석 차감](MODELS.md#현재-값으로-조건부-수정하기)과 입장 영수증·감사·발송 대기 이벤트를 같은 명령으로 저장한다. 같은 배지의 영수증이 이미 있으면 잠정 차감을 롤백하고 기존 영수증을 돌려준다. [등록·접수·보고서 요청](../examples/agenda/README.md#발표-입장과-행사별-보고서)

다른 업무에 응용할 때는 [관계별 묶음 조회](MODELS.md#관계별-읽기와-페이지), [여러 관계의 독립 집계](MODELS.md#여러-관계의-독립-집계), [커서 페이지](MODELS.md#커서로-다음-페이지-읽기)를 참고한다.

### P10 자동 처리를 교체하는 경계

생성과 수정은 필요한 동작만 선택해 바꾼다. 예를 들어 가입 화면의 초대 코드는 [가상 입력](MODELS.md#등록과-수정에서-다른-입력-받기)으로 선언하고, 발급 기록의 사용 여부는 [직접 작성한 뷰](../crates/nuages/src/resource/write_view.rs)에서 변경한다.

```rust
async fn register(mut view: WriteView<Registration>) -> Result<Saved<Registration>> {
    let code = view.input().text("invite")?;
    let active = invitations_for(view.actor(), code)?;
    let changed = view.update_where(&active, vec![Invite::USED.set(true)]).await?;
    if changed != 1 {
        return Err(Error::field("invite", "invalid_value"));
    }
    view.save().await
}

let registrations = Resource::<Registration>::new()
    .api("/api/registrations/")
    .pages("/registrations/")
    .with_schema(signup_schema())
    .on_create(register)
    .notify_on_create();
```

여기서 `signup_schema`와 `invitations_for`는 앱이 정의한다. 코드는 비밀 입력으로 받고, 저장된 검증값과 대상·주체·사용 조건을 함께 조회한다. 수정만 교체할 때는 `.on_update(handler)`를 사용한다.

1. [공통 명령](../crates/nuages/src/resource/command.rs)이 한 연결에서 로그인 세션, 최신 사용자, 관리자 권한과 행 범위, 기대 버전, 입력 허용 범위를 확인한다. 생성·수정 핸들러의 중복 선언과 읽기 전용 리소스의 변경 핸들러는 등록 단계에서 거부한다.
2. `view.input()`은 변환한 외부 이름 기준 입력이다. 자동 작성자·버전·비교가 끝난 확인값은 포함하지 않는다. `view.id()`와 `view.expected()`로 수정 대상과 버전을 조회할 수 있다. `view.actor()`가 확인된 주체다.
3. `view.one`, `view.lock_one`, `view.insert`, `view.get_or_create`, `view.update_where`는 등록한 저장 전용 모델의 작업을 같은 트랜잭션에서 처리한다. `App::commands()`를 켜도 이 처리기 안에서는 모델 메서드로 별도 조회·변경을 실행하거나 새 연결을 열 수 없다. 뷰에 SQL 연결이나 중간 커밋 권한을 주지 않는다. `save().await`가 최초에 허용된 변경을 한 번 실행한다. 원래 요청에서 받은 `Saved`를 반환해야 같은 명령이 계속된다. 그 뒤 오류를 반환해도 저장과 부수 변경을 함께 취소한다.
4. 필수 감사와 선택한 알림을 기록하고 정책을 다시 적용해 응답을 만든다. 변경 뒤 읽을 수 없는 행은 JSON 본문에 포함하지 않는다. `notify_on_create`와 `notify_on_update`는 버전이 있는 모델에만 사용한다. `after_commit`은 커밋 이후의 프로세스 내 작업으로만 쓴다.

설정은 등록한 리소스 단위다. 한 모델을 서로 다른 경로에서 변경하도록 각각 등록하면 앱은 각 리소스에 필요한 핸들러를 지정해야 한다. 같은 동작을 공유할 HTML·JSON·관리자는 한 리소스에 등록한다. 관리자 함수가 `selection.update(...)`를 반환하면 각 행의 수정 핸들러도 같은 트랜잭션에 참여한다. [선택한 행의 수정 실패](../crates/nuages/tests/storage/admin/functions.rs)는 앞선 행의 부수 변경도 취소한다. 명명한 전환과 파일·삭제 명령은 생성·수정 핸들러를 호출하지 않는다. [JSON 생성과 관리자 수정, 저장 후 롤백 비교](../crates/nuages/tests/storage/contracts.rs)

## 6. 게시 승인

```rust
pub fn publish(_row: &Article) -> Result<Vec<Assignment<Article>>> {
    Ok(vec![Article::PUBLISHED.set(true)])
}
```

승인 함수는 변경할 열과 값을 반환한다. [공통 명령](../crates/nuages/src/resource/command.rs)이 같은 트랜잭션에서 최신 계정·행 범위·권한·기대 버전을 확인하고 글과 필수 감사, 선택한 알림 이벤트를 저장한다. 현재 리소스마다 이름 있는 전환을 최대 한 개 등록할 수 있다. `.notify(PUBLISH)`를 켜면 커밋한 이벤트로 로컬 알림을 만든다. 변경 뒤 글을 읽을 수 없는 사용자는 응답에서 글 내용을 받지 않는다.

### 승인과 수정이 겹치는 예

작성자 A와 편집자 E가 초안 17번의 버전 2를 열었다. 작성자가 제목을 바꾸는 동안 편집자가 게시를 승인한다. 아래는 각 요청에 유효한 인증과 CSRF 정보가 있고 편집자의 커밋이 먼저 끝난 경우다.

| 순서 | 요청 | 결과와 DB 상태 |
| --- | --- | --- |
| 1 | E가 `POST /api/articles/17/publish/`에 `{"version":2}` 전달 | 200. `published=true`, 버전 3과 승인 감사 한 건을 함께 저장 |
| 2 | A가 이전 폼에서 제목과 버전 2 제출 | 최신 상태에서 작성자 수정 권한이 없어 403. 제목·버전·성공 감사는 그대로 유지 |
| 3 | E가 이전 화면에서 `PATCH /api/articles/17/`에 `{"title":"수정","version":2}` 전달 | 수정 권한은 있지만 버전이 달라 409. 다시 읽고 변경 여부를 결정 |
| 4 | 일반 독자가 글을 다시 조회 | 게시된 본문과 문자열 ID `"17"`을 확인. 검토 메모는 응답에서 생략 |

동시에 들어온 두 요청이 변경 전 검사를 모두 통과할 수도 있다. 이때는 쓰기 조건이나 잠금으로 한 건만 반영한다. 조건부 변경이 0건이면 범위와 권한을 다시 확인하고, 여전히 변경 가능한 대상일 때만 버전 충돌을 알린다. 승인 감사 삽입에 실패하면 게시 상태와 버전도 변경 전으로 돌아간다.

## 7. 주문과 재고를 함께 저장할 때

[Shop](../examples/shop/README.md)은 같은 계정·권한 시스템을 쓰는 별도 JSON 앱이다. [모델](../examples/shop/src/models.rs)은 조직, 회원 자격, 분류, 상품, 태그, 주문, 주문 항목을 선언한다. 조직에 속한 모델은 `App::model`로 등록하고 서비스 명령에서 `cmd.membership(org, Membership::USER, Membership::ACTIVE).await?`로 회원 자격과 범위를 확인한다. 자동 리소스에는 [`Resource::membership`](SECURITY.md#조직별-자동-리소스)을 사용한다. 조직 범위만 있는 모델을 회원 자격 확인 없이 웹에 등록할 수 없다.

```rust
#[derive(Model)]
#[model(name = "shop.Product", table = "shop_product",
        scope = organization, unique(organization, code),
        index(organization, category))]
pub struct Product {
    pub id: Key<Product>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(max_len = 128)]
    pub code: String,
    pub name: String,
    #[column(on_delete = Restrict)]
    pub category: Option<Ref<Category>>,
    #[column(max_len = 3)]
    pub currency: String,
    #[column(min = 0)]
    pub price_minor: i64,
    #[column(min = 0)]
    pub stock: i64,
}
```

[주문 폼](../examples/shop/src/routes/checkout.rs)의 `Input::for_value(Line::QUANTITY).required()`는 저장 모델의 양수 제약과 레이블을 읽는다. 이 입력은 업무 명령의 인자다. 리소스의 쓰기 허용 필드나 기존 보고서의 선택 가능 열을 바꾸지 않는다. 같은 폼으로 HTML, JSON, 이미지 첨부의 `data`와 승인 요청을 검증한다. HTTP를 거치지 않는 명령에서도 `Line::QUANTITY.parse_integer`로 직접 입력과 합산을 확인한다.

`dto`를 켜고 `Route::create_with(name, path, form, handler)` 또는 `Route::accept_with(name, path, form, handler)`를 쓰면 폼이 요청 명세를 정하고 핸들러는 정리된 값을 `Deserialize` 타입으로 받는다. 입력 DTO에 `JsonSchema`나 같은 길이·숫자 범위를 다시 선언할 필요가 없다. `Creation`과 `Acceptance`의 신규 응답은 201과 202, 재전송은 모두 200이다. 자체 입력 스키마가 필요한 경우에는 폼 자리에 스키마 함수를 넘길 수 있다. 폼이 없는 DTO 전용 경로는 `create_typed`와 `accept_typed`를 쓴다.

### 조회와 주문의 권한 경계

[앱 설정](../examples/shop/src/lib.rs)에서 계정과 `App::commands()`를 켜면 로그인한 사용자의 요청에서 `ctx.command().await?`로 [서비스 명령](../crates/nuages/src/service.rs)을 시작할 수 있다. `App::command_images::<Purchase>(...)`는 명령 기능을 함께 켜고 이미지 소유 모델을 지정한다.

- GET과 HEAD에서는 `cmd.is_read_only()`가 참이다. [회원 자격 조회](../examples/shop/src/catalog.rs)는 `ctx.snapshot()`에서 요청 주체와 현재 조직의 활성 회원 행을 읽는다. 명시적 행 잠금, 데이터 변경, `record`와 `attach`는 `Error::Forbidden`을 반환한다.

- 인증된 요청에서 여러 조회로 한 보고서를 만들면 `ctx.read_with(async |db| report(db, org, page).await).await?`로 [같은 시점에 권한과 업무 데이터를 읽는다](DATABASES.md#p9-트랜잭션과-취소). [Shop 지출 보고서](../examples/shop/src/spending.rs)는 회원 확인·합계·순위에 받은 `db`만 쓴다. 성공하면 자동으로 끝내고 실패하면 롤백한다. 클로저는 재시도하지 않는다.
- 이 안에서는 POST라도 읽기 전용이다. 명령을 직접 빌린 동안에는 새 명령이나 모델 호출로 연결을 다시 얻을 수 없다. 일반 모델 메서드를 조합할 때는 [`ctx.read(async { … })`](MODELS.md#현재-앱과-트랜잭션-고르기)로 같은 스냅샷을 공유한다. 직접 수명을 정하거나 기한을 공유하려면 `ctx.snapshot()` 또는 `ctx.snapshot_with(&deadline)`을 열고 직접 종료한다.
- POST에서는 세션·출처·CSRF 검사 후 쓰기 가능한 명령을 시작한다. 명령은 트랜잭션 안에서 주체와 권한을 다시 확인한다. Shop은 `cmd.membership(...)`으로 회원 자격을 잠그고 주문에 필요한 `can_order`를 직접 검사한다. 조직 범위를 선택하는 것만으로 회원 자격이나 구매 권한이 생기지 않는다.

[GET·HEAD 경계 검사](../crates/nuages/tests/storage/tag_app.rs)와 [HTTP 처리 순서](WEB.md#서비스-명령의-읽기와-쓰기)를 참고한다. 아래는 `POST /api/organizations/{org}/orders/`의 요청 본문이다.

```json
{
  "idempotency_key": "basket-014",
  "lines": [{"product_id": "17", "quantity": "3"}]
}
```

1. [주문 명령](../examples/shop/src/orders.rs)은 호출자가 연 인증된 트랜잭션을 사용한다. 실제 사용자로 회원 자격을 확인해 대상을 고정하고 구매 권한을 검사한다. 계정·가격·현재 재고·조직은 장바구니에서 받지 않는다.
2. 주문의 동일성은 조직·구매자·요청 키 단위다. 같은 상품의 수량을 합치고 상품순으로 정리해 이미지 해시와 함께 저장한 요청과 비교한다. 첫 성공은 201, 동일 내용의 재전송은 200, 같은 키로 다른 주문을 보내면 `409 idempotency_conflict`다.
3. `Product::for_update().get(&keys)`로 상품을 키 순서대로 잠그고 모든 상품의 잔여 재고, 통화 일치와 금액 계산의 정수 넘침을 확인한다. `Product::set_many`로 재고를 차감하고, 여러 주문 항목은 `Line::create_many`로 저장한 뒤 주문 키로 다시 읽는다. 주문 항목은 당시 상품명·코드와 통화·단가·수량을 보존한다. 금액은 해당 통화의 최소 단위를 나타내는 십진 문자열로 전송한다. [여러 행 변경](MODELS.md#한-트랜잭션에서-여러-행을-변경할-때)
4. `cmd.attach`는 선택한 이미지를 연결한다. `cmd.record`는 행위자와 감사 정보, 선택한 알림을 추가한다. 최상위 명령이 커밋을 확인해야 결과가 반영된다. 재고가 부족하거나 다른 조직의 참조가 섞이면 전체 주문을 되돌린다. 커밋 응답이 유실되면 동일한 요청 키와 내용으로 확인한다.

5. [일반 JSON 주문](../examples/shop/src/routes/checkout.rs)은 `retry_atomic(TransactionRetry::max_retries(2), async move || { ... })` 안에서 처리한다. [서버가 보고한 교착·직렬화 실패와 전체 롤백](DATABASES.md#행-잠금과-재시도)을 확인하면 거래를 처음부터 다시 계산한다. 첨부 주문의 임시 파일은 재사용하지 않는다.

Shop의 주문 키와 Supply의 전표 번호는 앱마다 다른 응답을 만든다. Shop은 저장해 둔 영수증을 다시 반환한다. [Supply 처리기](../examples/supply/src/inventory/movements.rs)는 `WriteView::get_or_create`로 상품과 전표 번호를 함께 식별한다. 이미 반영한 번호는 충돌로 돌려주며 수량을 바꾸지 않는다. 수량에 변화가 없는 새 전표는 검증에서 실패하고 전표 기록도 롤백된다. 이 처리기는 등록된 저장 전용 모델에만 직접 생성 권한을 가지며 상품 자체는 기존 쓰기 권한과 감사 절차를 거친다.

[실제 요청과 재시작](../examples/shop/tests/commerce/checkout.rs) · [경합](../examples/shop/tests/commerce/concurrency.rs) · [조직 간 격리](../examples/shop/tests/commerce/isolation.rs)

### 현지 날짜와 승인 월로 조회하기

두 경로는 IANA 시간대 이름을 `time_zone`으로 받는다. 조회자가 선택한 기간을 UTC 시작 이상·끝 미만의 조건으로 만들어 기존 권한 범위에 더한다. [기간 조건과 추출](MODELS.md#현지-날짜와-경과-시간)

| 요청 | 응답과 범위 |
| --- | --- |
| `GET /api/performances/day/?day=2024-11-03&time_zone=America%2FNew_York` | [Agenda](../examples/agenda/README.md#현지-날짜로-공연-찾기)는 공연 시작 시각이 해당 현지 날짜에 속하는 항목을 시각순으로 표시한다. 시작 미정과 다음 날 자정은 제외한다. 현재 독자의 리소스 정책과 페이지 크기를 지킨다. |
| `GET /api/organizations/{org}/approvals/monthly-sales/?month=2024-03&time_zone=America%2FNew_York` | [Shop](../examples/shop/README.md#승인-시각-기준-월별-매출)은 해당 조직의 승인 담당자에게 승인 월별 매출을 통화별로 나누어 돌려준다. 주문 생성 시각으로 추정하지 않는다. 같은 스냅샷에서 승인 시각을 모르는 과거 주문 수도 별도로 읽는다. |

Shop의 `items`에는 `currency`, `orders`, `total_minor`가 있다. 합계는 통화별 최소 단위를 유지하고 건수와 금액은 JSON 문자열이다. `undated_orders`는 조회 월과 무관한 **조직 전체의 시각 미상 승인 건수**다. 이 건들은 어떤 달의 합계에도 들어가지 않는다. [시차·권한·큰 금액 검사](../examples/shop/tests/commerce/approval/monthly_sales.rs)

### 통화별로 상위 구매자 조회하기

[Shop 승인 보고서](../examples/shop/src/approval.rs)의 `GET /api/organizations/{org}/approvals/top-buyers/`는 선택한 조직의 활성 승인 담당자만 호출할 수 있다. [경로](../examples/shop/src/routes/approvals.rs)가 읽기 스냅샷을 시작한다. 같은 스냅샷에서 `Reviewer::check`가 회원과 조직을 결정한 뒤 집계한다.

```rust
let approved = approved_orders(&mut cmd, org).await?;
let total = Purchase::TOTAL_MINOR.sum().named("total");
let groups = approved
    .group_by(|p| (p.currency, p.buyer))
    .annotate(|p| (p.id.count(), total))
    .order_by_expr(total.desc())
    .top_per(|p| p.currency, 10);
let rows = cmd.run(groups.all()).await?;
```

예를 들어 원화로 5,000원짜리 주문 두 건을 승인했다면 응답의 해당 구매자 항목은 다음과 같다.

```json
{"currency":"KRW","buyer_id":"17","orders":"2","total_minor":"10000"}
```

응답의 `items`는 통화별로 최대 열 건이다. 같은 금액의 주문도 각각 한 번 더한다. 대기 주문은 순위에서 제외하며 동점은 구매자 키가 작은 순서로 정한다. 회원의 다른 조직 거래와 구매자 이름·영수증·첨부는 포함하지 않는다. 조회자와 구매자의 기존 개별 주문 권한은 유지한다. [데이터베이스가 반환한 행 수](LOAD.md#p21-통화별-상위-구매자) · [다중 그룹과 조건부 집계](MODELS.md#조건부-집계와-상위-그룹)

### 중간 모델로 관계 집합 바꾸기

[Shop의 상품과 태그](../examples/shop/src/catalog.rs)는 `ProductTag`에 조직·상품·태그 조합의 고유 제약을 선언한다. 다음은 업무 권한과 조직을 확인한 쓰기 명령에서 현재 상품의 태그를 교체하는 예다.

```rust
let mut tags = Product::TAGS.edit(&mut cmd, product_id)?;
let changes = tags.replace(&selected_tag_ids).await?;
cmd.commit().await?;
```

- [`Product::TAGS`](../examples/shop/src/models.rs)는 `ManyToMany<Product, ProductTag, Tag>`로 두 참조를 지정한다. 상품 카드의 `#[from_query(many = Tag, through = Product::TAGS)]`도 같은 선언을 쓴다. 양쪽 조회에 추가 조건이 있으면 `Product::TAGS.edit_filtered(&mut cmd, &products, product_id, &tags)`를 사용한다. 기존 `cmd.through(…)`도 같은 검사를 수행한다.
- `add(&ids)`는 빠진 관계를 추가하고 `remove(&ids)`는 지정한 관계만 해제한다. `replace(&ids)`는 전달한 집합과의 차이만 적용한다. 빈 집합으로 교체하면 모두 해제한다. 같은 키의 중복은 한 번으로 센다. 유지한 관계의 행 ID는 보존하며 `changes.added`와 `changes.removed`는 실제 변경 건수다.
- 세 모델 모두 직접 접근 가능한 저장 모델이어야 한다. 조직의 선택·회원 자격과 앱의 권한 검사는 호출자가 맡는다. 부모와 대상 쿼리에 업무 조건을 넣을 수 있다. 부모를 잠그고 요청한 대상 키를 묶어서 확인한다. 대상이 사라졌거나 범위 밖이면 `Error::NotFound`다. 교체할 때는 이미 연결된 대상도 확인하므로 제한된 조회가 보이지 않는 관계를 지우지 않는다.
- 중간 모델에는 기본 키와 선택한 조직 범위 외에 필수 참조 두 개만 두고 두 참조와 조직을 포함하는 고유 키를 선언한다. 같은 모델 사이의 방향 있는 관계도 두 참조로 구분한다. 수량·역할 등 추가 데이터가 있거나 필수 감사·첨부 처리가 필요한 중간 모델은 해당 업무 명령으로 다룬다.
- [변경 연산](../crates/nuages/src/data/transaction/through.rs)이 시작된 뒤 실패하거나 취소되면 부분 변경을 커밋할 수 없다. 전체를 롤백하거나 복구 가능한 오류를 예상하면 미리 `savepoint`를 사용한다. [UUID 자기 참조와 충돌 복구](../crates/nuages/tests/storage/through.rs) · [타 조직 키 거부](../examples/shop/tests/commerce/isolation.rs)

### 예약에 파일과 확정 메일 연결하기

[Agenda](../examples/agenda/README.md#첨부와-확정-메일)에서 `delivery`를 켜면 같은 예약에 안내문과 직원용 기록을 붙인다. `smtp`를 켜면 SMTP도 선택할 수 있다. 로컬 테스트에서는 다음과 같이 앱을 초기화한다.

```rust
use nuages::mail::Mailer;

let inbox = Mailer::local();
let definition = agenda::app_with_mailer(inbox.clone());
```

[앱 등록 코드](../examples/agenda/src/delivery.rs)에서 허용할 파일과 작업 시점을 정한다. `Attachment::new`는 항목별 개수·파일당 바이트 수·읽기 조건을 정한다. `.enqueue(CONFIRM, CONFIRMATION)`은 확정이 커밋될 때 발송할 작업을 등록한다. 예제는 예약을 확정한 편집자의 현재 인증 주소로 안내문을 보낸다. `inbox.take()`로 꺼내는 [전달 검사](../examples/agenda/tests/delivery.rs)에서 실제 수신자와 첨부 원문을 확인한다.

| 필요한 동작 | 앱에서 선택할 API |
| --- | --- |
| 일반 문서와 이미지 | `nuages/files`로 [여러 첨부](FILES.md#p13-파일과-외부-저장소), `nuages/s3`로 S3 호환 저장소를 선택한다. 기존 대표 이미지 처리는 `nuages/images`다. |
| 업무 후속 처리 | [리소스와 명령의 작업](TASKS.md)에는 업무와 같은 커밋을 사용한다. 독립 배치에는 `app.tasks().enqueue(...)`와 `enqueue_at(...)`을, 매일 반복할 때는 `app.schedule(...)`을 쓴다. |
| 계정 링크 전달 | `Accounts::mailer`에 [메일 전송기](MAIL.md)를 연결한다. `nuages/smtp`는 선택 사항이다. |
| 허용된 보고서 재사용 | `nuages/cache`의 [`cmd.cached`](CACHE.md)와 `cmd.invalidate_cache`를 사용한다. 공유 저장소에는 메모리나 `nuages/redis`를 선택한다. |
| 언어와 별도 화면 | `nuages/i18n`으로 [표시 언어](WEB.md#p13-현지화와-클라이언트)를 추가한다. [React 클라이언트](../examples/react/README.md)는 Board의 `describe` 결과로 생성한다. |

## 8. 상세 템플릿

[도서 모델과 상세 화면을 추가하는 예제](../examples/books/README.md)는 생성된 프로젝트에서 두 파일과 등록 코드만 추가한다. 현재 행은 [`record`와 화면 조작 정보](MODELS.md#데이터와-화면-조작을-구분하는-템플릿)로 전달된다. 선택된 관계는 `record.owner.username`처럼 읽는다. 권한으로 감춰진 필드와 편집 URL은 템플릿에서 없을 수 있다. 상세 JSON은 모델 필드를 최상위에 둔다.

HTML을 켠 앱에서 `posts.detail_template("article.html")`을 선택하고 `app.template("article.html", include_str!("article.html"))`로 내용을 등록한다. 아래는 [기본 화면](../crates/nuages/src/ui/detail.html)을 줄인 예다.

```html
<article>
  <h1>{{ record.title }}</h1>
  {% if record.author is defined and record.author %}
    <p>{{ record.author.username }}</p>
  {% endif %}
  <div>{{ record.content }}</div>
  {% if record.review_note is defined and record.review_note %}
    <aside>{{ record.review_note }}</aside>
  {% endif %}
  {% if links.edit %}
    <a href="{{ links.edit|local_url }}">수정</a>
  {% endif %}
</article>
```

필드 정책을 통과한 데이터만 렌더러에 전달한다. HTML은 기본 이스케이프가 적용된다. 템플릿에서 버튼을 숨겨도 실제 요청 권한은 서버에서 확인한다. 사용자 정의 JSON 뷰와 React에는 같은 원칙을 적용한다.

## 9. 실제 사용자 흐름을 확인하는 코드

`nuages new`로 생성한 Board에는 테스트 런타임과 `tests/ownership.rs`가 들어 있다. `cargo test --test ownership`으로 기존 예제를 실행한다. 아래 코드를 추가로 확인하려면 `tests/reader.rs`에 저장하고 `cargo test --test reader`를 실행한다. `nuages help testing`에는 공개 목록의 SQL 횟수를 세는 예시도 있다.

```rust
#[cfg(feature = "sqlite")]
#[tokio::test]
async fn reader() -> nuages::Result<()> {
    let app = board_app::app().test().await?;
    let mut guest = app.client();
    let mut reader = app.user("reader").await?;
    let page = guest.get("/api/articles/").await?.expect_status(200).json()?;
    assert_eq!(page["items"].as_array().unwrap().len(), 0);
    guest.get("/api/mine/").await?.expect_status(401);
    reader.get("/api/mine/").await?.expect_status(200);
    app.close().await
}
```

앱 관리 코드에서 `app.audit("board.articles", id).await?`로 작업·행위자·변경한 필드 이름·버전·요청 ID를 확인할 수 있다. 필드 값은 저장하지 않는다. 직접 HTTP에 노출할 때는 앱이 감사 조회 권한을 확인해야 한다.

`app.client()`는 호출마다 독립된 쿠키를 보관한다. `post_form`, `post_json`과 `patch_json`은 세션에서 CSRF 토큰을 얻고, `raw`는 출처와 토큰을 직접 지정할 때 쓴다. 리다이렉트는 자동으로 따라가지 않는다. 이 클라이언트는 실제 앱 라우터와 앱이 선택한 DB를 사용하며 별도 포트를 열지 않는다. 위 코드는 임시 디렉터리에 SQLite DB를 만든다.

- [가입, 폼 작성, 관리자 승인과 공개 조회](../examples/board/tests/flows/html.rs)
- [금지 필드, 동시 수정, 감사 실패와 재시작](../examples/board/tests/flows/policy.rs)
- [계정 교체와 복구](../examples/board/tests/flows/accounts.rs) · [이미지 교체와 삭제](../examples/board/tests/flows/covers.rs)
- [API 전용 모드와 OpenAPI](../examples/board/tests/flows/contract.rs) · [다른 크레이트의 모델·정책·템플릿](../examples/board/tests/flows/reuse.rs)

### 테스트 계정과 브라우저 준비

`sqlite` 기능이 켜진 앱에서 `App::test().await?`를 호출하면 [TestApp](../crates/nuages/src/app/testing.rs)이 새 임시 프로젝트에 현재 선언으로 이력 파일을 만들고 SQLite에 적용한다. 앱에 지정한 기존 DB나 CLI의 `DATABASE_URL`을 열지 않는다. 일반 시작 검사와 계정 ID 설정을 거치며 [테스트 클라이언트](../crates/nuages/src/client.rs)는 서버 포트를 열지 않고 실제 라우터를 호출한다.

- `app.user(name)`은 새 계정을 만든 후 실제 로그인한 클라이언트를 반환한다. `app.staff::<M>(name, grants)`는 아래의 직원 권한 부여와 로그인을 한 번에 처리한다. ID가 필요하거나 같은 사용자로 여러 번 로그인하려면 `test_user` 또는 `test_staff`를 사용한다. [Board의 두 세션](../examples/board/tests/flows/policy.rs)
- 이미지와 로컬 파일은 임시 프로젝트에 저장하며 메모리 캐시는 빈 상태에서 시작한다. 계정 메일은 `Accounts::local_mailbox()`나 `Mailer::local()`로 받는다. 직접 넘긴 `Mailer::local()`의 복제본은 하나의 받은편지함을 공유한다. 디렉터리·외부 계정 메일, 소셜 로그인 제공자, S3와 Redis가 설정되면 시작을 거부한다. 앱 코드가 직접 호출하는 외부 서비스는 따로 격리한다.
- 테스트에서 직접 연 `database_path()`의 SQLite 연결과 트랜잭션을 마친 뒤 `app.close().await?`로 앱을 종료하고 임시 디렉터리 삭제 결과를 확인한다. 선언을 바꾸지 않는 재시작은 `app.restart().await?`로 처리한다. 이전 버전에서 업그레이드하는 검사는 별도 디렉터리에서 `Project`를 직접 구성한다. [DB 격리와 계정 권한 검사](../crates/nuages/tests/storage/login/test_app.rs)

일반 `Application`에도 계정을 만드는 도구가 있다. 실제로 DB를 변경하므로 격리한 테스트 DB에서만 사용한다. Board의 게시 권한을 로그인 전에 부여하려면 다음처럼 쓴다.

```rust
let editor = app.test_user("editor").await?;
app.auth()?.provision_staff(editor.id(), "editors", "board.publish").await?;
let mut client = editor.login().await?;
let response = client.get("/admin/articles/").await?.expect_status(200);
```

`test_user`는 실제 사용자 이름 계정을 만들며 기존 사용자를 덮어쓰거나 권한을 자동으로 부여하지 않는다. `id()`는 테스트 설정용 로컬 번호, `public_id()`는 앱의 정수 또는 UUID 키다. `login()`은 매번 새 클라이언트에서 일반 세션과 CSRF를 거쳐 로그인한다. 비밀번호를 반환하거나 인증 검사를 건너뛰지 않는다. 이미 확인된 주소가 있으면 [이메일 계정 준비](#이메일-계정과-복구-메일-테스트)를 쓴다. 실제 주소 확인과 다중 인증, 정확한 거부 사유를 확인할 때는 전용 절차와 `app.client()`를 사용한다. [Agenda의 사용자 흐름](../examples/agenda/tests/agenda.rs)

### 이메일 계정과 복구 메일 테스트

[Board의 복구와 작업 처리 검사](../examples/board/tests/flows/policy.rs)에서는 임시 DB의 계정으로 글을 작성하고 앱을 재시작한 뒤, 이전에 받은 복구 메일로 비밀번호를 바꾸고 같은 글을 다시 읽는다.

```rust
use nuages::prelude::*;

let app = board_app::app()
    .accounts(Accounts::email().local_mailbox().reset_url("/reset/"))
    .test().await?;
let address = "reader@example.test";
let reader = app.test_verified_user("reader", address).await?;
let mut client = reader.login().await?;
client.post_json("/api/auth/password/reset/", serde_json::json!({"email":address}))
    .await?.expect_status(204);
let mail = app.take_account_mail()?;
assert_eq!(mail.len(), 1);
assert!(mail[0].to == address && !mail[0].is_verification());
drop(client);

let app = app.restart().await?;
assert!(app.take_account_mail()?.is_empty());
let password = UuidKey::<()>::new_v4()?.to_string();
app.client().post_json("/api/auth/password/confirm/", serde_json::json!({
    "token": mail[0].token, "password":password, "password_confirm":password,
})).await?.expect_status(204);
app.close().await?;
```

- `test_verified_user`는 [격리된 테스트 앱](../crates/nuages/src/client/users.rs)에서만 제공한다. 새 계정과 이미 확인한 주소를 한 번에 저장하므로 주소가 중복되면 새 사용자도 남지 않는다. 로그인에는 앱이 선택한 사용자명 또는 이메일을 쓴다. 주소 소유 여부를 확인하는 절차 자체를 검사하려면 일반 가입 요청을 보낸다.
- `take_account_mail()`은 해당 앱의 개발용 메일함에 쌓인 계정 메일을 발송 순서대로 꺼낸다. 메일 발송이 꺼져 있거나 `Accounts::local_mailbox()`를 사용하지 않으면 오류다. 별도로 만든 `Mailer::local()`은 해당 전송기의 `take()`로 확인한다. 본문과 토큰을 기록하지 않는다.
- `restart()`는 이전 앱을 닫고 같은 임시 DB·파일·선언으로 다시 시작한다. 새 이력을 만들거나 적용하지 않는다. 기존 트랜잭션과 외부 연결은 먼저 닫고 새 클라이언트를 만든다. 프로세스 메모리에만 있던 계정 메일은 재시작 전에 꺼낸다.
- `app.run_ready_tasks(3).await?`는 현재 실행할 수 있는 작업을 최대 세 번 처리한다. 스케줄러를 돌리거나 다음 재시도를 기다리지 않는다. 만료된 작업 회수와 실패도 처리 수에 포함된다. `app.tasks().get(&receipt).await?.state`와 `app.tasks().backlog().await?`로 전달 여부와 남은 작업을 따로 확인한다. 앱의 실제 작업 코드를 실행하므로 외부 전송기는 테스트용으로 교체한다.

### 직원별 권한과 거절된 변경 확인

이미 시작한 격리 앱에서 `test_staff::<M>(username, grants)`는 새 계정, 직원 자격, 한 모델의 직접 권한과 관련 감사 기록을 함께 저장한다. 앱에 등록한 기본 `Policy`의 `STAFF_PERMISSIONS`가 활성화된 모델에 사용한다. 비어 있지 않은 권한 목록은 `Permission::View`를 포함해야 한다. 빈 목록은 직원 자격만 부여한다.

예를 들어 [Supply](../examples/supply/tests/restock.rs)와 [Board](../examples/board/tests/flows/discussion.rs)가 설치한 공지 모듈에서 등록 담당자와 조회 담당자는 별도 브라우저로 로그인한다. 조회 담당자에게 수정을 거부한 뒤 작성자 화면과 감사 기록을 다시 읽는다.

```rust
use desk_kit::{NOTICES, Notice};
use nuages::{data::assert_queries, prelude::*};
use serde_json::json;

let writer = app.test_staff::<Notice>("writer", &[Permission::View, Permission::Add]).await?;
let reader = app.test_staff::<Notice>("reader", &[Permission::View]).await?;
let mut desk = writer.login().await?;
let mut viewer = reader.login().await?;
let saved = desk.post_json("/api/notices/", json!({
    "title":"Open", "body":"Today", "published":true,
})).await?.expect_status(201).json()?;
let id: Key<Notice> = saved["id"].as_str().unwrap().parse()?;
let url = format!("/api/notices/{id}/");
viewer.patch_json(&url, json!({"version":1, "body":"Changed"}))
    .await?.expect_status(403);
assert_eq!(desk.get(&url).await?.json()?, saved);
assert_eq!(app.audit(NOTICES, id.get()).await?.len(), 1);

// 계정과 권한을 다시 읽는 비용은 아래의 SQL 횟수에서 제외한다.
let mut report = reader.snapshot().await?;
let mut notices = report.resource::<Notice>(NOTICES)?
    .filter_expr(Notice::PUBLISHED & Notice::ID.eq(id));
assert_eq!(assert_queries(1, notices.count()).await?, 1);
report.commit().await?;
```

계정을 등록한 앱에서 `TestUser::snapshot()`은 생성한 계정의 공개 키와 모델을 사용해 `Application::snapshot_for`를 호출한다. [정수·UUID 계정](../crates/nuages/tests/storage/login/test_app.rs) 모두 새 보고서를 열 때마다 활성 상태와 부여된 권한을 확인한다. 권한 회수 후에는 새 보고서로 결과를 대조한다.

기존 이름으로 생성하면 실패하고 기존 사용자의 직원 여부를 바꾸지 않는다. 권한 저장 중 오류로 롤백하면 새 계정과 부분 권한을 남기지 않는다. 다른 모델의 직접 권한은 `Auth::set_model_permissions`로 설정하고 조직 소속과 앱별 그룹은 직접 준비한다. 앱이 직원 자격 자체에 부여한 권한도 그대로 적용된다. 이미 만든 프로젝트와 DB 설정을 그대로 사용하므로 실서비스나 개발 데이터가 든 DB에는 이 설정을 실행하지 않는다. [실패와 복구 검사](../crates/nuages/tests/storage/admin/staff.rs)

`assert_queries(n, work).await`는 [`measure_queries`](../crates/nuages/src/data/measurement.rs)와 같은 범위에서 프레임워크가 실행을 요청한 SQL 문장 수를 검사한다. 실패한 문장과 재시도도 센다. 횟수가 맞으면 원래 반환값 또는 오류를 그대로 전달하고, 다르면 호출자의 파일명과 줄 번호, 숫자 통계를 포함한 단언 오류를 낸다. SQL 본문·인자·반환 행을 수집하지 않는다.

전체 HTTP 요청에는 인증이나 세션 갱신이 추가될 수 있다. 위와 같이 조건이 분명한 조회만 감싸고, 전달 행 수가 필요하면 `measure_queries`를 쓴다. 따로 시작한 작업과 드라이버의 트랜잭션 제어는 집계 범위 밖이다. [두 앱이 함께 쓰는 공지 테스트](../examples/desk-kit/tests/support/receipts.rs) · [실패한 쓰기와 중첩 집계](../crates/nuages/tests/storage/resource_reads/measurement.rs)

## 10. 확장 순서

| 필요한 작업 | 시작할 API | 확장할 때 |
| --- | --- | --- |
| 모델 CRUD | `Model`, `Policy`와 `Resource` | [생성·수정 중 필요한 뷰만 교체](#p10-자동-처리를-교체하는-경계) |
| 사용자 정의 입력 | `Schema`와 `FieldOptions` | [추가 입력과 독립 폼](MODELS.md#p10-스키마-확장) |
| 관계 조회 | [관계 묶음 조회와 집계](MODELS.md#p9-복합-조회와-집계) | [중첩 읽기와 공개 필드 선택](MODELS.md#발표자를-중첩해서-조회하기) |
| 직접 만든 웹 경로 | [공개·보호 조회](WEB.md#p6-공개-경로와-입력-선언)와 인증된 변경 | [버전·호출 제한과 브라우저 출처](WEB.md#p10-앱별-화면과-api) |
| 인증과 조직 | [계정](SECURITY.md#계정과-식별자)과 [조직별 자동 리소스](SECURITY.md#조직별-자동-리소스) | [작업별 API 토큰](SECURITY.md#독립-클라이언트용-api-토큰)과 [여러 모델의 명령](#7-주문과-재고를-함께-저장할-때) |
| 관리 기능 | 목록·검색·정렬·관계 선택·이력·복수 작업 | [관리 화면](WEB.md#여러-작업과-실패-단위)에서 항목별 처리와 선택 전체 취소를 지정한다. |

계약을 고정하기 전 프레임워크의 공개 진입점만 쓰는 앱에서 해당 기능의 예시를 확인한다. 매크로가 생성한 코드의 문자열이나 보조 타입 개수를 테스트의 기준으로 삼지 않는다.

## 전면 리팩토링에서 검토할 호출

[P66 당시 구현](https://github.com/progresshans/nuages/tree/fb9386c329134f5552d056664216dbf681c9c240)에서 시작한 앱은 기존 조회를 계속 사용할 수 있다. 새로 작성하는 보고서는 실행할 위치와 반환할 타입을 먼저 고른다. [모델과 조회](MODELS.md#모델에서-조회하고-실행하기) · [입력과 실행의 책임](ARCHITECTURE.md#조회-계획에서-응답까지)

| 앱에서 하는 일 | P66에서 쓰던 경로 | 현재 호출과 적용 범위 |
| --- | --- | --- |
| 단건과 사용자 조건 | `Product::get(id)`, `Product::filter(…)`, `#[queryset(Product)]` | 같은 호출을 유지한다. `available()`은 앱에서 정의한 조건이 필요한 곳에서만 사용한다. [조건과 정렬](MODELS.md#자주-쓰는-조회에-이름-붙이기) |
| 고정된 열로 목록 읽기 | 저장 조회의 `select::<T>().page((n, size))`, 리소스의 `select::<T>().page(n)` | 두 경로 모두 `select::<T>().limit(20).all()`을 지원한다. 리소스는 허용된 로컬 열과 등록된 페이지 크기 이내의 명시적 상한이 필요하다. [목록·커서](MODELS.md#이름-있는-조회-결과와-관계) |
| 권한이 있는 비용표 | [Orchard 0.6](../dev/orchard/v0.6/orchard/src/tickets/costs.rs)의 `COSTS.read(&mut snapshot)`과 명시적 종료 | [Orchard 0.7](../dev/orchard/v0.7/orchard/src/tickets/costs.rs)은 `ctx.read_with(…)`에서 받은 명령으로 같은 관리 전용 리소스를 조회한다. |
| 다대다 관계 변경 | `cmd.through(…)`에 양쪽 조회와 두 참조를 전달 | [Shop](../examples/shop/src/catalog.rs)은 `Product::TAGS`를 카드와 `.edit(&mut cmd, id)?.add(&tags)`에 공유한다. 별도 업무 값이나 필수 감사가 있는 연결은 [직접 명령](MODELS.md#같은-다대다-관계-읽고-변경하기)에서 바꾼다. |
| 집계 후 조건과 정렬 | `tx.grouped(groups, measures)` | `group_by_expr(keys).annotate_expr(measures).having(condition).order_by_expr(order)` 뒤에 `all()` 또는 `page(…)`를 쓴다. [관리 화면과 저장 조회](MODELS.md#조건부-집계와-상위-그룹)에 같은 그룹 연산을 적용한다. |
| 관계 편집 | 키 입력과 중첩 응답에는 `nested`, 선택기에는 `relation` | [Books](../examples/books/src/book.rs)는 `nested_with_picker`로 하나의 출판사 조회를 중첩 응답과 검색·선택에 공유한다. |
| 앱의 비밀번호 설정 | `Accounts::username()`으로 시작하고 저장 방식은 고정 | 기본 Argon2id는 7 MiB·5회다. `password_profile`로 다른 방식을 선택한다. [실패 제한과 계산 용량](SECURITY.md#로그인-실패와-서버-과부하)은 따로 설정한다. 기존 계정에는 [전환 순서](SECURITY.md#비밀번호-저장-정책-전환)를 적용한다. |

고정된 열을 읽는 선언, 응답에서 보여 줄 필드, 입력으로 수정할 수 있는 필드를 구분한다. 모델에 없는 `password_confirm`, 응답의 중첩 작성자, 등록 전용 필드는 각 용도에서만 정한다. 일반적인 CRUD에는 별도의 Form과 DTO를 모두 작성하도록 요구하지 않는다.
