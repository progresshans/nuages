# Nuages 공개 API와 게시판 예제

아래 예제는 [Board](../examples/board/src)와 `nuages new`로 생성하는 프로젝트의 코드다. SQLite로 시작하거나 [서버 DB](DATABASES.md)를 선택한다. [주문과 재고](#7-주문과-재고를-함께-저장할-때)는 별도 Shop 앱을 예로 든다. 크레이트 발행과 API 안정화는 [후속 단계](ROADMAP.md)다.

## 1. 기본 앱

[처음 실행하기](../README.md#run-your-first-app)에 따라 앱을 만든다. [CLI](../crates/nuages-cli/src/main.rs)는 프로젝트를 생성하고, 나머지 명령은 앱의 [main 함수](../examples/board/src/main.rs)가 호출하는 `board_app::app().run()`으로 전달한다. 앱 디렉터리에서 `nuages check`와 `cargo run -- check`는 같은 선언을 검사한다.

### 첫 프로젝트에서 사용할 명령

| 작업 | 명령 | 결과 |
| --- | --- | --- |
| 선언과 계약 확인 | `nuages check`, `nuages describe` | 앱 조립 오류를 확인하고 실제 JSON 경로의 OpenAPI를 출력한다. SQLite를 만들지 않는다. |
| 읽기 스키마 초안 | `nuages schema init Article` | 읽을 수 있는 필드를 바탕으로 Rust 선언을 출력한다. 기존 코드를 수정하지 않는다. |
| 변경 기록 | `nuages migrations make` | 모델과 기록된 저장 상태에 차이가 있으면 `migrations/`에 JSON 이력을 추가한다. |
| 반영 전 확인 | `nuages migrations plan` | 적용할 SQL을 검토한다. 빈 프로젝트에 DB를 남기지 않는다. |
| 적용과 조회 | `nuages migrations apply`, `nuages migrations status` | 선택한 DB에 적용하고 이력을 확인한다. 기본은 `.local/nuages.sqlite3`다. |
| HTTP 시작 | `nuages run` | 기본 포트는 8000이다. `NUAGES_BIND=127.0.0.1:0 nuages run`은 빈 포트를 고르고 실제 주소를 출력한다. |
| 로컬 유지 관리 | `nuages jobs`, `nuages cleanup` | 준비된 로컬 알림을 처리하거나 미참조 파일을 정리한다. |

이미 적용한 이력은 그대로 두고 새 변경을 별도 파일에 기록한다. 앱에서 `NUAGES_SOURCE`를 계속 설정할 필요는 없다. 새 프로젝트 생성 시에만 사용할 Nuages 저장소 위치를 지정할 수 있다. 생성된 앱을 옮겼다면 `Cargo.toml`의 상대 경로를 확인한다.

### 게시판 구성

```rust
//! A user application. All framework imports come from the public facade.
mod articles;
mod views;

use articles::{Article, PUBLISH, publish};
use nuages::prelude::*;

schema!(ArticleCard for Article, fields(id, title, author), read_only);

pub fn app() -> App {
    let posts = Resource::<Article>::new()
        .name("board.articles")
        .api("/api/articles/")
        .list_view("mine", "/api/mine/", views::mine)
        .search(Article::TITLE)
        .filter_by(Article::PUBLISHED)
        .order_by(Article::ID.desc())
        .page_size(10)
        .action(PUBLISH, "publish", publish)
        .notify(PUBLISH);

    #[cfg(feature = "html")]
    let posts = posts.pages("/articles/").article_layout().admin(
        Admin::at("/admin/articles/")
            .column(Article::TITLE)
            .column(Article::AUTHOR)
            .column(Article::PUBLISHED)
            .action(PUBLISH)
            .bulk_action(PUBLISH),
    );

    #[cfg(feature = "images")]
    let posts = posts.cover(ImageOptions::default());

    let cards = Resource::<Article>::new()
        .name("board.cards")
        .schema::<ArticleCard>()
        .narrow(|_| Article::PUBLISHED.eq(true))
        .api("/api/cards/");

    App::new("Board")
        .accounts(
            Accounts::username()
                .signup()
                .password_confirmation()
                .local_mailbox(),
        )
        .mount(posts)
        .mount(cards)
}
```

[실제 등록 코드](../examples/board/src/lib.rs)에서 `posts`는 폼과 JSON을 함께 제공한다. `cards`는 공개 글의 일부 필드만 보여 준다. `.article_layout()`은 게시판용 표시 방식을 선택한다. 다른 모델의 기본 HTML은 선언한 필드와 열을 사용한다. `Admin`에는 표시할 열, 개별 작업과 일괄 작업을 선택한다.

`app().api_only()`는 화면과 관리 경로를 닫고 같은 저장 이력과 API를 쓴다. HTML과 이미지 의존성까지 빼려면 새 프로젝트에서 첫 이력 생성부터 일관되게 `cargo run --no-default-features --features sqlite -- migrations make`처럼 실행한다. 기존 이미지 테이블을 삭제해 기능 구성을 맞추지 않는다. 전용 클라이언트는 [React 예제](../examples/react/README.md)를 참고한다.

## 2. 회원가입

`Accounts::username().signup().password_confirmation()`으로 가입과 비밀번호 확인을 켠다. `username`, `password`, `password_confirm`을 같은 검증 경로에서 처리한다. 확인용 값은 저장하지 않는다. 가입이 끝나면 로그인해야 한다. 회원가입 요청에 직원 자격이나 권한을 추가하면 요청 전체를 거부한다.

- HTML은 `/auth/signup/`와 `/auth/login/`의 폼을 사용한다. JSON은 먼저 `GET /api/session/`으로 쿠키와 `csrf`를 받는다. 변경 요청에는 같은 출처, 쿠키와 `X-CSRF-Token`이 필요하다. 로그인 후 세션이 교체된다.
- 앱 디렉터리에서 `nuages manage staff reviewer board.publish`를 실행하면 기존 사용자 `reviewer`를 직원과 `editors` 그룹에 추가하고 그 그룹에 게시 권한을 부여한다. 영향을 받은 계정은 다시 로그인한다.
- `.local_mailbox()`를 켠 개발용 앱에서 `nuages manage verify reviewer reviewer@example.test`로 해당 계정의 복구 주소를 설정한다. 재설정 링크는 `.local/mail/`에 저장한다. API 전용 구성에 별도의 확인 화면이 없으면 복구 경로를 열지 않는다.
- 사용자 정의 계정은 P0의 정수 키와 사용자명 계약 안에서 `Accounts::username().user_model::<Member>()`로 선언할 수 있다. [사용자 정의 앱](../crates/nuages/tests/custom_app.rs)과 [계정의 현재 범위](SECURITY.md)를 참고한다.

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

등록 예제의 `schema!(ArticleCard for Article, fields(id, title, author), read_only);`는 기존 필드 정의를 참조한다. `.schema::<ArticleCard>()`와 `.narrow(...)`를 함께 사용하면 작성자 본인에게도 게시된 글의 선택한 필드만 반환한다. 원래 리소스의 쓰기 권한은 상속하지 않는다.

`nuages schema init Article`의 출력을 검토해 필요한 필드만 남기고 앱에 명시적으로 추가한다. 새 모델 열이 기존 응답에 자동으로 포함되지 않는다. [입력과 출력의 예외](MODELS.md)에서 `read_only`·`write_only`·`create_only`·`update_only`의 범위를 설명한다.

## 4. 권한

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

    fn can_admin(user: &Actor) -> bool {
        user.is_staff() && user.can(PUBLISH.name())
    }
}
```

`scope`는 조회할 수 있는 행을 정한다. `allows`는 현재 행에 대해 수행할 수 있는 작업, `fields`는 공개하고 받을 필드를 결정한다. 행마다 더 좁은 제한이 필요할 때는 `restrict`를 추가한다. 관리 화면은 직원 자격과 `can_admin`을 확인하고 실제 변경 시 같은 정책을 다시 검사한다.

## 5. ORM, 자동 처리와 직접 작성한 뷰

```rust
use crate::articles::Article;
use nuages::prelude::*;

pub async fn mine(ctx: ListView<Article>) -> Result<Response> {
    let me = ctx.require_user()?;
    let page = ctx
        .objects()
        .filter(Article::AUTHOR.belongs_to(me.key_for().ok_or(Error::Forbidden)?))
        .page(ctx.page()?)
        .await?;
    ctx.json(page)
}
```

[직접 만든 뷰](../examples/board/src/views.rs)에는 등록한 리소스의 `ListView<Article>`이 전달된다. `ctx.objects()`의 기본 범위에 작성자 조건을 추가한다. `ctx.json(page)`은 같은 필드 정책으로 응답한다. `ctx.get`으로 동일한 대상을 반복 요청하면 해당 읽기 요청 안에서 허용된 표현을 재사용한다. 별도 요청이나 변경 뒤로 캐시를 넘기지 않는다.

입력용 타입, `Filter::related`와 집계, 저장 전용 트랜잭션은 [모델과 쿼리](MODELS.md) 및 [Tag 예제](../crates/nuages/tests/storage/tag_app.rs)를 참고한다. 웹에 등록했거나 필수 감사가 있는 모델은 저장 전용 트랜잭션의 대상에서 제외한다.

## 6. 게시 승인

```rust
pub fn publish(_row: &Article) -> Result<Vec<Assignment<Article>>> {
    Ok(vec![Article::PUBLISHED.set(true)])
}
```

앱은 변경할 열을 반환한다. [공통 명령](../crates/nuages/src/resource/command.rs)이 같은 트랜잭션에서 최신 계정·행 범위·권한·기대 버전을 확인하고 글과 필수 감사, 선택한 알림 이벤트를 저장한다. P0에서는 리소스마다 이름 있는 전환 한 개를 등록한다. `.notify(PUBLISH)`를 켜면 커밋한 이벤트로 로컬 알림을 만든다. 변경 뒤 글을 읽을 수 없는 사용자는 응답에서 글 내용을 받지 않는다.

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

[Shop](../examples/shop/README.md)은 같은 계정·권한 시스템을 쓰는 별도 JSON 앱이다. [모델](../examples/shop/src/models.rs)은 조직, 회원 자격, 분류, 상품, 태그, 주문, 주문 항목을 선언한다. 앱이 상품을 등록하고 재고를 차감할 때는 이름 있는 조직 범위를 한 번 적용한다.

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

[라우팅](../examples/shop/src/routes.rs)에서 `Route::post`로 JSON을 받고, `.with_image()`를 붙인 경로는 multipart 안의 `data`와 `file`을 받는다. `ctx.input::<PlaceOrder>()`는 같은 타입을 읽는다. DB에 연결하기 전 경로와 입출력 타입에서 OpenAPI를 만든다. 사용자 정의 DTO의 JSON Schema를 만드는 `schemars`는 Shop이 선택한 의존성이다.

```json
{
  "idempotency_key": "basket-014",
  "lines": [{"product_id": "17", "quantity": "3"}]
}
```

1. [주문 명령](../examples/shop/src/orders.rs)은 `ctx.command().await?`로 넘겨받은 주체와 트랜잭션을 사용한다. `cmd.scope(org)?`로 대상을 고정하고 로그인한 사용자의 회원 자격과 구매 권한을 확인한다. 계정·가격·현재 재고·조직은 장바구니에서 받지 않는다.
2. 주문의 동일성은 조직·구매자·요청 키 단위다. 같은 상품의 수량을 합치고 상품순으로 정리해 이미지 해시와 함께 저장한 요청과 비교한다. 첫 성공은 201, 동일 내용의 재전송은 200, 같은 키로 다른 주문을 보내면 `409 idempotency_conflict`다.
3. 잔여 재고와 금액을 확인하고, 계산할 때마다 정수 넘침을 확인한다. 통화가 다른 상품을 한 주문에 담지 않는다. 주문 항목은 당시 상품명·코드와 통화·단가·수량을 보존한다. 금액은 해당 통화의 최소 단위를 나타내는 십진 문자열로 전송한다.
4. `cmd.attach`는 선택한 이미지를 연결한다. `cmd.record`는 행위자와 감사 정보, 선택한 알림을 추가한다. `cmd.commit().await?`까지 성공해야 결과가 반영된다. 재고가 부족하거나 다른 조직의 참조가 섞이면 전체 주문을 되돌린다. 커밋 응답이 유실되면 동일한 요청 키와 내용으로 확인한다.

[실제 요청과 재시작](../examples/shop/tests/commerce/checkout.rs) · [경합](../examples/shop/tests/commerce/concurrency.rs) · [조직 간 격리](../examples/shop/tests/commerce/isolation.rs)

## 8. 상세 템플릿

HTML을 켠 앱에서 `posts.detail_template("article.html")`을 선택하고 `app.template("article.html", include_str!("article.html"))`로 내용을 등록한다. 아래는 [기본 화면](../crates/nuages/src/ui/detail.html)을 줄인 예다.

```html
<article>
  <h1>{{ article.title }}</h1>
  {% if article.author is defined and article.author %}
    <p>{{ article.author.username }}</p>
  {% endif %}
  <div>{{ article.content }}</div>
  {% if article.review_note is defined and article.review_note %}
    <aside>{{ article.review_note }}</aside>
  {% endif %}
  {% if article.edit_url %}
    <a href="{{ article.edit_url|local_url }}">수정</a>
  {% endif %}
</article>
```

필드 정책을 통과한 데이터만 렌더러에 전달한다. HTML은 기본 이스케이프가 적용된다. 템플릿에서 버튼을 숨겨도 실제 요청 권한은 서버에서 확인한다. 사용자 정의 JSON 뷰와 React에는 같은 원칙을 적용한다.

## 9. 실제 사용자 흐름을 확인하는 코드

다음은 앱의 `async` 테스트에서 실행할 수 있는 첫 조회다. `tempfile`을 개발 의존성으로 쓰고 `board_app`이 테스트 대상인 경우다.

```rust
let dir = tempfile::tempdir()?;
let project = board_app::app().project(dir.path())?;
project.migrations().make()?;
project.migration_command("apply").await?;
let app = project.start().await?;
let mut visitor = app.client();
let page = visitor.get("/api/articles/").await?.expect_status(200).json()?;
assert_eq!(page["items"].as_array().unwrap().len(), 0);
app.close().await;
```

앱 관리 코드에서 `app.audit("board.articles", id).await?`로 작업·행위자·변경한 필드 이름·버전·요청 ID를 확인할 수 있다. 필드 값은 저장하지 않는다. 직접 HTTP에 노출할 때는 앱이 감사 조회 권한을 확인해야 한다.

`app.client()`는 호출마다 독립된 쿠키를 보관한다. `post_form`, `post_json`과 `patch_json`은 세션에서 CSRF 토큰을 얻고, `raw`는 출처와 토큰을 직접 지정할 때 쓴다. 리다이렉트는 자동으로 따라가지 않는다. 이 클라이언트는 실제 앱 라우터와 SQLite를 사용하며 별도 포트를 열지 않는다.

- [가입, 폼 작성, 관리자 승인과 공개 조회](../examples/board/tests/flows/html.rs)
- [금지 필드, 동시 수정, 감사 실패와 재시작](../examples/board/tests/flows/policy.rs)
- [계정 교체와 복구](../examples/board/tests/flows/accounts.rs) · [이미지 교체와 삭제](../examples/board/tests/flows/covers.rs)
- [API 전용 모드와 OpenAPI](../examples/board/tests/flows/contract.rs)

## 10. 확장 순서

| 필요한 작업 | 첫 선택 | 커질 때 확장 |
| --- | --- | --- |
| 단순 CRUD | Model + Schema + Policy + Resource | 사용자 정의 작업과 뷰 |
| 사용자 정의 입력 | 모델 필드 선택과 추가 입력 | 독립 Input, 여러 모델을 다루는 명령 |
| 관계 조회 | 타입 있는 키와 하위 필드 선택 | 명시적 JOIN, prefetch와 집계 |
| API 전용 앱 | 해당 앱에서 API와 필요한 인증만 등록 | 토큰 공급자, 버전별 스키마와 클라이언트 생성 |
| 관리 기능 | 권한 공유, 목록·검색·필터·폼·업무별 일괄 작업 | 관계 인라인 편집과 고급 이력 조회 |
| 전용 DB 기능 | 공통 쿼리와 능력 확인 | DB별 확장 모듈. 이식성 비용을 호출부에 드러냄 |

계약을 고정하기 전 프레임워크의 공개 진입점만 쓰는 앱에서 해당 기능의 예시를 확인한다. 매크로가 생성한 코드의 문자열이나 보조 타입 개수를 테스트의 기준으로 삼지 않는다.
