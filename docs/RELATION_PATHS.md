# 관계를 따라 조건 만들기

`Model`이 생성하는 필터 클로저에서 외래키를 따라간다. 역참조와 다대다 관계는 부모 모델의 `#[model(...)]`에 이름을 붙인다. [Shop 모델](../examples/shop/src/models.rs)의 `Organization`은 `has_many(products = Product::ORGANIZATION)`으로 역참조를 선언한다. `Product`는 [자동 연결 모델](MODELS.md#같은-다대다-관계-읽고-변경하기)의 테이블과 열 이름을 기존 상품·태그 이력에 맞췄다. 새 관계는 `many_to_many(tags = Tag)`로 만들고, 중간 모델을 직접 관리하면 `through = Product::TAGS`를 지정한다. 필터와 미리 읽기 문법은 양쪽 모두 같다.

```rust
let notebooks = Product::filter(|p| {
    p.category.organization.slug.eq("demo")
        & p.tags.name.eq("Stationery")
        & p.tags.count().gte(2)
});
let sellers = Organization::filter(|org| {
    org.products.any(|p| p.category.is_null() & p.tags.exists())
});
```

클로저에서 조회 계획을 만들 때는 SQL을 실행하지 않는다. 실행할 때 각 경로를 부모와 연결된 서브쿼리로 평가한다. 같은 상품에 태그가 여러 개 일치해도 상품은 한 번만 나온다. [Shop의 조직별 조회](../examples/shop/tests/commerce/isolation.rs)가 두 조건을 실제 데이터로 확인한다.

- `p.category.belongs_to(id)`는 저장된 키를 비교한다. `p.category.is_null()`은 분류가 없는 상품을 찾는다. `p.category.name.eq("Books")`에는 분류 행이 있어야 한다. 이 조건으로 `exclude`하면 분류가 없는 상품도 남는다.
- 한 번의 `filter`에서 같은 역참조·다대다 경로를 반복하면 같은 자식 행이 조건을 만족해야 한다. [Shop 태그 검색](../examples/shop/src/catalog.rs)의 `search_tag`는 검색어를 한 태그 이름 안에서 모두 찾는다. 태그 두 개를 각각 찾으려면 아래처럼 조건을 두 번 준다.
- `none(|t| ...)`은 조건을 만족하는 대상이 없을 때, `is_empty()`는 대상이 하나도 없을 때 참이다. `exists()`는 대상이 있는지 확인한다. `count()`는 다대다 연결이 중복돼도 서로 다른 대상 키의 개수를 비교한다.
- 저장 조회에서 부모·중간·대상 모델 모두 직접 조회가 가능해야 한다. 각 단계의 조직 범위와 참조 열, 참조한 대상 열의 공개 여부를 검사한다. 리소스에 추가하는 조건에는 로컬 열만 허용한다. 관계를 따라 리소스 정책을 우회할 수 없다.

## 같은 자식과 서로 다른 자식 구분하기

```rust
let same = Product::filter(|p| {
    p.tags.name.contains("Paper") & p.tags.name.contains("A5")
});
let both = Product::filter(|p| p.tags.name.eq("Paper"))
    .filter(|p| p.tags.name.eq("Stationery"));
let explicit = Product::filter(|p| {
    p.tags.any(|t| t.name.eq("Paper")) & p.tags.any(|t| t.name.eq("Stationery"))
});
```

이전 버전에서 한 조건에 태그 두 개의 일치를 요구했다면 `both` 또는 `explicit`으로 옮긴다. 각각의 `filter`와 `any`는 독립적으로 일치하는 행을 찾는다. 새 조건은 [Django의 다중 관계 필터](https://docs.djangoproject.com/en/6.1/topics/db/queries/#spanning-multi-valued-relationships)처럼 호출 단위로 묶는다. 결과는 일치하는 자식 수와 무관하게 부모당 한 행이다. `filter_expr`에 전달한 한 식도 똑같이 처리된다.

한 `exclude`에 결합한 조건은 같은 자식이 전부 만족할 때 부모를 제외한다. 예를 들어 `exclude(|s| s.tickets.valid & s.tickets.seat.eq(2))`는 유효한 2번 좌석 입장권이 있는 공연만 뺀다. 이는 `s.tickets.none(|t| t.valid & t.seat.eq(2))`와 같다. `!`로 경로 조건을 부정하면 해당 조건의 존재 여부 전체가 반전된다. 자식의 필드를 부정하려면 `any` 안에 쓴다. `count()`도 별도 집합을 센다.

## 관계가 없을 때의 NULL

```rust
let missing = Show::filter(|s| s.lead.is_null());
let unnamed = Show::filter(|s| s.lead.name.is_null());
let blank_name = Show::filter(|s| s.lead.is_not_null() & s.lead.name.is_null());
```

`missing`은 발표자가 없는 공연, `unnamed`는 발표자가 없거나 이름이 NULL인 공연, `blank_name`은 발표자가 있지만 이름이 NULL인 공연을 찾는다. 마지막 열이 필수여도 경로 중간이 선택 참조이면 `is_null()`을 쓸 수 있다. 컬렉션은 자식이 하나도 없거나 해당 열이 NULL인 자식이 있을 때 일치한다. 실제 자식이 있는 경우만 검사하려면 `any` 안에서 열을 비교한다. `is_not_null()`은 끝까지 이어지는 경로와 값이 모두 필요하다.

경로에 비공개 열이나 직접 읽을 수 없는 모델이 있으면 빈 결과나 다른 OR 조건에 관계없이 실행 전에 실패한다. [관계 조건 검사](../crates/nuages/tests/storage/relations/paths.rs)

## 일대일 관계 양쪽에서 읽기

외래키를 가진 쪽에는 `OneToOne<T>`, 반대쪽에는 `has_one`으로 이름을 붙인다. 부모 모델에 별도 열은 생기지 않는다.

```rust
#[derive(Model)]
#[model(name = "directory.Member", table = "member",
        has_one(profile = Profile::OWNER))]
struct Member {
    id: Key<Self>,
    name: String,
}

#[derive(Model)]
#[model(name = "directory.Profile", table = "profile")]
struct Profile {
    id: Key<Self>,
    #[column(on_delete = Cascade)]
    owner: OneToOne<Member>,
    nickname: String,
}

let member = Member::create([Member::NAME.set("Alex".into())]).await?;
Profile::create([
    Profile::OWNER.set(OneToOne::new(member.id)),
    Profile::NICKNAME.set("Lex".into()),
]).await?;
let user = Member::with(|m| m.profile).get(member.id).await?;
let name = user.profile.as_ref().map(|p| p.nickname.as_str());
let names = Member::values(|m| m.profile.nickname).get(&ids).await?;
let pending = Member::filter(|m| m.profile.is_null()).count().await?;
```

- `Profile::filter(|p| p.owner.belongs_to(id))`는 외래키를 비교한다. `p.owner.name`은 회원의 이름을 조회한다. 반대쪽 `m.profile.nickname`은 프로필이 아직 없으면 NULL이므로 결과 타입은 `Option<String>`이다. 프로필의 존재 여부는 `m.profile.is_not_null()`로 확인한다.
- `with(|m| m.profile)`은 LEFT JOIN으로 읽는다. `prefetch(|m| m.profile)`은 같은 부모의 키를 묶어서 별도로 읽고 중복 위치에 값을 공유한다. 두 방식 모두 프로필이 없는 회원을 유지한다. 조건을 만족하는 프로필만 붙이려면 `with(|m| m.profile.query(Profile::filter(...)))`을 사용한다.
- `Option<OneToOne<T>>`는 연결 자체가 없어도 된다. 대상 삭제 시 연결을 해제할 때는 `on_delete = SetNull`과 함께 사용한다. 기존 `Ref<T>`나 `UuidRef<T>`에 필드 단위 `unique`가 있으면 참조를 유지한 채 `has_one`을 선언할 수도 있다.
- [Shop 배송 알림](../examples/shop/src/delivery.rs)은 조직과 배송 이벤트의 기존 복합 고유 제약으로 일대일을 보장한다. 같은 열에 불필요한 단일 고유 제약을 추가하지 않는다. 기존 데이터에 고유 제약이 없으면 먼저 중복 행을 확인하고 제약을 적용해야 한다.

[정방향·역방향·자기 참조 검사](../crates/nuages/tests/storage/relations/unique.rs) · [작업자 실행 전후 배송 알림](../examples/shop/tests/commerce/delivery.rs)

## 단일 관계를 따라 선택하고 정렬하기

```rust
let rows = Product::order_by(|p| (p.category.name.asc(), p.id))
    .values(|p| (p.name, p.category.name))
    .limit(20)
    .await?;
```

단일 관계를 따라간 열은 부모마다 최대 한 값이다. 일반 저장 조회의 정렬은 이 값을 사용하고, 미리 읽은 제한 없는 같은 경로가 있으면 그 JOIN을 재사용한다. 그 외에는 부모의 행 수를 유지하는 단일 값 서브쿼리를 사용할 수 있다. 필터를 준 자식은 정렬용 참조와 다를 수 있다. 외래키 자체를 고르면 로컬 키 순서다.

- `distinct()` 결과는 선택한 경로만 정렬할 수 있다. 분류 이름과 제조사 이름처럼 끝 열이 같아도 다른 경로다.
- 여러 자식 중 어느 값을 사용할지 정하지 않은 정렬은 지원하지 않는다. 필요한 집계 또는 대표값을 명시한다.
- 등록된 권한 조회와 커서에서는 로컬 정렬 열을 사용한다. 직접 조회의 관계 경로를 넘기면 거절한다. `count()`와 `exists()`도 경로의 접근 가능성과 정렬 가능한 타입을 검사한다.

## 조회한 관계를 필드로 읽기

```rust
let products = Product::filter(|p| p.tags.name.eq("Stationery"))
    .with(|p| p.category.organization)
    .prefetch(|p| (p.organization, p.tags));
let notebook = products.get(id).await?;
if let Some(category) = notebook.category.as_ref() {
    println!("{}", category.organization.slug);
}
for tag in notebook.tags.iter() {
    println!("{}", tag.name);
}
let stored = notebook.into_model();
```

`with`는 단일 참조를 JOIN한다. 컬렉션과 `prefetch`로 지정한 참조는 부모 페이지가 정해지면 필요한 키만 묶어 읽는다. 같은 경로를 여러 번 요청해도 명시한 `prefetch`가 우선한다. 위 조회에서 태그 조건은 상품만 고른다. 상품에 붙은 다른 태그도 함께 읽는다.

필수 참조의 대상이 없으면 `NotFound`가 된다. 선택 참조는 `Option`이고 대상이 없으면 `None`이다. 원래 키는 `model()`로 확인한다. 묶어서 읽은 단일 대상과 자식 목록은 같은 조회 안에서 `Arc`로 공유한다. 불러오지 않은 관계의 타입은 `Missing`이다. 필드 접근 자체는 SQL을 실행하지 않는다.

관련 모델 전체를 반환하려면 모든 열을 선택할 수 있어야 한다. 비공개 열이 있다면 [이름 있는 조회 결과](MODELS.md#이름-있는-조회-결과와-관계)에서 필요한 열만 지정한다. 등록된 리소스와 필수 감사 대상의 접근 제한은 그대로 적용된다.

## 부모별로 자식 조회 지정하기

```rust
let tags = Tag::filter(|t| t.name.contains("Paper")).order_by(|t| t.name.asc()).limit(2);
let products = Product::prefetch(|p| p.tags.query(tags));
let page = products.page((1, 20)).await?;
```

태그가 없는 상품도 남는다. 필터와 정렬을 적용한 뒤 **상품마다** 태그 두 개까지 읽는다. `offset`도 부모별로 계산하며 여러 연결 행이 같은 대상을 가리켜도 대상은 한 번만 센다. 연결 행의 업무 데이터는 `Product::TAGS.links_for(id)?`로 조회한다.

`with(|p| p.organization.query(organizations))`처럼 단일 참조에 자식 조건을 지정하면 대상이 조건에 맞지 않을 수 있어 필수 외래키도 `Option`으로 반환한다. `prefetch`로 읽어도 동일하다. 자식 모델의 접근 제한과 조직 조건은 부모가 없거나 자식 한도가 0이어도 적용된다.

같은 경로에는 한 곳에서 자식 조회를 지정한다. 동일한 조회를 복제해서 다시 지정하면 한 번만 읽는다. 서로 다른 조건이나 범위를 지정하면 실행 전에 `Error::Invalid`를 반환한다. 분기한 조회는 다른 분기의 자식 조건을 바꾸지 않는다.

## 이미 읽은 페이지에 미리보기와 집계 연결하기

실행 전의 `with`와 `prefetch`는 경로를 고른다. `load_page`로 부모의 범위와 순서를 정한 뒤에는 `attach_preview`, `attach_summary`, `attach_children`을 사용해 실제 반환할 행을 만든다. 다음 페이지가 있는지 확인하기 위해 읽은 추가 행은 대상에 포함하지 않는다.

[Board 토론 목록](../examples/board/examples/discussion/tags.rs)은 한 스냅샷에서 글과 댓글, 태그의 공개 범위를 각각 확인한다. 댓글은 게시글마다 최신 두 개만 보여주고 집계는 그 글의 보이는 댓글을 모두 센다.

```rust
let articles = CARDS.read(&mut report)?
    .order_by(|row| row.id)
    .load_page(number).await?;
let comments = COMMENTS.read(&mut report)?.order_by(|row| row.id);
let discussions = articles.attach_summary(
    comments, Comment::POST, DigestReply::preview(2), Comment::ID.count(),
    |_, article, comments, total| Ok(Discussion {
        article, comments, comment_count: total.unwrap_or(0),
    }),
).await?;
```

- `attach_preview`는 공개된 부모 키와 기존 항목, 해당 부모의 자식 페이지를 변환 함수에 준다. `attach_summary`는 같은 자식 범위의 집계도 전달한다. 빈 그룹은 `None`, 보이는 그룹에서 SQL 집계만 NULL이면 `Some(None)`이다. 키가 공개되지 않은 부모는 `load_page`에서 거절한다.
- `try_map`은 보이는 항목을 바꾸고 연결용 키와 페이지 순서를 보존한다. 오류가 있으면 일부 결과를 돌려주지 않는다. `into_rows()`는 구성한 항목만 담은 `Page<T>`, 기존 `into_page()`는 공개 키가 필요한 경우 `Page<(Id, T)>`를 반환한다.
- [Shop 지출 순위](../examples/shop/src/spending.rs)는 저장 조회의 `RelatedPage::attach_children`으로 순위가 정해진 주문마다 품목을 묶는다. 변환 함수에 전달하는 것은 원래 선택한 행과 자식 목록뿐이다. 내부 연결 키는 노출하지 않는다.

기존 `prefetch`, `prefetch_with`는 튜플 결과가 필요한 코드에서 계속 사용할 수 있다. 같은 일괄 조회를 거치므로 변환 함수가 행마다 추가 SQL을 실행할 필요는 없다.

## 자식의 일부 열만 선택하기

```rust
let labels = Tag::select::<NamedRef>().order_by(|t| t.name.asc()).limit(5);
let products = Product::with(|p| p.category.query(Category::select::<NamedRef>()))
    .prefetch(|p| p.tags.query(labels));
```

[Shop의 `NamedRef`](../examples/shop/src/catalog.rs)는 분류와 태그에서 표시용 ID와 이름만 읽는다. 이름 있는 자식 결과에는 단일 관계도 포함할 수 있다. 해당 결과에 여러 자식이 필요한 경우에는 모델 경로로 컬렉션을 따로 지정한다. 이미 선택한 하위 경로를 다른 결과 타입으로 덮어쓸 수 없다.

자식의 입력·정렬·반환 열은 각각 접근 권한을 확인한다. 비공개 열이 있는 모델도 허용된 열만 선택할 수 있다. 선택한 결과에 키가 없을 때는 일괄 조회가 연결에 필요한 키를 따로 읽으며 결과 타입에 필드를 추가하지 않는다.

## 필요할 때 한 열 읽기

```rust
let product = Product::get(id).await?;
let slug = product.load(|p| p.category.organization.slug).await?;

let products = Product::filter(|p| p.stock.gt(0))
    .order_by(|p| p.id.asc())
    .fetch_mode(FetchMode::Peers)
    .limit(20)
    .await?;
if let Some(product) = products.first() {
    let name = product.load(|p| p.category.name).await?;
}
```

일반 모델의 `load`는 현재 앱과 권한에서 모델의 키로 한 건을 다시 조회한다. 과거에 모델을 읽은 조건과 연결을 보관하지 않는다. 원래 조건까지 보존하려면 조회를 실행하기 전에 `fetch_mode`를 지정한다. [Shop의 분류와 조직](../examples/shop/tests/commerce/isolation.rs)처럼 선택 관계를 지날 때는 결과가 `Option`이다.

| 선택 | 같은 경로를 처음 읽을 때 | 같은 실행 범위에서 다시 읽을 때 |
| --- | --- | --- |
| 일반 모델의 `load` | 현재 키로 한 건 | 새 조회 |
| `FetchMode::Single` | 해당 행과 최초 조건으로 한 건 | 그 행의 성공한 결과 사용 |
| `FetchMode::Peers` | 반환한 부모 범위의 같은 열을 바인드 예산에 맞춰 일괄 조회 | 같은 묶음에 한해 재사용 |
| `FetchMode::Strict` | 추가 조회를 거절 | 같은 오류 |

세 모드를 지정한 결과는 `Deferred<M>`이다. 일반 열을 읽어도 추가 SQL을 실행하지 않는다. 한 묶음이 같은 필드를 동시에 요청하면 첫 읽기를 공유한다. 초기화가 실패하거나 취소되면 미완성 결과를 보관하지 않는다. 트랜잭션 자체가 중단된 경우 다시 연 트랜잭션에서 새 쿼리를 실행해야 한다. 쓰기와 저장점 경계에서는 기존 값을 무효화한다. 다른 작업이 이미 커밋한 값을 자동으로 추적하지 않는다.

이 기능은 직접 저장 모델의 단일 관계에 사용한다. 명시적인 트랜잭션에서는 `tx.run(async { ... })` 안에서 조회와 접근을 마친다. 다른 실행 범위에 캐시를 전달하거나 별도의 `page_as` 연결에 붙일 수 없다. `into_model()`로 분리하면 결과 묶음이 분리되고 일반 모델을 얻는다. 컬렉션은 `with` 또는 `prefetch`를 사용한다. 권한에 따라 출력이 달라지는 화면에는 해당 리소스의 미리보기를 사용한다.
