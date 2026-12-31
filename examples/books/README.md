# Board에 개인 서재 추가하기

새 책은 등록한 사람과 도서 담당자만 볼 수 있다. 등록할 때 공개를 선택하거나 나중에 공개로 바꾸면 누구나 책 제목, 출간일과 등록자를 읽을 수 있다. 직원 메모는 공개 도서에서도 담당자에게만 보인다. 도서 목록과 상세 화면, JSON API, 선택한 관리자 화면이 한 모델과 권한 규칙을 공유한다.

1~7절은 [모델](books.rs)과 [템플릿](detail.html)을 직접 복사하는 실습이다. 바로 실행할 수 있는 [Books 앱](src/lib.rs)과 기존 출판사 문자열을 별도 테이블로 옮기는 과정은 [8절](#8-실행-예제에서-출판사-연결하기)에 있다. [9절](#9-저자와-대출을-분리해서-추가하기)은 기존 서재에 저자 다대다와 대출·반납을 추가하고 서로 다른 이력을 합친다.

## 기존 서점 DB의 도서 코드 확인하기

관리자가 입고 전 기존 서점의 도서 코드를 대조할 때는 [도서 코드 예제](examples/legacy_codes.rs)를 사용한다. 외부 `legacy_editions` 테이블에서 단일 정수 기본 키 `id`와 NULL을 허용하지 않는 `VARCHAR(24)` 열 `code`를 읽는다. 기존 DB의 다른 열과 Books의 관리 대상은 건드리지 않는다.

저장소 루트에서 `DATABASE_URL`을 별도 조회용 계정이나 기존 SQLite 파일의 절대 경로로 설정한다. 아래 명령은 한 페이지에 20개씩 ID 순으로 도서 코드를 출력한다.

```sh
cargo run --locked -p books --example legacy_codes -- 1
```

서버 DB는 `--example` 앞에 `--features postgres` 또는 `--features mysql`을 추가한다. `has_next`가 참이면 마지막 인수를 다음 페이지 번호로 바꾼다. 이 도구에는 HTTP 권한 판정이 없으므로 사용자용 API에 바로 연결하지 않는다. [부분 매핑의 검증 범위](../../docs/EXISTING_DATABASES.md#외부-테이블의-일부-열만-읽기)

지점별 소장 번호가 있는 서점이면 같은 예제의 `copy` 명령을 쓴다. `legacy_copies`의 기본 키는 `(branch, accession)`이다. 지점과 코드는 각각 `VARCHAR(24)`, 소장 번호는 정수이며 세 열 모두 NULL을 허용하지 않는다. 같은 소장 번호여도 다른 지점의 자료를 섞지 않는다.

```sh
cargo run --locked -p books --example legacy_codes -- copy East 7
```

조회한 도서의 `code`만 JSON으로 표시한다. 메모 등 불필요한 열은 [복합 기본 키 부분 매핑](../../docs/EXISTING_DATABASES.md#복합-기본-키를-가진-외부-테이블)에서 제외한다.

### PostgreSQL과 MySQL의 원래 타입으로 도서 조회하기

별도 서점이 관리하는 `legacy_native_editions` 테이블을 읽을 때는 [네이티브 조회 예제](examples/native_editions.rs)를 사용한다. 기존 서점에서 부여받은 읽기 전용 계정으로 `DATABASE_URL`을 설정한다. 이 예제는 해당 테이블을 새로 만들거나 책을 자동으로 가져오지 않는다.

`code`에는 일반 인덱스가 있고, `amount`는 정밀도 18·소수점 이하 4자리의 금액이다. `received_at`은 시점이 확정된 열이고, 시간대 정보가 없는 `returned_at`은 UTC로 저장한다고 확인한 경우다. 테이블과 값의 의미가 다르면 [열별 선언](../../docs/EXISTING_DATABASES.md#열별-선언과-경계)을 검토해 모델을 먼저 맞춘다.

```sh
cargo run --locked -p books --no-default-features --features postgres --example native_editions -- 15.5000 1
cargo run --locked -p books --no-default-features --features postgres --example native_editions -- 15.5000 1 --explain
```

MySQL에서는 `postgres`를 `mysql`로 바꾼다. 첫 명령은 사용 중인 도서 중 금액이 15.5000 이상인 도서를 코드 순서로 20건씩 읽는다. JSON 본문 전체는 출력하지 않고 값이 있는지, SQL NULL인지, JSON null인지 구별한다. 두 번째 명령은 같은 조건과 페이지의 계획을 확인한다.

## 1. 모델과 화면 연결하기

Nuages 0.1.0-dev의 기본 [Board 앱](../board)과 로컬 SQLite를 사용한다. Rust와 Cargo를 설치하고 새 터미널에서 저장소 또는 [소스 묶음](../../docs/PACKAGING.md)의 루트로 이동한다. 아래는 macOS·Linux 기준이다. 이 터미널에서 외부 DB와 출처 설정을 해제하고 현재 소스의 CLI를 준비한다. 같은 CLI가 이미 설치돼 있다면 설치 명령은 생략한다.

```sh
unset DATABASE_URL NUAGES_ORIGIN
export NUAGES_SOURCE="$PWD"
cargo install --path crates/nuages-cli --locked --root "$NUAGES_SOURCE/.local/cli"
export PATH="$NUAGES_SOURCE/.local/cli/bin:$PATH"
```

Nuages 소스 디렉터리와 나란히 새 연습용 앱을 만든다. 이미 만든 연습용 Board 앱을 확장한다면 아래 두 명령 대신 서버를 멈추고 그 앱의 `Cargo.toml`이 있는 디렉터리로 이동한다. 기존 앱에서는 변경 이력과 데이터를 먼저 백업한다.

```sh
nuages new ../library && cd ../library
```

생성이 실패하면 여기서 멈추고 경로를 확인한다. 생성한 앱은 원본 Nuages를 상대 경로로 참조하므로 두 디렉터리를 모두 유지한다. 이제부터는 계속 **앱 루트**에서 작업한다. 같은 이름의 파일이 없는지 확인한 후 [모델](books.rs)과 [템플릿](detail.html)을 복사한다.

```sh
mkdir -p templates/library
cp "$NUAGES_SOURCE/examples/books/books.rs" src/books.rs
cp "$NUAGES_SOURCE/examples/books/detail.html" templates/library/detail.html
```

`src/lib.rs`의 `mod articles;`와 `mod views;` 사이에 다음 선언을 추가한다.

```rust
mod books;
```

같은 파일의 `app()` 끝에서 `app.accounts(`부터 마지막 `.mount(cards)`까지를 아래 코드로 바꾼다. 위쪽의 `let app = App::new("Board");`와 HTML용 `app.admin_site("/admin/")`, 함수 끝의 닫는 중괄호는 유지한다. 기존 앱의 계정이나 리소스 구성을 바꾼 적이 있다면 기존 체인의 반환값을 `app`에 담아 마지막에 `books::mount(app)`만 연결한다.

```rust
    let app = app
        .accounts(
            Accounts::username()
                .signup()
                .password_confirmation()
                .local_mailbox(),
        )
        .mount(posts)
        .mount(cards);

    books::mount(app)
```

[books.rs](books.rs)의 `mount`는 `App`을 받아 다음 순서로 등록한 뒤 갱신된 앱을 돌려준다.

1. `Resource::<Book>::new()`에 `.name("library.books")`, `.api("/api/books/")`, `.view(Route::list("library.mine", "/api/my-books/", mine))`를 연결한다.
2. `html` 기능이 켜져 있으면 `.pages("/books/")`, `.detail_template("library/detail.html")`과 선택한 관리자 설정을 붙인다.
3. 같은 기능 조건에서 `app.template("library/detail.html", include_str!("../templates/library/detail.html"))`로 [상세 템플릿](detail.html)을 등록한다. `include_str!`의 상대 경로는 `src/books.rs`를 기준으로 계산한다.
4. `app.mount(books)`로 한 번만 등록한다. `App::model::<Book>()`을 추가할 필요가 없다.

도서 관리자 화면을 제공하지 않을 경우 `src/books.rs`의 두 번째 `let books`를 아래 코드로 바꾼다. 관리자 주소를 제거해도 `Policy`가 부여한 도서 관리자의 API 권한은 유지된다.

```rust
    #[cfg(feature = "html")]
    let books = books
        .pages("/books/")
        .detail_template("library/detail.html");
```

현재 행과 [화면에서 사용할 링크](../../docs/MODELS.md#데이터와-화면-조작을-구분하는-템플릿)를 분리한다. `record.title`은 공개한 필드, `record.owner.username`은 선택한 관계 필드다. 권한에 따라 빠지는 필드는 `is defined`로 확인한다. `links.edit`이 있는 경우에만 편집 링크를 제공한다. 상세 JSON에서는 `title`과 `owner`가 최상위 키로 온다. 이 예제의 `Date`도 `nuages::prelude::*`로 가져온다.

`#[schema(fields(...))]`에 표시할 필드를 나열한다. `Policy::scope`가 읽을 수 있는 행을 결정하고 `fields`가 직원 메모를 숨긴다. `allows`가 수정·삭제 가능 여부를 판정한다.

[내 책 목록](books.rs)의 `mine`은 로그인한 사용자의 키를 확인한 뒤 `ctx.objects().filter(|b| b.owner.belongs_to(owner))`로 등록자 조건을 더한다. 다른 사람의 공개 도서도 이 목록에는 나오지 않으며 담당자도 자기 책만 본다. `mount`에서는 `let b = Book::cols();`로 열을 한 번 가져와 `b.title`을 검색과 관리자 목록에 함께 쓴다. 기존 `Book::TITLE`과 같은 열이다.

## 2. 변경 이력을 확인하고 실행하기

```sh
nuages check
nuages describe
nuages migrations make
nuages migrations check
nuages migrations plan
```

`nuages describe`가 출력한 API 명세에 `/api/books/`, `/api/books/{id}/`, `/api/my-books/`가 있는지 확인한다. 계획에는 `library_book` 테이블 추가가 있어야 한다. 첫 실행이면 게시판과 계정 테이블도 포함될 수 있다. 기존 앱에서는 적용한 이력을 보존하고 예상한 변경만 있는지 확인한다. `migrations check` 성공은 저장 선언과 이력 파일이 일치한다는 뜻이다. DB에는 아래 `apply` 단계에서 반영한다.

```sh
nuages migrations apply
nuages migrations status
NUAGES_BIND=127.0.0.1:18787 nuages run
```

`status`에서 모든 이력이 `applied`로 표시되는지 확인한다. 앱의 `Cargo.lock`, 모델과 `migrations/`를 함께 버전 관리한다. 기본 기능에서는 HTML과 API를 모두 사용할 수 있다. 브라우저에서 [가입](http://127.0.0.1:18787/auth/signup/) 후 [로그인](http://127.0.0.1:18787/auth/login/)한다. Board의 홈은 기존 게시판으로 연결되므로 [도서 목록](http://127.0.0.1:18787/books/)으로 직접 이동한다.

### 게시판과 서재 이력을 나눠 설치하기

[Books의 전체 실행 예제](tests/library.rs)를 빈 DB에서 앱별 이력으로 설치할 때는 위의 번호 이력 생성 대신 다음 명령을 쓴다. 이미 번호 파일이 있으면 그 파일은 유지하고 새 변경부터 앱별로 기록한다. 아래의 번호 기반 분기와 압축 실습은 별도의 프로젝트 디렉터리에서 진행한다.

```sh
nuages migrations make --app nuages --name services
nuages migrations make --app board --name articles
nuages migrations make --app library --name catalog
nuages migrations graph --target library.catalog
nuages migrations plan --target library.catalog
nuages migrations apply --target library.catalog
nuages migrations status
nuages migrations apply
```

책 소유자의 외래키로 계정 테이블이 먼저 준비된다. 서재만 적용한 뒤에는 게시판이 미설치 상태이며 마지막 `apply`로 전체 앱을 준비한다. [구입 대장 추가](tests/library/acquisitions.rs)와 [기존 가격을 유지하는 저장 전환](tests/library/quotes.rs)은 서재의 이전 작업에 이어진다. [앱별 이력과 복구](../../docs/DATABASES.md#앱별-의존성과-기존-이력-이어-쓰기)

## 3. 한 권을 등록하고 다른 계정에서 읽기

1. `reader1`로 로그인해 [새 책 등록 폼](http://127.0.0.1:18787/books/new/)에서 제목에 `<em>봄</em> & 여름`, 출간일에 `2024-02-29`를 입력한다. 공개는 선택하지 않는다.
2. `/books/{id}/`에서 ‘내 서재 · 비공개’, 제목, 출간일, 등록자, 도서 수정 링크를 확인한다. 제목의 `<em>`은 글자로 표시되어야 한다. 아래 경로의 `{id}`에는 실제 도서 ID를 넣는다.
3. [내 책 API](http://127.0.0.1:18787/api/my-books/)의 `items`에서 방금 등록한 책을 찾는다. `/api/books/{id}/`의 `owner.username`은 `reader1`이다. `staff_note`는 응답에서 빠진다.
4. 별도 브라우저 프로필에서 로그아웃 상태와 두 번째 계정 `reader2`를 각각 확인한다. 둘 다 목록에서 비공개 책을 볼 수 없으며 상세 HTML과 JSON은 404를 반환한다. 로그아웃 상태에서 `/api/my-books/`는 401을 반환한다.
5. `reader1`이 상세 화면에서 ‘도서 수정’을 눌러 공개로 바꾼다. `reader2`와 방문자에게 같은 책이 보이고 수정 링크는 보이지 않아야 한다. `reader2`의 내 책 목록에는 여전히 나타나지 않는다. [공개 도서 검색](http://127.0.0.1:18787/api/books/?is_public=true&q=봄)에서도 확인한다.

## 4. JSON으로 등록하고 변경하기

앱에 로그인한 탭에서 같은 출처로 요청한다. 브라우저의 쿠키와 현재 세션의 `csrf` 값을 함께 사용한다. 아래 예제는 로컬 테스트용으로 별도의 비공개 책 한 권을 만든다. 브라우저 개발자 도구의 콘솔에서 첫 번째 코드 블록을 실행하고 201 응답을 확인한다.

```js
async function bookRequest(method, path, payload) {
  const { csrf } = await (await fetch("/api/session/")).json()
  const response = await fetch(path, {
    method,
    headers: { "Content-Type": "application/json", "X-CSRF-Token": csrf },
    body: JSON.stringify(payload),
  })
  return { status: response.status, data: await response.json() }
}

const created = await bookRequest("POST", "/api/books/", {
  title: "달력 속 식물",
  published_on: "2024-02-29",
})
console.log(created)
```

응답에 `is_public: false`와 현재 `version`이 있어야 한다. 아래 첫 요청은 책을 공개하고 출간일을 지운다. 두 번째 요청에는 의도적으로 변경 전 버전을 사용한다.

```js
const path = "/api/books/" + created.data.id + "/"
const version = created.data.version
console.log(await bookRequest("PATCH", path, { version, is_public: true, published_on: null }))
console.log(await bookRequest("PATCH", path, { version, title: "이전 버전으로 수정" }))
```

첫 요청은 200, 다음 요청은 409다. 다시 조회해 제목이 원래 값이고 출간일은 `null`인지 확인한다. 공개 후에도 `reader2`는 이 책을 수정할 권한이 없다. 일반 등록자가 최신 버전과 함께 `staff_note`를 보내면 403으로 전체 변경이 거부된다. 잘못된 날짜 `2023-02-29`를 보내면 422이며 저장된 버전과 값은 유지된다.

## 5. 담당자 화면을 선택한 경우

`reader1`로 출간일과 공개 여부를 비워 둔 책을 한 권 더 등록한다. 상세 화면의 출간일은 ‘미상’으로 표시된다. 격리된 연습용 앱에서 `librarian`을 가입시킨 뒤 같은 앱 디렉터리의 다른 터미널에서 다음 명령을 실행한다.

```sh
unset DATABASE_URL NUAGES_ORIGIN
cargo run --locked -- manage staff librarian --group librarians --grant library.manage
```

이 명령은 해당 계정에 직원 자격과 `librarians` 소속을 부여하고 **그룹 전체에 권한을 추가**한다. 기존 그룹을 사용하는 환경에서는 영향을 먼저 확인한다. 권한 변경 후 다시 로그인한다.

[도서 관리자](http://127.0.0.1:18787/admin/books/)에서 비공개 도서도 조회하고 공개 도서와 비공개 도서에 각각 직원 메모를 저장한다. 담당자는 일반 상세 화면과 API에서도 메모를 볼 수 있다. `reader1`과 `reader2`에게는 메모가 노출되지 않아야 한다. 담당자의 내 책 목록은 담당자가 직접 등록한 책으로 한정된다.

## 6. 기존 책을 유지하며 출판사 추가하기

앞에서 `reader1`이 처음 등록해 공개한 책을 사용한다. 로그아웃한 브라우저에서 `/api/books/{id}/`를 열고 실제 ID, 제목, 출간일, 등록자, 공개 여부와 `version`을 기록한다. `staff_note`는 보이지 않아야 한다. 비공개 도서도 확인하려면 한 권은 비공개로 남겨 둔다. 도서 상세 주소를 보관한 뒤 서버 터미널에서 Ctrl+C로 서버를 멈춘다. [백업 안내](../../docs/OPERATIONS.md#백업과-복원)에 따라 변경 전 앱 코드와 이력, DB와 파일을 함께 보관한다. 이 실습은 같은 SQLite 파일과 `migrations/`를 계속 사용한다.

`src/books.rs`에서 다음 두 곳에 표시한 줄을 추가한다. `+`는 추가할 줄을 나타낸다. `Option<String>`으로 선언해 기존 행을 일괄 수정하지 않고 NULL을 허용한다. 공개 도서의 출판사는 방문자도 볼 수 있도록 `schema`에 명시한다.

```diff
 #[schema(fields(
     id,
     title,
+    publisher,
     published_on,
```

```diff
     pub version: Revision,
+    #[column(label = "출판사")]
+    pub publisher: Option<String>,
 }
```

자동 입력 폼은 모델의 레이블을 사용한다. 직접 작성한 상세 화면에는 `templates/library/detail.html`의 `<dl class="attributes">` 바로 아래에 표시할 내용을 추가한다.

```html
    <div><dt>출판사</dt><dd>{{ record.publisher or "미상" }}</dd></div>
```

두 명령을 차례로 실행한다. **두 번째 명령에서 아직 기록하지 않은 열을 알려 주며 중단되는 것이 정상**이다.

```sh
nuages check
nuages migrations check
```

`check`는 올바른 앱 선언을 확인한다. `migrations check`는 DB에 접속하거나 이력을 만들지 않고 빠진 `column library.Book.publisher`를 보고한다. 다른 열이나 이력 오류가 보이면 [진단 안내](../../docs/DATABASES.md#선언과-이력의-차이만-확인하기)에서 원인부터 확인한다.

```sh
nuages migrations make
nuages migrations check
nuages migrations status
nuages migrations plan
```

이제 파일 검사는 성공한다. `status`에서 기존 이력은 `applied`, 새 이력 하나는 `pending`이어야 한다. 계획에서 `library_book`에 `publisher`를 추가하는지 확인한다. 이전 파일은 수정하지 않는다.

```sh
nuages migrations apply
nuages migrations status
nuages migrations plan
NUAGES_BIND=127.0.0.1:18787 nuages run
```

모든 이력이 `applied`이고 계획이 `No pending migrations.`라고 표시되면 다음을 확인한다.

1. 보관해 둔 같은 도서 API 주소를 다시 연다. 기존 값과 버전이 그대로이고 `publisher`만 `null`로 추가된다. 상세 화면에는 출판사가 ‘미상’으로 나온다.
2. `reader1`로 로그인해 도서 수정 폼에서 출판사에 `여름책방`을 입력한다. 기존 공개 선택을 유지해 저장한다. 같은 API 주소에서 새 값과 한 단계 증가한 버전, 방문자에게 계속 숨겨진 직원 메모를 확인한다.
3. 비공개로 남긴 책이 있다면 방문자에게 여전히 404인지 확인한다. 담당자 화면을 구성했다면 `librarian`으로 이전에 입력한 메모도 확인한다.

선택 열 추가는 `migrations revert`로 자동 취소할 수 없다. 기존 이력을 지우거나 열을 삭제하면 새로 입력한 값을 잃을 수 있다. [되돌리기](../../docs/UPGRADING.md#되돌리기)에서 변경 전 백업과 이후 쓰기 처리 방법을 확인한다.

## 7. API만 사용하는 앱

기본 기능으로 이미 만든 앱에서 화면만 닫으려면 `src/main.rs`에서 `board_app::app().api_only().run()`을 호출한다. 같은 이력을 유지한 채 도서 API가 동작하고 도서 HTML 및 관리자 경로는 닫혀야 한다. 처음부터 HTML과 이미지 의존성을 제외하려면 새 앱에서 첫 마이그레이션부터 `cargo run --no-default-features --features sqlite -- migrations make`와 같은 기능 조합을 모든 명령에 사용한다.

## 8. 실행 예제에서 출판사 연결하기

[Books](src/lib.rs)는 `board_app::app()`에 [도서](src/book.rs)와 [출판사](src/press.rs)를 등록한다. 같은 이름을 여러 책이 공유하며, 이름을 수정하면 연결된 책 모두에 새 이름이 표시된다. 기존 서재는 6절의 `publisher` 원문과 `press_id` 연결을 대조한 뒤 원문 열을 제거한다. 새 서재는 처음부터 선택 참조 `press_id`만 둔다.

[도서 등록과 수정](src/book.rs)에서 출판사 이름으로 검색하고 선택할 수 있다. 일반 독자에게는 공개된 책이나 본인의 책에서 확인할 수 있는 출판사만 보이며 사서는 전체 출판사를 선택할 수 있다. 기존 출판사를 유지하거나 빈 항목을 선택해 연결을 해제한다. JSON 입력은 `press_id`, 응답은 `press` 객체 또는 `null`이다. HTML을 제외한 앱에도 같은 저장 권한을 적용한다.

### 새 서재 또는 기존 서재 준비하기

저장소 루트에서 아래 명령으로 현재 앱과 두 단계의 이전용 실행 파일을 준비한다. 다른 디렉터리를 `CARGO_TARGET_DIR`로 지정했다면 실행 파일 경로도 바꾼다. 이 예에서는 기본 기능인 SQLite·HTML·이미지를 세 실행 파일에서 동일하게 사용한다.

```sh
unset DATABASE_URL NUAGES_ORIGIN BOOKS_MIGRATION_STAGE
cargo build --locked -p books --bin books --example publisher_text --example publisher_links
BOOKS="$PWD/target/debug/books"
EARLIER="$PWD/target/debug/examples/publisher_text"
LINKS="$PWD/target/debug/examples/publisher_links"
mkdir -p .local/books
cd .local/books
```

**새 서재**에서 새 이력으로 시작할 때는 다음 명령만 실행한 뒤 [도서와 출판사 확인](#도서와-출판사-확인)으로 이동한다. 이전 이력을 배포받았다면 새 파일을 만들지 않고 그 이력의 계획을 확인해 적용한다.

```sh
"$BOOKS" migrations make
"$BOOKS" migrations plan
"$BOOKS" migrations apply
NUAGES_BIND=127.0.0.1:18787 "$BOOKS" run
```

기존 서재의 전환을 연습하려면 **별도의 비어 있는 작업 디렉터리**에서 [이전 저장 정의](examples/publisher_text/app.rs)를 사용한다.

```sh
"$EARLIER" migrations make
"$EARLIER" migrations apply
NUAGES_BIND=127.0.0.1:18787 "$EARLIER" run
```

기존 버전 실습은 Board의 가입·로그인과 도서 API만 사용한다. [회원가입](http://127.0.0.1:18787/auth/signup/) 후 [로그인](http://127.0.0.1:18787/auth/login/)한 탭에서 4절의 `bookRequest` 함수를 정의하고 다음처럼 두 권을 등록한다. 응답의 책 ID와 버전을 기록하고 서버를 멈춘다.

```js
await bookRequest("POST", "/api/books/", {
  title: "꽃과 나무", publisher: "  여름책방  ", is_public: true
})
await bookRequest("POST", "/api/books/", {
  title: "나의 정원", publisher: "여름책방"
})
```

6절의 프로젝트에 이미 책이 있다면 이전 버전 준비를 생략한다. 해당 프로젝트의 기존 이력과 DB를 [백업](../../docs/OPERATIONS.md#백업과-복원)하고 같은 기능을 켠 실행 파일로 그 프로젝트 디렉터리에서 진행한다. 추가로 정의한 앱이나 모듈이 있다면 해당 선언도 유지해야 한다.

### 변경 기록과 적용

**기존 서재**에서 웹 서버와 워커, 관리 명령 등 모든 쓰기를 멈춘다. 원문과 관계가 함께 있는 [중간 단계의 저장 정의](src/publisher_links.rs)를 사용해 출판사 모델과 참조 열을 기록하고 [이름 분리 함수](src/split_publishers.rs)를 별도 데이터 이전으로 추가한다. 이미 참조와 분리 이력을 적용한 서재는 이전 파일을 그대로 두고 [대사와 원문 열 제거](#대사와-원문-열-제거)로 이동한다. 미리 보기는 등록 작업과 버전을 보여 주며 실제 행은 읽지 않는다.

```sh
"$LINKS" migrations make
"$LINKS" migrations make --dry-run --data library.split_publishers 1
"$LINKS" migrations make --data library.split_publishers 1
"$LINKS" migrations check
"$LINKS" migrations plan
```

계획에 `library_publisher` 생성, `library_book.press_id` 추가와 `library.split_publishers` 실행이 포함되어야 한다. 중간 실행 파일은 이력 작성과 적용에만 쓴다.

```sh
"$LINKS" migrations apply
"$LINKS" migrations status
```

### 대사와 원문 열 제거

**삭제 전 복원 가능한 백업을 확인하고, 대사 시작부터 삭제가 끝날 때까지 쓰기를 계속 중지한다.** [대사 함수](src/reconcile_publishers.rs)는 128권씩 읽어 공백을 정리한 원문과 연결된 출판사 이름을 대조한다. 출판사명이 바뀌었거나 유효한 원문에 연결이 없으면 해당 책 ID와 함께 적용을 멈춘다. 원문이 없는 새 책의 유효한 연결은 보존한다.

```sh
"$LINKS" migrations make --data library.reconcile_publishers 1
BOOKS_MIGRATION_STAGE=catalog "$BOOKS" migrations make --dry-run --drop-column library.Book publisher
BOOKS_MIGRATION_STAGE=catalog "$BOOKS" migrations make --drop-column library.Book publisher
BOOKS_MIGRATION_STAGE=catalog "$BOOKS" migrations check
BOOKS_MIGRATION_STAGE=catalog "$BOOKS" migrations plan
```

`--drop-column`은 데이터 손실을 명시적으로 선택하는 명령이다. **반드시 대사 파일을 먼저 작성한다.** 계획에 `library.reconcile_publishers`와 그 뒤의 `library_book.publisher` 제거가 순서대로 있는지 확인한다. 대사에서 오류가 발생하면 변경 작업을 중단하고 원문·참조·업무 기록을 확인해 잘못된 쪽을 정정한 뒤 같은 이력을 다시 적용한다. 출판사명을 의도적으로 수정한 경우 원문을 검토 없이 덮어쓰지 않는다. 이미 대사를 통과한 뒤에 쓰기가 재개됐다면 이전 대사 결과를 신뢰할 수 없다. 삭제를 보류하고 백업과 대사 이후 변경을 확인한다.

```sh
BOOKS_MIGRATION_STAGE=catalog "$BOOKS" migrations apply
BOOKS_MIGRATION_STAGE=catalog "$BOOKS" migrations status
```

제거한 원문의 양 끝 공백, NULL과 공백 문자열의 구분은 관계만으로 복원할 수 없다. 이력과 적용 전 백업을 보존한다. [기존 서재 전환과 새 설치](tests/library.rs)는 `./db verify sqlite pg mysql --books`가 기존 설치, 압축 설치와 직접 설치를 엔진마다 서로 다른 임시 DB에서 실행한다. [SQLite 복구 예제](tests/library/recovery.rs)에서는 두 번째 페이지의 불일치와 누락을 각각 고친 뒤 130권의 연결과 참조 무결성을 확인한다.

기존 서재는 이제 출판사 연결만 있는 P24 상태다. 다음 [9절](#9-저자와-대출을-분리해서-추가하기)에서 이력을 확장하고 현재 서버를 실행한 뒤 도서를 확인한다.

### 도서와 출판사 확인

[도서 목록](http://127.0.0.1:18787/books/)과 [내 책](http://127.0.0.1:18787/api/my-books/)에서 같은 출판사로 등록한 두 책이 같은 `press.id`와 `press.name`을 참조하는지 확인한다. 새 설치에서는 도서 담당자로 출판사를 먼저 등록하고 연결된 책을 만든다. 방문자는 공개된 첫 번째 책만 읽을 수 있다. 원래 등록자와 버전, 출간일, 공개 여부 및 직원 메모는 유지된다. 도서 담당자 설정은 5절에서 사용한 `library.manage` 권한을 따른다.

| 대상 | 동작 |
| --- | --- |
| [도서 API](http://127.0.0.1:18787/api/books/) | 응답은 `"press":{"id":"1","name":"여름책방"}` 또는 `"press":null`을 담는다. 관계를 지정할 때는 `"press_id":"1"`을, 해제할 때는 `"press_id":null`을 보낸다. 실제 ID를 사용한다. |
| 일반 등록자 | 이미 볼 수 있는 책에 연결된 출판사만 지정할 수 있다. 다른 사람의 비공개 책에만 등장하는 출판사 ID와 존재하지 않는 ID는 동일하게 거부된다. |
| 도서 담당자 | [출판사 관리자](http://127.0.0.1:18787/admin/publishers/)와 `/api/staff/publishers/`에서 출판사를 관리한다. 이미 참조 중인 출판사의 삭제는 거부된다. |

### 출판사 이름의 기준과 실패 복구

- 양 끝 공백을 제거한 문자열이 같을 때 하나의 출판사로 연결한다. 대소문자와 내부 공백은 구분한다. NULL과 공백뿐인 문자열은 연결하지 않는다. ‘미상’처럼 글자가 있는 이름은 그대로 사용한다.
- 이름 한도는 이 예제의 고유 문자열 열에 선언한 255자다. 한도를 넘거나 기존 연결이 원문과 충돌하면 책 ID와 함께 오류를 반환한다. 원문을 자동으로 잘라 저장하지 않는다.
- 기본 키 순서로 128권씩 읽고 한 이전 작업을 하나의 트랜잭션에서 처리한다. 페이지 경계에서 커밋하지 않는다. 실패하면 `migrations status`와 `migrations plan`을 확인하고 원문과 기존 연결을 대조한다. DDL 적용 여부는 엔진에 따라 달라질 수 있다. 쓰기를 중지하고 해당 기록을 올바르게 정정한 뒤 같은 이력으로 `migrations apply`를 다시 실행한다.
- 이전 후 새 책과 출판사 수정까지 일괄 취소하면 데이터가 손실될 수 있어 자동 역적용을 제공하지 않는다. 이전 상태로 돌아가려면 같은 시점의 백업과 그 이후 쓰기를 함께 검토한다. 이력 재생에 필요한 [버전 1 소스](src/split_publishers.rs)를 보존하고 데이터 규칙 변경은 새 버전으로 기록한다. [과거 모델 이전과 복구](../../docs/DATABASES.md#과거-모델로-데이터-옮기기)

저장소 루트에서 `cargo test --locked -p books --test library`로 SQLite를 확인하거나 `./db verify sqlite pg mysql --books`로 선택한 엔진을 함께 확인한다. [공통 시나리오](tests/library.rs)는 기존 책과 권한, 공개 응답과 출판사 연결을 검증한다. [SQLite 복구 검사](tests/library/recovery.rs)는 130번째 책에서 실패한 후의 전체 롤백, 원문 보존과 재시도를 확인한다.

## 9. 저자와 대출을 분리해서 추가하기

[저자 카드](src/authors.rs)는 목록과 연결 결과에서 같은 타입을 쓴다. [대출](src/loans.rs)·[예약](src/holds.rs)은 URL로 대상을 정하는 빈 입력 객체와 각 영수증을 선언한다. 대출자가 아닌 회원에게는 대출 가능 여부만 보이며 `loan`은 `null`이다. [가격 이전](src/quotes.rs)도 한 응답 타입으로 소수 네 자리를 유지한다. 각 응답의 타입은 직렬화와 OpenAPI에서 함께 사용한다.

[대출 가능 여부](src/loans.rs)는 `ctx.read`에서 도서 공개 여부와 현재 대출을 한 시점에 조회한다. 보호된 도서는 `Command::with` 안에서 리소스의 `values(|b| b.is_public).get(book)`으로 허용된 값만 선택한다. 대출은 재시도할 때마다 권한과 현재 대출자를 확인한다. 반납은 `#[atomic]` 함수가 대출 기록을 잠그고 반납 시각과 변경 이력을 함께 확정한다.

[앱의 네 가지 선언](src/lib.rs)에서 `catalog()`는 원문 열을 제거한 기존 서재다. `with_authors()`와 `with_loans()`는 각각 저자와 대출만 추가한다. `app()`은 두 기능을 함께 제공한다. [실행 파일](src/main.rs)의 `BOOKS_MIGRATION_STAGE`는 `migrations` 명령에서만 사용하며 서버를 시작할 때는 지정하지 않는다.

### 기존 DB 유지와 이력 병합

8절의 출판사 전환까지 적용한 앱 디렉터리에서 시작한다. 적용한 파일은 그대로 두고 코드와 이력·DB를 함께 백업한다. 새 서재에 이미 최신 이력을 적용했다면 바로 [대출과 반납](#대출과-반납)으로 이동한다.

팀에서 별도 분기를 만들 필요가 없다면 `"$BOOKS" migrations make`로 새 테이블을 한 번에 기록할 수 있다. 두 분기가 다른 이력을 만든 상황을 재현하려면 대신 아래 순서로 진행한다. `LOANS`에는 공통 이력 파일만 복사한다. 해당 디렉터리에서 DB를 만들거나 기존 DB에 연결하지 않는다.

```sh
LOANS="$(mktemp -d)"
"$BOOKS" migrations branch "$LOANS/migrations"
(
  cd "$LOANS" || exit 1
  BOOKS_MIGRATION_STAGE=loans "$BOOKS" migrations make
)
BOOKS_MIGRATION_STAGE=authors "$BOOKS" migrations make
BOOKS_MIGRATION_STAGE=authors "$BOOKS" migrations plan
BOOKS_MIGRATION_STAGE=authors "$BOOKS" migrations apply
"$BOOKS" migrations merge "$LOANS/migrations" --ordered --json
```

미리보기에서 공통 파일과 양쪽 끝의 체크섬을 확인한다. 로컬에는 이미 저자와 연결 테이블이 있으므로 추가할 작업은 `library.Loan` 테이블 생성이다. 같은 번호를 가진 다른 분기의 파일로 기존 파일을 교체하면 적용한 이력이 손상된다. 두 분기를 만들었다면 아래 명령에서 검토한 지문을 입력한다. 한 이력에서 작업했다면 바로 `migrations check`부터 실행한다.

```sh
printf 'Reviewed fingerprint > '
IFS= read -r FINGERPRINT
"$BOOKS" migrations merge "$LOANS/migrations" --ordered --write --reviewed "$FINGERPRINT"
"$BOOKS" migrations check
"$BOOKS" migrations plan
"$BOOKS" migrations apply
"$BOOKS" migrations status
NUAGES_BIND=127.0.0.1:18787 "$BOOKS" run
```

[검토 지문](../../docs/DATABASES.md#두-이력의-부모와-검토한-결과-고정하기)은 계보와 실제로 추가할 파일을 고정한다. [분기 검사](tests/library/branches.rs)는 저자 이력 적용 후 실제 도서에 저자를 연결한 상태에서 대출 이력만 병합한다. 양쪽 원본 파일, 병합 재실행, 새 설치와 최종 저장 정의의 일치, 기존 도서와 연결 보존을 확인한다.

### 일곱 단계를 한 번에 설치하기

기존 원문 모델, 출판사 참조 추가, 이름 분리, 대사, 원문 삭제, 저자, 대출이 순서대로 1~7번인 경우다. 다른 단계가 있는 서재라면 `migrations status`로 끝 번호를 먼저 확인한다. [두 이전 함수](src/lib.rs)는 기존 책의 값만 처리하므로 빈 서재에서만 생략할 수 있다. 실제 책이 있는 DB에서는 계속 원래 함수를 실행한다.

```sh
"$BOOKS" migrations squash 7
"$BOOKS" migrations squash 7 --write
```

생성한 `migrations/squash/000007.json`을 원본 파일과 함께 보관한다. 기존 DB를 계속 쓸 때는 원래대로 `migrations apply`를 사용한다. 다음 명령은 **같은 이력을 복사한 빈 설치 디렉터리와 별도의 새 DB**에서만 실행한다.

```sh
"$BOOKS" migrations plan --squashed
"$BOOKS" migrations apply --squashed
"$BOOKS" migrations status
```

[설치 검사](tests/library.rs)에서 기존 DB에는 일곱 파일이 모두 기록되고 압축 설치에서는 첫 기록이 7번이다. 새 DB에 출판사와 책을 등록하고 저자를 연결해 대출·반납한 뒤 재시작해 감사를 확인한다. 7번 이전으로 되돌릴 때는 기존 설치의 백업이 필요하다.

### 저자 연결

[저자 코드](src/authors.rs)는 `#[model_field(trim)]`을 선언한 문자열 타입이다. 입력 폼, 직접 저장과 동등 조회에서 양끝 공백을 제거하고 대소문자는 그대로 둔다. `" R-1 "`과 `"R-1"`을 여러 번 전송해도 같은 저자와 연결되며, `"r-1"`은 별도 코드다. 이 규칙은 기존 폼이 사용하던 공백 처리와 같다. 이전에 DB에 직접 입력한 값이 있으면 도입 전에 [표준값과 충돌 여부](../../docs/WEB.md#모델-문자열의-입력과-저장)를 확인한다.

HTML을 활성화하면 [직원용 저자 관리](src/admin.rs)에서 `admin.register::<Author>()`에 입력 설정과 목록·내려받기를 연결한다. 저자명은 등록 API와 관리자 양쪽에서 앞뒤 공백을 제거하고 빈 값은 거부한다. 기존 이름은 읽을 때 바꾸지 않는다. `/admin/library/author/`에서 이름을 저장하면 저자를 공유하는 책에 반영된다. 저자 코드는 생성할 때만 입력할 수 있다. 같은 관리자 모듈에서 `admin.resource(BOOKS)`로 도서 화면을 구성해 [도서 리소스](src/book.rs)의 사서 자격과 비공개 도서 규칙을 그대로 쓴다.

교정 담당자에게는 직원 자격과 `library.Author.view`·`library.Author.change`를 부여한다. 비공개 도서를 보는 권한과 도서에 저자를 연결하는 업무 권한은 따로 유지된다. 관리자의 교정은 `admin.library.Author` 이력에, 기존 등록과 도서별 연결 작업은 각각 `library.Author`와 `library.Credit`에 기록한다. [교정 후 재요청과 권한 회수 검증](tests/library/reading.rs)

기존 도서 화면과 공개 API는 그대로 유지한다. 아래 추가 경로는 로그인해야 사용할 수 있다. 먼저 `library.manage` 권한을 가진 도서 담당자로 로그인한 뒤 4절의 `bookRequest`를 사용한다. `1`은 실제 도서 ID로 바꾼다.

```js
const authors = "/api/books/1/authors/"
const credit = await bookRequest("POST", authors, {code: "A-17", name: "이서진"})
console.log(await (await fetch(authors)).json())
```

[저자와 연결](src/authors.rs)의 기준은 담당자가 부여하는 저자 코드다. 이름이 같아도 코드가 다르면 다른 사람이다. 같은 코드를 다른 책에도 쓸 수 있다. 이름이 다르면 409로 거부한다. 책과 저자의 조합은 한 번만 연결되고 재전송은 같은 연결을 반환한다. 응답의 `id`는 연결 ID, `author_id`는 저자 ID다. 담당자는 `DELETE /api/books/{id}/authors/{credit}/`로 해당 연결만 지울 수 있다. 독자는 볼 수 있는 책에 한해 연결 목록을 20개씩 조회한다. 담당자용 저자 코드는 응답에 포함하지 않는다.

### 대출과 반납

로그인한 독자는 공개 도서 한 권을 대출할 수 있다. 한 도서 레코드는 한 권의 실물을 의미한다. [대출 처리](src/loans.rs)는 로그인한 계정과 서버 시각을 사용하므로 본문에는 빈 객체를 보낸다.

```js
const loans = "/api/books/1/loans/"
const { data: receipt } = await bookRequest("POST", loans, {})
console.log(await (await fetch(loans)).json())
console.log(await bookRequest("POST", loans + receipt.id + "/return/", {}))
```

- 대출 중에는 `(book, active)` 고유 제약에서 한 권당 `active=true`인 행 하나만 허용한다. 같은 독자의 진행 중인 대출 요청은 기존 영수증을 반환한다. 다른 독자가 먼저 대출했다면 409다.
- `GET`은 도서 접근 정책과 대출 상태를 같은 스냅샷에서 읽는다. 대출자와 담당자에게만 진행 중인 영수증을 보여 준다. 다른 독자에게는 `available`과 `loan: null`을 반환한다. 대출자의 계정 정보는 공개하지 않는다.
- 대출자와 담당자는 영수증 ID를 지정해 반납한다. 반납 후 `active`는 NULL이고 반납 시각은 보존된다. 이전 영수증으로 다시 반납해도 다음 대출은 영향을 받지 않는다. 반납 후 다시 대출을 요청하면 새 대출이다.
- 소유자가 책을 비공개로 전환하더라도 기존 대출자는 보관한 영수증으로 반납할 수 있다. 대출 이력이 있는 도서의 삭제는 제한된다. 대출·반납 및 저자 연결 변경은 감사 기록과 같은 트랜잭션에 담는다.

[독자·담당자 검사](tests/library/reading.rs)는 같은 책에 대한 두 독자의 동시 요청, 재전송, 이전 영수증과 권한 범위를 확인한다. `./db verify sqlite pg mysql --books`로 기존 데이터 전환, 압축 설치와 현재 모델의 직접 설치를 비교한다.

## 선택형 브라우저별 도서 목록 설정

[설정 예제](examples/preferences/app.rs)는 공개 도서만 보기 여부를 현재 브라우저의 로그인 세션에 저장한다. 같은 계정으로 로그인한 다른 브라우저의 설정에는 영향을 주지 않는다. [세션 설정과 수명](../../docs/WEB.md#브라우저별-화면-설정-저장하기)

8~9절에서 준비한 일반 서재의 코드·이력·DB를 함께 백업한다. 아래는 저장소 루트에서 예제를 빌드하고 8절의 프로젝트에 적용한다. 프로젝트 경로나 빌드 디렉터리, DB 기능을 바꿨다면 같은 설정을 사용한다.

```sh
cargo build --locked -p books --example preferences
PREFERENCES="$PWD/target/debug/examples/preferences"
cd .local/books
"$PREFERENCES" migrations make
"$PREFERENCES" migrations plan
"$PREFERENCES" migrations apply
NUAGES_BIND=127.0.0.1:18787 "$PREFERENCES" run
```

- 로그인 후 `GET /api/reading-preferences/`를 호출하면 기본값은 `{"public_only":false,"books":"/api/books/"}`다.
- 같은 출처와 CSRF 값을 사용해 `POST /api/reading-preferences/`에 `{"public_only":true}`를 보낸다. 응답의 `books` 주소를 열면 공개 도서만 조회한다. 기존 계정별 도서 정책과 직원 메모 제한을 유지한다.
- `POST /api/reading-preferences/toggle/`에 빈 객체를 보내면 현재 설정을 전환한다. 같은 브라우저의 두 탭에서 동시에 전환하면 두 변경을 순차 적용해 처음 값으로 돌아온다.
- `DELETE /api/reading-preferences/`를 호출하면 현재 브라우저의 선택만 초기화한다. 앱 재시작 후에도 유효한 세션의 설정은 유지된다. 로그아웃하고 새로 로그인하면 기본값으로 시작한다.

이력을 만든 뒤에는 설정 예제로 실행한다. 저장 모듈을 선언하지 않는 원래 실행 파일로 최신 이력을 관리하지 않는다. [기존 서재 전환과 여러 브라우저 확인](tests/library/preferences.rs)

## 선택형 수령 예약

SQLite와 PostgreSQL에서 [수령 예약 예제](examples/conditional_holds.rs)를 실행하면 [수령 예약](src/holds.rs)만 추가한 서재를 사용할 수 있다. 기존 앱과 분리한 실습용 사본에서 실행한다. 아래 명령은 저장소 루트를 기준으로 하며 SQLite를 사용한다. PostgreSQL은 별도 실습용 DB의 `DATABASE_URL`과 `--features postgres`를 지정한다.

```sh
cargo run --locked -p books --example conditional_holds -- migrations make
cargo run --locked -p books --example conditional_holds -- migrations plan
cargo run --locked -p books --example conditional_holds -- migrations apply
cargo run --locked -p books --example conditional_holds -- migrations constraints --verify
cargo run --locked -p books --example conditional_holds -- run
```

- 로그인한 사용자가 공개 도서에 `POST /api/books/{id}/holds/`로 빈 JSON 객체를 보내면 수령 예약 영수증을 받는다. 동시에 같은 책을 예약하면 한 건만 생성되고 다른 요청은 409다.
- 신청자가 `POST /api/books/{id}/holds/{hold}/cancel/`에 빈 객체를 보내면 해당 예약만 취소한다. 다음 신청자에게 같은 책을 배정해도 이전 영수증을 다시 취소해서 새 예약을 바꿀 수 없다. 다른 독자의 영수증은 조회하지 않는다.
- [조건부 고유 키](../../docs/DATABASES.md#조건에-맞는-행의-고유-키)는 취소되지 않은 예약만 제한한다. 수령 예약과 대출은 서로 다른 기록이다. 기본 `books_app::app()`에는 예약 모듈이 없으며 MySQL을 포함한 세 엔진의 기존 대출 방식을 유지한다. MySQL에서 예약 모듈을 설치하려 하면 적용 전에 실패한다.

## 출판사를 삭제하기 전에 도서 수 확인하기

Books가 설치된 프로젝트 루트에서 실제 출판사 ID를 넣어 `nuages preview-delete library.Publisher 1`을 실행한다. 앱 실행 파일을 직접 사용하는 경우에는 `"$BOOKS" preview-delete library.Publisher 1`을 쓸 수 있다. [보고서의 범위](../../docs/DATABASES.md#한-행을-삭제하기-전에-참조-확인하기)는 앱이 관리하는 외래키다. `library.Book`의 `press_id`에 해당하는 `direct_rows`가 1이면 도서 한 권이 이 출판사를 참조한다. `Restrict`는 실제 참조가 남은 출판사의 삭제를 제한한다.

[실행 검사](tests/library.rs)는 새 설치와 압축 이력 설치에서 같은 명령을 실행해 출판사명과 책 제목이 보고서에 없고 감사 기록이 그대로인지 확인한다. 이후 담당자가 기존 HTTP 삭제 요청을 보내면 해당 참조 때문에 409를 받는다. 명령은 삭제 권한을 부여하지 않는다.

## 적용 전후의 키와 참조 확인

`nuages migrations constraints`로 선언된 물리 열·고유 키·인덱스와 참조 대상부터 확인한다. 이 단계는 DB에 접속하지 않는다. `nuages migrations apply` 이후 `nuages migrations constraints --verify`를 실행하면 설치된 DB와 등록한 이력을 검사한다. [제약 목록과 한계](../../docs/DATABASES.md#선언한-제약과-설치된-제약-확인하기)를 참고한다. 외부에서 읽기만 하는 테이블은 앱이 관리하는 모델의 검증 범위에 추가되지 않는다.


## 선택 기능으로 서가와 구획 관리하기

HTML 앱에서 `books_app::with_shelves()`을 사용하고 마이그레이션을 생성·적용한다. [서가 모듈](src/shelves.rs)은 기존 대출과 비공개 도서 정책을 건드리지 않고 열람실, 서가, 구획을 등록한다.

1. 시설 담당자에게 `library.Room`의 조회·추가 권한을 주고 `/admin/library/room/`에서 열람실을 등록한다.
2. 서가 담당자에게 열람실 조회와 `library.Shelf`·`library.Section`의 조회·추가·수정 권한을 준다.
3. `/admin/library/shelf/add/`에서 열람실을 검색해 고른 뒤 서가 코드와 첫 구획을 저장한다. 이후 편집 화면에서 구획을 더하거나 이름을 바꾼다.

서가 코드의 [열 설명과 단일 인덱스 위치](../../docs/MODEL_FIELDS.md#열-설명과-인덱스-위치)는 엔진별 지원 범위에 맞춰 적용한다. 직원용 구획 관리는 별도 URL을 열지 않는다. [소비 앱 검사](tests/library/shelves.rs)는 검색 결과, 저장한 참조, 부모와 자식의 이력, 구획 검증 실패와 열람실 조회 권한 회수까지 확인한다.
