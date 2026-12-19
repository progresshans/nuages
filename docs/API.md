# Nuages 공개 API와 게시판 예제

**Nuages로 만들 앱의 목표 API다.** `nuages`는 공개 크레이트와 CLI에 사용할 이름이다. 아직 설치하거나 실행할 제품 패키지는 없다. [이전 실험](RESEARCH.md)과 구분하고 실제 Rust 타입·수명·컴파일 진단을 확인하면서 문법을 조정한다.

이 예제에서 개발자는 `Article`의 필드 타입을 한 번 적고 공개할 필드와 권한을 선택한다. HTML 폼, JSON API와 기본 관리자가 같은 선언을 쓴다. 내 글 목록과 게시 승인처럼 앱에 고유한 동작은 Rust 함수로 추가한다. [제품 컨셉](DECISIONS.md#제품-컨셉과-소개-문구)

## 1. 기본 앱

작성자는 자기 초안을 수정·삭제할 수 있다. 편집자는 전체 글을 검토하고 게시를 승인한다. 일반 독자에게 내부 메모가 노출되지 않는다. 브라우저 화면과 외부 프런트엔드에서 같은 계정과 게시글을 사용한다.

### 첫 프로젝트에서 사용할 명령

아래는 개발할 CLI의 목표 사용법이다. 현재 실행 가능한 [로컬 DB 도구](LOCAL_DEVELOPMENT.md)와 구분한다. `new`가 만든 프로젝트에 아래 게시판 선언을 추가한 뒤 변경 이력을 만든다.

```sh
nuages new board
cd board
# 계정, Article과 리소스를 등록한 뒤 실행
nuages check
nuages migrations make
nuages migrations plan
nuages migrations apply
nuages run
```

개발자는 로컬 전용 관리 명령에서 직원 계정을 준비하고 게시 권한을 가진 그룹에 넣을 수 있어야 한다. 기본 계정과 비밀번호를 프로젝트 소스에 남기지 않는다. 일반 가입에는 직원·게시 권한이 없다.

### 게시판 구성

```text
src/
  main.rs               앱·계정·경로 등록
  articles.rs           모델과 권한, 게시 승인 명령
  views.rs              추가 뷰
templates/articles/
  detail.html           프로젝트가 바꾼 상세 화면
migrations/             검토한 변경 이력
```

```rust
mod articles;
mod views;
use nuages::prelude::*;
use articles::{Article, PUBLISH, publish};

fn main() -> Result<()> {
    App::new("Board")
        .accounts(Accounts::username().signup().password_confirmation())
        .mount(
            Resource::<Article>::new()
                .name("board.articles")
                .pages("/articles/")
                .detail_template("articles/detail.html")
                .api("/api/articles/")
                .search(Article::TITLE)
                .order_by(Article::ID.desc())
                .page_size(10)
                .action(PUBLISH, "publish", publish)
                .admin(
                    Admin::at("/admin/articles/")
                        .column(Article::TITLE)
                        .column(Article::AUTHOR)
                        .column(Article::PUBLISHED)
                        .action(PUBLISH),
                ),
        )
        .get("/api/mine/", views::mine)
        .run()
}
```

`pages`·`api`·`admin`은 독립적으로 선택한다. JSON 전용 앱도 같은 `App`에서 시작한다. 사용할 화면과 미들웨어만 등록한다. 읽기 전용 리소스는 쓰기 경로를 만들지 않는다. 업무 작업은 이름으로 등록하며 `publish`는 이 앱에서 정의한다. URL과 명세는 [웹 계약](WEB.md)에 따른다.

`.get("/api/mine/", views::mine)`은 개발자가 추가한 뷰다. 경로의 문자열만으로 인증·응답 형태를 유추하지 않는다. 5절처럼 타입 정보나 뷰 메타데이터를 함께 등록해 생성 명세에 포함한다.

### 같은 게시판에 선택 기능을 연결하는 예

다음은 별도 기능을 켰을 때의 추가 선언이다. 위의 `board.articles` 등록을 교체하는 코드 일부다. 같은 주소를 두 번 등록하지 않는다. `cover`는 모델의 일반 쓰기 필드에 추가하지 않는다.

```rust
let articles = Resource::<Article>::new()
    .name("board.articles")
    .pages("/articles/")
    .api("/api/articles/")
    .action(PUBLISH, "publish", publish)
    .attachment("cover", ImageSlot::new().thumbnail("thumb"))
    .admin(Admin::at("/admin/articles/").action(PUBLISH).bulk_action(PUBLISH));
```

앱은 [대표 이미지 사용법](FILES.md)에서 정한 저장 위치와 변환 정책을 설정한다. HTTP 업로드 타입이나 이미지 코덱을 일반 모델에 넣지 않는다. 승인 알림을 켤 때는 `board.publish`의 성공 결과를 사용한다. 뷰가 직접 메일을 보내거나 관리자 작업이 승인 규칙을 복제하지 않는다.

## 2. 회원가입

표준 사용자명 가입은 `Accounts::username().signup().password_confirmation()`으로 켠다. 기본 정책은 가입 후 별도 로그인이다. 이메일 로그인을 쓸 앱은 고유성·정규화·주소 소유 확인을 첫 마이그레이션 전에 선택한다.

추가 입력이 있는 앱을 위한 확장 문법이다. 기본 가입을 쓸 때 이 선언은 필요 없다.

```rust
schema!(Signup for User,
    fields(id, username(create_only)),
    create_input(password: Secret, password_confirm: Secret, invite: String),
    confirm(password, password_confirm)
);
```

`username`의 타입은 모델에서 가져온다. 두 비밀번호는 비교하고 확인값을 제거한다. 나머지 비밀번호는 인증 모듈에 전달하고 초대 코드는 앱 서비스에서 소모한다. 초대 소모, 계정 생성, 필수 감사가 한 업무라면 같은 트랜잭션에서 처리한다. 회원가입 명령은 사용자가 보낸 직원 여부·소속·업무 권한을 그대로 저장하지 않는다. 생성 응답은 이 스키마에서 허용한 계정 식별자와 사용자명만 보낸다.

여기서 `User`는 프로젝트가 선택한 계정 타입을 가리킨다. 기본 사용자와 사용자 정의 계정에 모두 고정된 테이블명을 요구하지 않는다. 사용자명·표시 이름 등 필요한 공개 필드의 매핑은 계정 등록 시 확인한다.

## 3. 일반 모델과 게시글

게시판과 동시에 사용할 작은 저장 예제인 Tag에는 작성자·시간·버전이 없다. 앱에 등록해 최초 설치와 열 추가 후 데이터 보존을 확인한다. 모델만 정의해도 HTTP 경로가 공개되지는 않는다.

```rust
#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
pub struct Tag {
    pub id: Key<Tag>,
    #[column(max_len = 60, unique)]
    pub name: String,
}
```

게시글은 필요한 기능을 조합한다. 모델 선언에서 타입을 정의하고 같은 파일의 스키마에서 외부 표현을 선택한다.

```rust
#[derive(Model)]
#[model(name = "board.Article", table = "board_article", audit = Required)]
#[schema(fields(
    id, title, content,
    author(fields(id, username)),
    published(read_only), review_note, version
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

`nuages schema init Article`의 조회용 결과에는 스키마 수준의 `read_only`가 들어간다. 공개할 필드를 검토한 뒤 카드용으로 줄인 예가 `ArticleCard`다. 외부 데이터 가져오기처럼 쓰기 목적이 다르면 `ImportRow`처럼 별도 입력을 둔다.

```rust
schema!(ArticleCard for Article,
    fields(id, title, author(fields(id, username))), read_only
);

schema!(ImportRow for Article,
    fields(title, content, review_note),
    create_input(source: String)
);
```

필드를 한 번만 적고 `read_only`, `write_only`, `create_only`, `update_only`로 예외를 둔다. `required_on`은 전송 의무, nullable은 값 허용 여부다. 모델 이외의 입력과 계산 출력은 별도 경로로 선언한다. [필드 선택과 기본값](MODELS.md)

## 4. 권한

단일 사이트에서는 모델에 기본 정책 한 개를 두는 것으로 충분하다. 목표 문법에서 `Policy<M = Self>`의 `M`은 대상 모델이다. 정책 구현 타입과 대상 모델을 다르게 지정할 수도 있다. 조직이 있는 경우 정책 호출 전에 필수 조직 범위를 적용한다.

```rust
pub const PUBLISH: Action = Action::named("board.publish");

impl Policy for Article {
    fn scope(user: &Actor) -> Filter<Self> {
        if user.can(PUBLISH) { return Filter::all(); }
        let public = Self::PUBLISHED.eq(true);
        match user.id() {
            Some(id) => public.or(Self::AUTHOR.belongs_to(id)),
            None => public,
        }
    }

    fn can_create(user: &Actor) -> bool {
        user.is_authenticated()
    }

    fn allows(row: &Self, user: &Actor, action: Action) -> bool {
        let editor = user.can(PUBLISH);
        let own_draft = row.author.is(user) && !row.published;
        match action {
            Action::Edit | Action::Delete => editor || own_draft,
            PUBLISH => editor && !row.published,
            _ => false,
        }
    }

    fn fields(user: &Actor) -> FieldAccess<Self> {
        let mut access = FieldAccess::schema();
        if !user.can(PUBLISH) {
            access.hide(Self::REVIEW_NOTE);
        }
        access
    }

    fn can_admin(user: &Actor) -> bool {
        user.is_staff() && user.can(PUBLISH)
    }
}
```

`scope` 안의 `all()`은 현재 필수 조직 범위 안의 모든 글을 뜻한다. 행별 표시 차이가 있으면 `fields_for(user, row)`에서 허용 필드를 더 좁힌다. 객체 변경 권한과 필드 권한은 각각 통과해야 한다.

### 같은 모델에 두 번째 사용처를 추가할 때

기존 `board.articles`와 별개로 게시된 글만 보이는 카드 목록을 추가할 수 있다. 앱이 소유한 정책 타입을 사용하면 재사용 모듈이 제공한 모델에도 적용할 수 있다.

```rust
struct PublishedOnly;

impl Policy<Article> for PublishedOnly {
    fn scope(_user: &Actor) -> Filter<Article> {
        Article::PUBLISHED.eq(true)
    }
    // 생략한 생성·변경·관리 권한은 거부된다.
}

let cards = Resource::<Article>::new()
    .name("board.cards")
    .policy::<PublishedOnly>()
    .schema::<ArticleCard>()
    .api("/api/cards/");
```

`App`에 `.mount(cards)`를 추가한다. 두 리소스는 테이블과 마이그레이션을 공유한다. 카드 목록에는 작성자 자신의 초안도 나오지 않고 수정·승인 주소는 생기지 않는다. 기존 정책이 있으면 추가 정책으로 그 허용 범위를 넓힐 수 없다. 기본 정책이 없는 모델은 명시적 리소스 정책이 있어야 공개할 수 있다. [권한 결합 규칙](SECURITY.md)

## 5. ORM, 자동 처리와 직접 작성한 뷰

```rust
#[endpoint(auth = "session", response = Page<Article>)]
pub async fn mine(ctx: Context) -> Result<Response> {
    let me = ctx.require_user()?;
    let articles = ctx.resource::<Article>("board.articles")?;
    let page = articles.objects()
        .filter(Article::AUTHOR.belongs_to(me))
        .order_by(Article::ID.desc())
        .page(ctx.page()?, 10)
        .await?;
    ctx.json(page)
}
```

일반 리소스 경로에는 선택한 리소스가 묶여 있다. 그 안에서는 `Article::objects(&ctx)`처럼 줄여 쓸 수 있다. 별도 뷰인 `mine`에서는 코드에 등록한 리소스를 명시한다. 외부 요청에서 정책 이름을 받지 않는다. `objects`의 필수 조건은 뒤의 필터가 제거할 수 없고 `page`에서 DB에 접근한다. `Page<Article>`은 해당 리소스에서 허용한 항목의 페이지다. 다음 두 뷰는 `board.articles`의 생성과 수정을 직접 대체하는 경우다.

```rust
async fn create(ctx: Context) -> Result<Response> {
    let input: ArticleCreate = ctx.bind_create::<Article>()?;
    let article = Article::create(&ctx, input).await?;
    ctx.created(article)
}

async fn edit(ctx: Context, id: Key<Article>) -> Result<Response> {
    let (version, change): (Revision, ArticlePatch) =
        ctx.bind_patch::<Article>(&id)?;
    let article = Article::patch(&ctx, id, version, change).await?;
    ctx.json(article)
}
```

`ArticleCreate`와 `ArticlePatch`는 생성 타입이다. `ArticlePatch::default()`의 필드 상태는 모두 `Change::Keep`이다. `review_note`를 지우려면 `Change::Set(None)`, 값을 쓰려면 `Change::Set(Some(text))`을 사용한다. 사용자가 공개 쓰기에서 금지된 필드를 함께 보내면 요청 전체를 거부한다.

직접 만든 핸들러는 자동 핸들러와 같은 경로에 이중 등록하지 않는다. 리소스에서 해당 작업을 명시적으로 대체하거나 새 경로를 등록한다. `post`·`patch` 같은 메서드 등록과 JSON·폼 같은 전송 형식의 선택은 분리한다.

## 6. 게시 승인

```rust
pub async fn publish(
    ctx: &ServiceContext,
    id: Key<Article>,
    expected: Revision,
) -> Result<Item<Article>> {
    Article::transition(ctx, id, expected, PUBLISH, |_row| {
        Ok(Article::PUBLISHED.set(true))
    }).await
}
```

이 명령은 HTTP 응답을 직접 만들지 않는다. 라우트는 요청의 기대 버전을 읽어 서비스 컨텍스트와 함께 전달한다. 이 명령은 정책상 승인 가능한 행에서만 실행된다. 등록한 작업과 변경 가능한 상태 필드를 연결하고, 요청에서 임의 열 이름을 받지 않는다. 관리자는 같은 명령을 실행한 뒤 목록으로 이동하고 JSON API는 변경 결과를 반환한다. 공개 작업의 이름은 감사 이벤트에도 사용한다. [상태 전이와 감사](SECURITY.md)

편집자는 승인한 글을 계속 읽을 수 있으므로 이 명령은 `Item<Article>`을 돌려준다. 반면 다른 조직에 작업을 이관하는 등 변경 후 자신의 읽기 권한이 사라지면, 본문 없는 완료 응답이나 허용된 작업 영수증을 사용한다. 성공 응답 형식을 정하기 위해 권한 없는 행을 다시 조회하지 않는다.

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

다음은 주문 앱의 서비스 예시다. `reserve_stock` 등은 이 앱의 함수다. 프레임워크는 한 트랜잭션에 참여할 실행 문맥을 전달한다.

```rust
async fn place_order(ctx: &ServiceContext, input: OrderInput) -> Result<Receipt> {
    ctx.transaction(async |tx| {
        let order = create_order(tx, &input).await?;
        reserve_stock(tx, &input.lines).await?;
        add_lines(tx, &order, &input.lines).await?;
        record_order_audit(tx, &order).await?;
        enqueue_confirmation(tx, &order).await?;
        Ok(Receipt::for_order(&order))
    }).await
}
```

각 함수는 같은 주체·조직·연결 안에서 현재 권한과 재고 조건을 확인한다. `record_order_audit`는 이 업무의 필수 감사 한 건을 맡고, `enqueue_confirmation`은 보낼 이벤트를 DB에 기록한다. 커밋 성공 뒤 별도 전달자가 메일을 보낸다. 재고 부족이나 감사 실패 때는 주문부터 이벤트까지 함께 되돌린다. 상세한 재전송과 실패 처리는 [저장 계약](DATABASES.md)을 따른다.

## 8. 상세 템플릿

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
  {% if actions.edit %}
    <a href="{{ url_for('board.articles.edit', id=article.id) }}">수정</a>
  {% endif %}
</article>
```

필드 정책을 통과한 데이터만 렌더러에 전달한다. HTML은 기본 이스케이프가 적용된다. 템플릿에서 버튼을 숨겨도 실제 요청 권한은 서버에서 확인한다. 사용자 정의 JSON 뷰와 React에는 같은 원칙을 적용한다.

## 9. 실제 사용자 흐름을 확인하는 코드

다음은 프레임워크가 제공할 테스트 클라이언트의 사용 예다. `BoardFixture`는 게시판 예제의 준비 코드다. 새 임시 DB에 제품 이력을 적용하고 편집자 E만 준비한다. 사용자 A와 B는 실제 가입·로그인 경로를 호출한다.

```rust
let app = BoardFixture::new().await?;
let mut a = app.browser();
let mut b = app.browser();
let mut editor = app.editor_browser().await?;

a.signup_and_login("writer").await?;
b.signup_and_login("reader").await?;
a.form("/articles/new/")
    .field("title", "첫 글")
    .field("content", "안녕하세요")
    .submit().await?.expect_status(303);

let draft = a.get("/api/mine/").await?.first_item()?;
let detail = app.article_api(&draft.id)?;
b.get(&detail).await?.expect_status(404);

editor.form(app.admin_publish(&draft.id)?)
    .field("version", draft.version)
    .submit().await?.expect_status(303);

let visible = b.get(&detail).await?.json()?;
assert_eq!(visible["id"], draft.id);
assert_eq!(visible["published"], true);
assert!(visible.get("review_note").is_none());
```

세 클라이언트는 쿠키를 서로 공유하지 않는다. 폼 도우미는 실제 화면이나 세션 경로에서 CSRF 값을 얻고, 응답 상태를 확인하기 전에 리다이렉트를 자동으로 따라가지 않는다. 사용자가 제출하지 않은 직원·작성자·버전을 테스트 코드에서 임의 주입하지 않는다. 테스트용 URL 도우미도 실제 등록에서 역방향 주소를 만든다.

이 예시는 첫 통합 경로 하나다. 버전 경합·감사 실패·파일 교체처럼 다른 위험은 관련 명령에서 추가로 확인한다. 동일한 성공 시나리오를 화면별·DB별로 반복할 의무는 없다.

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
