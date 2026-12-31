# 관리자와 서비스의 접근 범위

[권한 설정](SECURITY.md#직원별-권한을-지정하는-방법) · [리소스와 스키마](API.md) · [기존 앱 이전](UPGRADING.md)

## 한 줄로 직원용 편집기 등록

일반 저장 모델에는 전용 `Policy` 구현과 공개 스키마 없이도 관리자 페이지를 붙일 수 있다.

```rust
// library/admin.rs
use nuages::prelude::*;
use super::models::Book;

pub fn register(admin: &mut AdminSite) {
    admin.register::<Book>();
}
```

```rust
// library/models.rs
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Book", table = "library_book")]
pub struct Book {
    pub id: Key<Self>,
    #[column(max_len = 128)]
    pub title: String,
    #[column(private)]
    pub internal_note: Option<String>,
}
```

```rust
App::new("Library")
    .accounts(Accounts::username())
    .admin_site("/admin/")
    .admin(library::admin::register)
```

`library.Book`은 기본적으로 `/admin/library/book/`에서 편집한다. 등록 순서에 관계없이 모델은 한 번만 저장 이력에 들어간다. 공개 HTML과 JSON 경로는 생성하지 않는다. `App::admin_site`는 직원용 디렉터리와 권한 관리 화면의 주소를 설정한다. `app.admin_site("/staff/")`를 앞이나 뒤에 선언하면 기본 편집 경로도 `/staff/library/book/`으로 바뀐다. 특정 편집기의 `.at(...)`은 선언 순서에 관계없이 우선한다.

기본 편집기는 모델의 외부 스키마를 바꾸지 않는다. 명시한 `#[schema(fields(...))]`가 있으면 해당 열의 읽기·입력 방향을 따른다. 스키마가 없으면 일반 값 열을 추론하며, 비공개 열·관계·JSON 문서는 자동 선택에서 빠진다. 키·버전·작업자 열은 일반 입력으로 받지 않는다. 새 일반 열은 자동 선택 대상이므로 민감 정보는 반드시 `#[column(private)]`로 표시한다. 필수 값을 안전하게 받을 수 없으면 자동 추가를 거부한다. 저장 모델의 원래 키, 타입, 제약, 기본값과 디코더를 재사용한다.

### 기존 리소스의 권한으로 관리하기

[Books 관리자](../examples/books/src/admin.rs)는 저자와 도서에 다른 권한을 적용한다. 저자는 `admin.register::<Author>()`로 등록한다. 도서는 사서 및 소유자 정책이 있는 [기존 리소스](../examples/books/src/book.rs)를 정확히 가리킨다.

```rust
const BOOKS: ResourceHandle<Book> = ResourceHandle::new("library.books");

fn catalog(admin: &mut AdminSite) {
    admin.resource(BOOKS)
        .list(|b| (b.title, b.press, b.owner, b.is_public))
        .search(|b| b.title)
        .order_by(|b| b.title.asc())
        .page_size(50);
}

let app = app.admin(catalog)
    .mount(BOOKS.builder().default_api())
    .admin_site("/staff/");
```

직원 화면은 `/staff/books/`에서 기존 리소스의 행·필드·조직·쓰기·감사 규칙을 유지한다. 직원용 검색·정렬·페이지 크기는 `/api/books/`에 영향을 주지 않는다. `admin.resource` 자체는 공개 API를 설치하지 않는다. 리소스 이름, 모델과 정책 타입이 모두 일치해야 한다. 같은 리소스에 `Admin`도 직접 붙이거나 핸들 대상을 등록하지 않으면 앱 구성 단계에서 오류를 낸다. 조회 핸들러 하나에만 허용한 리소스를 전체 목록으로 바꾸지 않는다.

`.list`, `.search`, `.filter_by`, `.sortable`, `.order_by`, `.page_size`, `.list_edit`, `.page_for`, `.at`, `.read_only`는 양쪽 등록이 공유한다. 일반 편집기의 `.field`와 `.related`는 모델에서 추론한 화면을 조정한다. 보호된 화면의 입력 규칙과 관계 선택기는 기존 리소스에서 지정한다. [등록 순서와 정책 검사](../crates/nuages/tests/storage/admin/bindings.rs)

### 직원 전용 파일과 표지 관리

[파일·이미지 필드](FILES.md#모델에서-파일과-이미지를-선언하기)를 가진 버전 모델에는 기존 정책을 사용하는 직원 화면을 등록한다. 아래 예는 `Manual`에 선언한 필드를 `/staff/manuals/` 아래에서만 사용한다.

```rust
const MANUALS: ResourceHandle<Manual> = ResourceHandle::new("desk.manuals");

let app = App::new("Manuals")
    .accounts(Accounts::username())
    .admin_site("/staff/")
    .admin(|admin| { admin.resource(MANUALS); })
    .file_storage(FileStorage::local())
    .mount(MANUALS.builder().model_media());
```

상세·수정 화면에는 허용된 문서와 대표 이미지의 축소본을 보여 준다. 소유 행을 먼저 저장하고 파일을 별도의 폼으로 올리면, 버전과 권한을 다시 검사한 뒤 상세로 돌아간다. 공개 HTML이나 JSON 경로를 따로 등록하지 않아도 된다. 직원의 파일 링크는 직원 경로를 사용하고 내려받을 때도 현재 관리자 접근 권한과 행·첨부별 공개 범위를 검사한다. 교체와 삭제에는 관리 권한과 해당 행의 편집 권한이 추가로 필요하다. [직원 전용 등록과 권한 검사](../crates/nuages/tests/storage/attachments/staff.rs)

### 목록 조정

```rust
admin.register::<Book>()
    .at("/desk/books/")
    .label("도서")
    .group("도서관")
    .field(Book::TITLE, FieldOptions::new().trim())
    .list(|b| (b.id, b.title))
    .search(|b| b.title)
    .sortable(|b| b.title)
    .page_size(50);
```

`.filter_by(...)`로 정확히 일치하는 값을 고를 수 있다. `.read_only()`는 직원에게 변경 권한이 있어도 해당 등록의 쓰기를 닫는다. 목록·검색·정렬·필터에 비공개 열을 지정하면 앱 구성 시 오류를 낸다.

`.field(...)`는 참조가 아닌 열에 기존 `Schema::field`의 설정을 적용한다. 위 예에서는 직원이 제출한 제목의 양쪽 공백을 제거한다. 공백만 입력하면 필수 제목이 비어 저장되지 않는다. 기존 데이터나 다른 API의 입력 규칙은 바꾸지 않는다. 같은 열의 설정은 하나의 `FieldOptions`에 묶는다.

`.list(...)`의 선택은 목록과 상세, 이력에 표시할 열 이름에 적용한다. 목록에서 뺀 열도 모델이 편집을 허용하면 폼에 나타날 수 있다. 입력 자체를 막으려면 모델의 쓰기 방향을 제한하거나 편집기에서 `FieldOptions::read_only()`를 지정한다. 생성에 반드시 필요한 열을 폼에서 임의로 생략할 수 없다.

목록에 제목만 보여 주면서 먼저 등록한 책부터 정렬하려면 `.list(|b| b.title).order_by(|b| b.id.asc())`를 사용한다. 상세 링크에 쓰이는 기본 키를 명시적 정렬 기준으로 지정해도 목록 열이나 내려받기에 ID를 추가하지 않는다. 사용자가 선택할 수 있는 `.sortable(...)` 열과 키 이외의 정렬 열은 목록에 포함해야 한다.

버전 열이 있는 모델은 목록에서 여러 행을 함께 수정할 수 있다. `WideDecimal<P, S>`의 값은 고정소수점 문자열로 처리한다. 측정용 `f64`는 유한한 값만 받는다. 목록 필터에서 `Binary`는 소문자 16진수로 지정하며 빈 바이트와 NULL을 따로 선택한다.

```rust
admin.register::<Item>()
    .list(|i| (i.title, i.stock))
    .order_by(|i| i.title.asc())
    .list_edit(|i| i.stock);
```

조회·수정 권한을 가진 직원이 현재 페이지에서 선택한 행에만 적용한다. 전송한 각 버전을 확인하고 수정 및 이력 저장을 한 트랜잭션으로 묶는다. 비공개 열 위조, 오래된 버전, 이력 저장 실패 시 일부만 반영되지 않는다. [격리된 테스트](../crates/nuages/tests/storage/admin/standalone/operations.rs)에서는 `App::test()`가 반환한 앱의 `staff::<Item>("operator", &[Permission::View, Permission::Change])`로 실제 로그인과 저장을 확인한다.

### 분류 이름으로 상품 검색

```rust
admin.register::<Product>()
    .at("/desk/")
    .list(|p| (p.id, p.title))
    .search(|p| p.title)
    .related(|p| p.category.name);
admin.register::<Category>().list(|c| c.name);
```

`related`는 목록과 상세에 분류 이름을 추가한다. `?q=Books`는 제목 또는 분류 이름에서 문자열을 찾고 `?category=Books`는 분류 이름 전체를 비교한다. `?sort=category`와 `?sort=-category`는 이름으로 정렬한다. SQL에서 조건과 순서를 적용하고 페이지가 결정된 뒤 그 페이지의 고유 분류 키를 묶어 표시할 이름을 읽는다. 분류가 없는 상품도 목록에 남는다.

`?category=`는 필터를 해제한다. `?category:blank=empty`는 분류 이름이 빈 문자열인 상품을 찾는다. 분류 참조나 이름이 NULL을 허용하면 `?category:blank=null`로 분류가 없거나 이름이 NULL인 상품을 함께 찾을 수 있다. 이름과 빈 값 조건을 동시에 지정하면 400을 반환한다.

편집기 두 개를 등록한 뒤 각 모델에 조회 권한을 부여한다. 두 권한 중 하나라도 없으면 목록·검색·필터·정렬·상세를 포함한 해당 상품 관리 화면 전체가 열리지 않는다. 참조한 열을 대상 편집기 목록에서 제외하거나 비공개 필드를 지정하면 구성 단계에서 거부한다. 등록 순서는 자유롭다.

이 선언은 한 외래키로 도달하는 일반 문자열 열을 사용한다. 관계 선택 입력을 추가하거나 JSON API의 필드를 바꾸지 않는다. 조직, 동적 행 정책이나 선택 가능한 대상 목록이 필요하면 기존 `Resource`의 `membership`, `nested`와 `picker`를 사용한다. [권한 회수와 일괄 읽기 검증](../crates/nuages/tests/storage/admin/standalone/references.rs)

### 검색해서 참조를 고르고 하위 행 편집하기

[Books 서가 관리](../examples/books/src/shelves.rs)는 서가 위치를 검색하고 구획을 같은 폼에서 저장한다. 모델에는 별도 공개 스키마가 필요 없다.

```rust
pub fn register(admin: &mut AdminSite) {
    admin.register::<Room>().search(|r| r.label);
    admin.register::<Shelf>()
        .list(|s| (s.id, s.code))
        .search(|s| s.code)
        .autocomplete(|s| s.room.label)
        .inline::<Section>();
}
```

`autocomplete`는 한 번 지정한 참조와 이름을 목록·검색·필터·정렬과 입력 선택기에 사용한다. 읽기 전용 이름만 필요할 때는 `.related(...)`를 쓴다. 대상의 독립 편집기에 이름 열이 보여야 하며 현재 직원이 양쪽 모델을 조회할 수 있어야 한다. 새 값을 저장할 때도 같은 트랜잭션에서 유효한 대상인지 다시 검사한다. 비공개 참조와 라벨을 선택할 수 없다. 조직이나 업무 정책이 있는 대상에는 [명시적인 리소스 선택기](../crates/nuages/src/resource/picker.rs)와 기존 관계 규칙을 사용한다.

`inline::<Section>()`은 부모를 가리키는 필수 참조 한 개를 찾는다. 하위 모델의 테이블 이름이 폼 그룹 이름이 된다. 하위 행을 추가·수정할 수 있고 추가용 빈 행은 하나다. 부모와 자식은 모두 `Revision`이 필요하다. 독립 하위 편집기는 직접 접근하는 목록·생성 경로를 열지 않는다. 한 페이지를 넘는 기존 행은 같은 부모 수정 화면의 이전·다음 링크로 조회한다. 페이지 이동 전에는 수정한 값을 먼저 저장한다. 폼에서 부모 키를 임의로 교체할 수 없다.

그룹 이름과 참조, 삭제 여부를 고르려면 `inline_named`를 쓴다. `inline_with`는 별도 정책이 있는 자식 리소스와 해당 관리 화면을 연결한다. 두 메서드 모두 `admin.register`와 `admin.resource`에서 쓸 수 있다.

```rust
admin.register::<Shelf>().inline_named(
    "sections",
    Section::SHELF,
    ChildWrites::new().create().update().delete().extra(2),
);

admin.resource(BATCHES).inline_with(
    "lines",
    Line::BATCH,
    Resource::<Line>::new().default_admin(),
    ChildWrites::new().create().update(),
);
```

하위 모델의 추가·수정·삭제 권한을 각각 확인한다. 자식의 검증, 버전 확인, 저장 또는 감사 기록이 실패하면 부모의 변경도 취소한다. [실제 서가 등록·권한 회수·실패 복구](../examples/books/tests/library/shelves.rs) · [명명한 그룹과 자식 권한](../crates/nuages/tests/storage/admin/standalone/children.rs) · [보호된 하위 리소스](../crates/nuages/tests/storage/inline.rs)

### 권한과 변경 이력

직원 자격과 모델 작업 권한은 따로 부여한다. 직원 등록만으로는 모델에 접근할 수 없다. 예를 들어 기존 직원에게 조회와 수정만 허용하려면 다음을 실행한다.

```rust
auth.set_model_permissions::<Book>(
    staff_id, &[Permission::View, Permission::Change]
).await?;
```

일반 그룹과 직원별 직접 권한을 함께 적용한다. 생성·수정·삭제 이력에는 작업자, 시간, 대상 키, 작업, 변경된 필드 이름 등을 기록하며 변경 전후의 본문은 저장하지 않는다. 이력 화면에 작업자의 현재 공개 이름이 필요하면 `.history_with_names()`를 사용한다. 신뢰된 관리 코드에서 `app.audit_key::<Book>(Book::ADMIN_RESOURCE, id)`로 삭제 후의 이력도 조회할 수 있다.

[직원별 권한](SECURITY.md#직원별-권한을-지정하는-방법)에서 저장된 권한과 화면별로 쓸 수 있는 기본 작업을 구분한다. 모델의 등록 이름을 변경했다면 [기존 관리자 이력](UPGRADING.md#모델-이름을-바꾼-뒤-관리자-이력-확인하기)도 원래 이름으로 확인한다.

이 편집기는 모델별 직원 권한을 적용하며 공개 API에 정의한 행 범위를 상속하지 않는다. 기존 `.mount(...)`가 보호한 모델에는 `admin.resource(BOOKS)` 또는 그 리소스의 `.admin(...)`을 사용한다. 독립 관리자를 함께 등록해 기존 정책을 우회하는 구성은 등록 순서와 관계없이 거부한다. 조직이 필수인 모델에는 `.membership(...)`을 지정한 리소스와 조직별 사이트를 사용한다. 기존 맞춤 편집과 업무 전이는 그대로 유지할 수 있다. [등록·권한·이력·UUID 검증](../crates/nuages/tests/storage/admin/standalone.rs)

외래키의 `Cascade`와 `SetNull`은 원래 모델에서 선언한 대로 DB가 실행한다. 독립 관리자는 직원이 명시적으로 수행한 작업을 기록한다. DB가 연쇄적으로 처리한 자식 행마다 권한을 검사하거나 별도 이력을 생성하지 않는다. 자식마다 필수 감사 또는 별도 변경 권한이 필요한 경우에는 자식의 `Restrict`와 명시적인 업무 명령을 사용한다. 보호된 자식이나 필수 감사 대상에 자동 삭제·참조 해제를 선언하면 기존과 같이 앱 구성 때 거부한다.

## 선택한 행에 일반 함수 실행하기

게시 승인처럼 API와 운영 화면이 함께 쓰는 상태 변경에는 기존 `Resource::action`을 쓸 수 있다. 직원만 실행하는 업무는 `admin.rs`에서 함수로 등록한다. 다음 예의 `Item`은 `archived: bool`을 수정할 수 있는 모델이다.

```rust
pub fn register(admin: &mut AdminSite) {
    admin.register::<Item>().action("archive", archive);
}

async fn archive(items: AdminSelection<Item>) -> Result<AdminResult> {
    items.update(|i| i.archived.set(true))
}
```

선택한 행 전체를 함수에 한 번 전달한다. `items.ids()`는 검사한 모델 키를 키 순서로 제공한다. `items.values(|i| (i.title, i.archived))?`는 선택한 행에서 이미 읽은 지역 열을 같은 순서로 반환한다. 화면에 없거나 한 행이라도 가려진 열, 관계 키를 요청하면 거절한다. 이 두 연산은 SQL을 더 실행하지 않는다.

`update`는 저장할 상수 대입 한 개 또는 여러 개를 반환한다. 프레임워크가 함수가 성공한 뒤에 실제 변경을 수행하므로 `update`에는 별도 `.await`가 없다. 액션의 이름은 함수 이름을 바꾸어도 URL과 변경 이력이 유지되도록 명시한다. 공개 API와 OpenAPI에는 작업 경로를 만들지 않는다.

### 확인 화면과 입력

```rust
admin.resource(ITEMS).action_with(
    AdminAction::new("restore", restore)
        .label("복원")
        .permit(|actor| actor.can("archive.restore"))
        .on_detail()
        .allow_all()
        .confirm("선택한 항목을 복원할까요?")
        .form(Form::new().field(Input::text("reason").required())),
);

async fn restore(mut items: AdminSelection<Item>) -> Result<AdminResult> {
    let reason = items.input().text("reason")?.to_owned();
    items.insert(Log::TITLE.set(reason)).await?;
    Ok(items.update(|i| i.archived.set(false))?.message("복원했습니다."))
}
```

- 기본은 목록의 체크한 행이다. `.on_detail()`은 상세와 수정 화면에도 저장된 한 건의 실행 버튼을 넣고, `.detail_only()`는 목록을 제외한다. 수정 중인 폼의 미저장 필드는 전송하지 않는다.
- `.allow_all()`은 현재 검색·필터에 맞는 모든 페이지를 한 번에 선택할 수 있게 한다. 확인 화면에서는 기본 키 순서로 행을 읽으며 건수와 키·버전의 지문만 누적한다. 기본 관리자처럼 행 전체가 필요 없는 경우에는 키와 버전만 조회한다. 저장된 값으로 수정 권한이나 검색 필드의 공개 여부를 판단해야 하면 한 행씩 읽어 검사한다. [조회 횟수·행 권한·버전 충돌 검사](../crates/nuages/tests/storage/admin/preview.rs)
- 실행을 승인하면 같은 조건으로 다시 읽고 권한과 키·버전을 대조한다. 대상이 바뀌면 실행하지 않는다. 이 단계에서는 `items.values(...)` 등 작업 함수가 사용할 모든 대상 행을 메모리에 올리며, 쓰기 작업은 한 트랜잭션 동안 해당 행을 잠근다. 큰 작업은 조건을 좁히거나 별도 배치 작업으로 나눈다.
- `.confirm(...)`과 `.form(...)`은 실행 전에 한 단계를 더 표시한다. 일반 폼의 단일 값 입력과 검증을 재사용한다. 전송용 `selected`, `across`, `confirmed`, `version`, `csrf`는 입력 이름으로 쓸 수 없다. 확인 화면에 표시한 대상은 현재 계정의 세션과 경로에 묶인다. `Revision`이 없는 모델은 버전 충돌을 감지할 수 없으며 잠근 시점의 값으로 처리한다.
- 쓰기는 현재 직원과 조직, 화면, 행별 수정 권한, 입력 필드 규칙과 버전을 다시 확인한다. `.permit(...)`은 기존 권한에 조건을 더한다. 작업 함수가 보조 저장 모델에 `insert`한 행, 기존 편집 처리기, 대상별 이력과 큐 등록은 한 번에 확정하거나 함께 취소한다. 별도 연결에서 모델을 쓰거나 외부 통신을 실행하지 않는다.
- 액션 폼의 값은 `items.input()`에서 읽는다. `items.update(...)`는 선택한 열의 값만 [리소스 수정 처리기](API.md#p10-자동-처리를-교체하는-경계)에 전달한다. 예를 들어 리소스의 `update_inputs`에 모델 열이 아닌 필수 `reason`이 있으면 액션 폼에서 같은 이름을 받아도 수정 요청은 거절된다. 이 경우 해당 입력을 받는 수정 화면을 사용한다.
- `items.after_commit(...)`은 성공 뒤 로컬에서 실행할 일에 사용한다. `AdminAction::enqueue(task_key)`는 버전이 있는 대상마다 [작업 큐](TASKS.md)에 현재 리비전의 참조를 등록한다. 작업자는 읽기 전에 현재 자격을 재확인한다.
- `.read_only()`는 조회 권한과 읽기 스냅샷만 사용한다. [Board의 제목 다운로드](../examples/board/src/admin.rs)는 선택한 업무 값과 `items.respond(Response::json_attachment(...)?)`로 파일을 반환한다. `items.success(...)`는 결과 메시지와 함께 목록으로 돌아간다. `items.respond(Response::redirect(...)?)`도 가능하다.

[선택·충돌·롤백과 큐 검사](../crates/nuages/tests/storage/admin/functions.rs) · [Board 브라우저 흐름](../examples/board/tests/flows/html.rs)

## 직원용 조회 화면과 내려받기

[Books 저자 편집기](../examples/books/src/admin.rs)는 직원용 목록에서 ID와 이름만 선택한다. 이름을 고칠 수 있는 직원은 같은 목록을 한 페이지씩 내려받을 수 있다.

```rust
admin.register::<Author>()
    .list(|a| (a.id, a.name))
    .page_for("bylines", "저자 목록", |a| a.can_model::<Author>(Permission::Change),
        |_, rows| Response::json_attachment("bylines.json", rows));
```

페이지의 GET 주소는 편집기 아래 `pages/bylines/`다. `page_for`는 메뉴와 직접 요청 모두에서 기본 권한과 추가 조건을 확인한다. `page`는 기본 조회 권한만 확인한다. 콜백은 이미 허가된 한 페이지의 로컬 목록 열을 템플릿이나 파일로 표현한다. 열 선택을 생략하면 편집기에서 볼 수 있는 로컬 열을 사용한다. 별도 관계 표시 레이블과 대화형 목록 검색은 자동으로 포함하지 않는다. 기본 목록의 검색·정렬·폼을 사용하려면 `list_page_for`에 별도 템플릿을 지정한다. 업무 전이와 일괄 변경은 GET에서 실행하지 않고 [기존 리소스 작업](WEB.md)에 연결한다.

## 모델을 유지하면서 HTTP 경로 추가

같은 모델에 여러 조회 경로가 있을 수 있다. 저장소에 접근하는 업무 코드와 사용자의 요청을 처리하는 경로를 구분한다.

| 등록 | 내부 ORM | HTTP와 명명된 보고서 | 변경 이력 |
|---|---|---|---|
| `app.model::<Product>()` | 모델의 원래 조건 적용 | 없음 | 모델의 필수 규칙 |
| `app.resource(products)` | 원래 조건 유지 | 해당 리소스의 정책·필드·조직 검사 | `.audit()`을 켠 리소스, 직원 권한 또는 필수 감사 |
| `app.mount(products)` | 같은 모델의 직접 접근 차단 | 해당 리소스의 정책·필드·조직 검사 | 기존 동작 유지 |

```rust
fn install(app: App) -> App {
    app.model::<Product>()
        .resource(Resource::<Product>::new()
            .name("shop.catalog")
            .api("/api/products/")
            .read_only())
        .resource(Resource::<Product>::new()
            .name("shop.editor")
            .api("/editor/products/")
            .audit())
}
```

여기서 두 리소스는 같은 모델의 `Policy`와 공개 필드를 쓴다. `shop.editor`에서 변경하면 업무 데이터와 변경 이력을 같은 트랜잭션에서 저장한다. `.audit()`은 그 등록에서 처리한 변경에 적용한다. 다른 등록이나 작업자의 직접 ORM 변경까지 추적해야 한다면 모델에 `audit = Required`를 지정한다. 모델 필수 감사나 기존 보호 등록이 있으면 등록 순서와 관계없이 직접 접근을 허용하지 않는다. 이력 저장을 처음 사용하면 공용 이력 테이블을 설치할 마이그레이션이 필요하다.

직접 ORM은 현재 조직과 모델 제약을 유지하며 HTTP 요청자의 행·필드 권한을 대신 판정하지 않는다. 네트워크에 결과를 보낼 때는 `view.objects()`, `ctx.read`와 등록한 리소스 핸들 또는 권한을 직접 확인하는 업무 함수를 사용한다. 동일한 조회 범위로부터 필터와 집계를 구성한다. 첨부 파일이나 표지 이미지는 삭제할 때 파일 정리도 함께 처리해야 하므로 해당 소유 리소스는 `App::mount`로 등록한다.

### 기존 앱을 옮길 때

1. 기존 `.mount(...)`는 그대로 사용할 수 있다. 접근 범위를 검토할 때 `Project::access_plan()`으로 각 모델의 직접 접근 가능 여부와 명명된 보고서를 확인한다.
2. 서비스가 직접 ORM을 사용할 모델에서만 독립 등록을 검토한다. 중첩 리소스와 인라인 자식도 등록 범위에 포함된다. 조직, 소유자, 필수 감사, 열 가림과 외래키 삭제 동작을 확인한다.
3. [재고 조회 예제](../crates/nuages/tests/storage/resource_reads/independent.rs)처럼 기존 DB에 HTTP를 추가했을 때 직접 조회 결과와 외부에 보이는 행을 각각 확인한다. 선택적 이력의 첫 설치나 모델 보호 규칙을 바꾼 경우에는 적용 전에 마이그레이션을 검토한다.
