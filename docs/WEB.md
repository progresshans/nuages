# Nuages의 HTTP·뷰·관리자·클라이언트

## 독립 관리자

일반 모델은 [앱별 admin.rs](ADMIN.md)에서 `admin.register::<Product>();`로 직원 CRUD를 설치한다. 계정을 설정한 앱에 `app.admin(admin::register)`를 연결한다. 공용 목차와 직원별 권한 화면도 필요하면 `app.admin_site("/admin/")`를 추가한다. 등록만으로 직원 자격이나 권한, 공개 API를 부여하지 않는다.

| 필요한 동작 | 등록 방식 |
|---|---|
| 기본 직원 CRUD와 변경 이력, 목록 열·검색·필터·정렬, 입력 설정, 관계 이름 표시, 목록 편집, 조회 화면·내려받기 | `admin.register::<Product>()`에서 필요한 옵션을 연결한다. [Books 저자 교정](../examples/books/src/admin.rs) · [Agenda 입장 내역](../examples/agenda/src/talks.rs) |
| 참조 선택과 부모 폼에서 하위 행 추가·수정 | [검색 선택기와 인라인](ADMIN.md#검색해서-참조를-고르고-하위-행-편집하기)을 사용한다. |
| 기존 접근 정책·감사·조직 범위를 공유하는 목록·편집기 | [같은 리소스 핸들](ADMIN.md#기존-리소스의-권한으로-관리하기)을 `admin.resource(BOOKS)`로 등록한다. |
| 선택한 행에 함수 한 번 실행, 확인과 추가 입력, 선택 내보내기 | [관리자 액션](ADMIN.md#선택한-행에-일반-함수-실행하기)을 등록한다. |
| 관계 선택기, 계산 열, 인라인 편집, 승인·일괄 처리나 업무 서비스 호출 | `Resource`에 `Admin`과 업무 정책을 연결한다. 기존 `App::mount`로 보호한 모델도 이 방식을 사용한다. [Agenda 발표 심사](../examples/agenda/src/presentations.rs) |

독립 편집기는 조회 권한에 필요한 추가·수정·삭제 권한을 조합한다. [직원별 권한 화면](SECURITY.md#직원별-권한을-지정하는-방법)에서 개인 권한을 바꿀 수 있다. 그룹 권한과 소속은 `Auth::set_permission`과 `Auth::set_membership`으로 관리한다. 편집기의 `.group(...)`은 메뉴 제목만 지정한다.

독립 편집기의 추가·수정·삭제와 목록 편집은 이력을 같은 트랜잭션에 기록한다. 조회는 기록하지 않는다. 서비스와 API의 이력은 등록별로 선택하며 필수 감사 모델의 보호는 유지한다. 독립 편집기를 기존 보호 등록에 겹쳐 설치할 수 없다. [기존 앱 이전](UPGRADING.md#모델과-직원-화면을-분리할-때)

Nuages 앱은 한 리소스에 `pages`, `api`, `admin`을 선택해 등록한다. 예를 들어 게시판을 HTML로 시작하고 JSON API와 관리 화면을 추가해도 필드 타입과 게시 승인 규칙은 그대로 쓴다. 직접 작성한 `/api/mine/`도 같은 리소스에서 허용된 글만 조회한다. 렌더러는 이미 허용된 결과를 각 형식으로 표현한다. [작업에 맞는 선언 고르기](API.md#작업에-맞는-선언-고르기) · [인증·권한](SECURITY.md)

## 1. 등록과 역방향 URL

경로 등록에는 안정적인 이름, 메서드, 경로 패턴, 인자 타입, 입력 위치와 형식, 응답 표현, 인증·CSRF 정책, 핸들러와 문서 정보가 포함된다. 한 번 등록한 정보에서 실행 라우터, 역방향 URL, 폼 제출 주소와 OpenAPI를 만든다.

프레임워크가 등록을 끝낸 뒤 Axum 라우터와 미들웨어를 구성한다. 정책 적용 뒤에 경로를 덧붙여 일부만 다른 규칙으로 실행되지 않게 한다. 라우트가 어느 리소스·작업에 속하는지 기록한다. 직접 만든 뷰는 필요한 리소스를 명시적으로 선택한다. [라우터 적용 순서](https://docs.rs/axum/latest/axum/struct.Router.html#method.layer)

- 중복 이름과 메서드·패턴 충돌은 [라우트 등록](../crates/nuages/src/web/routes.rs)에서 거부한다. 기존 작업을 덮어쓰지 않는다.
- 정적 경로가 동적 경로보다 우선한다. 동적 인자는 `{id}`처럼 한 세그먼트 전체를 차지한다. 같은 패턴의 인자 이름만 바꿔 등록하면 충돌로 처리한다.
- 전송 형식은 등록 정보로 정한다. `/api/` 여부, 쿼리 문자열, 확장자로 판단하지 않는다. `/v1/posts/`로 이동해도 같은 요청이 HTML 입력으로 오인되지 않아야 한다.
- `Context::url_for`는 등록한 이름과 인자로 URL을 만든다. 이름이 없거나 인자가 부족하면 진단한다. 기본 템플릿에는 허용된 작업의 주소만 전달한다. 별도 하위 경로 배포는 후속 범위다.
- 끝 슬래시까지 등록한 경로와 일치해야 한다. 예를 들어 Board에서 `/api/articles/`는 목록이고 `/api/articles`는 404다.

### 리소스 이름에서 기본 주소 만들기

같은 주소 조각을 여러 번 적을 필요가 없다. [Books의 도서 등록](../examples/books/src/book.rs)은 리소스 이름 `library.books`에서 주소를 만든다. HTML, JSON과 관리자 화면은 각각 필요한 것만 선택한다.

```rust
let books = Resource::<Book>::new()
    .name("library.books")
    .default_api()
    .default_pages()
    .default_admin();

let app = App::new("Library")
    .accounts(Accounts::username())
    .mount(books);
```

| 선택한 기능 | 생성되는 목록 주소 | 별도 주소를 쓸 때 |
| --- | --- | --- |
| `default_api()` | `/api/books/` | `api("/v2/catalog/")` |
| `default_pages()` | `/books/` | `pages("/catalog/")` |
| `default_admin()` | `/admin/books/` | `admin(Admin::at("/staff/catalog/"))` |

- 기본 주소에서 열이나 제목만 바꾸려면 `default_admin()` 대신 `admin(Admin::default().label("도서").column(Book::TITLE))`를 쓴다. 각 기능의 **마지막 호출이 그 설정 전체를 교체**한다. `admin_site("/staff/")`가 있으면 기본 관리자 경로는 `/staff/books/`다. `Admin::at`과 편집기의 `.at(...)`으로 지정한 주소는 유지한다.
- 마운트할 때 마지막으로 지정한 리소스 이름의 끝 조각을 그대로 쓴다. 주소 선택 뒤에 `name`을 호출해도 결과가 같다. 이름을 생략하면 모델 이름을 사용한다. `library.Book`이라면 `/api/Book/`이 된다. 대소문자와 복수형을 자동 변환하지 않는다.
- 이름의 각 조각은 영문자, 숫자, `_`, `-`로 구성하고 점으로 구분한다. `library.books`와 `archive.books`는 경로 이름은 다르지만 기본 API 주소가 같다. 충돌하면 `nuages check`에서 두 선언을 확인한 뒤 한쪽에 별도 주소를 지정한다. 조직 경로에는 `{org}`가 필요하다. 관리자는 동일한 조직의 `admin_site_for::<Office>("/offices/{org}/staff/")`도 상속한다.
- [명시적 주소와 같은 검사](../crates/nuages/tests/storage/routes/defaults.rs)를 거친다. 관리자 인증·권한과 행·필드 정책은 그대로 유지된다. `api_only()`에서는 기본 HTML과 관리자 화면도 제외된다.

### 리소스의 이름 공간과 API 버전

`Resource::name`에서 마지막 점 앞의 이름은 생성 경로의 이름 공간이다. 아래 두 목록은 같은 모델과 접근 정책을 사용하고 공개 경로와 응답을 별도로 설정할 수 있다. 다른 모델을 각각 `catalog.items`, `purchasing.items`로 등록해도 같은 규칙이 적용된다.

```rust
let site = App::new("Catalog")
    .mount(Resource::<Item>::new().name("catalog.v1.items").read_only().api("/v1/items/"))
    .mount(Resource::<Item>::new().name("catalog.v2.items").read_only().api("/v2/items/"));
```

- `ctx.url_for("catalog.v1.items_list", &[])?`는 `/v1/items/`를 만든다. 상세는 `catalog.v1.items_detail`에 `id`를 넘긴다. 같은 리소스에 HTML·관리자를 등록하면 목록 이름은 `catalog.v1.page_items_list`와 `catalog.v1.admin_items_list`다. 직접 지정한 서비스 이름에는 이름 공간이 자동으로 붙지 않는다.
- 같은 작업의 짧은 이름이 유일하면 역방향 URL에 전체 이름과 짧은 이름을 모두 쓸 수 있다. 예를 들어 Board의 `board.articles_list`는 `articles_list`와 같은 경로다. 위 두 버전처럼 이름이 겹치면 짧은 별칭 `items_list`는 사라진다. 이름 공간을 생략한 리소스나 명시한 서비스가 같은 이름을 차지하면 두 경로를 알려 주고 등록을 중단한다. [이름과 경로 검사](../crates/nuages/tests/storage/routes.rs)
- `Context::route_name()`과 미들웨어의 `RequestInfo::route_name()`은 첫 등록부터 `catalog.v1.items_list` 같은 전체 이름을 사용한다. 같은 모델의 v2를 추가하거나 등록 순서를 바꿔도 v1의 이름을 유지한다. 직접 등록한 서비스는 지정한 이름을 그대로 쓴다.
- OpenAPI의 [공개 작업 ID](API.md#공개-작업-id)는 기본적으로 전체 이름과 같다. `operation_prefix`나 `operation_id`로 기존 클라이언트의 식별자를 고정해도 경로 이름은 바뀌지 않는다. 예를 들어 [Board](../examples/board/tests/flows/contract.rs)의 첫 목록은 `board.articles_list`로 찾고 SDK는 `articles_list`로 연결한다.
- CORS와 프로필 경로 설정은 역방향 링크와 같은 이름표를 사용한다. 유일한 짧은 별칭도 받아들이지만, 겹치는 별칭으로 특정 경로를 선택하면 앱 구성이 실패한다. 기존 앱의 [전환 예](UPGRADING.md#p43-자동-경로-이름-전환)를 참고한다.
- 한 리소스의 `api`, `pages`, `admin`은 각각 마지막 호출로 해당 설정을 교체한다. 동시에 여러 주소를 제공하려면 위 예처럼 별도 이름과 경로로 마운트한다. 두 리소스의 필드 구성과 조회 조건은 따로 지정하며 모델의 공통 정책은 유지한다.

### 자동 목록의 링크와 필터 이름

```rust
let catalog = Resource::<Item>::new()
    .name("catalog.items")
    .pages("/items/")
    .api("/api/items/")
    .search(Item::TITLE)
    .filter_by_as(Item::PAGE, "has_page")
    .admin(Admin::at("/staff/items/").filter_by_as(Item::PAGE, "printed"));

let url = ctx.url_for_query(
    "catalog.items_list",
    &[],
    &[("q", "소식지"), ("has_page", "true"), ("page", "2")],
)?;
```

`page`가 모델의 불리언 열이어도 입력 필드와 응답 이름은 유지한다. 위 필터의 조회 키는 일반 화면·API에서 `has_page`, 관리자에서 `printed`다. OpenAPI의 `page`는 여전히 페이지 번호이고 `has_page`는 불리언이다. 일반 리소스와 관리자 모두 `filter_by`, `filter_by_as`로 선언한다. 별도의 키를 지정하지 않으면 스키마의 공개 이름을 따른다.

- 목록 조회 키의 중복과 충돌은 HTML·관리자·API 각각에 실제로 쓰이는 설정으로 등록할 때 검사한다. `page`와 `lang`은 공통, `q`는 검색을 켰을 때, `sort`는 정렬 선택을 켰을 때, `result`는 관리자에서 예약된다. 필터 키는 영문자·숫자·밑줄·하이픈으로 구성한다.
- 역방향 링크는 등록된 목록의 페이지·언어·검색·필터·정렬 인자를 요청과 같은 방식으로 검사하고 한 번 인코딩한다. 반복 키나 다른 목록의 전용 필터는 거부한다. 링크를 만들 때 DB를 조회하거나 사용자 권한을 부여하지 않는다. 실제 요청에서 로그인과 접근 가능한 열·행을 다시 확인한다. [목록과 링크의 왕복](../crates/nuages/tests/storage/routes.rs)

### 여러 열에서 검색하고 정렬하기

[Supply 카탈로그](../examples/supply/src/inventory.rs)는 일반 HTML 화면과 JSON 목록이 같은 이름과 품번을 검색한다. 방문자는 상품명 또는 품번으로 정렬할 수 있다. 품번은 앱의 [사용자 정의 필드](MODELS.md#사용자-정의-필드와-조회-조건)라서 문자열 검색에는 `.storage()`로 안쪽 열을 지정한다.

```rust
schema!(ProductCard for Product, fields(id, sku, name), read_only);

let catalog = Resource::<Product>::new()
    .name("catalog.items")
    .read_as::<ProductCard>()
    .pages("/catalog/")
    .api("/api/catalog/")
    .search(Product::NAME)
    .search(Product::SKU.storage())
    .filter_by(Product::SKU)
    .sortable(Product::NAME)
    .sortable(Product::SKU)
    .order_by(|p| (p.name.asc(), p.sku.asc()));
```

- `?q=P-10&sku=P-10`은 이름과 품번 중 한 곳 이상에 `P-10`이 있고 품번이 정확히 `P-10`인 상품을 찾는다. 선택 문자열도 검색할 수 있다. 여러 필터를 보내면 모두 일치해야 한다. 입력값과 빈 값은 [관리 목록과 같은 규칙](#관리-목록의-검색과-정렬)을 따른다.
- 기본 순서는 상품명, 같은 상품명 안에서는 품번 오름차순이다. 요청과 리소스에 순서가 없으면 [모델 정렬](ORDERING.md)을 따르고 모델 기본값도 없으면 기본 키 내림차순이다. 지정한 열이 모두 같고 기본 키를 명시하지 않았을 때는 기본 키 오름차순으로 순서를 고정한다. 고정 정렬에는 해당 사용자에게 공개하는 열을 사용한다.
- `?sort=-sku`는 기본 순서를 품번 내림차순으로 교체한다. 한 요청에서 `sortable`로 허용한 한 열을 선택한다. 필터 전용 별칭과 정렬 이름은 독립적이다. 예를 들어 재고 API에서 `threshold=3&sort=-reorder_at`을 쓴다. 허용하지 않은 이름은 400, 계정에게 숨긴 열을 직접 지정하면 403이다. 행마다 감춘 검색·필터·선택 정렬 값은 [페이지를 정할 때](SECURITY.md#읽기와-쓰기-권한을-따로-제한하기) 제외한다.
- 관리자는 검색·필터·선택 정렬을 각각 상속하거나 교체한다. [OpenAPI](../crates/nuages/src/spec.rs)는 일반 API에서 쓸 수 있는 필터와 빈 값 선택, 정렬 이름을 설명한다. `Route::list`처럼 앱이 직접 만든 목록에서는 계속 앱이 선언한 조회 인자만 받는다.
- `Resource`의 `search`와 `filter_by`·`filter_by_as`는 호출한 순서대로 열을 추가한다. 기본 정렬은 `order_by`로 교체하고 동점 기준은 튜플로 전달한다. 같은 용도로 열을 거듭 지정하거나 기본 키 뒤에 다른 정렬 기준을 붙이면 앱을 등록할 때 오류를 돌려준다. [등록과 세 DB의 목록 검사](../crates/nuages/tests/storage/admin_listing.rs)

### 검색과 무관한 열만 행마다 숨기기

제목만 검색하는 목록에서 게시한 글의 검토 메모를 숨기려면 `Policy`에서 제한할 열에 `hide_if`를 선언할 수 있다.

```rust
const FIELD_MASKS: &'static [FieldMask<Self>] = &[
    Self::REVIEW_NOTE.hide_if(|row, _| row.published),
];
```

함수의 인자는 모델과 `Option<&Actor>`다. 참을 반환하면 그 열을 응답과 해당 행의 수정 입력에서 제외한다. 다른 열이나 사용자별 제한은 바꿀 수 없다. 같은 열에 여러 조건을 두면 하나만 참이어도 숨긴다. 결과를 여러 곳에서 재사용하므로 함수는 외부 상태를 변경하지 않아야 한다. 생성 전에는 대상 행이 없으므로 생성 제한은 `fields`나 `can_create` 등에 지정한다.

검색·필터·요청 정렬의 어떤 열도 숨길 수 없다면 DB가 페이지를 선택하고 응답에 담는 행에만 규칙을 적용한다. 메모도 검색하면 메모가 숨겨진 행에서는 다른 공개 열의 일치를 확인한다. 이 판단을 마친 뒤에만 행을 페이지와 `has_next`에 포함한다. `ROW_ACCESS`를 함께 쓰면 모든 입력 열을 가릴 수 있다고 본다. [입력 판정](../crates/nuages/src/resource/listing.rs) · [전체 규칙과 열별 규칙의 페이지 비교](../crates/nuages/tests/storage/listing.rs)

### 검색 열의 공개 여부를 SQL로 판단하기

[Press의 게시글](../examples/board/tests/flows/reuse.rs)에서는 제목과 검토 메모를 함께 검색한다. 게시 여부처럼 같은 모델의 필수 `bool` 열로 가림을 결정할 수 있다면 다음과 같이 선언한다.

```rust
const FIELD_MASKS: &'static [FieldMask<Self>] = &[
    Self::REVIEW_NOTE.hide_when(Self::PUBLISHED),
];
```

`hide_when`은 참일 때 숨기고 `visible_when`은 참일 때만 허용한다. 계정 제한과 다른 가림 규칙도 모두 적용한다. 두 열의 검색 조건은 `제목 일치 OR (메모 일치 AND 미게시)`다. 게시한 글은 제목으로 찾을 수 있지만 메모 내용으로는 찾을 수 없다. 응답과 기존 행의 수정 입력에도 같은 선언을 쓴다.

정확한 일치 필터와 요청 정렬은 해당 열이 보이는 행만 포함한다. 입력에 추가 Rust 판정이 필요하지 않으면 DB가 페이지와 다음 행, 건수와 존재 여부를 계산한다. [같은 4,800건을 조회하는 검사](../crates/nuages/tests/storage/listing.rs)는 200페이지의 공개 ID와 순서를 비교하고 한 번의 SQL로 20건과 다음 행만 전송하는지 확인한다. DB 내부에서 검사한 행 수와 앱이 받은 행 수는 다르다.

### 게시판의 기본 경로

| 경로 | 메서드 | 성공 동작 |
| --- | --- | --- |
| `/`, `/openapi.json` | GET | 게시글 목록으로 이동, 등록된 API 명세 조회 |
| `/auth/signup/`, `/auth/login/` | GET, POST | 폼 표시와 처리. 성공하면 다음 화면으로 303 |
| `/auth/logout/` | POST | 세션 종료 후 이동 |
| `/auth/password/reset/`, `/auth/password/confirm/` | GET, POST | 복구 기능 선택 시 요청·확인 폼. 변경은 POST에서만 실행 |
| `/articles/`, `/articles/{id}/` | GET | 허용 범위 목록과 상세 |
| `/articles/new/`, `/articles/{id}/edit/` | GET, POST | 폼 표시와 저장 |
| `/articles/{id}/delete/` | POST | 기대 버전 검사 후 삭제 |
| `/admin/articles/` | GET | 관리 목록과 검색 |
| `/admin/articles/add/`, `/admin/articles/{id}/change/` | GET, POST | 관리 폼 |
| `/admin/articles/{id}/publish/` | POST | 승인 명령 후 목록으로 이동 |
| `/admin/articles/publish-selected/` | POST | 일괄 승인 선택 시 항목별 결과를 알리고 303 이동 |
| `/admin/articles/actions/export/`, `/admin/articles/{id}/actions/export/` | POST | 직원에게 보이는 글의 제목과 게시 여부를 JSON으로 내려받기 |
| `/api/session/` | GET | 현재 사용자와 브라우저용 CSRF 정보 |
| `/api/auth/signup/`, `/api/auth/login/`, `/api/auth/logout/` | POST | 가입 201, 로그인 200, 본문 없이 요청한 로그아웃 204 |
| `/api/auth/password/reset/`, `/api/auth/password/confirm/` | POST | 복구 요청·확인 성공 시 204 |
| `/api/articles/` | GET, POST | 목록 200, 새 글 201 |
| `/api/articles/{id}/` | GET, PATCH, DELETE | 상세·부분 수정 200, 삭제 204 |
| `/api/articles/{id}/publish/` | POST | 승인 후 변경된 표현 200 |
| `/api/mine/` | GET | 로그인한 작성자의 글 200 |
| `/api/cards/`, `/api/cards/{id}/` | GET | 게시된 글의 ID·제목·작성자만 조회 |

위 경로는 [기본 Board 등록](../examples/board/src/lib.rs)을 기준으로 한다. HTML, 관리자, 계정 복구는 앱에서 활성화한 경우에만 제공한다. 목록의 기본 정렬은 ID 내림차순이고 `page`는 1부터 시작한다.

- 게시글 목록과 관리 목록은 `q`로 제목의 일부를 검색하고 `published=true`나 `published=false`로 상태를 고른다. 검색은 대소문자를 구분하고 `%`와 `_`도 문자 그대로 찾는다.
- `/api/mine/`과 `/api/cards/`의 목록 입력은 `page`만 허용한다. 공통 언어 선택용 `lang`은 별도로 처리한다. 허용하지 않은 필터나 정렬을 보내면 400을 반환한다.
- `board.cards`는 작성자와 직원에게도 공개 글만 보여 준다. `schema`로 선택한 열만 응답에 담고 쓰기 경로를 등록하지 않는다.

대표 이미지를 등록하면 [첨부와 축소본 경로](FILES.md)가 추가된다. 파일 전송은 multipart, 일반 게시글 생성·수정은 기존 입력 형식을 유지한다. 선택 기능을 등록하지 않은 앱의 라우트와 OpenAPI에 사용하지 않는 경로를 노출하지 않는다.

### 앱이 작성한 API 경로

[Shop 라우트](../examples/shop/src/routes.rs)는 `App::route`로 [서비스 경로](../crates/nuages/src/route.rs)를 등록한다. Shop은 모든 서비스에 기본 인증과 양의 정수 키를 사용한다. 새로운 조회 경로는 공개 여부와 인자 종류를 직접 선택할 수 있다. `ctx.path_key::<Product>("id")?`처럼 대상 모델을 지정해 읽는다.

| 선언 | 입력과 응답 |
| --- | --- |
| `Route::get` | JSON 조회다. `.paged()`를 붙이면 쿼리와 OpenAPI에 `page`가 추가된다. |
| `Route::image` | PNG 또는 JPEG를 `Response::image`로 반환하는 GET 경로다. `images` 기능이 필요하다. |
| `Route::post` | JSON 객체를 받는다. `.created()`는 최초 생성 201과 재전송 200을 명세에 표시한다. 실제 중복 판정과 응답 상태 선택은 앱이 맡는다. |
| `Route::patch` | 일부 키만 받아 변경한다. `#[serde(default)]`와 `Change<Option<T>>`로 누락과 명시적 null을 구별한다. |
| `Route::put_replace` | 전체 교체 대상 키를 모두 명시한다. NULL 허용 키도 생략할 수 없다. |
| `Route::delete` | 요청 본문 없이 작업하고 성공하면 204를 반환한다. 기대 버전 등은 쿼리로 선언할 수 있다. |
| `Route::post(...).with_image()` | multipart의 `data`에 JSON 객체를, `file`에 이미지 한 장을 받는다. `App::command_images`로 저장 전용 소유 모델 하나를 등록해야 한다. |

JSON 객체 안에서 같은 키가 두 번 나오면 중첩 위치와 관계없이 400을 반환한다. `ctx.input::<PlaceOrder>()?`는 파싱한 입력을 꺼내 앱의 요청 타입으로 변환한다. 타입 변환에 실패하면 422와 `invalid_input` 필드 오류를 반환한다. OpenAPI에 제공한 스키마만으로 앱의 업무 규칙을 검사하지는 않는다. [실제 요청 예시](../examples/shop/README.md)

### 요청과 응답 타입으로 JSON 경로 선언하기

리소스의 필드를 그대로 쓰는 목록은 [`Route::list`와 `view.objects()`](API.md#직접-작성한-목록에서-페이지-사용하기)를 사용한다. 주문 영수증이나 지출 확인처럼 앱이 직접 정한 JSON 형식에는 전송 구조체(DTO)를 쓴다. 직접 만든 경로에서는 앱이 조회·변경 권한을 확인하고 응답에 담을 값도 선택한다.

`dto` 기능을 켜면 `Route::get_typed`는 핸들러의 반환 타입에서, `post_typed`·`patch_typed`·`put_replace_typed`는 입력과 반환 타입에서 검증 규칙과 OpenAPI를 만든다. 입력 타입에 `Deserialize`와 `schemars::JsonSchema`를, 출력 타입에 `Serialize`와 `schemars::JsonSchema`를 구현한다. 쓰기 핸들러는 변환이 끝난 객체를 두 번째 인자로 받는다. `ctx.input()`을 다시 호출할 필요가 없다.

```rust
Route::post_typed(
    "shop.acknowledge",
    "/api/organizations/{org}/spending/acknowledge/",
    |ctx, selection: spending::Selection| async move {
        spending::acknowledge(ctx.command().await?, ctx.path_key("org")?, selection).await
    },
)
```

[Shop의 지출 확인](../examples/shop/src/routes.rs)은 `Result<spending::Acknowledgement>`를 반환한다. 성공 상태는 200이다. 최초 생성과 중복 요청을 구별하는 POST에는 `Route::create_typed`를 사용한다. 앱이 `dto::Creation::Created(value)`를 반환하면 201, `Replayed(value)`를 반환하면 200이며 두 경우 모두 내부 값만 JSON으로 보낸다. 중복 판정은 앱이 맡는다.

주문 승인처럼 접수한 뒤에 별도 처리가 필요하면 [`Route::accept_typed`](../examples/shop/src/routes/checkout.rs)를 선택한다. `dto::Acceptance::Accepted(receipt)`는 202, `Replayed(receipt)`는 200과 함께 같은 형식의 접수증을 보낸다. [202 Accepted](https://www.rfc-editor.org/rfc/rfc9110.html#section-15.3.3)는 처리 완료를 보장하지 않는다. 실제 저장, 재시도 여부와 중복 판정은 앱이 맡는다. 접수증에는 사용자가 현재 상태를 확인할 수 있는 경로를 함께 제공하는 것이 좋다.

기존 인증·CSRF와 아래의 객체·오류 규칙을 그대로 적용한다. PATCH와 PUT은 `#[serde(deny_unknown_fields)]` 등으로 허용 필드를 닫고 전체 교체에는 모든 키를 요구한다. HTML과 같은 `Form`을 쓰거나 응답 헤더를 직접 붙일 때는 일반 경로에 `dto::request`나 `dto::response`를 조합할 수 있다. [방향별 필드와 응답 상태 검사](../crates/nuages/tests/storage/dto/typed.rs)

#### 목록을 페이지 타입으로 반환하기

`dto` 기능에서 `Page<T>`를 그대로 반환할 수 있다. 항목 타입 `T`는 `Serialize`와 `schemars::JsonSchema`를 구현한다. `.paged()`는 요청의 `page` 인자를 등록한다. 반환 타입은 응답에 쓰는 항목과 페이지 정보를 정한다. [Shop 상품 목록](../examples/shop/src/routes.rs)은 아래처럼 선언한다.

```rust
async fn products(ctx: Context) -> Result<Page<ProductView>> {
    catalog::list(ctx.snapshot().await?, ctx.path_key("org")?, ctx.page()?).await
}

Route::get_typed("shop.products", "/api/organizations/{org}/products/", products)
    .paged()
```

응답은 리소스 목록과 같은 `items`, 1부터 시작하는 `page`, `has_next` 세 항목을 요구한다. 그 밖의 최상위 키는 허용하지 않는다. 각 행에는 `T`의 직렬화 규칙을 적용한다. 경로를 바꿀 때는 명세를 기준으로 생성한 클라이언트도 갱신한다.

[Agenda의 문의함](../examples/agenda/src/inquiries.rs)은 직원 권한을 확인한 뒤 [`projection!`으로 지정한 열](MODELS.md#이름-있는-조회-결과와-관계)을 읽어 같은 `Page<Message>`를 HTML과 JSON에 사용한다. [Shop 상품 목록](../examples/shop/src/catalog.rs)은 조직 소속을 확인한 뒤 `FromQuery`로 상품과 분류, 태그를 함께 읽는다. 페이지 타입만으로는 사용자와 조직 범위를 검사할 수 없다.

`rows.map(...)`은 항목을 바꾸며 페이지 번호와 다음 페이지 여부를 보존한다. [Shop 주문 내역](../examples/shop/src/orders.rs)처럼 변환이 실패할 수 있으면 `rows.try_map(...)?`으로 첫 오류를 반환한다. 두 메서드 자체는 SQL을 실행하지 않는다. 결과에 별도 합계가 필요한 [지출 보고서](../examples/shop/src/spending.rs)는 앱의 응답 구조체를 사용한다.

### 직접 작성한 JSON 경로의 계약
입력에는 스키마를 반환하는 함수 또는 `Form`을 직접 전달할 수 있다. 다음 예시는 모델에서 가져온 제목을 정리하고 길이를 확인한다. 핸들러의 `ctx.input()`은 정리된 필드를 받는다. 이 경로는 내용을 미리 볼 뿐 저장하지 않는다.

```rust
let draft_title = Form::new().field(Input::for_create(Article::TITLE).trim());
let preview = Route::post(
    "board.preview",
    "/api/preview/",
    draft_title,
    || serde_json::json!({"type":"string"}),
    |mut ctx| async move {
        let draft: serde_json::Value = ctx.input()?;
        ctx.json(&draft["title"])
    },
);
```

- `Form`은 변환·필드·확인값·사용자 검사를 한 번 수행한다. 동일한 정의에서 요청 명세를 만든다. `trim`을 선택하면 양끝 공백을 제거한 값에 길이 조건을 적용한다. 클라이언트는 [공백 제거와 요청 명세](API.md#공백-제거와-요청-명세)에 따라 정리한 값을 검사하고 전송할 원문을 보존할 수 있다. 확인용 필드는 비교 후 제거한다.
- [생성·수정 필드 선택](MODELS.md#모델-필드를-폼과-직접-만든-api에서-재사용하기)은 입력을 구성하는 방법이다. 명령 안에서 주체와 객체를 확인하고 변경한다. PATCH의 누락과 명시적 null을 구별한다. 전체 교체용 폼은 모든 키를 필수로 선언한다.


`Route::get`, `post`, `patch`, `put_replace`에 제공하는 JSON 스키마 함수는 경로를 만들 때 평가한다. 등록 단계에서 [검사기](../crates/nuages/src/route/body.rs)를 준비하고 같은 선언을 OpenAPI에 넣는다. 잘못된 선언과 해석할 수 없는 외부 참조는 앱 구성 오류다. 단일 스키마 안의 참조를 사용한다. 파일이나 네트워크에서 참조를 불러오지 않는다.

- 직접 상태를 정하는 `Route::post(...).accepted()`는 200과 202를 허용한다. `Response::json(202, receipt)`처럼 상태를 명시하고 두 응답에 같은 출력 스키마를 사용한다. `.created()`와 `.accepted()`를 함께 쓰거나 다른 HTTP 메서드에 붙이면 등록을 거부한다. 기본 POST 성공은 200이다.
- 수동 JSON 입력은 객체다. 파싱한 값을 핸들러 호출 전에 검사한다. 추가 키를 금지하려면 POST에서 `additionalProperties: false`를 선언한다. PATCH·전체 교체는 기존의 닫힌 필드 집합 규칙을 유지한다. 키 생략과 명시적인 null은 서로 다르며 기본값을 주입하지 않는다. `with_image`는 JSON으로 전달하는 `data` 부분에 적용한다.
- 일반 스키마는 JSON Schema Draft 2020-12의 타입, 길이, 필수 항목, 중첩 객체·배열, 수치 조건 등을 쓴다. `format`, `readOnly`, `writeOnly`, `x-*`는 주석이다. 형식 변환과 앱별 업무 검사는 별도로 작성한다. `FormView`와 자동 리소스는 기존 입력 변환과 검증을 유지한다. 수동 경로의 입력 검사는 인증과 본문 처리, 요청 한도 판정 후 핸들러 호출 전에 수행한다.
- 선언에 맞지 않는 입력은 422와 경로별 오류다. 자동 리소스에서 허용하지 않은 필드에 접근하면 403일 수 있다. 파싱 오류·권한 오류와 구분한다. 성공 JSON의 타입과 제약은 직렬화에 사용한 값으로 확인한다. 기본 200과 명시한 추가 상태(`.created()`의 201 또는 `.accepted()`의 202)에 맞지 않는 성공 응답은 본문을 공개하지 않고 500을 반환한다. HTML, 파일, 오류 응답과 자동 생성 목록에는 일반 JSON 검사기를 추가하지 않는다.
- **직접 작성한 JSON 목록**은 `Route::list`를 리소스에 등록할 때 해당 공개 필드로 페이지 응답 명세를 한 번 준비한다. 페이지 번호·목록·다음 페이지 여부가 빠지거나 명세 밖의 필드를 포함한 성공 응답은 내부 오류로 처리한다. [공개 행의 조회](API.md#직접-작성한-목록에서-페이지-사용하기)는 실제 사용자와 행별 권한을 적용한다. 스키마 검사는 접근 판정을 대신할 수 없다.
- **저장이 먼저 끝났을 수 있다.** 응답 검사는 이미 커밋한 변경을 롤백하지 않는다. 같은 쓰기를 자동으로 재시도하지 않는다. [공통 입력 시나리오](../crates/nuages/tests/storage/json_contracts.rs)에서 수동 POST·PATCH, 폼 API와 자동 CRUD의 명세와 실행 결과를 비교한다.

### 모델 문자열의 입력과 저장

문자열 업무 타입 하나에 입력과 저장의 공통 규칙을 선언할 수 있다. 아래 품번은 앞뒤 공백을 제거하고 영문을 대문자로 통일한다. 공백을 포함해 64자까지 입력받고 정리한 결과는 16자로 제한한다. 숫자와 영문 이외의 문자는 앱이 지정한 오류 코드로 거절한다.

```rust
use nuages::prelude::*;

#[derive(ModelField)]
#[model_field(trim, normalize = str::to_ascii_uppercase, validate = Sku::validate, raw_max_len = 64)]
struct Sku(String);

impl Sku {
    fn validate(value: &str) -> std::result::Result<(), &'static str> {
        if !value.is_empty() && value.bytes().all(|ch| ch.is_ascii_alphanumeric()) {
            Ok(())
        } else {
            Err("invalid_sku")
        }
    }
}

#[derive(Model)]
#[model(name = "catalog.Product", table = "catalog_product")]
#[schema(fields(id, code))]
struct Product {
    id: Key<Self>,
    #[column(unique, max_len = 16)]
    code: Sku,
}

let form = Form::new().field(Input::for_create(Product::CODE));
let item = Product::filter(|p| p.code.eq(Sku("  a11  ".into())));
```

`model_field`의 네 옵션은 독립적이다. [Books의 저자 코드](../examples/books/src/authors.rs)는 공백만 제거한다. 아무 옵션도 없으면 [기존 ModelField](MODELS.md#사용자-정의-필드와-조회-조건)는 안쪽 타입의 저장 방식을 그대로 쓴다. 문자열 규칙은 `String`을 감싸는 타입에 선언한다. 선택 항목은 모델에서 `Option<Sku>`로 쓴다.

1. 일반 폼, 관리자, 자동 JSON 리소스는 입력 권한을 먼저 확인한다. 누락과 명시적인 null의 의미를 유지하고, 선택한 원문 길이 제한은 화면의 `trim`보다 먼저 적용한다. 길이는 유니코드 스칼라 수다.
2. `trim` 뒤에 `normalize`가 실행된다. 정리 함수는 같은 표준값에 다시 적용해도 결과가 같아야 한다. 앱에서 부작용 없이 작성한다. `validate`는 표준값을 검사하고 원문을 포함하지 않는 고정 오류 코드를 반환한다. 입력 폼의 길이, 패턴과 선택지에도 표준값을 사용한다. 원문 길이 초과는 `raw_too_long`, 정리한 값의 길이 초과는 `too_long`으로 구별한다.
3. `Input::for_create`와 `Input::for_update`는 모델 규칙을 공유한다. 별도 화면은 모델 제한을 좁힐 수 있다. `Input::text`로 새로 선언한 필드에는 모델 규칙이 자동으로 붙지 않는다. 양끝 공백만 정리하면 [공백 제거 명세](API.md#공백-제거와-요청-명세)를 사용한다. Rust 함수가 값을 바꾸면 `x-custom-normalization`과 `x-normalized-schema`로 변환 여부와 정리 후 검사를 표시한다. `x-custom-validation`은 앱 고유 검사를 나타낸다. 원문 한도는 입력의 `maxLength`로 검사할 수 있다. [브라우저 클라이언트](../examples/react/wire.js)는 원문을 보내며 앱 함수의 판정은 서버가 수행한다.
4. 타입이 있는 `set`·`eq`·`is_in`, JSON 기반 모델 할당과 `filter_by` 동등 조건도 같은 규칙을 거친다. `storage()`는 실제 저장 표현을 사용한다. 관리자에서 `search_exact_if(Product::CODE.storage(), ...)`로 지정한 검색은 저장값과 원문을 그대로 대조한다. 부분 검색의 대소문자 정책도 자동 변경하지 않는다. 표준값과 다른 문자열을 직접 쓰거나 DB 표현식으로 앱 검증을 건너뛰는 변경은 거절한다.

규칙은 DB 열이나 이전 마이그레이션을 다시 쓰지 않는다. 도입하기 전에 이전 모델로 모든 값을 읽어 새 표준값이 유효한지, 같은 고유 키로 합쳐지는 행이 있는지 확인한다. 예를 들어 `aa`와 `AA`를 모두 저장한 DB라면 어느 레코드를 유지할지 결정하고 참조를 정리한 뒤 데이터 이전을 끝내야 한다. DB 기본값도 표준값으로 지정한다. 표준값이 아닌 문자열을 새 타입으로 읽으면 `Error::Storage`가 발생한다. [폼과 실제 저장·재편집·이전 데이터 검사](../crates/nuages/tests/storage/forms/model_text.rs)

#### 변환 후 더 긴 값을 다시 편집하기

기본 `raw_max_len`은 정리 전 입력의 상한이다. 별도의 원문 한도가 필요 없으면 `#[column(max_len = ...)]`으로 **저장할 값**만 제한하는 방식이 가장 단순하다. 원문에 별도의 짧은 한도가 있고 한 글자가 여러 글자로 바뀐다면 이미 표준형인 입력을 허용할 길이를 명시할 수 있다.

```rust
#[derive(ModelField)]
#[model_field(normalize = str::to_uppercase, raw_max_len = 1, canonical_input_max_len = 2)]
struct Mark(String);
```

예를 들어 라벨 열의 저장 한도가 두 글자라면 `ß`에서 만든 `SS`를 그대로 검색하거나 다시 제출할 수 있다. `ss`는 아직 변환이 필요한 두 글자이므로 거절한다. 두 입력 한도 중 큰 값보다 길면 사용자 정리 함수를 호출하기 전에 거절한다. 저장 열의 최대 길이, 유효성 검사와 권한은 그대로 적용한다. 표준 입력 한도를 지정하려면 정리 함수와 더 작은 원문 한도가 필요하다. 기존 값의 최대 길이까지 재편집하려면 해당 길이를 포함하도록 정한다.

[명세](../crates/nuages/src/spec.rs)는 전송 가능한 최대 길이를 `maxLength`로, 짧은 원문 한도와 표준 입력 한도를 `x-raw-max-length`, `x-canonical-input-max-length`로 제공한다. JSON Schema만으로 앱의 정리 함수를 재현할 수 없으므로 표준형 여부는 서버가 검사한다. [폼·관리자·JSON·ORM 왕복](../crates/nuages/tests/storage/forms/model_text.rs)

#### 기존 응답에 새 입력을 추가할 때

수리 접수의 장비 번호나 방문 희망일은 작성자가 입력 중에 확인해야 한다. 기존 앱이 허용하는 응답 키를 유지하려고 이 필드를 현재 리소스의 출력에서 뺄 때 `FieldOptions::new().omit_from_response()`를 지정한다. 일반 텍스트에는 텍스트 입력을, 날짜에는 달력 입력을 사용한다. 공개 화면과 관리자 모두 저장값을 미리 채우거나 오류 화면에 입력값을 돌려보내지 않는다. API 입력에는 `writeOnly`가 유지된다.

입력 오류가 있을 때 작성한 내용을 유지하려면 일반 항목에 `FieldOptions::new().redisplay_input()`을 지정한다. 이 옵션도 응답에서 해당 열을 뺀다. 오류 화면에서만 현재 제출한 문자열을 HTML 이스케이프해 사용한다. 예를 들어 장비 번호와 방문일을 다시 입력하지 않고 잘못된 제목만 고칠 수 있다. 수정 화면에서는 기존 저장값이나 기본값을 노출하지 않는다. 권한으로 숨긴 필드와 참조 키, 비밀번호 확인, 불리언·문서 입력에는 적용하지 않는다. 앱이 다루는 별도의 비밀값은 반드시 `write_only()`로 선언한다.

비밀번호 등 비밀 입력에는 여전히 `write_only()`를 사용한다. 원래 모델이 읽기를 금지했거나 명시적으로 비밀 입력을 지정했다면 `omit_from_response`로도 가림을 풀 수 없다. [일반·관리자 폼과 저장 후 응답 검사](../crates/nuages/tests/storage/admin/fields.rs)

### P27 입력 오류와 스키마 참조

[모델 기반 폼과 선택형 DTO](API.md#p27-폼과-api-선언-선택하기)는 기존 리소스·직접 작성한 경로와 같은 인증·요청 한도·저장 정책을 따른다. 입력 형식과 접근 거절을 구분한다.

| 상황 | 외부 동작 |
| --- | --- |
| JSON 문법 오류, 중복 키, 최상위에 객체 이외의 값 제출 | 처리기 호출 전 400 |
| POST 입력 명세 자체가 객체를 명시적으로 배제 | 앱을 구성할 때 이름과 객체로 감싸는 방법을 표시한다. `false`, 단일 타입과 타입 배열을 확인한다. 임의의 참조나 복합 조건의 만족 가능성을 전부 추론하지 않는다. |
| 폼에 없는 필드 제출 | 독립 폼은 422와 `unknown_field` 및 필드 위치를 돌려준다. 리소스는 허용되지 않은 입력에 먼저 403을 반환할 수 있다. |
| 스키마로 보면 문자열이지만 날짜 타입이 거부한 값 | `ctx.input`은 422와 `invalid_input`을 반환한다. 예를 들어 두 번째 항목의 시작일이면 `["days","1","startsOn"]`이다. |
| 알려지지 않은 맵 키나 열거형 값에서 역직렬화 실패 | 명세에서 확정할 수 있는 속성과 배열 위치까지만 표시한다. 값과 내부 오류 원문은 보내지 않는다. |
| 유효한 주문의 재고 부족이나 대출·입장 중복 | 업무 명령이 해당 앱의 충돌·재전송 정책을 적용한다. 입력 검사로 대체하지 않는다. |

요청용 JSON Schema는 역직렬화 방향, 응답용은 직렬화 방향으로 생성한다. 재귀 구조체는 모든 하위 스키마를 인라인으로 만들 수 없다. [OpenAPI 생성기](../crates/nuages/src/spec/references.rs)는 각 작업의 JSON 본문, 첨부 `data`, 각 성공 응답 아래에 들어간 로컬 JSON Pointer 참조를 해당 문서 위치로 연결한다. 실행 중 검사기는 원래 스키마를 사용한다. 별도 `$id`가 지정된 하위 스키마, 예시와 기본값의 데이터는 바꾸지 않는다. 임의의 사용자 정의 키워드와 이름 기반 앵커까지 재작성하지 않는다.

[재귀 입력과 참조 검사](../crates/nuages/tests/storage/dto/references.rs) · [타입 변환과 응답 검사](../crates/nuages/tests/storage/json_contracts.rs) · [실제 앱 비교](RELEASE.md#p27-모델-폼과-api)

### P6 공개 경로와 입력 선언

[P5에서 확인한 제약](RESEARCH.md#p5-범용성-검토)을 줄이기 위해 [서비스 경로](../crates/nuages/src/route.rs)에 공개 여부와 [인자 규칙](../crates/nuages/src/route/params.rs)을 선언한다. 아래 앱은 계정 등록 없이 동작한다. 프로젝트의 DB 준비는 다른 앱처럼 `migrations apply`로 한다.

```rust
use nuages::prelude::*;
use serde_json::json;

pub fn app() -> App {
    App::new("Guide").route(
        Route::get(
            "guide",
            "/guide/{slug}/",
            || json!({"type": "object"}),
            |ctx| async move {
                let slug = ctx.param("slug")?;
                let q = ctx.query::<&str>("q")?.unwrap_or("");
                let url = ctx.url_for_query("guide", &[("slug", slug)], &[("q", q)])?;
                ctx.json(json!({"slug": slug, "q": q, "url": url}))
            },
        )
        .public()
        .slug("slug")
        .query("q"),
    )
}
```

위 경로에 `GET /guide/jazz/?q=live`를 보내면 `slug`는 `jazz`, `q`는 `live`이고 생성한 URL은 요청 주소와 같다. [독립 라우트 검사](../crates/nuages/tests/storage/routes.rs)는 계정 없는 앱, 한글과 특수문자 왕복, 언어 전환과 인증 기본값을 확인한다.

| 선언 | 동작 |
| --- | --- |
| 기본값과 `.public()` | 기본은 로그인 필요다. 명시한 GET과 그 HEAD만 익명으로 열 수 있다. POST에서 공개 설정은 구성 오류다. 공개 조회도 사용자별 데이터 정책을 유지하고 기존 쿠키 변경 요청에는 CSRF 검사가 적용된다. |
| `.uuid("booking")` | UUID 경로 한 구간을 선언한다. `ctx.path_uuid::<Reservation>("booking")?`로 읽는다. 모델을 탑재한 자동 경로는 키 타입을 따른다. |
| `.slug("slug")`, `.segment("name")` | slug는 영문자·숫자·하이픈·밑줄, segment는 UTF-8 한 구간이다. 빈 구간·점 경로·구분자·제어 문자는 허용하지 않는다. 명시하지 않은 동적 인자는 양의 정수 키다. 불일치 시 404다. |
| `.query("q")` | 선택 문자열 한 개다. `QueryParam::text`·`integer`·`boolean`은 문자열·부호 있는 64비트 정수·`true` 또는 `false`를 받는다. `.required()`는 키를 요구한다. 빈 문자열도 제출된 텍스트다. |
| `.query(QueryParam::text("tag").repeated())` | 반복 키 순서를 유지한다. `ctx.query::<Vec<&str>>("tag")?`로 읽는다. 한 건이어도 목록이다. 선택 키 누락은 `None`이다. 형식 오류·필수 키 누락·미등록 키·허용하지 않은 중복은 400이다. |
| `.query(QueryParam::key::<Product>("id").required().repeated())` | 모델 키 타입으로 [Supply의 스캔 목록](../examples/supply/src/stock_check.rs)을 선언한다. 정수 키는 `ctx.query::<Vec<Key<Product>>>("id")?`로 읽는다. UUID를 쓰는 모델이면 `UuidKey`로 읽는다. 링크를 만들 때와 요청을 받을 때 같은 형식을 검사하고 OpenAPI에도 문자열로 표시한다. 대상의 존재 여부와 조회 권한은 업무 코드에서 확인한다. |
| `.paged()`와 언어 | `page`는 1부터 시작하는 페이지, `lang`은 기본 `ko`·`en`과 앱에 등록한 언어를 받는다. 둘을 일반 조회 인자로 재등록할 수 없다. 커스텀 HTML 템플릿은 언어 전환 시 선언된 조회값을 보존한다. |
| `ctx.url_for_query` | 서비스나 [자동 목록](#자동-목록의-링크와-필터-이름)의 경로 이름과 디코딩된 경로·조회 쌍을 받는다. 입력과 같은 규칙을 적용하고 한 번 인코딩한다. 조회값이 필요 없으면 `ctx.url_for`를 쓴다. |
| `Route::page` | HTML GET을 등록한다. `ctx.template("guide.html", data)`는 등록된 템플릿에 `page`로 값을 제공한다. HTML은 OpenAPI와 API 전용 앱의 경로에서 제외한다. |
| `Resource::view` | [Agenda](../examples/agenda/src/lib.rs)의 `Route::list`와 `Route::list_page`는 같은 `ListView` 정책과 조회 스키마를 사용한다. 두 경로에 페이지 처리가 기본으로 포함된다. 읽기 전용 리소스는 자동 목록·상세 경로 없이도 등록할 수 있다. |

경로 이름과 패턴, 중복 인자, 공개 설정은 앱을 구성할 때 검사한다. [OpenAPI](../crates/nuages/src/spec.rs)는 JSON 경로에서 같은 선언을 읽는다. 계정 모듈이 있으면 공개 API에는 익명과 세션 두 경우를, 보호된 API에는 기본적으로 세션을 표시한다. `.api_token()`을 선언한 [직접 작성한 서비스](SECURITY.md#독립-클라이언트용-api-토큰)는 `apiToken`만 표시한다. 입력 포맷과 인증의 기본 원칙은 [요청 수명](#2-요청-수명)을 따른다.

### 서비스 명령의 읽기와 쓰기

계정을 등록하면 인증된 요청에서 `ctx.read`, `ctx.snapshot()`과 기한이 있는 `ctx.snapshot_with`를 쓸 수 있다. POST에서도 이 보고서로는 저장하거나 변경 이력을 추가할 수 없다. 요청마다 현재 자격과 권한을 다시 읽는다. 신뢰하는 관리 도구의 `app.snapshot_for`도 같은 규칙을 따른다.

앱에서 `App::commands()`를 켜면 핸들러가 `ctx.command().await?`로 현재 인증 수단에 연결된 명령을 시작할 수 있다. 이미지 명령을 등록해도 이 기능이 켜진다. [요청 처리기](../crates/nuages/src/web/dispatch.rs)가 HTTP 메서드로 읽기 전용 여부를 결정한다. [명령](../crates/nuages/src/service.rs)은 트랜잭션을 시작한 뒤 세션 또는 API 토큰과 계정 권한을 다시 확인한다.

| 요청 | 명령에서 가능한 작업 | Shop의 권한 확인 |
| --- | --- | --- |
| GET, HEAD | `cmd.is_read_only()`가 참이다. `scope`를 선택하고 조회·집계할 수 있다. | 상품과 주문을 읽기 전에 `ctx.snapshot()`의 `cmd.membership(...)`으로 활성 회원인지 확인한다. 주문과 첨부는 구매자만 조회한다. |
| POST, PATCH, PUT, DELETE | 브라우저는 출처와 세션별 CSRF 검사를, 토큰 전용 서비스는 작업별 인증을 거치면 쓰기 명령을 열 수 있다. | 쓰기 명령의 `cmd.membership(...)`으로 회원 자격을 잠그고 구매 권한을 확인한다. 상품의 조직·재고·금액도 검사한 뒤 변경한다. |

읽기 전용 명령에서 `lock`, `lock_one`, `lock_many`, `insert`, `insert_many`, `update`, `set_many`, `delete`, `record`, `attach`는 `Error::Forbidden`을 반환한다. 이 오류를 핸들러가 그대로 전달하면 HTTP 403이다. 읽기 전용 제한은 [서비스 트랜잭션](../crates/nuages/src/data/transaction.rs)에 적용한다. HTML 폼이나 `/api/session/`을 열 때 필요한 세션 발급·갱신은 별도로 처리한다.

조직을 선택해도 접근 권한이 자동으로 생기지 않는다. 앱은 `cmd.actor()`를 기준으로 대상에 대한 권한을 검사한다. `Application::command(user)`는 신뢰하는 로컬 관리 코드가 쓰는 진입점이다. HTTP 요청에서는 현재 인증 수단에 연결된 `Context::command`를 사용한다. [GET·HEAD 권한 테스트](../crates/nuages/tests/storage/tag_app.rs) · [주문 작성 과정](API.md#7-주문과-재고를-함께-저장할-때)

### 소셜 로그인과 콜백

[제공자 설정](API.md#소셜-로그인-설정)을 등록한 앱에서 `{provider}`는 `github`, `google` 또는 `microsoft`다. 이 표의 경로는 등록한 제공자마다 별도로 생성된다. API 전용 모드에서는 HTML 열의 화면만 빠진다.

| 목적 | HTML | JSON |
| --- | --- | --- |
| 시작 | `POST /auth/{provider}/start/` | `POST /api/auth/{provider}/start/` |
| 로그인·가입·연결·재인증 확인 | `GET·POST /auth/{provider}/confirm/` | `GET /api/auth/{provider}/pending/` 후 `POST /api/auth/{provider}/confirm/` |
| 연결 관리 | `GET /auth/{provider}/` | 로그인한 브라우저에서 `start/`에 `link`를 제출한다. |
| 연결 해제 | `POST /auth/{provider}/unlink/` | `POST /api/auth/{provider}/unlink/` |

[소셜 가입](API.md#소셜-가입과-추가-입력)을 열면 새 방문자도 같은 로그인 버튼을 누른다. 이메일 소유 확인이 필요한 경우 `GET /auth/{provider}/verify/`는 같은 브라우저에서 유효한 링크만 표시한다. 사용자가 확인 버튼을 누르면 같은 경로로 POST하고 확인 페이지로 돌아온다. JSON은 `POST /api/auth/{provider}/verify/`를 사용한다. 링크 미리 보기로 메일 인증을 끝낼 수 없다.

| 계정 관리 | HTML | JSON |
| --- | --- | --- |
| 로그인 수단 보기 | `GET /auth/methods/` | `GET /api/auth/methods/` |
| 첫 비밀번호 등록 | `POST /auth/password/set/` | `POST /api/auth/password/set/` |
| 복구 키 발급·교체 | `POST /auth/recovery-key/` | `POST /api/auth/recovery-key/` |
| 키로 계정 복구 | `GET·POST /auth/recover/` | `POST /api/auth/recover/` |

등록한 제공자가 하나 이상이면 로그인 수단 메뉴와 복구 화면이 생긴다. [기본 화면](../crates/nuages/src/ui/methods.html)은 새 키를 발급한 응답에서만 원문을 보여 준다. 로그인 수단과 키를 변경하는 조건은 [계정 보안](SECURITY.md#로그인-수단과-복구-키)을 따른다. 가입을 마치면 새 세션과 CSRF 값으로 로그인 수단 화면을 보여 준다. 그 뒤 로그인할 때는 승인 대기 중인 연결 화면, 앱의 홈, 로그인 수단 화면 순으로 목적지를 선택한다.

**콜백은 두 모드 모두 `GET /auth/{provider}/callback/`**이다. 설정 화면과 로그인 폼에는 현재 앱에서 사용할 수 있는 제공자만 표시한다. 사용자 확인을 마치기 전에는 세션을 발급하지 않는다. [브라우저 요청 순서](SECURITY.md#소셜-로그인-연결과-확인) · [OpenAPI 입력과 응답](../crates/nuages/src/spec/social.rs)

기본 템플릿을 바꿀 때 `social.html`에는 공통 화면을, `github.html`·`google.html`·`microsoft.html`에는 제공자별 화면을 둔다. `social_providers`에서 표시 이름과 현재 앱의 경로를 읽는다. 외부 제공자가 돌려준 표시 문자열은 텍스트로 이스케이프하고 `ticket`은 확인할 폼 안에서만 사용한다.

`methods.html`과 `recover.html`도 앱에서 교체할 수 있다. [가입·최초 비밀번호·키 복구](../crates/nuages/src/auth/github/tests/pages.rs)와 [메일 확인·기존 계정 로그인](../crates/nuages/src/auth/github/tests/mail_pages.rs) 검사는 실제 화면에서 제출 주소와 CSRF 값을 읽어 사용한다. 오류가 났을 때 비밀번호·키·비공개 추가 입력을 다시 채우지 않는다.

### 같은 키로 링크와 조회 경로를 정의하기

[Shop 승인 상태와 영수증](../examples/shop/src/routes/checkout.rs)처럼 같은 키를 여러 주소에서 읽고 쓰면 구조체에 모은다. 간단한 한 경로는 기존 `Route`와 `ctx.url_for`를 써도 된다.

```rust
#[derive(RouteParams)]
struct OrderKeys {
    org: Key<Organization>,
    id: Key<Purchase>,
}

const PROGRESS: NamedRoute<OrderKeys> = NamedRoute::new(
    "shop.order_progress",
    "/api/organizations/{org}/order-requests/{id}/",
);

let app = app.route(PROGRESS.get_typed(progress).conditional());
let link = PROGRESS.url(&ctx, &OrderKeys { org, id })?;
```

`progress(ctx: Context, keys: OrderKeys)`에서 `keys.org`와 `keys.id`는 해당 모델의 키다. 정수와 UUID는 `Key<M>`와 `UuidKey<M>`로 구분한다. 등록 시 중괄호 안 이름과 구조체 이름을 대조한다. 필드 순서는 무관하다. [이름·타입과 URL 검사](../crates/nuages/tests/storage/routes.rs)는 요청, 역방향 URL과 OpenAPI에 같은 제약이 적용되는지 확인한다.

`get`은 직접 응답을 만드는 JSON 조회, `get_typed`는 DTO 응답, `page`는 HTML 조회에 사용한다. `url_with`는 대상 경로의 쿼리 규칙을 검사한다. 링크만 만들 때 조회나 사용자 권한 검사를 대신하지 않는다. 본문이 있는 쓰기, 슬러그, 임의 문자열은 기존 경로 선언을 사용한다.

## 2. 요청 수명

1. 경로와 메서드를 결정하고 요청 ID를 발급한다. 허용된 Host를 확인한다.
2. `lang=`에 지정한 등록 태그, 언어 쿠키와 요청 헤더 순서로 언어를 선택한다. 브라우저의 변경 요청은 `Origin`이 앱의 공개 출처 또는 해당 작업에 허용한 출처와 일치해야 한다. `Origin: null`을 허용하지 않는다. 폼 제출 시 출처를 보존하고 복구 링크의 경로가 노출되지 않도록 `Referrer-Policy: strict-origin`을 보낸다.
3. 계정 기능을 켠 앱에서 경로의 인증 방식을 검사한다. [API 토큰 전용 서비스](SECURITY.md#독립-클라이언트용-api-토큰)는 `Authorization: Bearer`만 허용하고 `Origin`, `Cookie`, `X-CSRF-Token`을 거부한다. OpenAPI에서는 `apiToken`으로 구분한다. 세션 기반 JSON과 API 파일 업로드는 `X-CSRF-Token`을 본문보다 먼저 확인한다. `GET /api/session/`에서 받은 `csrf`와 쿠키를 사용하고 로그인 후 갱신한다.
4. 본문은 한 번만 읽는다. HTML 폼 내부의 CSRF 토큰은 크기를 제한한 파싱 과정에서 추출해 검증을 마친다. 이때까지 업무 명령을 호출하지 않는다. 입력 추출기가 요청을 소비하면 다른 추출기가 다시 전체 본문을 읽지 않는다. 스트리밍 업로드는 메모리·디스크·기한과 정리를 함께 관리한다.
5. 요청에 정한 스키마와 서비스 명령을 실행한다. 실제 객체 접근과 저장은 [정책](SECURITY.md)을 통과해야 한다.
6. 응답 표현, 캐시·보안 헤더, 감사 결과와 추적을 마무리한다. 예외·취소·스트림 종료 경로에서도 임시 파일과 연결의 수명을 정리한다.

`GET`이 있는 경로는 기본적으로 `HEAD`를 처리한다. 동일한 권한과 상태·관련 헤더를 적용하고 본문을 보내지 않는다. `OPTIONS`와 405의 `Allow`는 등록한 메서드에서 계산한다. 등록된 경로의 `OPTIONS`는 204로 응답한다. 교차 출처 자격 증명 사용을 자동으로 허용하지 않는다. [HTTP 의미](https://www.rfc-editor.org/rfc/rfc9110.html#name-head)

### 앱 미들웨어와 경로별 예산

`App::middleware(Middleware::new(before).after(observe))`를 추가할 수 있다. [요청 처리기](../crates/nuages/src/web/dispatch.rs)가 Host를 확인한 뒤 등록 순서대로 `before(RequestInfo)`를 기다린다. 요청 ID, 메서드, 등록된 작업 이름과 경로 패턴을 제공한다. `RequestInfo::route_pattern()`은 `/orders/{id}/`와 같은 등록 패턴을 돌려준다. 실제 경로 인자, URL 원문·쿠키·본문은 전달하지 않는다. `language()`는 진입 시와 일치하는 경로가 없을 때 `None`이며, 등록된 경로의 완료 시 응답에 선택한 언어를 알려 준다. 뷰에서는 `Context::method()`, `route_name()`, `route_pattern()`, `language()`, `request_id()`를 쓸 수 있다. 메서드가 없거나 일치하지 않는 요청과 자동 OPTIONS는 작업 이름이 없다.

진입 중 오류를 반환하면 뒤의 미들웨어와 핸들러를 호출하지 않는다. 응답이 결정되면 진입한 미들웨어의 `observe(&RequestInfo, status)`를 역순으로 실행한다. 관찰자는 응답이나 커밋 결과를 바꾸지 않는다. unwind 빌드에서 처리기 패닉은 같은 요청 ID의 500 응답으로 바뀐다. [404·405·오류와 호출 순서](../crates/nuages/tests/storage/http_contract/middleware.rs)

본문을 받는 앱 경로에는 `.body_limit(bytes)`와 `.read_timeout(duration)`으로 더 작은 한도를 지정할 수 있다. 앱의 전역 한도와 경로별 한도 중 작은 값이 적용된다. SQL과 외부 I/O는 각각의 [기한](DATABASES.md#서비스의-기한과-결과-스트리밍)을 사용한다.

#### 경로에서 선택한 요청 헤더

`Route::header`로 선언한 공개 헤더만 `RequestInfo::header`와 `Context::header`에서 읽는다. 이름은 대소문자를 구분하지 않는다. 미선언·생략한 값과 미등록 경로에서는 `None`을 반환한다. `Accept-Language` 원문과 앱이 선택한 `language()`는 다를 수 있다.

```rust
Route::get("build", "/build/", build_schema, |ctx| async move {
    ctx.json(build_info(ctx.header("X-Client-Version")))
})
.header(HeaderParam::text("X-Client-Version").required().max_len(24))
.header("Accept-Language")
.header("If-None-Match")
```

문자열 이름만 쓰면 선택 항목이다. 값은 인쇄 가능한 ASCII 한 줄이며 빈 값도 제출로 본다. 같은 이름의 여러 줄, 필수 헤더 누락, 길이 초과는 Host 확인 뒤 미들웨어 진입 전에 400으로 거절한다. 쉼표로 구분된 한 줄은 그대로 전달한다. OpenAPI에 헤더의 필수 여부와 길이를 표시한다. 수동 헤더 선언에서는 `If-None-Match`나 `Idempotency-Key`에 따른 동작과 교차 출처 전송 허용을 앱이 별도로 정한다.

인증·쿠키·CSRF·Host·Origin·전송 제어 등 예약된 이름은 등록할 수 없다. 서명 웹훅은 기존 전용 헤더 선언을 쓴다. `RequestInfo`의 디버그 출력은 값을 숨긴다. 앱 고유의 비밀 헤더도 이 목록에 넣지 않고, 미들웨어에서는 인증 전 입력을 권한 근거로 쓰지 않는다. [헤더 선언과 요청 검사](../crates/nuages/tests/storage/http_contract/middleware/headers.rs)

#### 변경되지 않은 JSON 응답 확인하기

[Shop의 주문 진행 상태](../examples/shop/src/routes/checkout.rs)처럼 같은 값을 자주 확인하는 `Route::get` 또는 `Route::get_typed`에 `.conditional()`을 선택할 수 있다. GET과 HEAD 모두 먼저 인증, 권한, 핸들러와 성공 응답 검사를 수행한다. 200의 실제 JSON 바이트로 약한 `ETag`를 만든다. 이전 값과 현재 값이 같을 때 본문 전송량을 줄이지만 DB 조회 횟수는 그대로다.

- `If-None-Match`에 이전 태그를 보내면 [약한 비교](https://www.rfc-editor.org/rfc/rfc9110.html#section-13.1.2)를 적용한다. 목록 중 하나가 일치하거나 값이 `*`이면 승인된 200 응답을 본문 없는 304로 바꾼다. 값이 다르거나 문법이 잘못되면 200을 유지한다. 현재 보이지 않는 행은 기존 권한 결과를 반환한다.
- 304의 `Content-Length`는 같은 [200 응답이 가졌을 바이트 수](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.6)다. 기본 `Cache-Control: private, no-store`를 유지한다. 브라우저가 응답을 저장하고 재검증할 것이라고 가정하지 않는다. 새 본문이 필요하면 조건 없이 다시 조회한다.
- [Shop의 선택형 주문 클라이언트](../examples/react/README.md#주문-승인-상태-확인하기)는 이전 응답에서 받은 태그 하나만 보낸다. 200과 304에서 `ETag`를 확인하고 304 본문은 파싱하지 않는다. 세션과 조회 조건이 유지될 때에만 탭에서 기억한 승인 상태를 재사용한다.
- 자동 처리를 선택하면 같은 요청 헤더를 `.header(...)`로 등록하지 않는다. 핸들러에서 `ETag`를 덮어쓰지 않는다. 교차 출처 앱은 해당 경로와 출처의 CORS 허용 헤더에 `If-None-Match`를 추가해야 태그를 읽고 전송할 수 있다. [실행 사례](../crates/nuages/tests/storage/http_contract/middleware/conditional.rs)

#### 브라우저별 화면 설정 저장하기

같은 계정의 휴대전화와 노트북이 도서 목록을 서로 다르게 표시할 수 있다. [Books의 선택형 설정](../examples/books/examples/preferences/app.rs)은 `App::session_key`로 로그인한 브라우저에 저장할 값 하나를 선언한다.

```rust
use nuages::prelude::*;

const PUBLIC_ONLY: SessionKey<bool> = SessionKey::new("library.public-only.v1");
let app = books_app::app().session_key(PUBLIC_ONLY);

// GET이나 HEAD 핸들러에서 읽는다.
let public_only = ctx.session_get(PUBLIC_ONLY).await?.unwrap_or(false);

// 변경 요청에서는 바인딩과 업무 검사를 마친 값을 저장한다.
ctx.session_set(PUBLIC_ONLY, &public_only).await?;

// 초기화 요청에서는 이전 값을 읽지 않고 지울 수 있다.
ctx.session_remove(PUBLIC_ONLY).await?;
```

- **등록과 이전**. 계정 설정이 필요하다. 앱 안에서 이름이 겹치면 시작 전에 거절한다. 첫 키를 등록하면 `session_values` 모듈이 추가된다. 앱의 `migrations make`, `plan`, `apply`로 적용한다. 기존 계정 테이블과 이력은 유지한다. 추가 키마다 새 테이블이 생기지 않는다. 적용한 모듈을 제거하는 작업은 별도로 검토한다.
- **수명**. 쿠키 값이나 세션 ID를 앱에 전달하지 않는다. 같은 계정의 다른 로그인, 로그인 전 방문자와 API 토큰은 이 설정을 공유하지 않는다. 로그아웃이나 권한 회수로 세션이 삭제되면 연결된 값도 삭제된다. 만료 시점부터 읽을 수 없고 만료된 세션을 정리할 때 저장값이 함께 사라진다. [계정과 브라우저 세션](SECURITY.md#브라우저-세션과-요청)
- **저장 경계**. 각 호출은 세션을 다시 검사하는 독립된 짧은 DB 작업이다. 업무 트랜잭션이나 연결을 점유한 조회를 마친 뒤 호출한다. `session_set`은 마지막 커밋이 남는다. [Books의 선택 전환](../examples/books/examples/preferences/app.rs)처럼 같은 세션에서 값을 읽고 수정할 때는 `ctx.session_update(PUBLIC_ONLY, |previous| Ok(!previous.unwrap_or(false))).await?`로 묶는다. 잠금 안에서 이전 값을 확인하고 짧은 계산만 한다. `session_take`는 한 요청이 기존 값을 읽고 지우면 다른 요청에는 남은 값이 없다. 읽은 뒤 응답이 유실될 수 있으므로 작업 전달에는 쓰지 않는다. 두 호출 모두 쓰기가 허용된 요청에서만 사용할 수 있고 해석 오류가 나면 원래 값을 유지한다. 여러 요청의 조회·수정, 주문 데이터와 설정 변경을 함께 커밋해야 한다면 별도 업무 모델과 명령을 사용한다.
- **형식과 범위**. 값은 DB에 JSON으로 저장한다. 반환값 `None`은 저장값이 없다는 뜻이고 `SessionKey<Option<T>>`에 저장한 JSON null은 `Some(None)`이다. 형식이 바뀌면 새 이름을 쓰거나 `Error::SessionValue`를 처리하고 명시적인 변경 요청에서 기존 키를 제거한다. 비밀값·권한·조직 소속은 저장하지 않는다. 앱이 적절한 입력 크기와 유효 범위를 정한다. 설정값으로 화면을 바꿔도 데이터 접근 권한은 매 요청에서 검사한다.

#### 요청 상태와 응답 헤더

`Middleware::provide`가 반환한 타입은 뒤 미들웨어의 `request.request_data::<T>()`와 뷰의 `ctx.request_data::<T>()`에서 빌려 쓴다. 타입 하나에 공급자 하나만 등록한다. 다른 요청의 값은 보이지 않는다.

```rust
struct Started(std::time::Instant);

let timing = Middleware::provide(|_| async { Ok(Started(std::time::Instant::now())) })
    .on_response(|request, _, headers| {
        if let Some(when) = request.request_data::<Started>() {
            headers.set("X-App-Elapsed-Ms", &when.0.elapsed().as_millis().to_string())?;
        }
        Ok(())
    });
let app = App::new("Reports").middleware(timing);
```

- 응답 경로는 진입한 순서의 역순으로 `on_response`와 `after`를 호출한다. 조기 거절, 오류와 처리 중 종료 응답도 실제 상태를 전달한다. 요청 ID는 전체 처리에서 동일하다. 응답이 만들어지기 전 요청 처리가 폐기되면 진입한 미들웨어의 `on_cancel`만 역순으로 정리한다. 응답 본문 전송이 끝났다는 알림은 아니다.
- `Response::with_header`와 같은 `X-App-*`·`Server-Timing`·`ETag`·`Last-Modified`만 추가할 수 있다. 원래 응답과 더 안쪽에서 이미 설정한 값이 우선한다. 잘못된 설정으로 실패한 콜백의 추가 헤더는 버리고 원래 상태와 커밋을 유지한다. 버전이 있는 공용 정적 자산에는 요청별 추가 헤더를 넣지 않는다.
- [Shop의 수신 처리 시간](../examples/shop/src/delivery.rs)과 [취소·동시 요청 검사](../crates/nuages/tests/storage/http_contract/middleware/lifecycle.rs)를 참고한다.

#### 입력을 공개하거나 다른 시스템과 연결할 때

- `public()`은 읽기에만 사용한다. [Agenda 문의](../examples/agenda/src/inquiries.rs)처럼 `FormView::guest()`를 명시하면 로그인 전에도 현재 브라우저 세션으로 제출할 수 있다. 허용 출처·세션·CSRF를 확인한다. HTML과 JSON이 하나의 폼 이름으로 호출 한도를 공유한다. [스펙과 재시도](SECURITY.md#비회원-양식과-서버-알림)
- 서버 간 알림에는 `Route::webhook`과 `Webhook::new`로 고정 POST 주소와 검증기·운영 계정을 선언한다. 서명한 원문 검증을 통과한 뒤에만 지정된 계정으로 처리한다. [Shop의 구현과 수신 확인](../examples/shop/README.md#배송사-알림과-재전송)
- `rate_limit`은 일반 인증 경로에서 계정별로, 비회원 폼에서 세션별로 각 앱 프로세스 안에서 적용한다. 여러 인스턴스가 같은 한도를 공유해야 하면 게이트웨이 또는 공용 저장소에서 제한 키, 기간, 원자적 갱신과 장애 시 동작을 정한다. 미들웨어의 완료 콜백에서 저장 작업을 재실행하지 않는다.

### 본문 한도와 파일

일반 JSON과 URL 인코딩 폼은 [요청 처리](../crates/nuages/src/web/dispatch.rs)에서 본문을 메모리에 모으므로 기본 한도를 2 MiB로 둔다. Axum의 기본 추출 한도와 같은 크기를 [앱 설정](../crates/nuages/src/app.rs)에서 직접 지정한다. `App::body_limit(bytes)`로 조정한다. 본문을 읽는 시간은 `App::read_timeout(duration)`으로 정하며 기본은 30초다. 초과하면 각각 413과 408을 반환한다. 이 값은 DB 문자열이나 응답 크기를 제한하지 않는다. multipart는 별도 [이미지 설정](FILES.md)을 사용한다.

- 본문을 읽을 때는 원래 요청의 메서드·헤더·확장 정보와 경로별 한도를 보존한다. 본문만 새 요청으로 감싸면 사용자가 지정한 제한이 사라질 수 있다. 특정 추출기의 기본값을 전체 서버나 제품의 공통 상한으로 설명하지 않는다. [Axum 기본 한도](https://docs.rs/axum/latest/axum/extract/struct.DefaultBodyLimit.html) · [관련 실험](RESEARCH.md)
- 길이 초과, 전송 중단, 형식 불일치, 구문 오류를 구분한다. 모든 읽기 오류를 413으로 바꾸지 않는다. 파일 업로드는 요청 전체, 개별 파일, 개수, 압축 해제 후 용량과 임시 공간의 책임을 구분한다. 실제 노출 경로에서 적용 위치와 조정 방법을 밝힌다. [파일 업로드 지침](https://cheatsheetseries.owasp.org/cheatsheets/File_Upload_Cheat_Sheet.html)
- 대표 이미지의 수신은 Axum, 임시 보관은 tempfile, 변환은 image, 로컬 저장은 object_store를 우선 사용한다. 전체 본문을 메모리에 올리지 않고 원래 요청의 필드와 한도 정보를 유지한다. [구현 경계와 실패 처리](FILES.md)

## 3. 응답과 오류

### 응답 헤더와 내려받기

`Response::with_header(name, value)`는 `ETag`, `Last-Modified`, `Server-Timing`과 `X-App-*`를 설정한다. 쿠키, 캐시 정책, `Content-Type`, CORS·보안 헤더와 요청 ID는 기존 처리기가 관리한다. 앱이 공개해도 되는 값만 사용한다. `ETag`를 추가해도 조건부 요청 처리나 공유 캐시가 자동으로 켜지지 않는다.

```rust
let report = Route::download("reports.export", "/reports/", |ctx| async move {
    let user = ctx.require_user()?;
    if !user.can("reports.export") {
        return Err(Error::Forbidden);
    }
    let chunks = futures_util::stream::iter([Ok(b"report\n".to_vec())]);
    Response::stream_attachment("report.txt", chunks)?
        .with_header("X-App-Report", "summary")
});
```

- `Route::download`는 `application/octet-stream` 응답과 파일 이름을 요구한다. `Response::stream_attachment`는 `Stream<Item = nuages::Result<Vec<u8>>>`을 받아 클라이언트가 읽는 속도에 맞춰 전달한다. 예제의 스트림 생성에는 앱의 `futures-util` 의존성을 사용한다. 이름은 경로 없이 영숫자, 밑줄, 하이픈과 영숫자 확장자로 구성한다. 기존 JSON 첨부 파일과 같은 255바이트 파일명 한도를 적용한다.
- 인증과 데이터 선택은 응답을 반환하기 전에 마친다. 이미 전송을 시작한 후 스트림이 실패하면 본문을 중단한다. 성공 상태가 오류 상태로 바뀌거나 저장이 다시 실행되지 않는다. `HEAD`는 동일한 진입 조건을 검사하고 본문을 소비하지 않는다. 미들웨어의 완료 상태는 **응답 결정**을 나타내며 파일 전체 전달을 보장하지 않는다.
- `csv` 기능을 선택하면 `Route::csv`와 `Response::csv_attachment("items.csv", ["id", "name"], rows)`를 사용할 수 있다. UTF-8 `text/csv`이며 첫 행과 행별 열 개수를 배열 크기로 맞춘다. [CSV 인코더](https://docs.rs/csv/1.4.0/csv/struct.WriterBuilder.html)가 따옴표와 줄바꿈을 처리한다. 셀의 원문을 유지하므로 스프레드시트에서 열 파일의 사용자 입력은 [소비 프로그램의 해석](https://owasp.org/www-community/attacks/CSV_Injection)에 맞게 앱이 처리한다.
- [Supply 재고 현황](../examples/supply/src/inventory.rs)은 허용한 관리자 열에서 부족한 상품의 한 페이지만 읽는다. 같은 페이지의 원문 JSON과 직원용 CSV를 별도 링크로 제공한다. 다운로드 중에는 조회용 트랜잭션을 유지하지 않는다. [헤더·스트림·오류 검사](../crates/nuages/tests/storage/http_contract/middleware.rs)

게시글 목록에서 독자가 볼 수 있는 응답 예다. 작성자와 게시글 ID는 문자열이고 `version`은 낙관적 잠금에 쓰는 정수다. 조건부 공개 필드는 호출자가 읽을 수 있을 때만 등장한다.

```json
{
  "items": [{
    "id": "17",
    "title": "첫 글",
    "content": "안녕하세요",
    "author": {"id": "3", "username": "writer"},
    "published": true,
    "version": 2
  }],
  "page": 1,
  "has_next": false
}
```

| 문제 | HTTP 상태 | 코드 예시 |
| --- | --- | --- |
| 본문 구문 오류, 중복 단일 키, 잘못된 URL 인코딩 | 400 | `invalid_request` |
| 유효한 인증 필요 | 401 | `login_required` |
| CSRF, 작업·필드 권한 위반 | 403 | `csrf_failed`, `forbidden` |
| 없는 경로·키 또는 범위 밖의 객체 | 404 | `not_found` |
| 경로는 있으나 메서드 미지원 | 405 | `method_not_allowed` |
| 본문 수신 시간 초과 또는 앱이 지정한 [저장 기한](DATABASES.md#서비스의-기한과-결과-스트리밍) 만료 | 408 | `request_timeout` |
| 저장 작업의 명시적 취소 | 408 | `request_cancelled` |
| 중복 키, 제약 위반, 기대 버전 충돌, 앱의 업무 충돌 | 409 | `duplicate`, `constraint`, `stale_version`, `insufficient_stock` |
| 요청 크기 초과 또는 지원하지 않는 형식 | 413, 415 | `body_limit`, `unsupported_media` |
| 필드·객체 검증 실패 | 422 | `validation_failed` |
| 요청 빈도 제한 | 429 | `rate_limited` |
| 내부 오류, 커밋 결과 불명 | 500 | `internal`, `commit_unknown` |
| 일시적인 과부하·풀 대기 기한 초과 | 503 | `unavailable` |

기본 오류 표현은 [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457.html)을 바탕으로 한다. 안정적인 `code`, 오류 목록과 요청 식별자를 확장 필드로 사용한다. 오류 목록의 순서는 보장하지 않는다. 개별 `path`는 상위 필드부터 하위 필드·배열 인덱스까지 순서대로 기록한다. 메시지 번역, 드라이버명, 예외 문자열은 API 계약이 아니다. 예제에서 `type`은 공개 주소가 정해지기 전의 상대 URI다.

```json
{
  "type": "/problems/validation_failed",
  "title": "입력을 확인하세요.",
  "status": 422,
  "code": "validation_failed",
  "errors": [{"path": ["title"], "code": "too_long", "params": {"max": 120}}],
  "request_id": "req_example"
}
```

401 응답의 `WWW-Authenticate`는 세션 경로에서 `Session realm="Nuages"`, 토큰 전용 경로에서 `Bearer realm="Nuages"`다. 유효한 토큰에 해당 작업이 허용되지 않으면 403이다. 변경 요청에서 유효한 세션 쿠키나 CSRF 토큰이 누락되면 403이 먼저 발생할 수 있다. 요청 횟수를 초과하면 429와 함께 `Retry-After`에 남은 대기 시간(초)을 전달한다. [오류 응답 구현](../crates/nuages/src/web/response.rs) · [HTTP 401](https://www.rfc-editor.org/rfc/rfc9110.html#name-401-unauthorized) · [HTTP 429](https://www.rfc-editor.org/rfc/rfc6585.html#section-4)

리소스를 변경한 뒤 현재 사용자의 조회 범위에서 대상이 사라지면 JSON 경로는 204로 응답한다. 204 응답에는 본문이 없다. HTML 경로는 허용된 화면으로 303 이동한다.

게시판의 수정·승인은 JSON 본문, HTML 변경은 숨은 입력에 `version`을 제출한다. API 삭제는 `DELETE /api/articles/17/?version=2`처럼 쿼리에 기대 버전을 담는다. 중간 서버마다 본문 처리 방식이 다를 수 있어 DELETE 본문에 의존하지 않는다. 이 예시에서 기대 버전을 생략하면 422, 수정 권한이 있는 대상의 버전이 다르면 409다. 현재 기대 버전은 `If-Match` 헤더로 받지 않는다. [DELETE 의미](https://www.rfc-editor.org/rfc/rfc9110.html#name-delete) · [If-Match](https://www.rfc-editor.org/rfc/rfc9110.html#name-if-match)

키와 참조는 JSON에서 십진 문자열이다. 모델의 일반 `i64` 필드도 전체 정밀도를 유지하도록 정규 십진 문자열로 주고받는다. 낙관적 잠금용 `Revision`은 JSON 정수다. [저장 값의 계약](DATABASES.md)

## 4. 화면과 관리자

- [HTML 렌더러](../crates/nuages/src/ui/mod.rs)는 확장자가 없는 프로젝트 템플릿까지 HTML 자동 이스케이프를 적용한다. `Resource::detail_template`으로 이름을 선택하고 `App::template`으로 내용을 등록한다. HTML을 켠 앱에서 선택한 상세 템플릿이 없거나 문법이 잘못되면 앱 구성 단계에서 실패한다.
- 외부 모델에 `Policy<MySite>`를 구현한 앱은 `Resource::<Article, MySite>`와 `ListView<Article, MySite>`로 같은 정책을 선택한다. `narrow`는 호출할 때마다 기존 조건에 AND로 추가된다. HTML과 JSON은 행·필드 정책을 통과한 데이터만 받는다. [Press 정책과 템플릿](API.md#다른-크레이트의-모델에-프로젝트-정책-적용하기)
- 폼은 초기값과 제출값, 권한으로 허용한 입력, 위젯, 필드·객체 오류를 묶는다. 검증 실패는 원래 화면에서 수정할 수 있게 하고 비밀번호와 접근 토큰을 다시 채우지 않는다.
- [선택 입력의 저장 규칙](MODELS.md#p6-선택-입력의-저장-의미)에 따라 미결정·예·아니요를 별도로 표시하고, 빈 메모는 값 없음과 빈 문자열을 구별한다. 복수 선택·목록 입력을 추가할 때는 오류 위치를 보존한다. 레이블 연결, 키보드 이동, 오류 요약과 해당 입력으로 이동하는 경로를 기본 위젯에 둔다. [레이블](https://www.w3.org/WAI/tutorials/forms/labels/) · [오류 안내](https://www.w3.org/WAI/tutorials/forms/notifications/)
- 서버가 Unicode scalar로 정한 길이를 HTML `maxlength`에 그대로 복사하지 않는다. UTF-16과의 차이를 고려하고 한글 입력 조합 도중 잘라내지 않는다. 한국어·영어의 메시지가 달라도 필드 경로와 오류 코드는 같다. [문자열 길이와 HTML](https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#attr-fe-maxlength)
- 관리 화면은 등록한 리소스의 목록, 검색, 필터, 생성·수정과 허용된 작업을 제공한다. 직원 자격과 `can_admin`이 모두 필요하다. 관리 목록은 정책으로 허용된 열을 표시하고, `Admin::column`으로 열을 지정하면 선언한 순서대로 보여 준다. 허용된 항목에는 [변경 이력](#변경-이력) 화면을 추가할 수 있다.
- 일괄 승인은 선택한 항목마다 `selected=id:version`을 반복해 제출한다. 중복 ID를 거부하고 개별 승인 명령과 같은 권한·버전·감사·알림 처리를 호출한다. 항목별 트랜잭션과 성공·거부·충돌을 구분하며 숨겨진 대상의 존재를 알리지 않는다. 선택 전체를 한 SQL로 갱신하지 않는다.
- `ListView::get`과 `ctx.objects().page(...)`는 등록한 리소스의 허용 필드를 선택한다. 직접 만든 응답을 `ctx.json`에 전달할 때는 앱이 공개할 값을 먼저 선별한다.

### P10 앱별 화면과 API

[버전별 예약 API](../crates/nuages/tests/storage/http_contract.rs)는 같은 주소에 부분 수정, 전체 교체와 삭제를 등록한다. PATCH와 PUT의 입력은 `type: object`, 명시적 `properties`와 `additionalProperties: false`를 사용한다. PUT은 모든 필드를 `required`에 포함해야 한다. 핸들러 전에 [선언된 요청 제약](#직접-작성한-json-경로의-계약)을 확인한다. 요청 타입으로의 변환과 업무 검사는 앱에서 처리한다. 이 예제의 쓰기에는 인증과 세션별 CSRF 검사가 적용된다.

경로에 `.version("v1").deprecated("2026-07-01", "2027-07-01")`을 붙이면 `API-Version`, `Deprecation`과 `Sunset` 헤더 및 OpenAPI에 버전과 일정이 표시된다. 날짜는 UTC 자정 기준이다. 버전마다 URL, 입력과 유지 기간을 앱이 정한다. 이 선언이 다른 URL을 등록하거나 종료일에 자동으로 요청을 거부하지 않는다.

[두 앱이 같은 이름의 부분 템플릿을 쓰는 예제](../crates/nuages/tests/storage/assets.rs)에서 `.template_in("agenda", "detail.html", source)`는 `agenda/detail.html`을 등록한다. `{% include './card.html' %}`은 같은 디렉터리의 파일을, `{% include 'press/card.html' %}`은 다른 앱의 파일을 고른다. `.template("agenda/card.html", override_source)`로 프로젝트에서 해당 조각만 교체할 수 있다. 기본 화면을 확장하는 `base.html`은 `{% extends 'nuages/base.html' %}`로 원본을 상속한다. 앱 내 동일 경로의 중복 등록과 `nuages/` 원본 교체는 거부한다.

HTML 앱은 `.asset("venue", "css/site.css", include_bytes!("css/site.css"))`로 배포할 바이트만 등록한다. `{{ asset_url('venue/css/site.css') }}`, `ctx.asset_url("venue/css/site.css")?`와 `project.asset_url(...)`이 같은 URL을 만든다. [이름 공간의 파일 이름과 내용](../crates/nuages/src/assets.rs)이 바뀌면 그 공간의 버전이 함께 바뀐다. CSS의 상대 경로도 같은 버전을 참조한다. 대소문자만 다른 경로와 파일·디렉터리 충돌은 등록 단계에서 거부한다.

`nuages collectstatic release-01`은 프로젝트 바로 밑의 **새 디렉터리**에 등록한 바이트와 기본 CSS만 수집한다. 배포 서버의 `/static/`을 이 디렉터리에 연결한다. 업로드나 소스 디렉터리를 순회하지 않는다. [macOS와 Linux의 수집기](../crates/nuages/src/assets/collect.rs)는 기존 경로나 링크를 교체하지 않는 파일 시스템의 원자적 이름 변경을 요구한다. 같은 대상에 동시에 발행하면 하나만 성공한다. API 전용 사이트는 이 자산을 제공하거나 수집하지 않는다.

[별도 포트의 프런트엔드 예제](../crates/nuages/tests/storage/http_contract/cors.rs)는 읽기와 변경에 필요한 허용 범위를 나눠 등록한다.

```rust
app.cors("http://127.0.0.1:5173", &["session", "count"], &[])
   .cors("http://127.0.0.1:5173", &["login", "book"], &["Content-Type", "X-CSRF-Token"])
```

메서드별 경로 이름과 정확한 출처를 사용한다. 자동 API는 `.cors("https://store.example", &["catalog.v1.items_list"], &[])`처럼 전체 이름으로 허용한다. v2는 별도로 설정해야 한다. 같은 출처에 전체 이름과 짧은 별칭을 중복 지정하면 등록이 거절된다. 임의로 지정한 공개 작업 ID는 CORS 대상에 추가되지 않는다. [경로별 확인 사례](../crates/nuages/tests/storage/routes.rs)

HTTPS와 루프백 HTTP만 허용한다. 브라우저의 OPTIONS 사전 요청은 업무나 로그인 한도를 소비하지 않는다. 쿠키를 보내는 프런트엔드는 `credentials: "include"`와 세션별 CSRF를 함께 사용한다. CORS를 설정해도 브라우저의 SameSite·타사 쿠키 정책은 유지된다.

`Route::rate_limit(30, Duration::from_secs(60))`은 인증이 끝난 사용자와 작업별로 고정 구간을 센다. 구간이 끝나기 전에 한도를 넘으면 `429`와 남은 초를 `Retry-After`에 돌려준다. 요청 준비에서 거부한 시도는 세지 않고 핸들러에 진입한 요청은 업무가 실패해도 센다. 라우터 인스턴스의 메모리를 쓰므로 여러 서버가 자동으로 한도를 공유하지 않는다. 로그인 보호와 본문 제한은 별도로 설정한다.

[공통 변경 명령](API.md#p10-자동-처리를-교체하는-경계)을 사용하면 생성과 수정 중 한쪽만 바꿀 수 있다. 예를 들어 [Agenda 좌석 변경](../examples/agenda/src/workshops/bookings.rs)은 요청한 좌석 변경과 비공개 사유 저장을 한 번에 처리한다. 독립적인 HTML 제출에는 [`FormView::submit_at`](MODELS.md#모델-없는-입력-폼)을 쓸 수 있다.

공개 API의 버전별 지원 기간은 앱이 정한다. [HTTP 검사](../crates/nuages/tests/storage/http_contract.rs)에서 권한 오류·충돌·호출 제한과 버전 헤더를 명세에 대조한다. 직접 작성한 JSON 서비스에 [성공 응답 검사](#직접-작성한-json-경로의-계약)를 적용한다. 범용 SDK는 발행하지 않는다. [Board용 생성기](../examples/react/generate.js)는 명세에서 해당 클라이언트의 여섯 작업을 선택한다. 동적 권한에 따라 응답 필드가 생략될 수 있다.

### 앱에서 템플릿 필터 만들기

[Agenda 문의함](../examples/agenda/src/inquiries.rs)은 저장된 접수 시각과 JSON 응답을 UTC로 유지하고, 담당자가 보는 화면에서만 서울 시각으로 바꾼다. 앱이나 `App::module`의 설치 함수에서 한 값을 변환하는 동기 함수를 등록한다.

```rust
let app = app.template_filter("agenda_received", |at: UtcDateTime| {
    let (date, time) = at.to_local("Asia/Seoul")?;
    Ok(format!("{date} {time} KST"))
});
```

```html
<time datetime="{{ item.received_at }}">{{ item.received_at|agenda_received }}</time>
```

- 입력 타입은 `serde::de::DeserializeOwned`, 성공 결과는 `serde::Serialize`를 구현한다. 필터는 `nuages::Result`를 반환한다. 권한에 맞게 준비한 데이터에서 표시만 변환한다. DB 접근, 외부 전송과 쓰기는 요청 처리 단계에서 마친다.
- 결과는 일반 데이터로 전달하며 HTML 자동 이스케이프를 유지한다. URL을 렌더링할 때는 마지막에 `local_url`을 적용한다. 입력 누락, 타입 불일치와 필터 오류는 응답에 내부 값과 오류 내용을 포함하지 않고 500으로 처리한다. 명시적인 null은 `Option<T>`로 받을 수 있다.
- 이름은 영문자나 밑줄로 시작하고 영문자·숫자·밑줄만 쓴다. 각 모듈의 이름을 앞에 붙이면 같은 앱에서 충돌을 줄일 수 있다. 내장 필터, `nuages_` 계열과 `local_url`·`local_date` 같은 프레임워크 이름은 예약돼 있다. `nuages check`는 잘못된 이름, 예약어, 중복을 구분하며 중복이면 두 등록 위치를 알려 준다.
- 앱마다 별도 필터를 구성한다. HTML 경로가 없는 앱과 `api_only()`는 템플릿과 필터를 불러오지 않는다. [필터와 진단 검사](../crates/nuages/tests/storage/routes/filters.rs)

### 모델별 관리 작업과 표시

일반 HTML 목록과 상세 화면은 현재 사용자에게 공개한 값 중 비어 있지 않은 첫 문자열 필드를 제목으로 사용한다. 본문에서는 그 필드만 한 번 생략한다. 문자열 필드가 없으면 `#`와 객체 키를 제목으로 사용하며, 같은 값을 가진 외래키도 이름과 함께 표시한다. [표시 항목 만들기](../crates/nuages/src/resource/http.rs)

기본 관리 화면에서 `Admin::action_label_for(작업, 표시명)`을 지정하면 단건과 일괄 버튼에 같은 업무 이름을 표시한다. 이름을 생략하면 일반 관리자는 등록한 작업의 URL 조각을 사용한다. [메모 앱 예제](../crates/nuages/tests/custom_app.rs)는 `resolve` 경로에 `Resolve note`를 표시하고 선택한 항목마다 성공(`completed`)과 버전 충돌을 구분한다. 언어를 바꾸면 현재 목록의 검색어·페이지와 해당 모델에서 허용한 필터를 보존한다.

### 게시물의 표시 역할 선택하기

[Board](../examples/board/src/lib.rs)와 새로 생성한 게시판은 모델 열과 작업을 직접 연결한다. `Editorial::new`의 두 문자열 열은 제목과 본문이다. 작성자·별도 메모·게시 상태는 필요한 경우에만 선택한다.

```rust
let reader = nuages::Editorial::new(Article::TITLE, Article::CONTENT)
    .byline(Article::AUTHOR)
    .aside(Article::REVIEW_NOTE)
    .publication(Article::PUBLISHED, PUBLISH);
let posts = posts.pages("/articles/").editorial(reader);
```

- `byline`에는 `username`을 읽도록 선언한 계정 참조를 지정한다. `aside`는 상세 화면에 표시할 문자열 열이다. 템플릿은 각 역할의 별칭으로 이미 권한을 확인한 응답 값을 읽는다. 필드가 가려졌을 때 원본 모델에서 값을 다시 가져오지 않는다.
- `publication`은 불리언 열과 등록한 작업을 연결한다. URL 조각을 바꿔도 작업이 같으면 게시 문구와 기본 `published` 결과를 유지한다. 관리자에서 작업 이름을 직접 설정하면 해당 이름과 일반 완료 표시를 사용한다. 필터로도 선언한 상태 열은 관리자에게 보이는 초안만 센다. 상태 열의 집계를 허용하지 않은 직원에게는 초안 합계를 표시하지 않는다.
- 여러 필터가 있을 때 일반 관리자의 기본 불리언은 선언 순서로 선택한다. 게시물 화면이 명시적으로 선택한 상태 열만 게시 의미를 갖는다. 중복된 역할 열이나 읽기 불가 열, 미등록 게시 작업은 앱 등록 단계에서 거부한다. [별칭과 직원별 화면 검증](../crates/nuages/tests/storage/admin/editorial.rs)
- 일반 필드 이름과 작업 경로만으로 게시 상태를 추론하지 않는다. 템플릿의 작업·수정·삭제 주소는 서버가 권한 확인 후 생성한다. `action_url`처럼 이름이 같은 데이터 열의 값을 폼 제출 주소로 해석하지 않는다.

### 여러 모델을 묶는 관리 홈

```rust
let app = App::new("Library")
    .accounts(Accounts::username())
    .admin_site("/admin/")
    .mount(Resource::<Book>::new().admin(
        Admin::at("/admin/books/").group("Catalog").label("Books"),
    ));
```

`admin_site`는 등록된 관리자 목록을 모은다. 먼저 리소스를 등록해도 된다. `Admin::group`을 생략하면 리소스 네임스페이스로 분류한다. 현재 계정이 들어갈 수 있는 관리자와 그 관리자의 부가 페이지를 표시하고 생성 권한이 있어야 추가 링크가 나타난다. 목록, 상세, 변경 경로는 요청마다 권한을 확인한다. 기존 URL은 자동으로 덮어쓰지 않으며 API 전용 구성은 홈을 등록하지 않는다.

`Policy::STAFF_PERMISSIONS`를 사용하면 **내 기본 권한**에 현재 직원이 해당 관리 화면에서 쓸 수 있는 모델 권한을 표시한다. 조회·추가·수정·삭제 중 부여된 권한을 표시하고 조회 전용 관리자에는 변경 권한을 표시하지 않는다. 개별 행의 수정·삭제와 별도 업무 동작은 해당 행의 정책을 다시 확인한다. 앱이 직접 정한 역할을 기본 CRUD 권한으로 추정하지 않는다. [직원별 관리 홈과 API 검사](../crates/nuages/tests/storage/admin/staff.rs)

조직이 필요한 앱은 `.admin_site_for::<Office>("/review/{org}/")`로 해당 조직의 관리자만 모을 수 있다. 각 리소스의 실제 회원과 역할을 확인한 뒤 같은 조직 키를 모든 링크에 유지한다. 다른 조직이나 전역 관리자를 한 화면에 섞지 않는다. 일반 앱에는 조직 등록이 필요 없다. [관리 홈 구현](../crates/nuages/src/resource/site.rs) · [조직 예제](../crates/nuages/tests/storage/organization_routes.rs)

**내 최근 작업**은 지금 이 홈에서 관리할 수 있고 변경 이력을 켠 리소스에서 본인이 완료한 작업을 최근 10건까지 표시한다. 추가·수정·삭제와 앱이 기록한 작업의 시각, 리소스 이름, 작업명만 제공한다. 같은 리소스 명령을 사용한 API의 변경도 포함된다. 현재 조직과 일치하는 기록만 사용하고, 조직 기록을 켠 이후에는 소속을 확인할 수 없는 옛 기록을 섞지 않는다.

행을 삭제해도 내 삭제 기록은 남는다. 삭제된 행의 조회 권한과 필드 가시성을 복원할 수 없으므로 홈에서는 대상 키, 입력값, 변경 열과 요청 ID를 제공하지 않는다. 다른 운영자를 포함한 특정 행의 기록은 [상세 이력](#변경-이력)에서 권한을 다시 확인한다. 10건은 홈의 표시 범위이며 저장한 이력은 유지한다. [관리자별 예제](../crates/nuages/tests/storage/admin/staff.rs)

관리자 전용 화면에서 [모델별 기본 CRUD](SECURITY.md#작은-앱에서-시작하는-권한)를 선택할 수 있다. 쓰기 가능한 관리자 상세에서 삭제 권한이 있으면 확인 폼이 나타난다. `POST {id}/delete/`는 세션·CSRF, 관리자와 삭제 권한, 선언된 버전을 다시 확인하고 성공하면 관리자 목록으로 돌아간다. 공개 삭제 주소나 API를 따로 열 필요가 없다.

권한 편집은 전역 홈의 [직원별 권한](SECURITY.md#직원별-권한을-지정하는-방법)에서 연다. 명시적으로 위임한 관리자만 기존 직원의 계정을 검색하고 기본 정책을 켠 모델의 직접 권한을 저장한다. 주소는 전역 홈 뒤에 `permissions/`를 붙인다. 조직별 회원 역할과 앱이 직접 작성한 정책은 이 화면에서 변경하지 않는다.

### P12 조직별 관리자

일반 리소스의 `search`를 여러 번 호출하면 볼 수 있는 검색 열 중 하나 이상에서 일치할 때 표시한다. 관리 화면은 검색·필터·정렬 열과 여러 작업을 따로 지정한다. [회원 자격을 등록한 자동 리소스](SECURITY.md#조직별-자동-리소스)와 [별도 주문 서비스](SECURITY.md#조직과-주문) 양쪽에서 조직을 선택할 수 있다.

#### 여러 작업과 실패 단위

`Resource::action`을 반복해 서로 다른 동작 이름과 URL을 등록한다. API가 있으면 각 `POST {id}/{slug}/`가 별도 문서와 같은 버전 검사를 갖는다. 관리자에서 허용할 단건은 `Admin::action`, 선택 처리는 아래 둘 중 하나로 등록한다. `notify`도 동작마다 선택한다.

`action_label_for(APPROVE, "승인")`은 선언 순서와 관계없이 `APPROVE`의 단건·선택 버튼과 처리 결과에 적용된다. 표시명만 지정해도 작업이 등록되거나 허용되지는 않는다. 관리자에 등록하지 않은 작업, 빈 표시명, 같은 작업에 서로 다른 명시적 표시명을 주면 등록에 실패한다.

- `bulk_action`은 각 항목을 독립적으로 커밋한다. 다른 항목이 거절되거나 오래돼도 성공한 행과 그 감사·알림은 남는다.
- `atomic_bulk_action`은 같은 요청의 항목을 키 순서로 잠그고 한 번에 커밋한다. 실패한 행은 해당 코드, 함께 취소된 행은 `rolled_back`을 표시한다. 커밋 결과가 불명확하면 성공이나 취소로 단정하지 않는다.

두 방식 모두 `POST {slug}-selected/`에 같은 이름의 `selected=id:version`을 반복한다. 중복 키는 쓰기 전에 거절한다. 버튼은 현재 행에서 허용하는 작업만 표시하며 제출 시점의 회원 자격, 개체와 권한을 다시 읽는다. 숨긴 행의 거절과 없는 행의 오류는 구분하지 않는다. [두 모드의 변경·감사·알림 검사](../crates/nuages/tests/storage/admin/actions.rs)

#### 등록·수정 폼의 순서와 묶음

[Agenda의 공연 관리자](../examples/agenda/src/performances.rs)는 `#[projection(read)]`로 선언한 `Schedule`의 공연일·입장 시각·시작 일시·요금을 `.columns::<Schedule>()`로 목록에 표시한다. 등록 폼에서는 행사를 먼저 고르고 `.fieldset("일정과 요금", Schedule::columns())`로 같은 순서를 적용한다. [입력 가능 여부 검사](../crates/nuages/tests/storage/admin/fields.rs)는 등록과 수정에서 각각 적용한다. [공통 열의 적용 범위](MODELS.md#공통-열-선택과-권한)

[Supply의 발주 관리자](../examples/supply/src/purchasing.rs)는 등록할 때 상품과 수량을 먼저 받고 공급처를 따로 묶는다. 수정할 때는 기존 상품을 유지하며 공급처와 수량을 한 묶음으로 표시한다.

```rust
Admin::at("/admin/purchases/")
    .add_fields(|f| {
        f.fieldset("품목과 수량", (Purchase::PRODUCT, Purchase::QUANTITY))
            .fieldset("거래처", Purchase::SUPPLIER)
    })
    .change_fields(|f| {
        f.fieldset("발주 내용 수정", (Purchase::SUPPLIER, Purchase::QUANTITY))
    })
    .action(APPROVE)
    .bulk_action(APPROVE)
    .action(REJECT)
    .action_label_for(APPROVE, "승인")
    .action_label_for(REJECT, "반려")
```

- `Admin::fieldset`과 `Admin::field_order`로 공통 구성을 정한다. 등록 전용 `add_fields`와 수정 전용 `change_fields`에는 `nuages::AdminFields`를 받아 같은 방식으로 구성하는 함수를 넘긴다. 전용 구성이 있으면 그 화면에서는 공통 구성 대신 전용 구성을 적용한다. 같은 화면에서 여러 번 호출하면 선언 순서로 이어진다.
- `fields_when`으로 직원과 현재 행에 따라 구성을 선택할 수 있다. 첫 번째로 일치한 구성을 사용하고, 일치하지 않으면 등록·수정 전용 구성과 공통 구성 순으로 찾는다. 조건에는 등록 시 `None`, 수정 시 권한을 확인해 읽은 저장 행을 전달한다. 실패한 제출을 다시 표시할 때도 서버의 저장 행을 기준으로 한다. 화면의 차이로 드러내도 되는 정보만 조건에 사용한다.

```rust
Admin::at("/office/")
    .field_order((Request::TITLE, Request::NOTE))
    .fields_when(
        |actor, row| actor.can("clinic.priority") && row.is_some_and(|r| r.accepted),
        |f| f.fieldset("Priority", Request::TITLE).fieldset("Internal", Request::NOTE),
    )
```

- 모든 구성을 앱 등록 시 검사한다. 같은 구성에서 열을 중복 지정하거나 읽기 전용 관리자·편집할 수 없는 열·빈 제목을 설정하면 실패한다. 등록 전용에는 생성 가능한 열, 수정 전용에는 변경 가능한 열을 쓴다.
- 현재 사용자와 행의 정책을 통과한 입력만 배치한다. 등록할 때 `Purchase::PRODUCT`는 `product_id`로 제출하고 수정할 때는 생성 전용 설정에 따라 제외된다. 지정하지 않은 입력과 폼 추가 항목은 기존 순서로 뒤에 둔다. 입력을 전부 감춘 묶음은 제목도 숨긴다. 읽기 전용 처리와 필드 가림은 정책과 스키마가 담당한다. 이 설정으로 목록 열, 인라인 자식, 공개 페이지와 JSON은 바뀌지 않는다.
- 기본 폼은 `fieldset`과 `legend`로 제목을 연결한다. 오류 요약은 해당 입력으로 이동하고 입력은 `aria-describedby`로 오류 내용을 연결한다. 재표시할 때 쓰기 전용 값은 비운다. [정책·별칭·오류·감사 검사](../crates/nuages/tests/storage/admin/fields.rs) · [실제 승인·반려와 발주 폼](../examples/supply/tests/restock.rs)

#### 조회 전용 관리자

[조회 권한 예제](../crates/nuages/tests/storage/admin.rs)는 `Admin::at("/office/").column(Request::TITLE)`로 목록과 `/office/{id}/` 상세를 제공한다. 둘 다 직원 자격, `Policy::can_admin`, 현재 행 범위와 필드 정책을 확인한다. `.list_template("desk/list.html")`과 `.detail_template("desk/card.html")`로 화면을 각각 교체할 수 있다. [상세 화면의 `record`와 `fields`](MODELS.md#데이터와-화면-조작을-구분하는-템플릿)는 허용한 관리자 열로 제한한다.

- `Admin::read_only()`는 해당 관리자에 조회 경로만 설치한다. `Resource::read_only()`나 이름 있는 읽기 스키마를 사용하면 관리자도 조회만 허용한다.
- 같은 화면을 직원들이 공유할 때는 `Policy::can_manage`에서 관리자 변경 권한만 더 좁힌다. 이 권한이 없으면 주소를 직접 입력하거나 폼을 다시 보내도 저장할 수 없다. 자동 페이지와 JSON의 변경도 막으려면 공통 `can_create`와 `allows`에 같은 업무 규칙을 적용한다.

#### 앱 전용 관리자 화면과 JSON 내려받기

관리자 목록에 `Resource::admin_page`로 이름 있는 조회 화면을 연결한다. 이 예에서 `/front/pages/daily/`는 앱이 등록한 `desk/daily.html`에 현재 한 페이지를 `page.items`, `page.page`, `page.has_next`로 전달한다. `/front/pages/download/?page=2`는 두 번째 페이지를 JSON 파일로 내려준다.

```rust
let desk = Resource::<Request>::new()
    .name("clinic.front")
    .read_only()
    .admin(Admin::at("/front/").column(Request::TITLE))
    .admin_page("daily", "오늘의 접수", |view| async move {
        let rows = view.objects().page(view.page()?).await?;
        view.template("desk/daily.html", rows)
    })
    .admin_page("download", "접수 내역 내려받기", |view| async move {
        let rows = view.objects().page(view.page()?).await?;
        Response::json_attachment("desk.json", rows)
    });
```

- [진입 검사](../crates/nuages/src/resource/admin_page.rs)가 핸들러 호출 전에 직원 자격, `Policy::can_admin`과 등록한 조직의 현재 소속을 확인한다. `ListView::get`, `objects().page`, `objects().count`는 같은 읽기 스냅샷에서 행 범위를 유지한다. `get`과 목록의 각 항목에는 해당 사용자가 그 행에서 읽을 수 있는 관리자 열만 응답 이름으로 넣는다. 열을 생략하면 일반 관리자와 같이 읽을 수 있는 모델 열을 사용한다. 계산값과 편집 링크는 자동 추가하지 않는다.
- 화면 이름은 한 경로 조각으로 쓰는 ASCII 영숫자와 `-`, `_`만 허용한다. 위 다운로드의 경로 이름은 `admin_front_page_download`다. 조직이 있는 주소를 `url_for_query`로 만들 때는 현재 `org`를 넘긴다. `page`와 `lang`만 받으며 자동 목록의 검색 조건을 상속하지 않는다. 추가 필터와 별도 집계의 공개 범위는 핸들러가 정한다.
- 읽기 전용 관리자에서도 허용한다. POST 경로를 만들지 않고 API 전용 앱과 OpenAPI에서는 제외한다. JSON 파일 이름은 영숫자·`-`·`_`로 된 ASCII 기본 이름과 `.json` 확장자를 합해 최대 255바이트다. [화면과 파일 예제](../crates/nuages/tests/storage/admin/pages.rs), [조직별 권한 검사](../crates/nuages/tests/storage/organization_routes.rs)

#### 관리자 열과 직원별 메뉴

[Supply의 재고 관리](../examples/supply/src/inventory.rs)는 상품명 검색을 공통으로 제공하고 운영자에게만 품번 일치와 발주 기준 필터를 추가한다. 재고와 발주 기준은 같은 행에 있는 두 열이다.

```rust
let desk = Admin::at("/admin/inventory/")
    .columns::<StockLine>()
    .display("shortage", "부족 수량", (Product::ON_HAND, Product::REORDER_AT),
             |(count, threshold)| Some(deficit(count, threshold)))
    .search(Product::NAME)
    .search_exact_if(Product::SKU.storage(), manager)
    .condition_if("low", "발주 기준 이하", low_stock(), manager);
```

- `display`는 모델의 선택 가능한 스칼라 열 또는 튜플을 받는다. 함수에는 허용된 열의 실제 Rust 값만 복제해서 넘긴다. Supply는 HTML·재고표·CSV에서 같은 `deficit(i64, i64)`를 사용한다. JSON 숫자 문자열을 다시 해석하거나 행마다 DB를 읽을 필요가 없다.
- 관계 선택기의 표시명, 문서나 변환된 응답 값이 필요하면 `computed_text`에 공개 별칭을 지정한다. 이때 함수는 지정한 필드만 담긴 `&serde_json::Value`를 받는다. 관계 키가 보이는 것으로 간주하지 않는다.
- 두 방식 모두 `Option<String>`을 반환한다. 숨김 열이 필요하면 제목까지 생략하고 행별 숨김이나 NULL에는 함수를 호출하지 않는다. 입력·정렬·공개 API·CSV에 자동으로 추가되지 않는다. [가려진 행과 조회 수 검사](../crates/nuages/tests/storage/admin/computed.rs)
- `condition`은 이름과 표시 문구, 현재 모델의 필터를 받는다. `condition_if`와 `search_exact_if`는 여기에 `fn(&Actor) -> bool` 형태의 직원 조건을 적용한다. `?low=true`는 조건을, `?low=false`는 SQL의 NOT 조건을 적용한다. 비교 결과가 NULL인 행은 둘 다 통과하지 않는다. 일반 필터와 함께 쓸 때는 모든 조건을 만족해야 한다. 숨긴 열을 검색이나 집계에 사용하지 않도록 조건의 피연산자와 행 권한도 확인한다.
- `Policy::fields`에서 `deny_update`한 열이 원래 수정 가능한 관리 열이면 저장된 값을 읽기 전용으로 표시한다. 숨긴 열은 제외한다. 다시 제출한 값은 쓰기 경로에서 독립적으로 검사한다. [직원별 사례](../examples/supply/tests/restock/desk.rs)
- `admin_page_for("pending", "승인 대기 발주", manager, handler)`처럼 추가 조건을 지정하면 홈과 목록에 보이는 메뉴, 직접 요청에서 같은 조건을 확인한다. 이 조건은 모델·조직 권한을 넓힐 수 없다.

#### 기존 목록으로 별도 관리 화면 만들기

[Agenda 심사 화면](../examples/agenda/src/review.html)은 `admin_list_page_for`로 두 번째 목록 템플릿을 등록한다. 별도 직원 조건이 없으면 `admin_list_page`를 쓴다. `admin_page`로 만든 개별 보고서와 달리 이 화면은 원래 목록의 범위·검색·정렬·페이지 이동과 행별 권한을 적용한다.

- `urls.admin`은 기본 목록, `urls.listing`은 현재 화면이다. `admin_filters.html`과 `ui.pager()`를 재사용할 수 있다. 등록한 관계 선택기는 허용된 추가의 `urls.pickers`와 수정의 `row.links.pickers`에서 공개 별칭으로 찾는다. `row.links.history`가 있을 때만 이력 링크를 그린다.
- 기본 목록과 상세는 [공통 레코드](MODELS.md#데이터와-화면-조작을-구분하는-템플릿)를 쓴다. `ui.record_actions(row.key, row.revision, row.actions)`가 허용된 작업과 CSRF 입력을 표시한다. 데이터에 같은 이름의 열이 있어도 제출 주소로 사용하지 않는다.
- 기본 문구는 `t`, 열은 `field_label`을 사용한다. `label_or("admin.catalog.Book", "Books")`는 번역이 없으면 주어진 이름을 쓴다. 기본 관리 홈과 모델 목록·이력에서는 `admin.<등록한 리소스 이름>`을 찾는다. 별도 앱 문구에 번역이 반드시 필요하다면 `i18n`의 `tr`을 쓴다. 표시용 문자열은 자동 이스케이프하고 이동 주소는 `local_url`로 검사한다.

#### 관리자 목록에서 여러 행 수정하기

관리자에 `list_edit`로 수정할 열을 등록한다. 아래 예는 `/review/{org}/sessions/`의 제목을 보면서 장소와 정원만 바꾼다. `Session`은 조직 소속 검사와 `Revision` 열을 갖춘 모델이다.

```rust
let desk = Admin::at("/review/{org}/sessions/")
    .column(Session::TITLE)
    .column(Session::ROOM)
    .column(Session::SEATS)
    .list_edit(Session::ROOM)
    .list_edit(Session::SEATS);
```

1. 관리자 목록에서 **목록 편집**을 열면 현재 검색·필터·정렬·페이지가 `edit-list/`에 유지된다. 편집 가능한 행과 열만 표시한다. 같은 페이지에서 수정할 행을 체크하고 **선택한 항목 저장**을 누른다. 체크하지 않은 행의 입력은 버려진다.
2. 서버는 제출 시점에 같은 조건의 페이지를 다시 조회한다. 현재 화면에 없는 행이나 허용하지 않은 필드, 중복 선택을 보내면 전체 요청을 거부한다. 저장할 때 트랜잭션 안에서 직원 자격·조직 소속·수정 권한·행별 버전을 다시 확인한다. [조직별 목록 예제](../crates/nuages/tests/storage/admin_listing.rs)
3. 선택한 행의 저장 훅, 감사, 알림 대기는 한 트랜잭션에서 처리한다. 한 행이라도 실패하면 모두 취소한다. 현재 권한으로 다시 표시할 수 있는 경우 선택한 행의 입력과 제출한 버전을 유지한다. 오류 요약에서 실패한 행과 편집 가능한 해당 필드로 바로 이동할 수 있다. 이전 버전이 거절되면 최신 내용을 다시 열어 확인한다. [버전 충돌과 롤백 검사](../crates/nuages/tests/storage/list_edit.rs)

텍스트·정수·고정소수점·날짜와 시간·불리언 중 읽고 수정할 수 있는 열만 등록한다. 목록 열을 직접 골랐다면 그 안에서 선택한다. 관계·계정·조직·JSON 문서·쓰기 전용 값은 목록에서 수정할 수 없다. 별도의 필수 수정 입력이 있거나 수정 시 항상 필요한 열을 빼면 등록에 실패한다. 선택적인 추가 입력은 상세 화면과 API에서만 받는다. 목록에서는 해당 입력을 보내면 거부하고, 생략한 체크박스도 값이 없는 상태로 둔다. 폼 전체 검증과 저장 훅은 선택한 행의 입력으로 실행한다.

기본 폼은 CSRF와 `selected=행키:버전`을 체크한 행마다 보내고, 각 입력의 이름은 `row:행키:응답이름`으로 만든다. nullable 텍스트는 뒤에 `:blank`를 붙인 선택기로 `null`과 `empty`를 구분한다. 별도 관리자 일괄 작업은 기존 경로를 계속 사용한다.

#### 변경 이력

[기본 직원 권한](SECURITY.md#작은-앱에서-시작하는-권한)은 감사와 상세 이력을 함께 켠다. 기본 화면은 추가·수정·삭제 문구, 변경한 열의 레이블과 버전, UTC 시각, 공개 계정 ID를 표시한다. 요청 ID는 필요할 때 펼쳐 볼 수 있다. 사용자가 직접 작성한 템플릿에는 기존 `events[].fields`와 함께 `events[].labels`를 제공한다.

`Admin::at("/admin/notices/").history_with_names()`를 선택하면 이력 열람 권한이 있는 직원에게 처리자의 **현재** 사용자 이름도 표시한다. 이력과 계정을 한 번에 조회하고 이름을 별도로 저장하지 않는다. 당시 이름을 증명하지 않으며 계정을 찾을 수 없으면 이름은 생략한다. 과거 이름이나 연락처는 감사 데이터에 추가하지 않는다. [직원 공지](../examples/desk-kit/src/lib.rs) · [조회·필드 제한 검사](../crates/nuages/tests/storage/admin.rs)

직접 정책을 구현할 때는 감사가 필수인 모델에 `Admin::at("/office/").history()`를 지정하고 `Policy::can_view_history(&self, actor)`에서 허용한 행만 `/office/{id}/history/`로 열 수 있다. 기본값은 거부다. 목록의 현재 권한, 조직과 대상의 공개 범위를 한 스냅샷에서 다시 확인한다. 조직이 기록되지 않은 과거 항목은 조직별 화면에 포함하지 않는다.

[이력 조회](../crates/nuages/src/resource/http.rs)는 처리 시각·행위자·작업·버전·요청 ID와 현재 사용자에게 보이는 열의 외부 이름만 최신순으로 보여 준다. 원래 값은 저장하거나 표시하지 않는다. 다른 조직의 키, 자격 회수 후 열어 둔 이력 링크와 직접 입력한 주소에도 같은 검사를 적용한다. [조직 경로 검사](../crates/nuages/tests/storage/organization_routes.rs)

#### 관계 선택과 검색

[관계 선택기](../crates/nuages/src/resource/picker.rs)는 기존 참조 열, 후보를 읽을 리소스와 화면에 표시할 텍스트 열을 받는다. 후보의 이름 있는 읽기 스키마에서 `id`와 표시 열을 모두 선택한다. 리소스에 선언하면 관리 화면을 등록하지 않거나 `html` 기능을 꺼도 같은 조건을 검사한다.

```rust
schema!(Picker for Event, fields(id, title), read_only);

let events = Resource::<Event>::new()
    .read_as::<Picker>()
    .narrow(|_| Event::LISTED.eq(true))
    .page_size(20);
let submissions = Resource::<Proposal>::new()
    .relation(Proposal::EVENT, events, Event::TITLE)
    .api("/api/submissions/");
```

기존 `Admin::relation`도 같은 리소스에 적용된다. 같은 열을 두 번 등록할 수 없다. 화면 등록을 `#[cfg(feature = "html")]`로 감싼 앱은 관계 규칙도 함께 빠질 수 있다. 이때는 화면 바깥의 `Resource::relation`으로 옮긴다. 조직별 경로에는 다른 리소스와 마찬가지로 `membership`을 선언한다.

**지금 선택 가능한 대상과 이미 연결한 대상을 구분한다.** 행사 접수를 마감해도 과거 신청에는 행사명을 표시할 수 있다. [Agenda의 발표 신청](../examples/agenda/src/presentations.rs)은 승인 대기 중이거나 승인된 행사만 새로 연결한다.

```rust
let submissions = Resource::<Presentation>::new()
    .api("/api/presentations/")
    .relation_for(
        Presentation::EVENT,
        Resource::<Event>::new().read_as::<Picker>(),
        Event::TITLE,
        |actor| {
            if editor(actor) {
                Event::APPROVED.is_null() | Event::APPROVED.eq(Some(true))
            } else {
                Filter::none()
            }
        },
    );
```

- `relation_for`의 마지막 인자는 현재 사용자로부터 `Filter<T>`를 만든다. 이 조건은 후보를 검색하고 페이지를 나누기 전에 적용된다. 저장 명령은 사용자와 조직 소속을 다시 확인하고 같은 트랜잭션에서 대상 행을 잠글 때 이 조건을 적용한다. 선택 당시의 페이지나 캐시를 신뢰하지 않는다.
- 새 키를 명시하면 기존 키와 같아도 현재 후보여야 한다. 참조를 생략한 PATCH와 HTML의 `keep`은 원래 연결을 유지한다. 기존 관계의 열람도 막으려면 대상의 `Policy::scope` 또는 `narrow`로 제한한다. 새 조건은 이 읽기 범위를 넓히지 않는다.
- 앱이 등록한 `action`에서 관계 키를 계산해 넣을 수도 있다. 이 경우 명령이 실제 저장한 대상도 커밋 전에 같은 조건으로 확인한다. 허용되지 않는 대상이면 409로 거절하고 키·버전 변경과 감사 기록을 남기지 않는다.
- 마감된 부모의 기존 자식은 여전히 권한에 따라 편집할 수 있다. 새 자식은 부모 변경까지 반영한 상태에서 확인한다. 부모를 마감하면서 새 자식을 추가하면 전체 변경과 감사가 함께 취소된다. [두 직원의 조직별 권한과 후보 변경](../crates/nuages/tests/storage/admin_relation/eligibility.rs) · [Agenda의 같은 요청 안에서 마감과 신청](../examples/agenda/tests/types/presentations.rs)

조직별 등록은 [검증된 부모의 회원 자격](SECURITY.md#조직별-자동-리소스)을 상속한다. 후보의 행 범위와 추가 조건, 키·표시 열 권한도 확인한다. 다른 조직의 행, 표시 열이 비었거나 숨겨진 행, 키가 비공개인 행은 선택지와 페이지 수 계산에서 제외한다. 선택기에 연결한 원래 키를 그대로 정렬 기준으로 사용할 수 없다. 같은 열에 대해 `nested`와 `relation`을 별도로 등록하면 서로 다른 공개 규칙이 생길 수 있어 거절한다.

[Books 출판사 선택](../examples/books/src/book.rs)처럼 중첩 응답과 선택기가 모두 필요하면 `nested_with_picker`로 한 번 지정한다.

```rust
let books = Resource::<Book>::new()
    .name("library.books")
    .api("/api/books/")
    .nested_with_picker(Book::PRESS, press::card(), Publisher::NAME);
```

[출판사 카드](../examples/books/src/press.rs)는 키와 이름을 공개한다. 목록과 상세 템플릿은 `press` 객체를 받고, 폼과 JSON은 `press_id`를 입력받는다. 관리자 수정 화면의 `?pick=press_id&q=Press`와 검색 버튼은 같은 입력 이름을 사용한다. [독자와 사서를 비교한 검사](../examples/books/tests/library/picker.rs)는 다른 사용자의 비공개 도서에만 연결된 출판사를 독자가 검색하거나 저장할 수 없는지 확인한다. 기존 선택은 현재 권한으로 볼 수 있을 때만 다시 표시한다. 목록의 중첩 객체를 이미 읽은 경우 표시 이름 조회를 반복하지 않는다.

- [관리 폼과 일반 폼](../crates/nuages/src/resource/picker/form.rs)은 선택지를 이름순으로 보여 준다. 결과가 많으면 검색과 페이지 이동을 제공한다. 예를 들어 `session`이 참조 열의 별칭이면 추가 화면의 `?pick=session&q=Jazz&page=2`는 두 번째 후보 페이지를 연다. 화면의 검색·페이지 버튼은 기존 폼을 CSRF와 함께 POST한다. 저장하지 않고 입력과 기대 버전을 유지하며, 비밀 입력은 다시 표시하지 않는다.
- **같은 리소스의 일반 페이지와 JSON API에도 제한이 적용된다.** `relation`과 `relation_for`는 현재 볼 수 있는 대상의 키만 JSON에 표시한다. 관리 화면과 일반 화면은 허용된 이름을 표시한다. `nested_with_picker`는 중첩 스키마에서 각 사용자에게 허용된 필드만 내보낸다. 기존 대상이 숨겨진 경우 관련 없는 값을 수정할 수 있다. 폼의 `keep` 또는 PATCH에서 참조 키 생략은 기존 관계를 유지한다. 선택 참조에 빈 값이나 JSON `null`을 명시하면 연결을 해제한다.
- 생성과 수정은 대상 행을 같은 트랜잭션에서 다시 잠그고 확인한다. [검증 예제](../crates/nuages/tests/storage/admin_relation.rs)에서 권한이 사라진 키와 존재하지 않는 키는 모두 422로 거부되고 함께 보낸 제목도 저장되지 않는다. `api_only()`로 화면을 끈 뒤에도 리소스에 선언한 선택 규칙은 남는다.

| 관리 기능 | [행사 앱에서 확인하는 동작](../examples/agenda/tests/types/presentations.rs) |
| --- | --- |
| 복수 검색·필터·정렬 | [관리 목록 설정](#관리-목록의-검색과-정렬)으로 제목과 장소를 함께 검색하고 필터를 유지한다. 행마다 허용된 값만 검색 결과와 페이지 계산에 사용한다. |
| 읽기 전용·변경 이력 | 조회만 허용한 직원은 목록·상세와 허용된 이력만 본다. 링크를 숨기는 것과 별개로 변경 요청을 서버에서 차단한다. |
| 관계 선택·인라인·목록 편집 | 부모 행사와 자식 발표의 조직·각 행 권한과 버전을 확인한다. 함께 저장할 변경은 한 트랜잭션에 넣고 오류는 해당 행과 필드에 표시한다. |
| 복수 작업·전용 화면 | 승인·반려의 허용 상태와 명령을 따로 지정한다. 항목별 일괄 처리와 전체 원자적 작업의 실패 단위를 구분한다. 사용자 정의 화면도 같은 서버 정책을 거친다. |

[P11 회원 자격과 감사](SECURITY.md#p11-계정과-조직별-업무-권한)를 목록·개수·관계 자동완성·다운로드와 직접 주소로 제출한 요청에 일관되게 적용한다.

#### 부모와 자식 함께 편집하기

`Admin::inline("lines", Line::BATCH, lines, 2)`는 부모의 등록·수정 폼에 자식 편집과 빈 행 두 개를 추가한다. `lines`는 별도의 권한·스키마와 관리 주소를 갖춘 `Resource<Line>`이다. 프레임워크가 자식 리소스의 API와 관리자도 설치하므로 앱에서 두 번 마운트하지 않는다. API 전용 실행에서는 자식의 JSON 경로만 남는다. 앱의 첫 화면은 부모의 공개 페이지가 우선한다. 자식의 `Admin::label("배송 항목")`은 목록·인라인 제목이 되고, 그 관리자에 접근할 수 있는 직원에게 부모 목록에서 바로 가는 링크를 표시한다. [UUID 부모와 정수 자식 예제](../crates/nuages/tests/storage/inline.rs)

- 두 모델 모두 버전이 있고 조직 범위가 같아야 한다. 부모 관계는 필수 `create_only` 참조다. 자식 목록은 부모를 조건으로 조회해 자식 리소스의 한 페이지와 별도 관리 목록 링크를 보여 준다. 편집 권한이 없는 자식의 입력은 표시하지 않는다.
- `inline.lines.0.title`처럼 0부터 행을 구분한다. 기존 행은 `id`와 `version`도 보낸다. 부모 키는 서버가 넣는다. 직접 지정한 부모 키, 중복 행, 다른 부모의 행은 거절한다. 기존 행을 빼면 그대로 남는다. 체크되지 않은 체크박스만 있는 새 행처럼 통째로 전송되지 않은 빈 행은 건너뛴다. 뒤에 제출된 행의 위치를 유지하며, 표시할 행 수는 설정한 빈 행과 기존 행의 수로 계산한다. 기존 자식의 값이 같거나 변경 없이 유지할 쓰기 전용 입력만 비워 두면 자식 버전·감사·알림은 바뀌지 않는다. 자식만 단독으로 보낸 빈 수정은 계속 거절한다.
- 한 번의 제출에서 부모와 자식별 권한·조직·버전을 확인하고, 함께 변경한 행·감사·알림을 한 트랜잭션에서 커밋한다. 실패하면 해당 행·필드에 오류를 표시하고 입력 당시 버전을 유지한다. 오래된 내용은 다시 읽은 뒤 반영한다.
- 자식 폼에서 부모 선택기를 하나 둘 수 있다. 중첩 인라인과 다른 선택기가 필요한 자식은 별도 화면에서 편집한다. 이 기능이 임의의 중첩 JSON 쓰기나 삭제 권한을 부여하지 않는다.

#### 일반 폼과 API의 자식 저장

[Agenda 행사](../examples/agenda/src/lib.rs)는 일반 편집 폼과 관리자, JSON API에서 같은 발표 신청을 처리한다.

```rust
let events = Resource::<Event>::new()
    .api("/api/events/")
    .children(
        "talks",
        Presentation::EVENT,
        presentations::resource(),
        ChildWrites::new().create().update().delete().extra(2),
    );
```

- `ChildWrites::new()`에서 허용할 동작을 하나 이상 선택한다. 자식 리소스에 자체 경로를 지정하면 함께 등록된다. 이 경로가 필요 없으면 `Resource::new()`로 자식만 선언해도 된다. 관리자 편집에는 자식의 쓰기 가능한 관리 화면과 관리 권한이 필요하다. 관리 화면에만 적용할 때는 기존 `Admin::inline`을 쓴다.
- 부모와 자식 모두 버전이 있고 조직 범위가 같아야 한다. 부모 참조는 필수이며 읽기와 생성에만 허용한다. 사용자가 보낸 부모 참조를 그대로 저장하지 않는다. 다른 부모로 옮기기, 한 단계보다 깊은 편집과 추가 관계 선택기는 별도 동작으로 설계한다.
- 일반 HTML과 관리자에서는 `inline.talks.0.title`처럼 이름을 붙인다. 수정 시 원래 키와 버전을 전달하고 삭제는 `inline.talks.0.delete`를 선택한다. 새 행 수는 `extra`로 정한다. HTML에는 한 페이지와 추가 입력 범위가 있고, `max_rows`로 제출 예산을 더 좁힐 수 있다. JSON에는 명시한 `max_rows`와 본문 예산이 적용된다.
- [JSON 요청](API.md#행사와-발표-신청-함께-저장하기)은 생략한 자식을 보존한다. 자식만 바꿀 때도 부모의 수정 권한과 현재 버전이 필요하다. 잘못된 행에서는 부모와 다른 자식, 필수 감사와 트랜잭션 안의 알림이 모두 취소된다. 오래된 버전은 현재 값을 읽고 다시 편집한다. [일반 폼·권한·재제출 검사](../examples/agenda/tests/types/event_submissions.rs)

#### 관리 목록의 검색과 정렬

[관리 목록](../crates/nuages/src/resource/listing.rs)의 `search`, `filter_by`·`filter_by_as`, `sortable`은 호출할 때마다 열을 추가한다. 각각 관리자에 설정하지 않은 항목은 [리소스 설정](#여러-열에서-검색하고-정렬하기)을 따른다. 예를 들어 관리자가 `sortable`만 지정하면 선택 정렬 열만 교체하고 검색·필터는 그대로 사용한다. 관리 목록 설정은 일반 목록과 JSON API의 허용 입력을 바꾸지 않는다.

```rust
let desk = Admin::at("/admin/events/")
    .column(Event::TITLE).column(Event::ROOM).column(Event::SEATS)
    .search(Event::TITLE).search(Event::ROOM)
    .filter_by(Event::APPROVED).filter_by(Event::SEATS)
    .sortable(Event::TITLE).sortable(Event::SEATS);
let events = Resource::<Event>::new().api("/api/events/").admin(desk);
```

`?q=Blue&approved=null&seats=0&sort=-title`은 제목이나 장소에 `Blue`가 들어가고 승인이 미결정이며 좌석 수가 0인 행을 제목 내림차순으로 보여 준다. 검색은 대소문자를 구분하고 `%`와 `_`를 문자 그대로 찾는다. 필터는 모두 일치해야 한다. 별칭이 있으면 URL에서도 그 이름을 쓴다.

- 필터 입력을 비우면 해당 조건을 적용하지 않는다. 불리언은 `true`·`false`와 선택 열의 `null`을 구별한다. 정수·금액·날짜·시각·키는 모델의 문자열 표현을 사용한다. 다른 선택 열은 입력란을 비운 뒤 `seats:blank=null`처럼 값 없음을 고른다. 텍스트 필터는 `room:blank=empty`로 빈 문자열을 선택할 수 있고 `room=null`은 네 글자 그대로 찾는다.
- 표 머리글이나 정렬 선택기로 한 열을 고른다. `sort=seats`는 오름차순, `sort=-seats`는 내림차순이다. 값이 없는 행은 양쪽 모두 마지막이고 값이 같은 행은 기본 키 오름차순이다. 정렬을 바꾸면 첫 페이지로 돌아가며, 페이지·언어 링크는 검색·필터·정렬 조건을 보존한다.
- 읽을 수 없는 열과 JSON 문서, 중첩 객체나 ID를 숨긴 계정 관계는 등록할 수 없다. [두 조직의 관리 목록 검사](../crates/nuages/tests/storage/admin_listing.rs)는 같은 직원에게도 조직별로 허용된 조작만 보이고, 행에서 숨긴 값은 검색 일치나 선택한 정렬 순서, 다음 페이지 유무를 좌우하지 않는지 확인한다.

### 첫 화면과 테스트 클라이언트

A가 HTML로 작성한 초안을 JSON에서 조회하고 E가 관리자 화면에서 승인하는 [통합 예시](../examples/board/tests/flows/html.rs)가 있다. 앱의 실제 라우터·미들웨어·쿠키·CSRF·DB를 사용한다. 키보드 이동, 입력 조합, 이미지 선택처럼 브라우저에서만 확인할 수 있는 동작에는 해당 화면만 추가로 본다.

영어와 한국어로 같은 필드 오류를 렌더링한다. 오류 코드, 필드 경로, 원래 입력과 번역 전 매개변수는 일치해야 한다. 언어에 따라 사용자 범위나 저장 값이 바뀌지 않게 한다.

## 5. 클라이언트와 개발 서버

| 모드 | 서버가 담당하는 것 | 선택 도구 |
| --- | --- | --- |
| 서버 화면 | HTML, 폼, 관리, 정적 파일, 인증 | 별도 JS 도구 없이 시작 |
| API 전용 | 같은 앱에서 JSON, 명세, 인증, 권한과 저장. 화면 템플릿 및 관리자 자산을 요구하지 않음 | 외부 React·Next.js·다른 클라이언트 |
| 혼합 | HTML 관리와 JSON 리소스, 빌드된 정적 자산 | React 컴포넌트 또는 전용 어댑터 |

[React 예제](../examples/react/README.md)는 실제 앱의 세션, OpenAPI, 글 목록과 수정 요청을 사용한다. 별도 클라이언트에서 로그인 후 세션 정보를 갱신하고 409가 오면 최신 글을 다시 읽는다. 서로 다른 필드는 합쳐서 보여 주고 같은 필드에서 충돌하면 사용할 값을 직접 고른다. 확인 전에는 다시 저장하지 않는다. 간단한 연결 사례를 위해 프레임워크 전용 브리지, SSR, 전용 번들러를 먼저 구축하지 않는다.

기본 서버는 백엔드와 HTML을 한 주소에서 제공한다. React 예제는 선택적으로 Vite를 띄우고 `/api/`와 `/openapi.json`을 Nuages로 프록시한다. 브라우저 주소 하나와 실제 리스닝 포트 하나, Node 런타임 미사용은 각각 다른 요구다. 세 가지를 모두 제공하는 실시간 번들러는 첫 릴리스 범위에 포함하지 않는다.

OpenAPI는 같은 라우트와 스키마에서 생성한다. 생성·부분 수정·응답 타입, 인증과 헤더, 미디어 타입, 공개 오류를 구분한다. 사용자에 따라 생략되는 필드를 항상 필수로 표시하지 않는다. 문서의 `readOnly`·`writeOnly` 표기가 서버의 접근 검사를 대신하지 않는다. [OpenAPI 3.1.1](https://spec.openapis.org/oas/v3.1.1.html#validating-readonly-and-writeonly)

`Response`만으로는 실제 타입·페이징·인증을 모두 알 수 없다. 자동 경로와 [직접 작성한 목록 뷰](../examples/board/src/views.rs)는 같은 리소스 등록을 사용한다. 실제 [명세 생성](../crates/nuages/src/spec.rs)과 [HTTP 응답](../examples/board/tests/flows/contract.rs)을 함께 확인한다. 동적 권한으로 가려진 키와 허용된 NULL도 구분한다.

세션 기반 React는 세션 조회로 CSRF 값을 얻어 변경 요청에 보내고 로그인 후 갱신한다. 수정 가능한 필드 목록을 UI에 제공할 수 있지만 보안 판정은 서버에서 다시 수행한다. 브라우저 밖의 클라이언트는 앱이 별도로 등록한 [토큰 전용 API](SECURITY.md#독립-클라이언트용-api-토큰)를 사용할 수 있다. 별도 출처 연동은 실제 허용 출처·자격 증명, 로그인 후 세션 갱신, 시간·금액·ID 표현과 버전 충돌 처리를 확인한다. 브라우저 성능은 초기 표시, 내려받는 JS, 재방문 캐시와 실제 API 왕복을 함께 본다.

### P13 현지화와 클라이언트

#### 앱 언어와 표시 형식

`nuages/i18n`을 선택하면 [Locale](../crates/nuages/src/i18n.rs)에서 앱 문구와 복수형을 등록하고 [ICU4X](https://github.com/unicode-org/icu4x)로 수량, 날짜와 시각을 표시할 수 있다. UTF-8 문구는 일반 HTML 텍스트와 같이 이스케이프한다. 기본 한국어·영어 화면에는 이 기능이 필요 없다.

```rust
use nuages::prelude::*;

let app = App::new("Festival")
    .locale(Locale::new("ko", "한국어")
        .message("tickets", "티켓")
        .plural("seats", [("other", "{count}석")]))
    .locale(Locale::new("en", "English")
        .message("tickets", "Tickets")
        .plural("seats", [("one", "{count} seat"), ("other", "{count} seats")]));
```

- `ctx.language()`은 선택한 태그다. 명시한 `?lang=`, HTML에서 저장한 언어 쿠키, `Accept-Language`의 가중치 순으로 선택한다. 등록되지 않은 명시적 선택은 400이다. 지역 태그에 맞는 언어가 없으면 상위 언어를 찾는다. 한글 외 언어의 기본 화면과 앱 문구의 대체 언어는 영어다. 없는 문구 키나 잘못된 표시값을 조용히 출력하지 않는다.
- `ctx.locale().plural("seats", 3)?`처럼 사용한다. 복수형은 CLDR의 기수 분류를 따르며 `other`가 필수다. `number`는 정확한 십진수 자릿수를 보존한다. `date`와 `time`은 현지 값 그대로, `instant(when, "Asia/Seoul")`은 실제 시각을 지정한 시간대로 바꿔 표시한다.
- 템플릿에서 `{{ tr("tickets") }}`, `{{ plural("seats", page.count) }}`, `{{ page.price|local_number }}`, `local_date`, `local_time`, `local_instant("Asia/Seoul")`을 사용한다. `locale`은 실제 태그, `lang`은 내장 문구용 언어다. [공개 경로 검사](../crates/nuages/tests/storage/i18n.rs)는 한국어·영어 이외의 언어, 이스케이프, 시차와 JSON 값 보존을 확인한다.

#### 기본 화면과 메일에 같은 번역 쓰기

`i18n`을 켠 앱에서 언어별로 한 번 등록한다. 여러 앱이 같은 번역을 쓸 때는 공통 함수가 반환한 `Locale`에 각 앱의 키를 추가하거나 서로 다른 앱에 복제해 등록한다. 같은 앱에서 한 언어를 두 번 등록하거나 한 언어 안에 같은 메시지 키를 두 번 쓰면 기동 전에 거부한다.

```rust
fn french() -> Locale {
    Locale::new("fr", "Français")
        .message("save", "Enregistrer")
        .message("new", "Nouveau livre")
        .message("add", "Ajouter")
        .message("admin", "Bibliothèque")
        .message("field.title", "Titre")
        .message("error.validation_failed", "Vérifiez les champs")
        .message("error.too_long", "Texte trop long")
        .message("mail.receipt.subject", "Inscription")
        .message("mail.receipt.body", "Vous êtes inscrit.")
        .message("mail.reset.subject", "Mot de passe oublié")
        .message("mail.reset.body", "Lien à usage unique\n{link}")
}
```

- 문구는 요청 태그, 등록된 상위 태그, 한국어 계열이면 `ko` 아니면 `en` 순으로 찾는다. 예를 들어 `fr-CA`에서 빠진 버튼은 `fr`, `en`, 내장 영어 순서로 표시한다. 현재 언어의 일반 항목 추가 폼은 `save_draft`가 없으면 `save`를 쓴다. 게시판 초안은 `save_draft`를 별도로 지정한다. 임의의 앱 키를 찾는 `tr`는 앱 문구를 찾지 못하면 오류를 반환한다.
- 기본 템플릿의 `t("save")`와 앱 템플릿의 `tr("save")`가 같은 번역을 사용한다. [내장 키 목록](../crates/nuages/src/ui/labels.rs)을 참고한다. 사용자 정의 화면에서 직접 쓴 문장과 앱의 별도 관리자 제목은 자동 번역하지 않는다.
- `field.<이름>`은 폼과 기본 목록의 필드 이름에 적용한다. `error.<코드>`로 입력 오류와 API 오류 문구를 지정한다. HTML은 문구를 이스케이프하고 JSON은 상태·코드·경로·매개변수를 그대로 둔다. [프랑스어 관리자와 오류 예제](../crates/nuages/tests/storage/i18n.rs)
- `ctx.locale().mail("receipt", "reader@example.test")?`는 같은 언어의 제목과 본문을 묶어 일반 텍스트 [Mail](MAIL.md)을 만든다. 앱이 명시적으로 보낸다. 계정 메일 전용 `reset`과 `verify`는 이 호출에 쓰지 않는다.
- 인증 HTTP 요청의 비밀번호 재설정은 `mail.reset`, 주소 확인은 `mail.verify` 아래에 `subject`와 `body`를 함께 지정한다. 제목은 한 줄이며 링크를 넣을 수 없다. 본문에는 `{link}` 한 개만 별도 줄에 둔다. 실제 수신자와 일회용 URL은 인증 모듈이 정한다. 해당 번역이 없거나 요청 없이 인증 서비스를 직접 호출하면 기존 영어 문구를 사용한다. 언어를 바꿔도 확인 절차와 전송 시점은 같다.

#### 필드와 안내 문구 번역하기

폼과 관리자에 같은 이름의 필드가 있어도 등록한 리소스 이름이나 `FormView::new`의 첫 인자로 구분한다. 예를 들어 [Desk Kit](../examples/desk-kit/src/french.rs)의 `desk.notices`를 장착한 Supply와 Board는 각자 같은 프랑스어 공지를 표시한다.

| 표시 대상 | 우선 찾는 키 | 공통 키 |
| --- | --- | --- |
| 관리 목록 제목 | `admin.desk.notices` | 등록한 관리자 제목 |
| 독립 폼 제목 | `form.returns` | 등록한 폼 제목 |
| 필드 이름 | `field.desk.notices.title` | `field.title` |
| 선언한 도움말 | `help.desk.notices.published` | `help.published` |
| 고정 선택지의 표시명 | `choice.returns.method.mail` | `choice.method.mail` |
| 필드 오류 | `error.returns.method.invalid_value` | `error.method.invalid_value`, `error.invalid_value` |

각 언어 안에서 구체적인 키부터 찾는다. 예를 들어 `fr-CA`의 공통 필드 문구가 `fr`의 리소스별 문구보다 먼저 적용된다. 등록된 언어 어디에도 없으면 선언한 레이블·도움말·선택지 문구 또는 기존 내장 문구를 쓴다. 입력 이름이 공개 별칭으로 바뀌면 해당 화면의 이름을 사용한다.

- [인라인 편집](../crates/nuages/tests/storage/inline.rs)은 자식 리소스의 등록 이름을 쓴다. 예를 들어 `lines` 그룹의 자식이 `packing.cartons`라면 부모와 같은 이름의 `title`도 `field.packing.cartons.title`에서 찾는다. 행의 오류와 상단 요약, JSON의 `["lines", "0", "title"]` 오류는 자식의 같은 번역을 사용한다.
- [Agenda](../examples/agenda/src/presentations.rs)는 `talks`를 `agenda.presentations`에 연결한다. `["talks", "1", "speaker"]`의 두 번째 발표자 오류를 HTML의 `inline.talks.1.speaker`와 같은 문구로 보여 준다. 독립 `FormSet`의 행은 부모 폼의 번역을 공유한다.
- [오류 경로](../crates/nuages/tests/storage/forms/formset.rs)는 등록한 그룹과 올바른 행 번호가 있을 때만 그 뒤의 필드로 번역을 찾는다. 하위 배열 위치와 문서 키는 오류 경로에 남는다. `00`과 `+1` 같은 잘못된 위치를 다른 행에 붙이지 않는다. `unknown_field`에는 임의의 제출 필드명을 사용하지 않고 공통 오류 문구를 쓴다.
- 기본 화면과 직접 만든 템플릿에는 `field_label(name, label)`, `field_help(name, help)`, `choice_label(name, value, label)`이 있다. 직접 만든 문구에는 `label_or("desk.summary", "공지 현황")`처럼 대체할 텍스트를 지정할 수 있다.
- 정적 `choices`만 선택값을 번역 키에 사용한다. `choices_for`와 관계 선택기는 제공된 표시명을 유지한다. 폼 제출 값, 오류의 경로·코드·매개변수, OpenAPI의 제목·설명·허용값은 바뀌지 않는다. 같은 필드의 HTML 오류와 API 문제 응답에는 같은 문구를 쓴다. [통합 검사](../crates/nuages/tests/storage/i18n.rs)

#### 누락된 번역 확인하기

`i18n` 기능이 있는 앱에서 `project`를 구성한 직후 확인할 수 있다. [조회 코드](../crates/nuages/src/i18n/fields.rs)는 DB에 접속하거나 사용자별 선택지를 호출하지 않는다.

```rust
for entry in project.translation_report("fr-CA")? {
    match entry.locale {
        None => println!("missing {}", entry.key),
        Some(tag) if tag != "fr-CA" => println!("{} uses {}", entry.key, tag),
        _ => {}
    }
}
```

- `key`는 대상 키, `resolved_key`와 `locale`은 실제로 찾은 키와 언어다. `plural`은 복수형 여부다. 등록하지 않은 언어를 요청하면 오류가 난다. 카탈로그에 없는 항목도 기본 문구가 있어 화면이 동작할 수 있다.
- 등록된 리소스와 독립 폼의 필드, 도움말, 고정 선택값, 선언으로 확인할 수 있는 필수·최대 길이·선택 오류와 언어별로 등록한 문구·복수형을 모은다. Rust나 템플릿 소스를 파싱하지 않는다. 어느 언어에도 등록하지 않은 임의의 `tr(...)` 키와 동적으로 만드는 코드까지 찾지는 못한다.
- 이 목록에는 관리용 필드 이름도 들어간다. 앱 개발이나 운영 점검에 사용하며 공개 응답으로 내보내지 않는다.

#### 클라이언트와 화면 확장

- 표시 언어에 따라 권한, 오류 코드·경로, API의 날짜·금액 형식이나 저장값이 달라지지 않는다. 시간대 없는 날짜와 실제 발생 시각을 구별한다.
- [Board React](../examples/react/README.md)는 `board describe` 또는 `/openapi.json`에서 읽은 OpenAPI 3.1 문서로 [작업별 함수](../examples/react/board.generated.js)를 생성한다. 세션 교체 뒤 이전 응답을 폐기하고 중복 저장을 차단한다. 같은 글의 버전이 다르면 최신 값을 보여 주고 사용자가 선택한 변경만 다시 저장한다. React가 없어도 기본 HTML과 관리자는 실행되고, API 전용 앱은 화면 자산을 초기화하지 않는다.
- [선택형 호출 코드](../examples/react/README.md#타입스크립트와-비회원-문의)는 앱의 OpenAPI에서 선택한 작업만 JavaScript와 타입 선언으로 만든다. React를 사용하는 앱은 [공통 훅](../examples/react/react-client.js)을 추가로 사용할 수 있다. 생성기 자체를 별도의 SDK로 발행하지 않았다.

#### 프런트엔드 개발과 배포

| 실행 구성 | 프로세스·포트 | 적용 범위 |
| --- | --- | --- |
| Nuages HTML·관리 또는 JSON 전용 | 앱 서버 하나 | Rust 서버 실행에 별도 프런트엔드 도구가 필요 없다. |
| React 개발 | 루프백 Nuages와 Vite 두 프로세스, 포트 두 개, 브라우저는 Vite 주소 하나 | `NUAGES_BACKEND`와 `NUAGES_FRONTEND_PORT`로 [개발 프록시](../examples/react/local-server.js)를 정하고 서버의 `NUAGES_ORIGIN`을 브라우저 주소에 맞춘다. API와 명세만 전달한다. |
| 빌드 결과 확인 | 같은 로컬 설정으로 `npm run preview` | [Vite 미리보기](https://vite.dev/guide/static-deploy.html)는 로컬 검사에만 쓴다. 운영에서는 정적 파일을 제공하고 같은 출처에서 API로 연결한다. |

[React Fast Refresh](https://vite.dev/plugins/)는 컴포넌트를 교체할 때 편집 상태 보존을 돕는다. 루트 생성과 컴포넌트를 분리했다. 모듈 전체나 훅 구성이 바뀌면 상태가 초기화될 수 있다. 개발 도구는 Node.js와 Vite로 한정한다. Nuages에 개발용 번들러 프로세스를 내장하거나 Node.js 없는 React 빌드를 별도로 관리하는 비용을 당장 부담하지 않는다. 관리자와 서버 HTML이 있고 선택형 세 앱은 주로 로그인 후 상호작용과 카탈로그에 사용한다. [서버 렌더링](https://vite.dev/guide/ssr.html)에 필요한 서버용 번들·실행 환경과 수화 과정은 기본 제공하지 않는다. 이 결정은 정적 산출물 제공이나 독립 프런트엔드 선택을 막지 않는다.
