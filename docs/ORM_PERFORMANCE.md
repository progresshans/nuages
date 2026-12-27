# ORM 성능과 공개 API 사용성

**P26에서 먼저 줄인 비용은 관계를 따라가며 반복하는 조회와 대량 조회의 원본 행 보관이다.** 적은 수의 열로 충분한 보고서에는 선택 열 벡터가 유용했다. 작은 페이지에서는 DB의 정렬 방법에 따라 결과가 달랐다.

[측정 API](MODELS.md#sql-실행-횟수와-계획-확인하기) · [독립 앱 설치와 복구](RELEASE.md#p26-성능과-공개-api) · [재현 명령](#필요한-측정만-다시-실행하기) · [이전 부하 측정](LOAD.md)

2026-12-27 UTC, Apple M3 Pro 18 GiB, macOS 27.2.1 ARM64, Rust 1.100.1, SQLx 0.9.1. 로컬 SQLite 3.54.1과 OrbStack의 PostgreSQL 17.12·MySQL 8.4.13을 사용했다. 매번 격리된 DB에서 실행했다. [P25 기준](https://github.com/progresshans/nuages/tree/48e9b0d83b298e17559481ebc871f9f601b1dcf1)에서 [P26 ORM과 앱](https://github.com/progresshans/nuages/tree/9bb2d5e181c5ea7652f05f2ced49e1ae64251fda)까지의 변경을 비교했다. Shop은 [세션 갱신을 구분한 검사](https://github.com/progresshans/nuages/tree/c15849127cecf46acc4d994478b5b26513e79c6b)를 사용했다. 조회 시간·할당·RSS는 Cargo `release` 프로필에서 측정했다. Books의 횟수 검사는 `verify`에서 실행했다.

## 요청에 필요한 SQL

[Shop의 지출 보고서](../examples/shop/tests/commerce/workload/spending.rs)는 같은 구매자와 조직, 주문 20건과 주문 항목 210건으로 두 경로를 비교한다. 한쪽은 주문마다 수량과 상품을 조회하는 비교용 라우트다. 다른 쪽은 이미 사용 중인 [일괄 조회](../examples/shop/src/spending.rs)다. 요청 순서를 매회 바꾸고 각 경로의 첫 회를 제외한 9회의 중앙값을 기록했다. 요청은 실제 인증·권한·핸들러·JSON을 거친다. 앱 내부 클라이언트를 사용해 브라우저와 네트워크 전송은 제외했다.

| 엔진 | 주문별 문장 → 일괄 문장 | SQLx 이벤트 | 요청 시간 중앙값 |
| --- | ---: | ---: | ---: |
| SQLite | 45 → 7 | 45 → 7 | 1.507 → 0.657 ms |
| PostgreSQL | 45 → 7 | 46 → 8 | 6.730 → 2.321 ms |
| MySQL | 45 → 7 | 48 → 10 | 6.540 → 2.600 ms |

- 매번 두 응답의 JSON 값이 같았다. 두 경로 모두 원본 결과 254행, HTTP 응답 본문 8,258바이트였다. **문장 수가 84.4% 줄어도 총 반환 행 수는 같았다.** 주문별 비교의 차이를 P25 대비 버전 개선율로 사용하지 않는다.
- [주문 목록](../examples/shop/tests/commerce/workload.rs)은 한 건과 20건 모두 결과를 요청한 문장이 5개였다. 반환 행은 5 → 233, 응답은 258 → 26,644바이트로 늘었다. 같은 SQL 횟수라도 결과를 읽고 변환하는 비용은 달라진다.
- [Books](../examples/books/src/book.rs)에서 저자 목록과 대출에 필요한 권한 확인은 같은 리소스와 조건에서 `exists()`를 호출한다. 출판사가 연결되고 저자가 한 명인 책을 동일한 사용자로 조회했다. [변경 전](https://github.com/progresshans/nuages/commit/240f0649a9011a8548805a8e056b9c6c5de4cbce)과 [변경 후](https://github.com/progresshans/nuages/commit/c7f36fe9c7871f95b4c0490bd65af24aca58d8c4)에 세 엔진 모두 문장과 반환 행이 각 5 → 4로 줄었고 본문은 79바이트로 같았다. 비공개 도서, 소유자, 대출과 감사 규칙은 유지했다.
- [비교하는 두 비공개 도서](../examples/books/tests/library.rs) 사이에 1.15초의 간격을 넣자 세 엔진 모두 세션 갱신 때문에 전체 문장이 4 → 5가 됐다. 두 응답의 `fetches`는 4, 반환 행은 3, 본문은 38바이트였다. 회귀 검사는 결과를 요청한 횟수와 반환 행을 대조한다. 대기 시간은 평소 검사에 추가하지 않았다.

[측정기](../crates/nuages/src/data/measurement.rs)의 `statements`와 `fetches`는 프레임워크에서 드라이버로 보낸 문장을 센다. SQLx 이벤트에는 연결·트랜잭션 제어 등이 포함될 수 있다. `rows_affected`는 결과를 요청하지 않은 실행에서 드라이버가 보고한 값이다. 읽기 스냅샷 고정도 엔진에 따라 이 수치에 영향을 줄 수 있다. 커밋 건수를 따로 확인한다. 바이트는 직렬화한 본문 길이이며 DB 통신량은 측정하지 않았다.

## 대량 조회와 최대 메모리

[Agenda](../examples/agenda/src/talks/volume.rs)의 직원용 발표 목록과 [Supply](../examples/supply/src/inventory/movements/volume.rs)의 상품별 이동 이력에서 원래 정렬과 검증을 유지했다. Agenda는 같은 담당자 권한으로 ID와 가격, Supply는 같은 상품의 ID·증감량·잔량을 대조했다. 두 작업 모두 10만 행의 ID 합계가 5,000,050,000이었다.

한 크기당 같은 SQLite DB를 두 버전에서 열었다. 각 버전의 전체 조회를 한 번 예열하고, 방식별로 **매번 별도 프로세스**를 사용해 7회 측정했다. 회차마다 실행 순서를 바꾸고 두 버전의 순서를 교대했다. 아래는 중앙값이다. RSS는 프로세스 전체의 최대 상주 메모리다. 소요 시간은 실행 파일을 시작해 확인과 종료까지 걸린 시간이다.

| 앱과 방법 | 1만 행 RSS | 10만 행 RSS | 10만 행 소요 시간 |
| --- | ---: | ---: | ---: |
| Agenda P25 전체 모델 | 40.08 MiB | 150.23 MiB | 176.53 ms |
| Agenda P26 전체 모델 | 30.47 MiB | 53.41 MiB | 159.67 ms |
| Agenda P26 선택 열 벡터 | 27.78 MiB | 29.31 MiB | 69.97 ms |
| Agenda P26 전체 모델 스트림 | 27.73 MiB | 27.89 MiB | 204.58 ms |
| Agenda P26 선택 열 스트림 | 27.56 MiB | 27.67 MiB | 80.75 ms |
| Supply P25 전체 모델 | 28.70 MiB | 88.95 MiB | 95.41 ms |
| Supply P26 전체 모델 | 23.20 MiB | 30.78 MiB | 79.78 ms |
| Supply P26 선택 열 벡터 | 22.89 MiB | 28.41 MiB | 63.28 ms |
| Supply P26 전체 모델 스트림 | 22.64 MiB | 24.59 MiB | 105.62 ms |
| Supply P26 선택 열 스트림 | 22.58 MiB | 24.53 MiB | 81.30 ms |

`tx.all`의 10만 행 RSS가 Agenda에서 **64.4%**, Supply에서 **65.4%** 감소했다. Agenda의 전체 모델 소요 시간 범위는 143.90~316.10 → 139.38~190.44 ms로 겹친다. 같은 표본의 전체 모델 스트림은 196.25 → 204.58 ms로 오히려 늘었다. Supply 전체 모델은 84.74~96.96 → 78.10~80.42 ms였다. 실행 시간의 개선 폭을 다른 환경에 그대로 적용하지 않는다.

초기 구현은 드라이버 행을 한 건씩 즉시 변환해 RSS가 줄었지만 SQLite에서 시간이 늘었다. 같은 릴리스 실험에서 1·64·256·1,024·4,096행의 묶음을 번갈아 비교했다. Agenda는 즉시 변환 200.16 ms, 256행 156.20 ms, 1,024행 161.45 ms였다. Supply는 각각 113.95, 84.48, 80.24 ms였다. 두 앱에서 메모리를 적게 쓰면서 속도를 회복한 [256행 묶음](../crates/nuages/src/db/statement.rs)을 SQLite의 수집 경로에만 적용했다. 이 수치는 조회 제한도, 바이트 상한도 아니다. 무제한 벡터의 메모리는 여전히 결과 크기에 비례한다.

실행 중 순서대로 처리하고 버릴 수 있으면 `stream`, 이후 재사용할 값이 몇 열이면 `project_with(...).all(tx)`, 모델 전체가 필요하면 `tx.all`을 사용한다. 스트림 방문자가 값을 모으거나 DB에서 큰 정렬을 하면 별도의 비용이 든다. [이전 대량 조회 검사](LOAD.md#p23-대량-조회와-메모리)의 프로필과 입력 조건은 다르다.

## 실제 실행 계획과 변환 시간

[Agenda의 디렉터리 검사](../examples/agenda/src/talks/volume/directory.rs)는 발표 8,192건을 한 행사에 넣고, 가격 내림차순과 동점 시 ID 오름차순으로 첫 20개를 가져왔다. 비담당자는 403을 받았다. 전체 요청에서 본문은 4,443바이트, 결과 요청은 3회, 반환은 23행이었다. 전체 문장은 SQLite·PostgreSQL 3회, MySQL 4회였다. 권한을 확인하고 연 스냅샷 안에서 실제 커서 목록만 재면 세 DB 모두 문장 1회, 반환 21행이다. 마지막 행은 다음 페이지 확인에 쓰인다.

| 엔진 | 첫 커서 조회에서 관찰한 계획 | 추정치 해석 |
| --- | --- | --- |
| SQLite | SEARCH, USE TEMP B-TREE | 인덱스로 찾은 뒤 일부 정렬. 행 수 추정은 제공하지 않는다. |
| PostgreSQL | Limit, Incremental Sort, Index Scan | 이 시점에 인덱스 단계에서 63행을 예상했다. |
| MySQL | ref, Using filesort | 접근 한 번에 4,096행을 조사할 것으로 예상했다. |

신규 임시 DB의 통계와 데이터 분포에 따라 계획은 달라진다. 이 수치는 실제로 스캔한 행이나 디스크 I/O를 나타내지 않는다. EXPLAIN의 실행과 카운터 수집은 아래 시간 측정에서 뺐다.

같은 스냅샷의 첫 번호 페이지에서 전체 모델과 ID·제목·가격만 선택하는 방식을 번갈아 실행했다. 첫 한 쌍을 제외한 41쌍에서 요약 JSON이 매번 2,783바이트로 동일했다. 조회에는 SQL 구성·대기·DB 실행·드라이버 반환·모델 또는 튜플 변환이 포함된다. 요약 객체 생성과 JSON 직렬화는 따로 측정했다.

| 엔진 | 전체 모델 조회 중앙값 / p95 | 선택 열 조회 중앙값 / p95 | 요약 객체 생성 중앙값 | JSON 변환 중앙값 |
| --- | ---: | ---: | ---: | ---: |
| SQLite | 296.3 / 308.0 μs | 239.5 / 248.9 μs | 1.92 → 1.42 μs | 2.33 → 1.88 μs |
| PostgreSQL | 235.8 / 270.8 μs | 251.8 / 273.3 μs | 1.46 → 1.38 μs | 1.75 → 1.75 μs |
| MySQL | 3,486.0 / 3,706.9 μs | 3,279.9 / 3,467.3 μs | 6.04 → 5.67 μs | 6.88 → 6.88 μs |

이 PostgreSQL 표본에서는 선택 열의 중앙값이 더 높았다. 작은 페이지라면 열을 줄이는 것만으로 빨라진다고 가정할 수 없다.

### 정렬과 인덱스를 따로 바꿔 본 결과

별도 격리 DB에서 앱을 시작한 뒤 `(event_id ASC, price_usd DESC, id ASC)` 인덱스를 임시로 추가하고 다시 제거했다. 기존 인덱스는 남겨 뒀다. 각 상태에서 같은 권한·커서·바인딩과 같은 목록 항목을 확인했다. 첫 회를 버린 41회의 커서 조회 중앙값이다. 이 실험에서만 검사 실행 파일에 임시 DDL과 실행 구간을 추가했다.

| 엔진 | 원래 계획 | 인덱스 추가 | 제거 후 | 관찰 |
| --- | ---: | ---: | ---: | --- |
| SQLite | 293.4 μs | 36.1 μs | 294.0 μs | 새 인덱스를 선택하고 추가 정렬이 사라졌다. |
| PostgreSQL | 308.2 μs | 181.7 μs | 307.6 μs | 새 인덱스를 사용해 Incremental Sort가 사라졌다. |
| MySQL | 3,499.4 μs | 3,519.5 μs | 3,498.3 μs | 기존 인덱스와 filesort를 계속 선택했다. |

기존 모델 선언은 열마다 정렬 방향이 다른 인덱스를 표현하지 않는다. 이력 밖에서 인덱스를 바꾸면 구조 검증에 실패할 수 있다. 이 실험의 DDL을 앱에 배포하지 않았다. 도입하려면 이력 형식과 전환·역적용, 실제 데이터 분포, 쓰기 비용과 추가 공간까지 비교한다. 현재 관찰로 SQLx가 주된 병목이라고 판단할 근거는 없다. 드라이버는 유지한다.

## 독립 앱의 할당과 빌드 비용

`nuages new fieldnotes`로 저장소 밖의 별도 Cargo 작업 공간을 만들었다. 기본 SQLite·HTML·이미지 기능과 자체 잠금 파일을 유지했다. [설치와 실패 후 복구](RELEASE.md#p26-성능과-공개-api)에서 같은 앱을 서버 DB에도 연결했다.

### 조회와 JSON 할당

기존 게시판에 [상품 모델](MODELS.md#필요한-열을-벡터로-받기)을 추가했다. 1,024개 상품에 각각 1,024바이트 설명을 넣고 `stock > 0`인 896개를 재고와 ID 순서로 읽었다. `tx.all`로 전체 모델을 받아 `(sku, stock)`으로 옮기는 경로와 `items.project_with(|i| (i.sku, i.stock)).all(&mut tx)`를 비교했다. 순서를 바꾸며 한 쌍을 예열한 뒤 11쌍을 측정했다. 두 방식 모두 같은 순서와 13,441바이트의 동일한 JSON을 확인했다.

독립 앱 측정판에서만 Rust `System` 할당자를 감싸고, 실행 스레드에서 성공한 할당·제로 초기화 할당·재할당의 요청 크기를 합했다. 재할당은 새 요청 크기 전체를 센다. 문장 작성과 결과 벡터 생성까지 포함하며 JSON은 다음 구간에서 측정했다. 누적 요청량은 최대 상주량과 다르다. SQLite 내부 C 할당, 다른 스레드와 DB 서버의 비용은 제외했다.

| 엔진 | 전체 모델 횟수 / 요청 바이트 | 선택 열 횟수 / 요청 바이트 | 같은 결과의 JSON 인코딩 |
| --- | ---: | ---: | ---: |
| SQLite | 2,922 / 1,162,947 | 1,041 / 100,338 | 8 / 32,640 |
| PostgreSQL | 3,805 / 2,416,610 | 1,867 / 179,082 | 8 / 32,640 |
| MySQL | 5,008 / 3,812,835 | 2,783 / 271,437 | 8 / 32,640 |

`limit(20)`을 별도로 적용했을 때 세 DB 모두 한 번의 실행으로 정확히 20개만 반환했다. 같은 트랜잭션에서 리소스로 등록한 게시판 글을 직접 세려는 요청은 `Forbidden`으로 거부됐다.

### 빌드와 편집기

독립 앱의 기본 소스에 대해 [P26 열 선택 도입 시점](https://github.com/progresshans/nuages/tree/d1da2b183ea39b9862ce35358e5a2acbf82afff1)에 로컬 Cargo 의존성 캐시와 빈 앱 전용 출력 디렉터리로 시작했다. 네트워크를 끄고 6개 작업을 허용한 `dev` 빌드다. 앱 생성·의존성 내려받기·잠금 파일 생성 시간은 제외했다. `cargo build --offline --locked --message-format=json-render-diagnostics`의 전체 경과 시간과 `fresh` 표시를 수집했다.

| 작업 | 시간 | 다시 만든 대상 |
| --- | ---: | --- |
| 첫 빌드 | 30.287초 | Cargo 산출물 269개 |
| 변경 없는 재호출 | 0.340초 | 0개 |
| 페이지 크기만 10 → 11 → 12 → 13 | 0.778 / 0.780 / 0.783초 | 매번 앱 라이브러리와 실행 파일만 |

생성 직후 기본 실행 파일은 `dev`에서 71,429,048바이트였다. 같은 앱과 잠금 파일의 `release` 실행 파일은 P25 24,141,488바이트, [최종 계측 API](https://github.com/progresshans/nuages/tree/cb6347c5644b751763cd4aaa419df2b74745c85e) 24,339,424바이트로 약 0.82% 늘었다. 한 컴퓨터의 관찰값이며 모든 기능 조합의 컴파일 시간이나 최소 지원 Rust 버전을 검증하는 자료로 쓰지 않는다.

- Rust 1.100.1의 rust-analyzer를 별도로 실행해 생성한 앱의 `Article::TI`, `Article::cols().ti`, `filter(|a| a.pu…)`와 `project_with(|c| (c.id, c.ti…))`에 대한 LSP 완성 후보를 확인했다. 각각 `TITLE`, `title`, `published`, `title`과 올바른 열 타입을 표시했다. 두 제목 열의 정의 이동은 모두 `src/articles.rs`의 같은 필드로 연결됐다.
- 상수의 완성 목록에는 도구가 내부 필드 초기값까지 길게 표시했다. `cols()`와 클로저의 필드는 간결한 `Column<Article, String>` 타입과 두 표기법의 도움말을 제공했다. IDE별 실제 UI 차이는 검증하지 않았다.
- `cargo check --lib`로 CHECK의 `stcok`, 스키마의 `stcok`과 `titel`을 각각 원래 위치에서 검출하고 `stock`, `title`을 제안했다. 모호한 후보는 임의로 고르지 않는다. 서로 다른 모델의 조건과 정수 열에 대한 문자열 비교도 거부했다. 수정한 소비 코드는 컴파일됐고, [가이드의 두 함수](MODELS.md#필요한-열을-벡터로-받기)를 별도 실행 파일에서 40개 상품으로 실행했다.

## 필요한 측정만 다시 실행하기

일상 CI는 선택된 동작 검사만 수행한다. 벽시계 시간이나 특정 인덱스 사용 여부는 통과 조건이 아니다. 작업 전 `./db status`로 서버를 확인하고, 서버가 필요한 경우에만 `./db up pg mysql`을 사용한다. 끝나면 이번에 켠 서버만 중지한다. [격리 원칙](LOCAL_DEVELOPMENT.md)

### Shop과 Books

`./db verify sqlite pg mysql --workload`는 주문 규모와 지출 보고서의 정합성을 확인한다. `--books`는 기존 설치에서 출판사 유무와 읽기 권한을 확인한다. 기본은 `verify` 프로필이다. 릴리스 수치가 필요하면 아래에서 원하는 명령만 실행한다.

```sh
NUAGES_TEST_ENGINE=pg ./db test pg -- cargo test --release --locked -p shop \
  --features shop/postgres,shop/mysql --test commerce -- \
  --ignored --exact workload::order_and_replay_by_basket_size --nocapture
```

### Agenda

```sh
NUAGES_TEST_ENGINE=pg ./db test pg -- cargo test --release --locked \
  -p agenda -p supply --features agenda/postgres,agenda/mysql,supply/postgres,supply/mysql \
  --lib -- --ignored --exact talks::volume::directory::profile --nocapture
```

두 예제 모두 엔진을 바꿀 때 환경 변수와 `./db test`의 `pg`를 함께 `sqlite` 또는 `mysql`로 바꾼다. 기능은 유지해 실행 파일을 재사용한다. 대상 테스트의 통과와 `shop engine=` 또는 `NUAGES_DIRECTORY` 출력을 확인한다. Agenda 명령은 대량 측정과 같은 기능 구성을 쓰므로 Supply의 라이브러리에서는 해당 필터와 일치하는 검사가 없다.

### 메모리

```sh
./dev/bulk --release --rows 10000 100000 --repeat 7
```

[실행기](../dev/bulk)는 새 임시 파일과 프로세스로 동작한다. 한 앱은 `--app agenda` 또는 `--app supply`로 고른다. `--skip-collect`를 더하면 두 벡터 모드를 모두 생략한다. 기본은 SQLite 기능만 있는 빌드다. 표에서는 두 버전 모두 위 Agenda 명령의 세 드라이버 기능을 켜고 `--no-run`으로 얻은 실행 파일을 사용했다. `dev/bulk`의 `run`으로 P25에서 한 번 만든 각 데이터셋을 열고 두 버전을 교대로 실행했다. P25에는 `project-all`이 없어 전체 모델과 스트림만 버전을 비교했다. DB 엔진 간 처리량 순위와 운영 환경의 용량은 이 실험의 범위 밖이다.
