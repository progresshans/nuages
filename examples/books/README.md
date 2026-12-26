# Board에 개인 서재 추가하기

새 책은 등록한 사람과 도서 담당자만 볼 수 있다. 등록할 때 공개를 선택하거나 나중에 공개로 바꾸면 누구나 책 제목, 출간일과 등록자를 읽을 수 있다. 직원 메모는 공개 도서에서도 담당자에게만 보인다. 도서 목록과 상세 화면, JSON API, 선택한 관리자 화면이 한 모델과 권한 규칙을 공유한다.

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

1. `Resource::<Book>::new()`에 `.name("library.books")`, `.api("/api/books/")`, `.list_view("library.mine", "/api/my-books/", mine)`를 연결한다.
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

`#[schema(fields(...))]`에 표시할 필드를 나열한다. `Policy::scope`가 읽을 수 있는 행을 결정하고 `fields`가 직원 메모를 숨긴다. `allows`가 수정·삭제 가능 여부를 판정한다. 별도 목록인 `mine`은 `ctx.objects()`에 `Book::OWNER.belongs_to(...)`를 추가하므로 담당자도 이 목록에서는 자기 책만 본다.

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
cargo run --locked -- manage staff librarian library.manage
```

이 명령은 해당 계정에 직원 자격과 `editors` 소속을 부여하고 **그룹 전체에 권한을 추가**한다. 기존 그룹을 사용하는 환경에서는 영향을 먼저 확인한다. 권한 변경 후 다시 로그인한다.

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
