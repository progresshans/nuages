# Shop · 조직별 상품과 주문

Shop은 Nuages의 [모델](src/models.rs), [상품 조회](src/catalog.rs), [주문 명령](src/orders.rs)을 연결한 JSON API 예제다. 같은 상품 코드를 여러 조직에서 사용하고, 주문 시점의 가격·수량·통화를 확인하며, 응답을 받지 못해 재전송한 주문도 한 번만 처리한다. 결제 승인이나 실제 배송은 다루지 않는다.

[상태 확인](../../docs/OPERATIONS.md#상태-확인과-경보)을 위해 `GET /ops/live/`와 `GET /ops/ready/`도 등록한다. 앱 내부에서 DB 연결과 응답을 확인할 준비 상태 기한은 이 예제에서 2초다. 서버가 준비되면 두 경로 모두 본문 없이 204를 돌려준다.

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
print(post(root + "orders/", order))
print(post(root + "orders/", order))
```

새 DB라면 노트 3권과 펜 2자루의 합계는 **16,800원**이다. 첫 요청은 201, 두 번째는 200이며 주문 ID가 같다. 노트 재고는 8개에서 5개로, 펜 재고는 12개에서 10개로 줄어든다. `seed`는 등록된 계정에 `demo` 조직의 구매 자격을 처음 부여한다. 다시 실행해도 기존 상품의 가격·재고와 이미 설정한 회원 상태·권한을 덮어쓰지 않는다.

## API와 권한

[경로 등록](src/routes.rs)에서 [OpenAPI 문서](http://127.0.0.1:8000/openapi.json)를 만든다. 아래 표는 `/api/organizations/{org}/` 뒤에 붙는 주소다. 변경 요청에는 같은 세션의 쿠키, 등록한 `Origin`과 현재 `X-CSRF-Token`을 보낸다. 로그인하면 CSRF 값도 바뀐다.

| 요청 | 결과 |
| --- | --- |
| `GET products/?page=1`, `GET products/{id}/` | 상품 코드·이름·가격·재고, 선택 분류와 태그 목록 |
| `POST orders/` | 위의 주문 JSON을 제출하고 영수증을 받는다. |
| `POST orders/with-image/` | `multipart/form-data`로 같은 JSON을 문자열 필드 `data`에, 정적 JPEG 또는 PNG 한 장을 `file`에 보낸다. |
| `GET orders/?page=1`, `GET orders/{id}/` | 본인의 주문 목록과 상세 영수증 |
| `GET orders/{id}/image/`, `GET orders/{id}/thumb/` | 본인 주문의 화면용 이미지와 축소본 |

활성 회원만 해당 조직의 상품을 읽을 수 있다. 주문 생성과 재전송에는 `can_order`가 필요하다. 구매 권한만 회수된 회원은 기존 영수증을 계속 읽을 수 있다. 다른 조직의 상품이나 다른 회원의 주문·이미지는 404다. 조직은 경로에서 선택하고 구매자는 인증한 계정으로 정한다. 요청에 구매자·가격·합계를 지정할 수 없다.

[회원 확인](src/catalog.rs)은 `cmd.membership(org, Membership::USER, Membership::ACTIVE)`로 현재 계정의 가입 행을 읽는다. GET은 `ctx.snapshot()`을 사용해 자격과 목록·관계·첨부 정보를 한 시점에서 확인한다. 쓰기는 가입 행을 잠근다. 그 잠금을 기다리던 주문은 먼저 커밋된 회원 자격 회수가 반영되면 404로 종료한다. 다른 조직의 자격은 별도로 확인한다. [두 조직의 권한·대기 중 주문 검사](tests/commerce/membership.rs)

목록은 페이지마다 20건과 다음 페이지 유무를 반환한다. 상위 행을 먼저 조회한 뒤 해당 페이지의 키로 분류·태그 또는 주문 항목을 묶어 조회한다. 같은 조직 안에서 상품 코드는 고유해야 한다. 분류·태그·주문 항목의 조직 일치는 복합 외래키로도 검사한다. 색인에 쓰는 상품 코드·분류명·태그명·조직 슬러그에는 이 예제에서 128자 상한을 두었다. 전체 값을 복합 색인에 넣을 수 있도록 [모델 선언](src/models.rs)에서 조정한다.

## 금액, 재전송과 실패 처리

- ID·수량·재고·금액은 JSON의 십진 문자열이다. 수량은 앞에 0이 없는 양의 정수다. 서버는 금액을 통화의 최소 단위로 저장한다. 예제의 `KRW`는 원 단위다. 통화는 대문자 세 글자이고 한 주문은 한 통화만 사용한다. 환율 변환은 하지 않는다.
- 주문 항목에는 상품 코드·이름·통화·단가·수량을 저장한다. 영수증은 이 값으로 항목별 금액과 전체 합계를 재계산한다. 카탈로그가 바뀌어도 과거 주문은 같은 가격을 보여 준다. 재고 부족, 통화 불일치와 64비트 정수 범위를 넘는 계산은 각각 409 `insufficient_stock`, `currency_mismatch`, `amount_overflow`다.
- `idempotency_key`는 주문 의도 하나당 새로 만든다. 같은 조직과 구매자 안에서 주문이 남아 있는 동안 유효하다. 서버는 같은 상품의 수량을 합치고 상품 ID 순서로 정렬한 뒤 첨부 원본의 SHA-256을 포함해 요청을 비교한다. 상품 순서가 달라도 같은 입력이면 기존 영수증을 반환한다. 수량이나 첨부 유무·바이트가 달라지면 409 `idempotency_conflict`다. 응답 유실이나 `commit_unknown` 뒤에는 같은 키와 같은 본문·파일을 다시 사용한다.
- 주문 명령은 회원 자격을 잠그고 상품을 ID 순서로 잠근다. 재고 차감, 주문·항목, 필수 감사 한 건, 로컬 알림 대기 기록, 첨부 연결을 한 트랜잭션에 저장한다. 도중에 실패하면 앞선 항목의 재고도 복구된다. 이미지는 권한을 먼저 확인한 뒤 트랜잭션 밖에서 변환하고 연결할 때 다시 권한을 검사한다. 원본 파일은 기본 8 MiB까지 허용하며 [변환과 실패 정리](../../docs/FILES.md) 규칙을 따른다.
- 알림은 커밋 후 서버가 로컬에서 처리한다. 관리 명령 `cargo run -- jobs`로 준비된 알림을 처리하고 `cargo run -- cleanup`으로 미연결 파일 정리를 재시도할 수 있다.

## 검사

저장소 루트에서 `cargo test -p shop --test commerce`는 격리된 SQLite 파일을 사용한다. 서버 DB까지 확인할 때는 준비한 엔진을 골라 `./db verify sqlite pg mysql --shop`으로 [같은 사용자 흐름](tests/commerce/main.rs)을 실행한다. 각 실행은 별도 임시 DB를 사용한다. 시나리오에는 조직 간 참조 거부, 같은 키의 동시 재전송, 마지막 재고 경쟁, 거래 롤백과 재시작 후 영수증·첨부 조회가 포함된다.
