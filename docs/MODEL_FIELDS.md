# 입력과 저장에 공통으로 쓰는 필드 규칙

[모델과 ORM](MODELS.md) · [웹 입력](WEB.md) · [스키마 변경](DATABASES.md)

## 생성 시각과 수정 시각

```rust
#[derive(Model)]
#[model(name = "library.Entry", table = "library_entry")]
#[schema(fields(id, title, created_at, updated_at))]
struct Entry {
    id: Key<Self>,
    title: String,
    #[column(auto_now_add)]
    created_at: UtcDateTime,
    #[column(auto_now)]
    updated_at: UtcDateTime,
}
```

`Entry::create([Entry::TITLE.set(title)]).await?`를 실행하면 ORM이 두 열에 같은 UTC 시각을 기록한다. `auto_now_add`는 생성할 때만 채우고 `auto_now`는 생성과 수정 모두에 채운다. 일반 저장 방식과 `#[column(native, auto_now)]` 모두 기존 UTC 코덱과 마이크로초 정밀도를 따른다. 시계의 값이 항상 증가한다는 보장은 없다. 동시 변경을 판정할 때는 `Revision`을 사용한다.

| 경로 | 시각 처리 |
|---|---|
| 직접 생성, 일괄 생성 | 앱 시계로 두 종류의 열을 채운다. 일괄 생성 안의 여러 구문도 같은 값을 쓴다. |
| 키 수정, 조건부 수정, 키별 일괄 수정 | 수정 시각만 쓴다. 수정 대상이 없으면 기존 행은 그대로다. |
| `get_or_create`의 기존 행, 충돌 무시 | 두 시각 모두 보존한다. |
| `update_or_create`와 충돌 갱신 | 기존 행의 생성 시각을 보존한다. MySQL에서 충돌을 복구해 다시 쓰는 경우에는 새 쓰기 시점의 시계를 사용한다. |
| 폼, API, 관리자 | 공개한 시각을 응답에 포함할 수 있다. 생성·수정 입력 명세와 입력 폼에서 빼며 임의 제출은 거부한다. |

애플리케이션의 저장 시각이므로 직접 SQL이나 DB의 외래키 동작에는 자동으로 적용되지 않는다. 과거 영수증에 적힌 시각처럼 사용자가 값을 지정해야 하는 필드는 일반 `UtcDateTime`을 사용한다. 자동 시각에는 NULL 허용이나 별도 기본값을 선언하지 않는다.

이미 있는 필수 `UtcDateTime`에 옵션을 추가해도 테이블과 기존 이력 지문은 그대로다. 필수 열을 새로 추가한다면 기존 데이터에 어떤 시각을 부여할지 결정하고 단계별로 이전한다. [Agenda 문의](../examples/agenda/src/inquiries.rs)는 재제출을 판별하는 입력과 서버가 기록하는 시각을 분리한다. [구버전 행과 보호된 입력](../crates/nuages/tests/storage/defaults.rs) · [일괄 쓰기와 충돌 갱신](../crates/nuages/tests/storage/query_flow/automatic.rs)
