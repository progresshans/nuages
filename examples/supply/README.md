# Supply · 상품 카탈로그와 발주 관리

작은 매장에서 상품을 공개하고 직원이 재고를 확인해 발주를 신청한다. [재고 현황](src/restock.rs)은 현재 수량이 발주 기준 이하인 상품과 승인 대기 건수를 한 시점에서 읽는다. 입고 때 실제 수량을 반영하므로 발주 승인만으로 재고가 바뀌지 않는다.

[재고표와 CSV](src/inventory.rs)는 같은 `StockLine`과 `low_inventory()`를 사용한다. 권한을 적용한 조회에서 상품별 수량과 발주 기준을 정수로 읽고 부족 수량을 계산한다. 명시한 표시 열을 읽을 수 없으면 거절한다. JSON 다운로드는 기존의 리소스 표현과 십진 문자열을 유지한다. `report-cache`를 켜면 조회 결과 형식의 버전을 3으로 구분하며 링크와 작업 권한은 요청마다 다시 계산한다.

## SQLite로 실행하기

저장소 루트의 새 터미널에서 시작한다. 아래 명령은 예제 전용 작업 디렉터리에 변경 이력과 데이터를 만든다. 다른 앱의 `DATABASE_URL`과 `NUAGES_ORIGIN`이 이 터미널에 설정되어 있다면 먼저 해제한다.

```sh
cargo build --locked -p supply
SUPPLY="$PWD/target/debug/supply"
mkdir -p .local/supply
cd .local/supply
"$SUPPLY" migrations make
"$SUPPLY" migrations apply
NUAGES_BIND=127.0.0.1:18789 "$SUPPLY" run
```

`CARGO_TARGET_DIR`을 변경했다면 실행 파일 경로도 그에 맞춘다. 다시 시작할 때는 위와 같은 작업 디렉터리에서 서버를 실행한다.

1. [회원가입](http://127.0.0.1:18789/auth/signup/)으로 `buyer` 계정을 만든다.
2. 같은 저장소 루트의 다른 터미널에서 아래 명령을 실행한다. 이 예제의 `buyers` 그룹 전체에 `supply.manage` 권한이 부여된다. 예제 전용 DB에서만 사용한다.

   ```sh
   SUPPLY="$PWD/target/debug/supply"
   cd .local/supply
   "$SUPPLY" manage staff buyer --group buyers --grant supply.manage
   ```

3. [다시 로그인](http://127.0.0.1:18789/auth/login/)하고 [직원용 재고 현황](http://127.0.0.1:18789/staff/)을 연다. **재고 관리 → 추가**에서 상품명 `연필`, 품번 `P-10`, 현재 수량 `3`, 발주 기준 수량 `3`을 저장한다.
4. [공개 카탈로그](http://127.0.0.1:18789/catalog/)에서 상품을 검색한다. 직원도 여기서는 상품 ID·상품명·품번만 본다.
5. [재고 현황](http://127.0.0.1:18789/staff/)의 상품 ID를 **발주 신청**에 입력하고 공급처와 발주 수량 `12`를 지정한다. **승인 대기**에서 신청을 확인하고 승인하거나 반려한다. 결정된 건은 수정할 수 없다. 상세 화면의 변경 이력에서 처리자를 확인할 수 있다.
6. 상품이 도착하면 재고 현황에서 상품명을 눌러 현재 수량을 `15`로 바꾼다. 기준을 초과한 상품은 현황과 JSON 내려받기에서 빠진다. 재고 관리 화면에서는 여러 상품의 수량을 한 번에 수정할 수도 있다.
7. 같은 계정으로 [상품 1의 재고 이동](http://127.0.0.1:18789/api/inventory/1/movements/)을 연다. 위에서 받은 상품 ID가 다르면 주소에서 `1`을 바꾼다. 수량이 3개에서 15개로 늘어난 첫 입고의 `delta`는 `"12"`다.

[공급처별 승인 대기 발주](http://127.0.0.1:18789/admin/purchases/pages/suppliers/)에서 매장 관리자는 전체 대기 건수와 공급처별 건수·수량 합계를 한 시점의 JSON 파일로 내려받는다. `?page=2`는 공급처 목록의 다음 페이지를 선택한다. [대기 조건과 건수](src/purchasing.rs)는 재고 현황에서도 사용한다. 재고 조회 권한만 있는 직원에게는 이 내려받기를 허용하지 않는다.

## 창고별 선반에 이름 붙이기

[선반](src/shelves.rs)은 창고 코드와 선반 번호를 [복합 기본 키](../../docs/MODELS.md#여러-열을-기본-키로-쓰는-저장-모델)로 사용한다. 위와 같이 마이그레이션을 적용한 예제 디렉터리에서 로컬 관리 명령을 실행한다.

```sh
"$SUPPLY" app shelf.add West 1 Paper
"$SUPPLY" app shelf.add East 1 Pens
"$SUPPLY" app shelf.rename West 1 Notebooks
"$SUPPLY" app shelf.get West 1
"$SUPPLY" app shelf.remove West 1
"$SUPPLY" app shelf.get East 1
```

같은 창고와 번호를 다시 추가하면 실패한다. 서쪽 1번 선반을 지워도 동쪽 1번 선반은 유지된다. 이 명령은 위치 안내를 관리하며 상품 수량이나 입출고 내역을 변경하지 않는다.

## 상품별 재고 이동 읽기

[입출고 내역](src/inventory/movements.rs)은 권한이 있는 재고 조회와 이동 내역을 같은 스냅샷에서 읽고, `Page<MovementLine>`을 기존 응답의 최상위 필드로 펼친다. [스캐너](src/stock_check.rs)는 조회한 열을 `Vec<Option<Scan>>`으로 반환한다. 두 경로 모두 `Route::get_typed`가 반환 타입으로 응답 명세를 생성한다. 기존 URL과 십진 문자열, 비어 있는 자리의 `null`은 그대로다.

기존 매장은 새 서버를 시작하기 전에 백업하고 `migrations make`, `migrations plan`, `migrations apply`로 `supply_movement`와 `supply_stock_operation`을 추가한다. 기존 상품의 현재 수량과 새 상품의 최초 수량은 기초 재고다. [기존 품번 이전 검사](tests/restock/rename.rs)처럼 저장된 수량은 유지하며 당시 입출고 내역을 추정해서 채우지 않는다.

[재고 변경 처리](src/inventory/movements.rs)는 상품을 잠근 뒤 `view.previous().integer("on_hand")?`와 새 수량을 비교한다. 재고 변경 권한이 있는 직원이 API, 관리자 상세 화면 또는 목록에서 실제 수량을 바꾸면 상품 수정·이동 기록·감사가 함께 커밋된다. 같은 수량의 재저장과 이름 변경, 발주 승인에는 이동을 기록하지 않는다. 이동 내역을 남긴 상품은 외래키가 삭제를 막는다.

`GET /api/inventory/{id}/movements/?page=1`은 현재 재고 조회 권한이 있는 직원에게만 열려 있다. 같은 스냅샷에서 상품과 이력을 확인하고 한 페이지에 20건을 반환한다. 같은 상품을 잠근 상태에서 발급된 이동 ID 순으로 누계와 직전·직후 수량을 계산한다. UTC 기록 시각은 표시용이므로 서버 시계가 뒤로 가거나 여러 변경의 시각이 같아도 재고 순서는 유지된다.

| 응답 필드 | 의미 |
| --- | --- |
| `product_id`, `on_hand` | 상품 ID와 조회 시점의 현재 수량 |
| `items[].id`, `recorded_at`, `position` | 이동 ID, UTC 기록 시각, 상품 안에서 1부터 시작하는 순번 |
| `delta`, `balance` | 입고는 양수, 출고는 음수로 표시한 증감량과 해당 이동 직후 수량 |
| `running_delta` | 기록을 시작한 이후 누적 증감량. 기초 재고는 포함하지 않는다. |
| `average_delta.sum`, `average_delta.count` | 현재 이동과 바로 앞 두 건까지의 증감량 합계와 건수. 두 정수의 비율이 이동평균이다. |
| `previous_balance`, `next_balance` | 직전·직후 이동의 수량. 해당 이동이 없으면 `null`이다. |
| `page`, `has_next` | 현재 페이지 번호와 다음 페이지 유무 |

수량·ID·순번·건수는 정밀도를 유지하는 십진 문자열이다. [윈도 함수](../../docs/MODELS.md#윈도와-누적-계산)는 페이지를 자르기 전에 계산하므로 두 번째 페이지의 첫 행에도 직전 수량과 누계가 이어진다. [HTTP 검사](tests/restock/movements.rs)는 두 상품을 함께 수정하다 실패하는 경우와 21건의 이동 내역, 권한 회수를 확인한다. 저장소 루트에서 실행 중인 엔진을 골라 `./db verify sqlite pg mysql --supply`로 같은 검사를 실행할 수 있다.

## 같은 입출고 전표를 두 번 반영하지 않기

재고 상세 편집과 JSON 수정에서 전표 번호를 선택적으로 보낼 수 있다. 예를 들어 현재 버전이 7인 상품을 실사한 결과가 15개라면 다음 요청을 보낸다. `on_hand`는 변경 후의 수량이다.

```http
PATCH /api/inventory/1/
Content-Type: application/json

{"version":7,"on_hand":"15","operation_ref":"IN-1042"}
```

- 재고를 수정할 수 있는 직원의 요청만 처리한다. 같은 상품과 버전을 두 명이 동시에 수정하면 먼저 반영된 한 건만 커밋된다. 다른 요청은 HTTP 409 `stale_version`을 받는다. 현재 수량과 이동 내역을 확인하고 원래 의도한 수량을 다시 계산한 뒤 새 버전으로 제출한다.
- 전표 번호의 앞뒤 공백을 제거하고 대소문자를 구분한다. 이 앱은 최대 64자까지 받는다. 이미 반영한 전표라면 최신 버전을 제출해도 HTTP 409 `stock_operation_reused`를 반환한다. 다른 상품에는 같은 전표를 사용할 수 있다.
- 새 전표를 보내면서 수량을 빼거나 기존 수량과 같은 값을 보내면 HTTP 422로 거부한다. 전표 등록·상품 수정·이동 기록·감사가 한 트랜잭션에 있어 실패한 전표 번호로 다시 시도할 수 있다. 전표 번호는 상품과 이동 내역의 응답에 포함하지 않는다.
- 전표를 생략한 요청과 관리자 목록 편집은 기존 버전 검사만 사용한다. 목록 편집에서는 전표 번호를 입력하지 않는다. 전표를 사용하기 전에는 이전 버전의 쓰기 프로세스를 교체한다. 이전 변경에 전표 번호를 추정해 붙이지 않는다.

[재고 경합 검사](tests/restock/movements.rs)는 서로 다른 직원이 같은 버전을 제출한 경우, 한 전표의 동시 재전송, 새 버전에서 이미 사용한 전표의 재제출과 다른 상품의 전표 사용을 확인한다.

## 여러 직원에게 다른 역할 맡기기

[관리 홈](http://127.0.0.1:18789/admin/)에 재고·발주·[직원 공지](../desk-kit/README.md)를 모았다. 공지와 재고는 [개별 권한 화면](../../docs/SECURITY.md#직원별-권한을-지정하는-방법)이나 CLI에서 지정한다. 등록한 `clerk`에게 아래처럼 재고 조회와 공지 작성만 맡길 수 있다. 앞에서 선택한 예제 디렉터리에서 실행한다.

```sh
"$SUPPLY" manage staff clerk
"$SUPPLY" manage rights clerk supply.Product view
"$SUPPLY" manage rights clerk desk.Notice view,add
```

아래 명령은 같은 직원에게 재고 조회·등록·수정 권한을 지정한다. 권한을 바꾼 뒤에는 다시 로그인한다.

```sh
"$SUPPLY" manage rights clerk supply.Product view,add,change
```

| 직원 권한 | [재고 관리](http://127.0.0.1:18789/admin/inventory/)에서 할 수 있는 일 |
| --- | --- |
| `supply.Product.view` | 상품명 일부로 검색하고 수량·발주 기준·부족 수량과 변경 이력을 확인한다. [재고 현황](http://127.0.0.1:18789/staff/)에서 현재 페이지를 내려받는다. |
| 조회와 `supply.Product.add` | 새 상품을 등록하며 최초 수량과 발주 기준을 입력한다. |
| 조회와 `supply.Product.change` | 상품명과 현재 수량을 수정한다. 기존 발주 기준은 수정 폼에 읽기 전용으로 표시한다. HTML이나 JSON으로 `reorder_at`을 직접 보내도 해당 변경 전체가 거부된다. |
| `supply.manage` | 발주 기준을 변경하고, 정확한 품번 검색과 기준 이하 필터를 사용한다. 재고 관리 화면의 **승인 대기 발주** 메뉴에서 발주 신청을 검토한다. |

재고 현황의 **품절**은 발주 기준 이하인 상품 중 현재 수량이 0인 상품 수다. 전체 건수와 품절 건수는 같은 SQL에서 집계한다. [발주 기준별 재고 집계](http://127.0.0.1:18789/admin/inventory/pages/thresholds/?page=1)는 같은 대상에서 기준별 상품 수와 현재 수량 합계를 JSON으로 내려받는다. 집계 결과의 `page`는 그룹 페이지 번호다. `has_next`가 참이면 주소의 `page`를 1 늘린다. 기존 CSV와 JSON은 선택한 상품 페이지에 대한 다운로드다. [조회 방식과 권한](../../docs/MODELS.md#권한을-적용한-열-선택과-집계)

재고를 확인할 수 있는 직원은 로그인한 상태에서 [여러 상품을 한 번에 확인](http://127.0.0.1:18789/api/stock-check/?id=2&id=1&id=2)할 수 있다. `GET /api/stock-check/?id=2&id=1&id=2`처럼 `id`를 스캔 순서대로 반복한다. `items` 배열은 입력과 같은 길이이며 상품마다 `id`, `sku`, `on_hand`를 문자열로 반환한다. 예시의 첫 번째와 세 번째 결과에는 같은 상품이 담긴다. 없는 상품은 해당 자리에 `null`을 넣는다. 로그인하지 않으면 HTTP 401, 재고 조회 권한이 없으면 HTTP 403을 반환한다. [조회 권한과 일괄 처리 방식](../../docs/MODELS.md#여러-키를-한-번에-조회하기)

[스캐너](src/stock_check.rs)는 `QueryParam::key::<Product>("id").required().repeated()`로 입력을 선언한다. OpenAPI에 각 키를 문자열로 표시하며 `1`부터 `9223372036854775807`까지 선행 0이 없는 십진수만 받는다. 키가 없거나 하나라도 형식이 잘못되면 HTTP 400을 반환한다.

같은 스냅샷에서 `STOCK.read(&mut report)?.values(|p| (p.id, p.sku, p.on_hand)).get(ids)`로 직원에게 허용된 세 열을 읽는다. 재고 수량은 응답 `Scan`에서 십진 문자열로 변환한다. 누락된 키를 생략하거나 같은 상품을 하나의 위치로 합치지 않는다.

재고 전용 직원에게는 승인 대기 메뉴와 건수를 표시하지 않는다. 메뉴 주소로 직접 접근해도 HTTP 403이 반환된다. 상품 삭제와 직원 공지에는 각각 별도 권한이 필요하다. 직원에게 허용된 재고 열도 공개 카탈로그에는 추가되지 않는다.

### 발주 기준과 재고 변경 확인하기

[운영자용 필터 예시](http://127.0.0.1:18789/admin/inventory/?q=P-10&low=true&sort=on_hand)에서 `q=P-10`은 상품명에 `P-10`이 포함되거나 품번이 정확히 `P-10`인 상품을 찾는다. `low=true`는 현재 수량이 발주 기준 이하인 상품, `low=false`는 기준을 넘은 상품만 남긴다. 재고 전용 직원은 상품명으로 검색할 수 있고 `low` 조건은 사용할 수 없다. [상품의 표시 규칙](src/inventory.rs)은 목록과 상세에서 이미 조회한 수량으로 **부족 수량**을 계산한다. 기준이 9개이고 재고가 2개라면 7개다. 기준과 같을 때도 재고 현황에 포함되며 부족 수량은 0개다.

- [재고 목록 수정](http://127.0.0.1:18789/admin/inventory/edit-list/)은 선택한 수량을 한 번에 저장한다. 한 행의 버전이 오래되면 모든 행의 수량 변경·이동 기록·감사를 취소한다. 최신 재고를 다시 확인하고 제출한다.
- [승인 대기 발주](http://127.0.0.1:18789/admin/purchases/?status=pending)에서 여러 발주를 선택해 승인하면 발주별로 결과를 보여준다. 오래된 행이 있어도 성공한 승인은 유지한다. 승인은 입고량에 영향을 주지 않는다.
- [발주 상태](src/purchasing.rs)는 Rust 열거형이다. DB와 API에는 기존 `pending`, `approved`, `rejected`를 그대로 쓰고 상태 변경은 승인·반려 작업으로만 받는다.
- 상품 상세에서 **변경 이력**을 열면 처리 계정 ID와 UTC 시각, 작업, 요청 번호와 실제로 바뀐 공개 항목을 확인할 수 있다. 부족 수량은 저장하는 열이 아니므로 변경 이력에 추가되지 않는다.

[직원별 화면과 저장 검사](tests/restock/desk.rs)는 [재고 이동 검사](tests/restock/movements.rs)와 같은 DB에서 실행된다. 저장소 루트에서 `cargo test --locked -p supply --test restock movements::supply_on_project_sqlite`로 SQLite 흐름을 확인한다.

기존 설치에는 공지 테이블을 추가한다. 앱을 전환하기 전에 `migrations make`, `migrations plan`, `migrations apply` 순서로 확인한다. 프랑스어 예제는 빌드 때 `--features french`를 추가한다. 공지 등록 권한이 있는 직원은 `/admin/notices/add/?lang=fr`에서 공지 제목과 게시 안내를 확인할 수 있다. [Desk Kit의 문구](../desk-kit/README.md#공용-프랑스어-문구)와 [앱의 점검 예제](tests/restock.rs)를 참고한다.

### 개인 권한과 그룹 권한 회수하기

[직원별 권한 화면](http://127.0.0.1:18789/admin/permissions/)의 체크박스는 계정에 직접 부여한 권한을 바꾼다. **그룹에서 허용** 표시가 있으면 직접 권한을 꺼도 그 그룹을 통해 같은 작업을 계속할 수 있다. 직접 수정 권한을 줄 때는 조회도 함께 체크한다. 권한 편집을 위임받은 직원에게 재고 조회나 매장 운영 권한이 자동으로 생기지는 않는다. [권한 편집 위임과 회수](../../docs/SECURITY.md#직원별-권한을-지정하는-방법)

[재고 정책](src/inventory.rs)은 관리자와 JSON API의 수정 가능 여부를 한 곳에서 정한다. `can_model`은 직원 자격과 조회 권한을 확인하고 직접 권한과 그룹 권한을 합쳐 판단한다. 이 예제에서는 매장 운영자도 재고를 수정할 수 있다.

```rust
fn inventory_editor(actor: &Actor) -> bool {
    manager(actor) || actor.can_model::<Product>(Permission::Change)
}
```

1. 직접 권한과 그룹 권한으로 모두 재고를 수정할 수 있는 직원이 상세 수정과 목록 수정 화면을 연다.
2. 위임 관리자가 직접 권한을 해제하면 기존 세션은 종료된다. 이전에 열어 둔 화면이나 같은 세션의 API에서 보낸 변경은 반영되지 않는다. 다시 로그인하면 남아 있는 그룹 권한으로 수정할 수 있다.
3. 그룹에서도 수정 권한을 회수하고 조회만 남기면 다시 로그인해도 수정 요청은 거부된다. 재고와 변경 이력은 읽을 수 있다. 조회 권한까지 회수하면 자신이 남긴 이력도 관리자에서 볼 수 없고 공개 카탈로그만 계속 볼 수 있다. 매장 운영자라면 별도 `supply.manage` 권한도 확인한다.

[발주 정책](src/purchasing.rs)은 매장 운영 권한에 해당 발주가 `pending` 상태인지 확인하는 조건을 더한다. 승인 전에 연 수정 폼을 승인 후 제출하거나 최신 버전으로 API에 수정을 요청해도 거부된다.

[기존 화면에서 뒤늦게 저장하는 검사](tests/restock/rights.rs)는 재고 이동과 같은 DB를 사용한다. 직원별 권한 변경은 `@staff/permissions`, 실제 재고 변경은 `inventory.items` 이력과 대조한다. 거부된 저장은 재고 버전을 올리거나 입출고 전표·이동 기록을 남겨서는 안 된다.

## 재고 현황을 여러 요청에서 재사용하기

기본 앱은 매번 현황을 읽는다. `report-cache`를 컴파일하고 다른 목적으로 `supply::app().cache(...)`를 설정해도 재고 현황은 매 요청마다 조회한다. 이 보고서의 공유와 상품·발주 무효화는 `supply::cached_app(cache)`에서 함께 켠다. 공유 캐시를 시험할 때는 위의 빌드에 `--features report-cache`를 추가한다. 기존 DB에서는 백업을 준비하고 같은 기능을 켠 실행 파일로 `migrations make`, `migrations plan`, `migrations apply`를 실행해 `cache_generation`을 추가한다. 이후 서버와 쓰기 명령에 같은 구성을 사용한다. 기능을 끄는 것만으로 이전 DB 구조로 돌아가지는 않는다.

[앱](src/lib.rs)은 상품과 발주의 변경을 한 그룹에 연결한다. [재고 현황](src/restock.rs)은 현재 계정의 재고 조회 권한을 매번 확인하고, 부족 건수·해당 페이지·매장 운영자용 대기 건수만 최대 60초 동안 메모리에서 재사용한다. 계정·권한 세대·언어·페이지·매장 운영자 여부를 구분한다. 화면과 수정 링크는 요청마다 만든다. 상품 입고, 발주 등록과 승인·반려를 저장하면 같은 트랜잭션에서 해당 그룹을 무효화한다. [캐시 적용 범위와 예외](../../docs/CACHE.md#자동-저장과-직접-저장을-함께-무효화하기)

저장소 루트에서 `cargo test --locked -p supply --features report-cache --test restock`으로 승인 대기 건수와 부족 상품의 갱신, 직원별 공개 범위와 권한 회수를 확인할 수 있다.

## 기존 상품의 고유 품번 옮기기

[이전 카탈로그 예제](tests/restock/rename.rs)는 외부에 `sku`로 제공하던 고유 열 `supply.Product.code`를 [현재 모델](src/inventory.rs)의 `sku`로 옮긴다. 두 열의 최대 길이는 40자이며 기존 고유 제약을 유지한다. 과거 이력에 이 정의의 `code`가 있을 때만 해당 프로젝트 디렉터리에서 다음 명령을 실행한다. 새 설치와 이미 `sku`를 쓰는 프로젝트는 위의 일반 절차를 따른다.

```sh
"$SUPPLY" migrations make --dry-run --rename supply.Product code sku
"$SUPPLY" migrations make --rename supply.Product code sku
"$SUPPLY" migrations check
"$SUPPLY" migrations plan
```

생성된 변경에서 `code`가 `sku`로 바뀌고 기존 발주가 참조하는 상품 ID는 그대로인지 확인한다. 함께 추가하는 모듈도 검토한다. 이전 실행 파일을 멈추고 백업을 준비한 뒤 `"$SUPPLY" migrations apply`와 `"$SUPPLY" migrations status`를 실행한다. [v3 열 이름 변경과 복구](../../docs/DATABASES.md#일반-열-이름-변경)

저장소 루트의 `cargo test --locked -p supply --test restock rename::`은 별도 임시 디렉터리에서 이전 앱으로 직원과 상품 두 개를 만들고 두 번째 상품을 발주한 뒤 실제 Supply 명령으로 이전한다. 발주가 같은 상품 ID와 품번을 가리키고 기존 신청 기록에 승인 감사가 이어지는지 확인한다. 공개 카탈로그에는 발주 정보가 노출되지 않으며 삭제 권한이 있는 직원도 발주가 참조하는 상품은 삭제할 수 없다. 기존 수량·버전과 중복 품번 거부, 다음 상품 ID도 확인한다.

## 두 버전의 카탈로그 사용하기

[선택적인 React 화면](../react/README.md#supply-카탈로그)은 `GET /api/v1/catalog/`의 상품 이름과 ID, `GET /api/v2/catalog/?q=연필`의 검색과 품번을 비교한다. 별도 지원 종료일은 없다. 기존 `/api/catalog/`와 관리자·직원 API는 그대로 유지한다. [클라이언트 생성과 명세 비교](../react/README.md#openapi에서-클라이언트-생성하기)는 앱의 `describe` 출력을 사용한다.

## 재고 현황 내려받기

[상품 조회](src/inventory.rs)의 `ProductQueries`는 현재 수량이 발주 기준 이하인 상품을 고르는 `low_inventory()`를 제공한다. [재고 현황](src/restock.rs)은 `STOCK.read(report)?.low_inventory()`, 관리 화면의 JSON과 기준별 집계는 `view.objects().low_inventory()`, CSV는 `view.objects().select::<StockLine>().low_inventory()`를 사용한다. [같은 조건을 조합](../../docs/MODELS.md#자주-쓰는-조회에-이름-붙이기)해도 요청마다 이미 정해진 직원 권한과 공개 열은 유지된다.

[직원용 재고 현황](http://127.0.0.1:18789/staff/)에서 현재 페이지의 부족 상품을 JSON이나 CSV로 내려받는다. [관리자에 등록한 두 경로](src/inventory.rs)는 같은 직원 권한과 재고 조건을 확인한다. `/admin/inventory/pages/low-csv/?page=1`은 첫 페이지의 UTF-8 CSV다. CSV는 상품 ID·품번·상품명·현재 수량·발주 기준 수량 뒤에 부족 수량을 마지막 열로 추가한다. 재고가 충분하면 열 이름만 남는다. JSON 내려받기는 기존 다섯 항목을 그대로 제공한다.

[재고 열 선언](src/inventory.rs)의 `#[projection(read)]`가 관리자 `.columns::<StockLine>()`과 화면·CSV의 `select::<StockLine>()`에 다섯 열을 제공한다. 직원 화면과 CSV는 `StockLine::shortage`로 계산한다. 관리자 `.display(…)`도 같은 계산 함수에 허용된 수량과 기준을 정수로 전달한다. 필요한 열이 숨겨진 경우 관리자 계산 칸은 생략하고, 해당 열이 반드시 필요한 구조체 조회는 거절한다. 공개 카탈로그와 재고 수정 권한은 별도로 지정한다.

발주 기준별 집계는 `group_by(|p| p.reorder_at).annotate(|p| (p.id.count(), p.on_hand.sum())).page(number)`로 읽는다. 원본 재고를 페이지별로 합치지 않고 DB에서 그룹을 만든 뒤 그 결과를 페이지로 나눈다. [권한과 집계](../../docs/MODELS.md#권한을-적용한-열-선택과-집계)

직원용 CSV는 스프레드시트가 수식으로 해석할 수 있는 선행 부호가 있으면 셀 앞에 탭을 넣는다. 이 처리는 모든 프로그램의 재저장·재열기 동작까지 보장하지 않는다. 원문이나 숫자 문자열을 그대로 다시 처리하려면 JSON을 사용한다. [프레임워크의 응답과 전송 범위](../../docs/WEB.md#응답-헤더와-내려받기)

## 공개 API와 앱의 역할

| 등록한 리소스 | 읽기와 쓰기 |
| --- | --- |
| [`catalog.items`](src/inventory.rs) | `/catalog/`와 `/api/catalog/`에서 이름과 품번을 검색한다. `?q=연필&sku=P-10&sort=-sku`로 정확한 품번과 선택 정렬을 조합할 수 있다. 선택하지 않으면 상품명, 품번 순이다. 수량은 공개하지 않는다. |
| [`inventory.items`](src/inventory.rs) | `/admin/inventory/`와 `/api/inventory/`에서 재고를 관리한다. `?on_hand=3&threshold=3&sort=on_hand`으로 수량과 기준을 함께 지정한다. API는 상품명·품번의 부분 검색과 `sort=-reorder_at`을 허용한다. 관리자 검색과 조건은 [직원 권한](#여러-직원에게-다른-역할-맡기기)에 따른다. 직원용 [부족 목록](http://127.0.0.1:18789/admin/inventory/pages/low/)은 현재 페이지를 JSON으로 내려받는다. |
| [`purchasing.items`](src/purchasing.rs) | `/admin/purchases/`와 `/api/purchases/`에서 발주를 신청하고 처리한다. `q`는 공급처를 검색한다. |

[앱](src/lib.rs)은 직원 자격과 리소스별 권한을 확인한다. 재고나 발주에 해당 권한이 없으면 해당 목록 API에 행이 보이지 않는다. 매장별 발주 기준이나 승인 절차는 앱이 결정한다. 이 예제에는 복수 매장, 결제, 자동 입고나 복수 결재선이 없다.

[API 명세](http://127.0.0.1:18789/openapi.json)와 같은 출처의 로그인 쿠키를 사용한다. 변경 요청에는 `GET /api/session/`이 반환한 `csrf`를 `X-CSRF-Token`에 넣는다. 아래는 `POST /api/purchases/`에 보내는 예시다. ID와 수량은 문자열이고 버전은 숫자다.

```json
{"product_id":"1","supplier":"문구상사","quantity":"12"}
```

응답의 `product`에는 공개 상품 정보가 들어간다. `requester`는 로그인한 계정으로 채운다. 승인과 반려는 `POST /api/purchases/{id}/approve/` 또는 `POST /api/purchases/{id}/reject/`로 현재 버전만 보낸다. 예를 들어 처음 등록한 발주의 본문은 `{"version":1}`이다.

저장소 루트에서 `cargo test --locked -p supply --test restock`을 실행하면 [격리한 SQLite 시나리오](tests/restock.rs)가 관리자 폼과 JSON, 발주 결정, 입고, 권한 회수를 한 흐름으로 확인한다.

## 품번과 재고 보고서

[Sku](src/inventory.rs)는 스캐너에서 붙은 양쪽 공백을 제거하고 빈 값과 내부 제어 문자를 거절한다. 매장 코드의 대소문자와 기호는 유지한다. 기존 고유 문자열 열의 길이 40은 표준화한 값에 적용한다. 폼, 관리자, JSON과 정확한 `?sku=` 조건이 이 규칙을 공유한다. 부분 문자열 검색과 관리자 원문 검색은 `SKU.storage()`로 저장된 값을 사용한다. 재고 보고서의 조건과 집계는 [등록된 리소스](src/inventory.rs)의 권한을 유지한다.

열 정의와 고유 키를 바꾸지 않으므로 이 규칙만으로 DDL이 생기지 않는다. 기존 데이터에서 앞뒤 공백을 의미 있게 쓰거나 제어 문자가 있는 매장은 적용 전에 해당 값과 정규화 시의 충돌을 확인한다. 과거 키를 읽을 때 자동으로 바꾸지 않는다. 변환이 필요한 경우 원래 모델로 대조하고 별도 데이터 이전을 계획한다. [업무 필드 규칙](../../docs/WEB.md)
