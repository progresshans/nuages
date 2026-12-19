# 개발자가 작성할 코드

**목표 API의 사용 예시다.** 이 저장소에서 아직 컴파일하거나 배포한 API는 없다. `fw`는 설명용 별칭이다. 이전 실험에서 실행한 문법과 변경한 이유는 [연구 근거](RESEARCH.md)에서 구분한다. 구현 중 실제 Rust 타입·수명·컴파일 진단을 확인해 조정하되 아래 업무 결과를 보존한다.

## 1. 기본 앱

작성자는 자기 초안을 수정·삭제할 수 있다. 편집자는 전체 글을 검토하고 게시를 승인한다. 일반 독자에게 내부 메모가 노출되지 않는다. 브라우저 화면과 외부 프런트엔드에서 같은 계정과 게시글을 사용한다.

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
use fw::prelude::*;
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

`pages`·`api`·`admin`은 독립적으로 선택한다. JSON 전용 앱은 `api`만 등록할 수 있다. 일반 읽기 전용 리소스는 쓰기 명령을 제공하지 않는다. 업무 작업은 이름으로 등록하며 `publish` 같은 단어가 코어에 필수인 것은 아니다. URL은 [웹 계약](WEB.md)에 따른다.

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

## 3. 일반 모델과 게시글

먼저 작성자·권한·시간·버전을 요구하지 않는 모델이다. 모델을 정의해도 라우트가 자동 공개되지는 않는다.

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
#[model(name = "board.Article", table = "board_article")]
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
- 120자는 이 게시판의 제목 제약이다. 모든 문자열이나 DB 함수에 적용하는 한도가 아니다.

### 스키마가 더 필요할 때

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

아래는 단일 사이트 예시다. 조직이 있는 경우 정책 호출 전에 필수 조직 범위를 적용한다.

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

    fn allows(&self, user: &Actor, action: Action) -> bool {
        let editor = user.can(PUBLISH);
        let own_draft = self.author.is(user) && !self.published;
        match action {
            Action::Edit | Action::Delete => editor || own_draft,
            PUBLISH => editor && !self.published,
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

`scope` 안의 `all()`은 현재 필수 조직 범위 안의 모든 글을 뜻한다. 직접 만든 뷰도 권한 있는 조회에서 시작한다. 역할에 더해 행별 표시 차이가 있을 때는 `fields_for(user, row)`에서 추가로 좁힌다. 객체 변경 권한과 필드 권한은 각각 통과해야 한다.

## 5. ORM, 자동 처리와 직접 작성한 뷰

```rust
pub async fn mine(ctx: Context) -> Result<Response> {
    let me = ctx.require_user()?;
    let page = Article::objects(&ctx)
        .filter(Article::AUTHOR.belongs_to(me))
        .order_by(Article::ID.desc())
        .page(ctx.page()?, 10)
        .await?;
    ctx.json(page)
}
```

`objects`에서 왔던 조건을 이후 필터가 제거할 수 없다. `page`가 DB 실행 지점이다. 직접 작성한 생성과 부분 수정 뷰도 같은 명령을 호출한다.

```rust
async fn create(ctx: Context) -> Result<Response> {
    let input: ArticleCreate = ctx.bind_create::<Article>()?;
    let article = Article::create(&ctx, input).await?;
    ctx.created(article)
}

async fn edit(ctx: Context, id: Key<Article>) -> Result<Response> {
    let (version, change): (Revision, ArticlePatch) =
        ctx.bind_patch::<Article>(id)?;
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

### 승인과 수정이 겹치는 예

작성자 A와 편집자 E가 초안 17번의 버전 2를 열었다. 작성자가 제목을 바꾸는 동안 편집자가 게시를 승인한다. 아래는 각 요청에 유효한 인증과 CSRF 정보가 있고 편집자의 커밋이 먼저 끝난 경우다.

| 순서 | 요청 | 결과와 DB 상태 |
| --- | --- | --- |
| 1 | E가 `POST /api/articles/17/publish/`에 `{"version":2}` 전달 | 200. `published=true`, 버전 3과 승인 감사 한 건을 함께 저장 |
| 2 | A가 이전 폼에서 제목과 버전 2 제출 | 최신 상태에서 작성자 수정 권한이 없어 403. 제목·버전·성공 감사는 그대로 유지 |
| 3 | E가 이전 화면에서 `PATCH /api/articles/17/`에 `{"title":"수정","version":2}` 전달 | 수정 권한은 있지만 버전이 달라 409. 다시 읽고 변경 여부를 결정 |
| 4 | 일반 독자가 글을 다시 조회 | 게시된 본문과 문자열 ID `"17"`을 확인. 검토 메모는 응답에서 생략 |

동시에 들어온 두 요청이 변경 전 검사를 모두 통과할 수도 있다. 이때는 쓰기 조건이나 잠금으로 한 건만 반영한다. 조건부 변경이 0건이면 범위와 권한을 다시 확인하고, 여전히 변경 가능한 대상일 때만 버전 충돌을 알린다. 승인 감사 삽입에 실패하면 게시 상태와 버전도 변경 전으로 돌아간다.

## 7. 상세 템플릿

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

## 8. 확장 순서

| 필요한 작업 | 첫 선택 | 커질 때 확장 |
| --- | --- | --- |
| 단순 CRUD | Model + Schema + Policy + Resource | 사용자 정의 작업과 뷰 |
| 사용자 정의 입력 | 모델 필드 선택과 추가 입력 | 독립 Input, 여러 모델을 다루는 명령 |
| 관계 조회 | 타입 있는 키와 하위 필드 선택 | 명시적 JOIN, prefetch와 집계 |
| API 전용 앱 | API와 인증만 등록 | 토큰 공급자, 버전별 스키마와 클라이언트 생성 |
| 관리 기능 | 권한 공유, 목록·검색·폼·작업 등록 | 필터·인라인·대량 작업·이력 조회 |
| 전용 DB 기능 | 공통 쿼리와 능력 확인 | DB별 확장 모듈. 이식성 비용을 호출부에 드러냄 |

계약을 고정하기 전 외부 소비자 앱 형태로 이 예시들을 검증한다. 매크로가 생성한 코드의 문자열이나 보조 타입 개수를 테스트의 기준으로 삼지 않는다.
