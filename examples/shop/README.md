# Shop · 조직별 상품과 주문

Shop은 Nuages의 [모델](src/models.rs), [상품 조회](src/catalog.rs), [주문 명령](src/orders.rs)을 연결한 주문 앱이다. 기본은 JSON API다. 주문·승인 화면은 `html` 기능으로 켠다. 같은 상품 코드를 여러 조직에서 사용하고, 주문 시점의 가격·수량·통화를 확인하며, 응답을 받지 못해 재전송한 주문도 한 번만 처리한다. 결제 승인이나 실제 배송은 다루지 않는다.

[상태 확인](../../docs/OPERATIONS.md#상태-확인과-경보)을 위해 `GET /ops/live/`와 `GET /ops/ready/`도 등록한다. 앱 내부에서 DB 연결과 응답을 확인할 준비 상태 기한은 이 예제에서 2초다. 서버가 준비되면 두 경로 모두 본문 없이 204를 돌려준다.

[카탈로그](src/catalog.rs)에서 상품 한 건은 `cmd.run(Product::select::<ProductView>().get(id))`로 읽는다. 조직 회원을 확인한 명령 안에서 상품·분류·태그를 읽으며 다른 조직의 키로 범위를 바꿀 수 없다. [모델 조회](../../docs/MODELS.md#모델에서-조회하고-실행하기)

## 로컬에서 주문 한 건 만들기

저장소 루트에서 다음 명령을 실행한다. 기본 DB는 `examples/shop/.local/nuages.sqlite3`이다. 별도 서버를 선택할 때는 [DB 설정](../../docs/LOCAL_DEVELOPMENT.md)을 참고하고, 서버와 관리 명령에 같은 Cargo 기능과 `DATABASE_URL`을 사용한다.

```sh
cd examples/shop
cargo run -- migrations make
cargo run -- migrations plan
cargo run -- migrations apply
cargo run -- run
```

기존 Shop DB도 위의 마이그레이션 단계를 실행한다. `App::audit_scopes()`가 추가하는 조직 감사 테이블은 과거 행을 고쳐 쓰지 않는다. 이전 감사는 `AuditScope::Legacy`로 읽고, 새 주문 감사에는 조직 테이블과 키가 함께 남는다.

[주문 항목의 소계](src/models.rs)는 DB가 주문 당시 단가와 수량을 곱해서 저장한다. 주문 전에는 수량과 전체 금액의 범위를 확인하고, 영수증에서는 저장된 소계의 합과 주문 총액을 대조한다. 이미 수량이 있으면 일반 마이그레이션으로 [계산 열](../../docs/MODEL_FIELDS.md#db가-계산하는-저장-열)을 추가한다. [예전 앱](tests/commerce/upgrade.rs)처럼 수량 열 자체가 없는 경우에는 올바른 과거 수량부터 별도의 단계로 이전한다. 예제의 1은 상품 한 건마다 반드시 한 개씩 주문한 자료에만 해당한다.

세 가지 초기화 명령은 [앱 관리 명령](src/commands.rs)으로 등록한다. `cargo run -- app --help`로 인자를 확인한다. 다른 앱과 같이 `app seed buyer`로 호출하거나 기존 실행 파일의 단축형 `seed buyer`를 쓸 수 있다. 운영 기록은 표준 오류, 결과 JSON은 표준 출력으로 나뉜다. 배송 웹훅 환경 변수는 초기화 명령에서도 세 값을 함께 설정하거나 모두 비워 둔다.

서버를 실행한 상태에서 새 터미널로 `examples/shop`에 들어간다. 다음 Python 3 예제는 새 개발 계정 `buyer`를 가입시키고, 같은 디렉터리에서 `cargo run -- seed buyer`를 호출한다. 비밀번호는 15자 이상 입력한다. 이미 가입한 계정을 쓰려면 가입을 호출하는 한 줄을 건너뛴다.

```python
from getpass import getpass
import json
from subprocess import check_output
from urllib.request import build_opener, HTTPCookieProcessor, Request
from uuid import uuid4

base = "http://127.0.0.1:8000"
browser = build_opener(HTTPCookieProcessor())

def get(path):
    with browser.open(base + path) as response:
        return json.load(response)

def post(path, data):
    headers = {"Content-Type": "application/json", "Origin": base,
               "X-CSRF-Token": get("/api/session/")["csrf"]}
    request = Request(base + path, json.dumps(data).encode(), headers)
    with browser.open(request) as response:
        return response.status, json.load(response)

password = getpass("개발 계정 비밀번호 ")
login = {"username": "buyer", "password": password}
post("/api/auth/signup/", {**login, "password_confirm": password})
seed = json.loads(check_output(["cargo", "run", "--quiet", "--", "seed", "buyer"]))
post("/api/auth/login/", login)
root = f"/api/organizations/{seed['organization_id']}/"
print(get(root + "products/"))
notebook, pen = seed["product_ids"]
order = {"idempotency_key": str(uuid4()), "lines": [
    {"product_id": notebook, "quantity": "3"},
    {"product_id": pen, "quantity": "2"},
]}
status, receipt = post(root + "orders/", order)
print(status, receipt)
print(post(root + "orders/", order))
print(get(root + "spending/"))
print(post(root + "spending/acknowledge/", {"order_ids": [receipt["id"]]}))
```

새 DB라면 노트 3권과 펜 2자루의 합계는 **16,800원**이다. 첫 요청은 201, 두 번째는 200이며 주문 ID가 같다. 노트 재고는 8개에서 5개로, 펜 재고는 12개에서 10개로 줄어든다. `seed`는 등록된 계정에 `demo` 조직의 구매 자격을 처음 부여한다. 다시 실행해도 기존 상품의 가격·재고와 이미 설정한 회원 상태·권한을 덮어쓰지 않는다.

### 브라우저 주문과 다시 보내기

`cargo run --features html -- run`으로 실행하고 구매자로 로그인해 `/organizations/{org}/orders/new/`를 연다. 요청 번호는 새 주문마다 다르게 정한다. 상품 ID와 수량을 한 행에 입력한다. 예를 들어 첫 줄과 셋째 줄에 같은 상품을 2개와 1개로 넣고 가운데 줄을 비우면 수량 3개로 주문한다. 수량만 빠뜨리거나 합계가 정수 범위를 넘으면 해당 줄을 고쳐 다시 보낼 수 있다. 처음 보여 주는 세 줄은 제출 가능한 항목 수의 상한이 아니다.

성공하면 구매자 전용 영수증 `/organizations/{org}/orders/{id}/`로 이동한다. 같은 번호와 같은 품목·수량을 JSON으로 다시 보내도 원래 영수증을 받는다. 상품 순서는 관계없다. 다른 주문 내용이나 첨부 파일로 번호를 재사용하면 409다. [재고·영수증·감사 검사](tests/commerce/checkout/browser.rs)

## 단가 조정 미리 보기

`cargo run -- preview-price buyer 1 1 1.000000000001`은 첫 번째 조직과 첫 번째 상품을 예로 든다. 실제 `seed` 결과의 두 ID를 사용한다. 이 명령은 지정한 계정의 현재 조직 회원 자격을 확인한다. [단가 조회](src/catalog.rs)는 허용되는 상품의 통화와 최소 화폐 단위 가격만 가져와 `WideDecimal<38, 12>` 배수를 곱한다. 4,800원 노트의 예측값은 `"4800.000000004800"`이다. 실제 판매 금액·재고·주문 이력을 변경하지 않는다. 결제에 적용할 반올림 규칙은 미리 보기와 별도로 정한다.

## API와 권한

[경로 등록](src/routes.rs)과 [주문 폼](src/routes/checkout.rs)에서 [OpenAPI 문서](http://127.0.0.1:8000/openapi.json)를 만든다. 아래 표는 `/api/organizations/{org}/` 뒤에 붙는 주소다. 변경 요청에는 같은 세션의 쿠키, 등록한 `Origin`과 현재 `X-CSRF-Token`을 보낸다. 로그인하면 CSRF 값도 바뀐다.

| 요청 | 결과 |
| --- | --- |
| `GET products/?page=1`, `GET products/{id}/` | 상품 코드·이름·가격·재고, 선택 분류와 태그 목록 |
| `POST orders/` | 위의 주문 JSON을 제출하고 영수증을 받는다. |
| 선택 `POST order-requests/` | 같은 주문을 신청하고 승인 진행 상태를 확인할 접수증을 받는다. |
| 선택 `GET order-requests/{id}/` | 구매자가 본인 주문의 승인 여부를 확인한다. |
| `POST orders/with-image/` | `multipart/form-data`로 같은 JSON을 문자열 필드 `data`에, 정적 JPEG 또는 PNG 한 장을 `file`에 보낸다. |
| `GET orders/?page=1`, `GET orders/{id}/` | 본인의 주문 목록과 상세 영수증 |
| `GET orders/{id}/image/`, `GET orders/{id}/thumb/` | 본인 주문의 화면용 이미지와 축소본 |
| `GET spending/?page=1` | 본인 주문의 통화별 총액과 금액 순위, 수량, 현재 상품과 확인 표시 |
| `POST spending/acknowledge/` | 선택한 본인 지출에 확인 표시를 남기고 이번에 바뀐 주문 수를 돌려준다. |
| `GET approvals/?page=1` | 승인 대기 건수와 주문별 금액 요약 |
| `GET approvals/top-buyers/` | 해당 조직의 승인 담당자에게 통화별 승인 금액 상위 구매자 10명까지 반환한다. |
| `GET approvals/monthly-sales/?month=2024-03&time_zone=America%2FNew_York` | 승인 담당자가 지정한 현지 월의 통화별 주문 수와 승인 금액, 조직 전체에서 승인 시각을 모르는 건수를 조회한다. |
| `GET orders/{id}/approval/` | 주문 합계·통화, 승인 여부와 현재 사용자의 승인 가능 여부 |
| `POST orders/{id}/approval/` | 앞서 본 `{"approval_version":"…"}`을 보내 주문 합계를 한 번 승인한다. |

활성 회원만 해당 조직의 상품을 읽을 수 있다. 주문 생성과 재전송에는 `can_order`가 필요하다. 구매 권한만 회수된 회원은 기존 영수증을 계속 읽을 수 있다. 다른 조직의 상품이나 다른 회원의 주문·이미지는 404다. 조직은 경로에서 선택하고 구매자는 인증한 계정으로 정한다. 요청에 구매자·가격·합계를 지정할 수 없다.

[회원 확인](src/catalog.rs)은 `cmd.membership(org, Membership::USER, Membership::ACTIVE)`로 현재 계정의 가입 행을 읽는다. GET은 `ctx.snapshot()`을 사용해 자격과 목록·관계·첨부 정보를 한 시점에서 확인한다. 쓰기는 가입 행을 잠근다. 그 잠금을 기다리던 주문은 먼저 커밋된 회원 자격 회수가 반영되면 404로 종료한다. 다른 조직의 자격은 별도로 확인한다. [두 조직의 권한·대기 중 주문 검사](tests/commerce/membership.rs)

목록은 페이지마다 20건과 다음 페이지 유무를 반환한다. [카탈로그](src/catalog.rs)의 목록과 상세는 [같은 관계 조회](../../docs/MODELS.md#한-페이지에-관계를-연결하기)를 쓴다. 상품과 선택 분류를 한 번에 읽은 다음 그 페이지의 상품 키로 중간 모델을 거쳐 태그를 묶어 읽는다. 분류가 없으면 `null`, 태그가 없으면 `[]`를 반환한다. 같은 조직 안에서 상품 코드는 고유해야 한다. 분류·태그·주문 항목의 조직 일치는 복합 외래키로도 검사한다. 색인에 쓰는 상품 코드·분류명·태그명·조직 슬러그에는 이 예제에서 128자 상한을 두었다. 전체 값을 복합 색인에 넣을 수 있도록 [모델 선언](src/models.rs)에서 조정한다.

[주문 경로](src/routes/checkout.rs)는 일반 주문을 `retry_atomic`으로 실행한다. 첨부 주문은 미리 준비한 이미지를 한 번만 쓸 수 있어 `cmd.run`으로 실행한다. 두 경로가 호출하는 [`reserve`](src/orders.rs)는 트랜잭션을 인자로 받지 않는다. 매번 `Command::with`로 구매 권한을 확인하고, `Product::for_update().get(&keys)`로 잠근 재고와 가격을 다시 검증한다. 재고·주문·항목·이미지 연결·감사·알림은 한 번에 확정한다.

[주문 모델](src/models.rs)에 `has_many(lines = Line::PURCHASE)`로 주문 항목을 연결한다. [주문 목록](src/orders.rs)은 구매자 본인의 주문을 ID가 큰 순서대로 읽는다.

```rust
let orders = Purchase::owned_by(member.user)
    .order_by(|p| p.id)
    .prefetch(|p| p.lines);
```

회원 자격을 확인한 명령 안에서 `orders.page((page, PAGE_SIZE))`로 주문 페이지를 정한 뒤 그 페이지의 항목만 묶어 읽는다. 빈 페이지에서는 항목을 조회하지 않는다. 목록과 상세, 재전송은 모두 주문 당시 단가와 수량으로 총액을 다시 계산하고 상품 ID 순으로 항목을 표시한다. 항목이 없거나 저장된 총액과 다르면 [해당 페이지 전체를 거부한다](tests/commerce/concurrency.rs).

[상품과 태그](src/models.rs)는 `many_to_many` 선언에서 `Product::TAGS`와 조직별 중간 모델을 자동 생성한다. [이전 설치](tests/commerce/upgrade.rs)의 `shop_product_tag` 테이블과 두 참조, 조직별 고유 제약·색인을 유지한다. 샘플 데이터는 `Product::TAGS.edit(&mut cmd, product.id)?.add(&tags)`로 연결하고, 상품 카드는 `#[from_query(many = Tag, through = Product::TAGS)]`로 태그를 묶어 읽는다. 같은 조직에서 직접 변경할 수 있는 연결만 이 방법으로 편집한다. [다대다 편집 조건](../../docs/MODELS.md#같은-다대다-관계-읽고-변경하기)

[상품 상세](src/catalog.rs)는 확인한 명령의 범위에서 `cmd.run(Product::select::<ProductView>().get(id))`로 읽는다. 목록도 같은 `ProductView`에 정렬과 페이지를 적용한다. `FromQuery`가 분류 한 건과 태그 묶음을 선언하고, 가격과 재고는 십진 문자열로 반환한다. [주문](src/orders.rs)은 `#[queryset(Purchase)]`로 구매자 조건을 한 번 정의한다. `Purchase::owned_by(member.user).filter(...)`로 요청 키 조건을 더한다. [지출 확인](src/spending.rs)은 `PurchaseQueries`를 가져와 구매자와 요청한 주문 ID를 제한한 뒤 `.unacknowledged()`로 확인 전 주문만 갱신한다. 조직과 회원 자격은 먼저 확인한다.

## 개인 지출 보고서

기존 Shop DB는 서버를 새 버전으로 띄우기 전에 위의 `migrations make`, `migrations plan`, `migrations apply`로 `Purchase.buyer_acknowledged`를 추가한다. 기본값 없이 NULL을 허용하는 열이라 기존 주문을 일괄 수정할 필요가 없다. 기존 주문과 새 주문 모두 확인 전에는 API에 `acknowledged: false`로 표시한다. 표시를 사용해도 구매 당시의 영수증, 승인 상태, 재고와 주문 생성·승인 감사는 그대로 남는다.

[지출 보고서 경로](src/routes.rs)는 `ctx.read_with`에서 받은 명령을 [보고서 함수](src/spending.rs)에 넘긴다. 회원 자격, 주문 합계와 순위, 상품 정보가 같은 스냅샷을 사용한다. `totals`는 페이지와 무관하게 해당 조직의 본인 주문 전체를 통화별로 집계한다. `items`는 통화 코드 순으로 묶고 각 통화 안에서 금액이 큰 주문부터 정렬한 뒤 전체에서 한 페이지에 20건씩 보여 준다. 같은 금액은 같은 순위이고 주문 ID 순서로 표시한다. 예를 들어 20, 20, 10달러라면 순위는 1, 1, 3이다. 주문 금액을 먼저 집계하므로 여러 상품이 든 주문도 한 번만 더한다. 금액이나 수량의 합이 64비트 정수 범위를 넘으면 [집계 규칙](../../docs/MODELS.md#그룹-집계)에 따라 조회가 실패한다.

각 주문의 `units`는 주문 당시 수량의 합이다. `products`는 다시 구매할 때 쓸 현재 상품 ID와 이름이다. 상품명이 바뀌면 보고서의 이름은 바뀌고 영수증에는 당시 이름이 유지된다. 첫 예제라면 16,800원, 5개, 상품 2종이다. 페이지에 나온 주문의 항목 수량과 현재 상품을 한 번에 읽는다. 항목마다 상품을 표시해야 하므로 이미 받은 수량을 주문별로 더하면서 정수 범위를 확인한다. 별도의 수량 합계 쿼리는 실행하지 않는다.

개인 확인은 조회와 별개다. 한 페이지에서 선택한 주문을 한 번에 처리하도록 `{"order_ids":["1","2"]}`처럼 주문 ID를 1~20개 보낸다. ID가 잘못됐거나 목록이 비었거나 20개를 넘으면 422다. 현재 회원 자격을 잠금으로 다시 확인한 뒤 해당 조직·구매자·미확인 조건으로 한 번 갱신한다. 다른 사람이나 다른 조직의 주문, 없는 ID, 이미 확인한 주문은 건너뛴다. 같은 ID를 두 번 보내도 한 번만 집계한다. 첫 응답이 `{"updated":"2"}`였다면 동일 요청을 다시 보냈을 때 `{"updated":"0"}`이다. 개인 표시에는 주문 승인 권한이 필요 없으며 별도의 승인 감사나 알림을 만들지 않는다.

## 조직별 주문 승인

기존 DB는 위의 마이그레이션 명령으로 `Membership.approval_role`과 `Purchase.approved_by`를 추가한다. 기존 회원에게 새 권한이 생기지 않는다. `viewer`와 `approver`만 해당 조직의 [승인 대기 목록과 금액](src/approval.rs)을 읽고, `approver`만 다른 사람이 만든 주문을 승인할 수 있다. 구매자 정보·항목·첨부는 검토용 응답에 포함하지 않는다.

`GET /api/organizations/{org}/approvals/top-buyers/`는 현재 조직에서 활성 상태인 `approver`만 조회한다. 로그인하지 않으면 401이고 일반 구매자·`viewer`·자격을 잃은 회원에게는 404다. 같은 사용자가 다른 조직에서 맡은 역할은 영향을 주지 않는다. [승인 보고서](src/approval.rs)는 회원 확인과 집계를 한 읽기 스냅샷에서 실행한다. 응답에는 구매자 ID와 승인된 주문의 통화·건수·합계만 포함한다.

```json
{"items":[{"currency":"KRW","buyer_id":"17","orders":"2","total_minor":"9600"}]}
```

[승인 보고서](src/approval.rs)의 `group_by(|p| (p.currency, p.buyer)).annotate(|p| (p.id.count(), total))`은 [그룹 집계](../../docs/MODELS.md#조건부-집계와-상위-그룹) 한 번으로 승인된 주문만 통화와 구매자별로 합산한다. 주문 항목 수나 같은 금액의 다른 주문 때문에 합계가 바뀌지 않도록 주문 자체를 각각 한 번씩 센다. 통화 오름차순, 통화 안에서는 합계 내림차순이고 동점이면 구매자 ID가 작은 쪽이 먼저다. 공동 10위도 DB에서 10명까지만 선택한다. [여러 통화와 조직을 함께 쓰는 검사](tests/commerce/approval/top_buyers.rs)는 11명씩 비교하고 대기 중인 주문과 다른 조직 주문이 제외되는지 확인한다.

### 승인 화면

화면도 사용하려면 주문을 만든 뒤 `examples/shop`에서 서버를 `cargo run --features html -- run`으로 다시 실행한다. 브라우저에서 `/auth/signup/`으로 구매자와 다른 개발 계정 `reviewer`를 만들고 별도 터미널에서 `cargo run --features html -- seed-approver reviewer`를 실행한다. 이 로컬 명령은 `demo` 조직의 새 회원만 추가한다. 기존 회원의 권한을 바꾸거나 자격을 되살리지 않는다. `/auth/login/`에서 로그인한 뒤 출력된 `organization_id`를 넣어 `/organizations/{org}/approvals/`를 연다.

[화면과 API](src/routes/approvals.rs)는 같은 제출 검증과 승인 명령을 쓴다. `approval_version`은 조직·주문·통화·합계·승인 상태를 비교하는 값이다. 쓰기 시 현재 회원과 주문을 잠가 권한과 값을 다시 확인한다. 자격을 회수하면 404, 조회자나 본인 주문의 승인은 403, 이전 화면이나 중복 승인은 409다. 응답이 유실되면 승인 상태를 다시 조회한다. 주문 생성 감사는 1회차이고 승인 감사는 2회차다. 조직과 담당자가 기록되고 알림 대기까지 함께 커밋된다.

### 승인 시각 기준 월별 매출

기존 Shop은 서버를 새 버전으로 시작하기 전에 위의 `migrations make`, `migrations plan`, `migrations apply`로 주문에 선택 열 `approved_at`을 추가한다. [이전 검사](tests/commerce/upgrade.rs)처럼 과거에 이미 승인한 주문은 승인자와 금액을 유지하고 시각은 NULL로 둔다. 새 [주문 승인](src/approval.rs)은 승인 담당자와 서버의 UTC 시각을 한 번에 기록하고 감사·알림과 함께 커밋한다. 승인 요청을 다시 보내도 원래 시각은 바뀌지 않는다.

활성 `approver`로 로그인한 뒤 조직 ID를 넣어 다음 주소를 연다. `month`는 연도와 두 자리 월, `time_zone`은 IANA 시간대 이름이다. 두 값 모두 필수다. 누락·중복·잘못된 월·알 수 없는 시간대에는 400을 반환한다. 조회자와 자격을 잃은 회원은 다른 조직의 승인 권한이 있어도 이 조직의 결과를 볼 수 없다.

```http
GET /api/organizations/{org}/approvals/monthly-sales/?month=2024-03&time_zone=America%2FNew_York
```

```json
{
  "month": "2024-03",
  "time_zone": "America/New_York",
  "undated_orders": "1",
  "items": [
    {"currency": "KRW", "orders": "2", "total_minor": "50"},
    {"currency": "USD", "orders": "1", "total_minor": "9007199254740993"}
  ]
}
```

[뉴욕의 2024년 3월](tests/commerce/approval/monthly_sales.rs)은 UTC로 3월 1일 05시부터 4월 1일 04시 직전까지다. 일광절약시간이 시작되므로 두 경계의 오프셋이 다르다. `in_local_month`가 두 경계를 각각 계산해 승인 시각을 마이크로초 단위로 비교한다. DB에서 주문 하나를 한 번씩 세고 통화별 최소 단위로 합산한다. 해당 월에 승인한 주문이 없으면 `items`는 빈 배열이다. `undated_orders`는 같은 조직의 전체 기간 중 승인 시각이 없는 승인 건수다. 이 주문은 어느 달의 합계에도 넣지 않으며 승인 대기 주문은 두 결과 모두에서 제외한다.

## 구매자가 승인 진행 상태만 확인하기

기본 Shop에는 두 경로가 없다. 기존 앱 등록을 `shop_app::with_order_requests()`로 바꾸거나 `examples/shop`에서 기존 Shop 서버 대신 `cargo run --locked --example order_requests -- run`을 실행한다. 기본 Shop과 같은 프로젝트 디렉터리와 DB를 사용한다. 별도 마이그레이션은 필요 없다.

[React 주문 화면](../react/README.md#주문-승인-상태-확인하기)의 `tracking=1` 설정과 [선택형 TypeScript 클라이언트](../react/orderRequests.generated.d.ts)를 이 서버에 연결할 수 있다. 기본 주문 화면과 `shop` 클라이언트의 영수증 계약은 유지된다.

`POST /api/organizations/{org}/order-requests/`에 기존 주문과 같은 `idempotency_key`와 `lines`를 보낸다. 새 신청은 기존 주문 명령이 재고를 차감하고 승인 대기 주문을 커밋한 뒤 `202`와 접수증을 돌려준다. 이미지를 받지 않는다.

```json
{"id":"17","status_url":"/api/organizations/3/order-requests/17/"}
```

구매자는 같은 세션에서 `status_url`에 GET을 보내 `{"id":"17","approved":false}`를 확인한다. 담당자가 승인하면 `approved`가 `true`로 바뀐다. 주문 소유자와 현재 조직 소속을 매번 확인한다. 다른 구매자에게는 404를 돌려준다.

같은 사용자가 진행 상태를 다시 확인할 때 응답의 `ETag`를 `If-None-Match`에 넣을 수 있다. 그대로라면 본문 없이 304를 받고, 승인 후에는 새 태그와 200을 받는다. 다른 직원이 같은 태그를 알아도 구매자의 상태를 확인할 수 없다. [조건부 조회](../../docs/WEB.md#변경되지-않은-json-응답-확인하기)

같은 사용자가 같은 조직에서 같은 키로 같은 주문을 다시 보내면 200과 기존 접수증을 받는다. 200은 재전송 결과다. 실제 승인 상태는 조회 경로에서 확인한다. 같은 키에 다른 장바구니를 보내면 409다. [기존 주문 경로와 키를 공유](src/routes/checkout.rs)하므로 경로를 바꿔도 재고를 두 번 차감하지 않는다. 전체 영수증을 주는 `/orders/` 경로는 최초 201, 재전송 200을 유지한다.

## 주문 입력과 OpenAPI

[주문 경로](src/routes/checkout.rs)는 `FormSet`으로 상품과 수량을 검사하고 `PlaceOrder`로 변환한다. 응답은 `dto::response::<Receipt>`로 선언한다. 일반 JSON과 첨부 요청의 `data` 부분, 브라우저에서 모두 같은 주문 규칙을 사용한다. [주문 명령](src/orders.rs)과 [지출 보고서](src/spending.rs)의 `Key<Product>`, `Vec<Key<Purchase>>`가 ID의 전송 형식을 제공한다. 주문 수량에는 `Input::positive_i64`와 응답용 `dto::PositiveI64`를 쓰고, 음수가 될 수 없는 금액은 `dto::NonNegativeInteger`로 문자열 형식을 설명한다. 양수인 순위와 건수에는 `dto::PositiveInteger`를 사용한다.

수량이 두 번째 항목에서 잘못되면 두 요청 형식 모두 422와 `["lines", "1", "quantity"]` 경로를 돌려준다. 주문 명령을 직접 호출해도 `Line::QUANTITY.parse_integer`가 저장 모델의 정수 범위와 최솟값을 적용한다. 같은 상품의 합산, 재고와 통화, 주문 재전송은 Shop이 검사한다. [주문 입력과 영수증 검사](tests/commerce/checkout.rs)

[승인 폼](src/routes/approvals.rs)은 API와 HTML에서 같은 입력 규칙을 사용한다. 현재 응답은 64자리 버전 값을 제공한다. 빈 값이거나 64자보다 긴 입력은 폼에서 거부한다. 허용 길이의 이전 버전 값은 권한과 현재 주문을 확인한 뒤 409 `stale_version`으로 응답한다.

## 금액, 재전송과 실패 처리

- ID·수량·재고·금액은 JSON의 십진 문자열이다. 수량은 앞에 0이 없는 양의 정수다. 서버는 금액을 통화의 최소 단위로 저장한다. 예제의 `KRW`는 원 단위다. 통화는 대문자 세 글자이고 한 주문은 한 통화만 사용한다. 환율 변환은 하지 않는다.
- 주문 항목에는 상품 코드·이름·통화·단가·수량을 저장한다. 영수증은 이 값으로 항목별 금액과 전체 합계를 재계산한다. 카탈로그가 바뀌어도 과거 주문은 같은 가격을 보여 준다. 재고 부족, 통화 불일치와 64비트 정수 범위를 넘는 계산은 각각 409 `insufficient_stock`, `currency_mismatch`, `amount_overflow`다.
- `idempotency_key`는 주문 의도 하나당 새로 만든다. 같은 조직과 구매자 안에서 주문이 남아 있는 동안 유효하다. 서버는 같은 상품의 수량을 합치고 상품 ID 순서로 정렬한 뒤 첨부 원본의 SHA-256을 포함해 요청을 비교한다. 상품 순서가 달라도 같은 입력이면 기존 영수증을 반환한다. 수량이나 첨부 유무·바이트가 달라지면 409 `idempotency_conflict`다. 응답 유실이나 `commit_unknown` 뒤에는 같은 키와 같은 본문·파일을 다시 사용한다.
- 주문 명령은 회원 자격을 잠그고 상품을 ID 순서로 잠근다. 재고 차감, 주문·항목, 필수 감사 한 건, 로컬 알림 대기 기록, 첨부 연결을 한 트랜잭션에 저장한다. 도중에 실패하면 앞선 항목의 재고도 복구된다. 이미지는 권한을 먼저 확인한 뒤 트랜잭션 밖에서 변환하고 연결할 때 다시 권한을 검사한다. 원본 파일은 기본 8 MiB까지 허용하며 [변환과 실패 정리](../../docs/FILES.md) 규칙을 따른다.
- 알림은 커밋 후 서버가 로컬에서 처리한다. 관리 명령 `cargo run -- jobs`로 준비된 알림을 처리하고 `cargo run -- cleanup`으로 미연결 파일 정리를 재시도할 수 있다.

일반 JSON 주문은 DB가 교착 상태나 직렬화 실패를 보고하고 전체 롤백을 확인한 경우에만 최대 두 번 더 실행한다. 매번 같은 요청의 인증과 회원 권한을 다시 검사하고 상품을 잠근 뒤 재고와 가격을 다시 읽는다. 재고 부족, 요청 키 충돌, 커밋 결과 불명에는 자동 재시도하지 않는다. 첨부 주문은 임시 파일을 한 번만 소비하므로 재전송 시 같은 키와 파일을 사용한다.

데모 데이터 설치는 조직과 그 안의 회원·분류·상품별 고유 키에 `get_or_create`를 사용한다. 재실행해도 기존 재고, 가격과 권한은 유지된다.

## 배송사 알림과 재전송

[배송 예제](src/delivery.rs)는 한 조직의 모의 배송사 `demo-carrier`를 연결한다. `GET /api/organizations/{org}/orders/{id}/deliveries/`에서 구매자 본인이 알림을 읽는다. 표시는 작업자가 게시한 최신 순이다. 늦게 도착한 알림도 그대로 남으므로 현재 배송 상태를 계산하는 기능으로 사용하지 않는다.

이벤트 하나당 구매자 알림은 최대 한 건이다. `DeliveryNotice.event`의 `OneToOne<DeliveryEvent>`가 기존 조직·이벤트 고유 제약을 사용한다. [처리 전후 검사](tests/commerce/delivery.rs)에서 `DeliveryEvent::with(|e| e.notice)`로 이벤트를 읽으면 작업 대기 중에는 `None`, 게시 후에는 해당 알림 한 건을 받는다. 재전송해도 알림과 감사 기록이 늘지 않는다.

1. 기존 앱이면 서버와 작업자 모두 같은 소스로 `migrations make`, `migrations plan`, `migrations apply`를 진행한다. 배송 이벤트·구매자 알림 테이블과 DB 작업 큐를 추가한다. 수신을 끈 프로세스도 같은 모델·작업을 사용한다.
2. 개발용 `demo` 조직에 구매·승인 역할이 없는 전용 운영 계정을 준비한다. 이 계정에는 직원 자격과 `shop.delivery` 권한이 필요하다. 다른 업무와 공유하지 않는 시험 DB에서만 `manage staff carrier --group carriers --grant shop.delivery`를 사용할 수 있다. 이 명령은 `carriers` 그룹 전체에 권한을 준다. 실제 앱은 필요한 사용자만 속한 별도 그룹을 지정한다. `seed-carrier carrier`로 기존 조직에 가입시키고 출력한 조직과 운영자 ID를 확인한다. 기존 역할을 부여하거나 되살리지 않는다.
3. 수신 서버에만 `SHOP_CARRIER_ORG`, `SHOP_CARRIER_USER`와 개발용 32바이트 키의 64자리 16진 문자열 `SHOP_CARRIER_KEY`를 설정한다. 세 값이 모두 없으면 수신 경로를 등록하지 않으며 일부만 설정하면 시작이 실패한다. 이 값은 브라우저·저장소·터미널 출력에 남기지 않는다.
4. `POST /hooks/carrier/`에 `Content-Type: application/json`, `X-Shop-Timestamp`(Unix 초), `X-Shop-Signature`를 보낸다. 본문은 `{"event_id":"parcel-458","order_id":"7","status":"shipped"}`처럼 작성한다. `status`는 `shipped` 또는 `delivered`다. 서명 대상은 `v1.demo-carrier.{조직 ID}.{시각}.`의 ASCII 바이트에 전송할 원문 바이트를 그대로 붙인 값이다. [RustCrypto HMAC](https://docs.rs/hmac/0.13.0/hmac/)으로 HMAC-SHA256을 검증한다. 서명은 16진수다. 이 예제의 시각 허용 오차는 300초다. 재시도할 때는 같은 이벤트 ID를 유지하고 새 시각과 원문으로 다시 서명한다.
5. 짧은 상태 알림을 받는 앱이므로 본문은 8,192바이트, 읽기는 4초, 처리 명령은 5초로 정했다. `X-App-Carrier-Ms`에는 [미들웨어](../../docs/WEB.md#앱-미들웨어와-경로별-예산)가 측정한 응답 준비 시간을 넣는다. 204는 이벤트와 후속 작업이 DB에 있음을 뜻한다. 같은 ID에 다른 주문이나 상태를 보내면 409다.
6. `tasks run`으로 준비된 작업을 처리한다. 회원이나 권한이 회수되면 중단한다. 다시 보낸 알림은 기존 접수만 확인한다. 원인을 해결한 뒤 `tasks list`와 `tasks history <id>`로 확인하고 `tasks replay <id> <generation>`을 선택한다. 이 작업은 로컬 DB에서 이벤트당 한 번만 게시한다. [외부 전달 결과를 알 수 없는 경우](../../docs/TASKS.md#운영자-복구)는 별도 절차를 따른다.

[통합 검사](tests/commerce/delivery.rs)는 서명과 원문, 시각, 동시 중복, 저장 후 재시작과 권한 회수·회복을 실제로 확인한다. 특정 배송사의 상용 프로토콜과 호환된다고 가정하지 않는다.

## 검사

[동시 주문 검사](tests/commerce/concurrency.rs)는 구매자 두 명이 각각 두 세션에서 마지막 한 개를 주문한다. 네 HTTP 요청 중 새 주문 한 건과 동일한 영수증 한 건이 성공한다. 다른 구매자의 두 요청은 재고 부족으로 끝난다. 재고와 주문 항목, 감사와 알림도 DB에서 대조한다.

저장소 루트에서 `cargo test -p shop --test commerce`는 격리된 SQLite 파일을 사용한다. 서버 DB까지 확인할 때는 준비한 엔진을 골라 `./db verify sqlite pg mysql --shop`으로 [같은 사용자 흐름](tests/commerce/main.rs)을 실행한다. 각 실행은 별도 임시 DB를 사용한다. 시나리오에는 조직 간 참조 거부, 같은 키의 동시 재전송, 마지막 재고 경쟁, 거래 롤백과 재시작 후 영수증·첨부 조회가 포함된다.

`cargo test -p shop --features html --test commerce`는 [두 조직의 승인 검사](tests/commerce/approval.rs)에 브라우저 폼을 포함한다. 한 조직에서 권한 회수 중 대기한 변경과 이전 폼이 거부된 후에도 다른 조직의 조회는 유지된다.

### 기존 주문과 상품에 중간 모델 연결하기

[기존 주문 전환 검사](tests/commerce/upgrade.rs)에서는 이미 저장한 주문과 상품 사이에 [주문 항목](src/models.rs) `shop.Line`을 추가한다. 중간 모델도 일반 모델과 같은 이력에 기록한다.

1. `Purchase`와 `Product`를 가리키는 모델을 등록하고 `migrations make`로 테이블을 만든다. 조직과 두 참조를 묶은 고유 키가 중복 연결을 막는다. 기존 주문의 상품과 주문 당시의 이름·단가는 앱이 확인해서 연결 행에 저장한다.
2. 기존 연결에 `index(organization, product)`를 추가한다. 인덱스 변경은 별도 이력으로 적용한다.
3. 예전 주문은 상품당 한 개씩만 살 수 있었다고 가정한다. 이 규칙이 확인된 이전 스키마에서만 [`Upgrade::fill_integer::<Quantified>("quantity", 1)`](tests/commerce/upgrade.rs)로 기존 수량을 채운다. 이후의 새 주문은 수량을 직접 지정한다. 기존 수량을 알 수 없는 앱은 원본 주문을 대조한 뒤 전환한다.

4. 단가와 수량이 모두 있는 테이블에 `subtotal_minor`를 저장 계산 열로 추가한다. 과거 수량이 1인 450원짜리 항목은 450원으로 유지되고 새 주문은 주문 당시 가격으로 계산된다.

이전 후에도 연결 행 ID, 조직, 주문·상품 참조와 중복 방지가 유지되는지 확인한다. 주문 당시 상품은 ‘Blue pen’ 450원이고 현재 카탈로그 상품은 ‘PEN’ 600원이다. 구매자가 보는 영수증은 주문 당시 이름과 금액을 사용하고, 지출 보고서는 당시 수량과 현재 상품 이름을 사용한다. 일반 Shop 설치는 이미 수량이 있는 현재 정의를 사용한다.

[지출 보고서 검사](tests/commerce/spending.rs)는 두 구매자와 두 조직의 노출 범위, 통화별 순위와 일괄 확인을 다룬다. 비용까지 비교하려면 `./db verify sqlite pg mysql --shop --workload`로 같은 검사 바이너리를 사용한다. [비교 코드](tests/commerce/workload/spending.rs)는 주문 20건과 주문 항목 210건을 고정하고 주문별로 수량과 상품을 읽는 검사 전용 경로와 실제 보고서 경로를 번갈아 호출한다. 같은 계정에서 응답 전체가 같은지 매번 확인한다. 경로마다 첫 회를 제외한 9회에 대해 Nuages가 보낸 문장 수, 결과를 요청한 횟수, 반환 행 수, 응답 본문 바이트, SQLx 이벤트와 요청 시간의 중앙값을 출력한다. 목록과 보고서의 반복 조회는 같은 초에 보내는지에 따라 달라지는 세션 갱신 UPDATE를 구분하기 위해 `fetches_median`으로 비교한다. 측정 후 주문 한 건을 추가해 동점이 두 페이지에 걸쳐도 순위와 전체 주문 구성이 유지되는지 확인한다.

### 상품 일괄 저장의 충돌 비용

기존 `./db verify sqlite pg mysql --workload`에 [상품 일괄 저장 측정](tests/commerce/workload/bulk.rs)이 포함된다. [격리 DB 준비](../../docs/LOCAL_DEVELOPMENT.md)를 마친 뒤 필요한 엔진만 선택한다. 일반 PR에서는 부하 측정을 실행하지 않는다.

- 같은 조직의 상품 20건을 기준으로 `insert_many_on_conflict`에 20행씩 전달한다. 조직과 상품 코드를 묶은 고유 키에서 기존 상품이 0·1·10·20건인 경우를 나눈다. 각 조건에서 `OnConflict::Ignore`와 `Update` 순서를 번갈아 바꾸고 입력 순서를 회전한다.
- `shop` 출력의 `bulk_ignore`와 `bulk_update`는 조건마다 첫 회를 제외한 9회 결과다. 저장 직후 ID와 필드 값을 읽어 신규·갱신·무시 건수와 API 반환값을 대조하고 매번 트랜잭션을 롤백한다. 카탈로그가 원래 상태인지 마지막에 다시 확인한다.
- [문장 통계](../../crates/nuages/src/data/measurement.rs)는 일괄 저장 호출 중 드라이버에 넘긴 문장 시도의 최솟값·중앙값·최댓값과 결과 요청·반환 행·영향 행의 중앙값을 제공한다. 저장점 제어문은 문장 수에서 제외한다. 시간은 저장점 처리를 포함한 호출의 중앙값이고 입력 준비·결과 검증·바깥 트랜잭션 롤백은 제외한다. 영향 행 수와 최종 저장 결과는 구분한다.
- `bulk_rollback`은 측정용 테이블에 별도 공급사 코드 고유 제약을 둔다. 뒤쪽 행이 이 제약을 위반하면 두 모드 모두 `Duplicate`를 반환해야 한다. 앞서 처리한 삽입과 갱신이 남지 않았는지 확인하고 같은 트랜잭션에서 추가한 정상 행까지 커밋한 뒤 다시 읽는다. 이 검사는 모드별 한 번씩 실행한다.

측정 결과의 `binds_median`은 호출 하나가 보낸 전체 매개변수 수의 중앙값이다. `largest_statement_binds`는 관측한 한 문장의 최댓값이다. MySQL에서 누락된 상품과 기존 상품을 나눠 쓰는 경우 문장 수가 감소해도 한 문장의 크기는 커질 수 있다. [충돌률별 결과와 예외 경로](../../docs/ORM_PERFORMANCE.md#mysql의-충돌-비용)
