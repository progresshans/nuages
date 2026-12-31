# 모델에 기본 정렬 지정하기

목록마다 같은 정렬을 반복한다면 모델에 한 번 선언한다. [Books](../examples/books/src/acquisitions.rs)는 구입일이 최근인 순서로 API와 관리자 목록을 표시한다.

```rust
#[derive(Model)]
#[model(
    name = "agenda.Talk",
    table = "agenda_talk",
    ordering = [rating.desc().nulls_last(), title.asc(), id]
)]
struct Talk {
    id: Key<Self>,
    title: String,
    rating: Option<i64>,
}

let page = Talk::query().page((1, 20)).await?;
let by_name = Talk::order_by(|t| t.title.asc());
let original = by_name.clear_ordering().first().await?;
```

- 정렬 우선순위는 현재 조회의 `order_by` 또는 허용된 HTTP `sort`, 명시적인 리소스 정렬, 모델의 `ordering` 순이다. 각 단계가 앞서 지정한 목록 전체를 교체한다. `clear_ordering()`은 조회에 명시한 키를 지우고 해당 원본의 기본 순서로 돌아간다.
- 모델 선언에는 읽을 수 있는 로컬 열을 나열한다. 방향을 생략한 열은 내림차순이다. `asc()`, `desc()`, `nulls_first()`, `nulls_last()`를 사용할 수 있다. NULL 기본 위치는 마지막이다. 같은 열을 두 번 쓰거나 기본 키 뒤에 열을 추가하면 선언한 위치에서 오류가 난다.
- 선택한 정렬에 기본 키가 없으면 마지막 동률을 기본 키 오름차순으로 결정한다. 기존 모델에 선언을 추가하지 않으면 직접 조회의 기본 키 오름차순과 리소스의 기본 키 내림차순이 유지된다. UUID 순서에 생성 시각의 의미를 부여하지 않는다.
- 리소스가 모델에서 상속하거나 직접 지정한 기본 정렬에는 응답 스키마와 계정이 허용한 열만 쓴다. `FIELD_MASKS`로 일부 행에서 가리는 열을 기본 순서로 등록하면 시작할 때 실패한다. 관리자가 표시할 열을 골랐다면 직접 지정한 기본 순서도 그 열 안에서 정한다. 행 링크에 쓰는 기본 키는 별도 열로 표시하지 않아도 `.order_by(|t| t.id)`로 지정할 수 있다.
- 임의의 `ROW_ACCESS` 함수가 있으면 모델 정렬을 자동 상속할 수 없다. 리소스에 직접 지정한 순서의 모든 열을 각 행에서 검사하고, 하나라도 가려진 행은 페이지와 개수에서 제외한다. `?sort=title`이나 보고서에서 정렬을 교체하면 새 기준에 필요한 열만 확인한다. 선언한 기본 순서가 없을 때 내부적으로 사용하는 기본 키와 동점 해소용 키는 조회자가 선택한 열로 간주하지 않는다. 커서에 포함되는 키는 항상 공개할 수 있어야 한다.
- `get(id)`와 `get([id, ...])`는 요청한 키를 기준으로 읽으므로 목록용 기본 정렬에서만 사용하는 값이 가려져도 상세 조회와 같은 결과를 돌려준다. 직접 덧붙인 필터나 정렬에 들어간 열과 기본 키의 권한은 그대로 검사한다.
- 독립 관리자에서는 `site.register::<Talk>()`가 정렬을 상속한다. 직원 화면만 바꾸려면 `site.register::<Talk>().order_by(|t| t.title.asc())`를 사용한다. 공개 API에 없는 관리자 전용 필드에도 해당 화면의 입력·조회 범위를 검사한다.
- `distinct()`와 그룹 집계는 개별 행의 기본 표시 순서에 의존하지 않는다. `Rank`나 `DenseRank`의 순위 기준은 조회에 직접 지정한다. 일괄 잠금은 표시 순서와 관계없이 키 순서로 처리한다.
- 모델 정렬은 저장 구조를 바꾸지 않는다. 기존 목록의 순서를 바꾸면 이전 커서가 거절될 수 있으므로 새 목록의 첫 페이지에서 다시 시작한다. 같은 키·방향·NULL 위치와 동일한 범위를 유지하면 모델 선언과 명시적 정렬로 같은 순서를 이어갈 수 있다.

[일반 조회와 커서 비교](../crates/nuages/tests/storage/seek.rs) · [기존 데이터와 리소스 검증](../crates/nuages/tests/storage/resource_reads/ordering.rs)
