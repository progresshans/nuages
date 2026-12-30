# 관계를 따라 조건 만들기

`Model`이 생성하는 필터 클로저에서 외래키를 따라간다. 역참조와 다대다 관계는 부모 모델의 `#[model(...)]`에 이름을 붙인다. [Shop 모델](../examples/shop/src/models.rs)의 `Organization`은 `has_many(products = Product::ORGANIZATION)`으로 역참조를 선언한다. `Product`는 `many_to_many(tags = Tag, through = Product::TAGS)`로 상품 편집과 조회에 쓰던 연결을 재사용한다. 두 선언은 테이블이나 열을 추가하지 않는다.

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
- `p.tags.name.eq("Paper") & p.tags.name.eq("Stationery")`는 두 태그를 각각 찾는다. 한 행이 조건을 모두 만족해야 하면 `p.tags.any(|t| t.name.contains("Paper") & t.name.contains("A5"))`로 묶는다.
- `none(|t| ...)`은 조건을 만족하는 대상이 없을 때, `is_empty()`는 대상이 하나도 없을 때 참이다. `exists()`는 대상이 있는지 확인한다. `count()`는 다대다 연결이 중복돼도 서로 다른 대상 키의 개수를 비교한다.
- 저장 조회에서 부모·중간·대상 모델 모두 직접 조회가 가능해야 한다. 각 단계의 조직 범위와 참조 열, 참조한 대상 열의 공개 여부를 검사한다. 리소스에 추가하는 조건에는 로컬 열만 허용한다. 관계를 따라 리소스 정책을 우회할 수 없다.
