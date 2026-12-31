# Nuages의 선택형 브라우저 클라이언트

Board의 같은 계정과 글을 별도 화면에서 사용한다. [생성된 클라이언트](board.generated.js)로 세션 조회·로그인·로그아웃·게시글 목록·상세·부분 수정을 호출한다. 이 예제에서는 본인이 작성한 초안만 수정하며 게시된 글은 읽기 전용으로 보여 준다. 실제 권한과 버전은 서버가 검사한다.

[Supply 카탈로그](#supply-카탈로그)는 같은 생성기와 HTTP 호출기를 쓰는 공개 조회 화면이다. [Shop](#shop-주문과-재전송)은 조직별 상품과 주문을 다룬다. 세 화면은 같은 Vite 프로젝트를 쓰고 각각 해당 앱의 API 서버에 연결한다. [Agenda](#타입스크립트와-비회원-문의)는 React 없이 호출하는 예다.

## Board 실행

1. [Board](../board) 또는 `nuages new`로 만든 앱에 마이그레이션을 적용한다. 처음이라면 기본 HTML 앱에서 가입하고 초안 하나를 저장한다. React 화면에서는 기존 계정으로 로그인한다.
2. 기본 서버를 종료한 후 같은 앱 디렉터리에서 다음 명령으로 다시 시작한다. 개발용 프록시를 사용하는 동안 브라우저의 출처는 포트 5173이다.

   ```sh
   NUAGES_ORIGIN=http://127.0.0.1:5173 cargo run -- run
   ```

3. 다른 터미널에서 이 저장소의 `examples/react`로 이동한다. Node.js 24와 npm으로 실행한다.

   ```sh
   npm ci
   npm run dev
   ```

4. [React 게시판](http://127.0.0.1:5173/)을 연다. 브라우저에 남아 있는 세션이 있으면 목록이 바로 표시된다. Vite는 `/openapi.json`과 `/api/` 요청을 `http://127.0.0.1:8000`에 전달하고 브라우저가 보낸 Host와 Origin을 유지한다. 경로 접두사나 포트를 바꾸면 [프록시 설정](vite.config.js)과 서버의 허용 출처를 함께 확인한다.

기본 백엔드 포트가 이미 사용 중이면 서버 터미널에서 `NUAGES_BIND=127.0.0.1:18787 NUAGES_ORIGIN=http://127.0.0.1:5173 cargo run -- run`을, 클라이언트 터미널에서 `NUAGES_BACKEND=http://127.0.0.1:18787 npm run dev`를 사용한다. 로그인 정보가 전달되므로 개발용 프록시는 루프백 HTTP 또는 HTTPS 출처만 허용한다. 브라우저는 5173번 주소만 사용하고 Vite와 Board는 별도 프로세스로 실행한다.

## Supply 카탈로그

[Supply](../supply/README.md)에서 재고 담당자가 상품을 추가하면 로그인하지 않고 상품 목록을 볼 수 있다. 먼저 같은 디렉터리의 기존 Supply 서버를 종료한다. 저장소 루트에서 다음 명령으로 Vite 프록시의 출처를 설정한다.

```sh
SUPPLY="$PWD/target/debug/supply"
cd .local/supply
NUAGES_BIND=127.0.0.1:18789 NUAGES_ORIGIN=http://127.0.0.1:5173 "$SUPPLY" run
```

다른 터미널에서 `examples/react`로 이동한다. 기존 Board용 Vite 서버가 있다면 중지하고 의존성은 그대로 사용한다. 이 디렉터리가 처음이면 `npm ci`로 설치한 뒤 다음 명령을 실행한다.

```sh
NUAGES_BACKEND=http://127.0.0.1:18789 npm run dev
```

[Supply 화면](http://127.0.0.1:5173/supply.html)에서 버전을 선택한다. [React 코드](supply.jsx)는 [생성된 두 호출](supply.generated.js)을 [공통 호출기](wire.js)로 실행한다. v1 화면으로 되돌아가면 이전 검색어와 페이지를 초기화한다. 응답에서 빠진 필드는 쓰기 기본값으로 채우지 않는다. 재고 수량이나 발주 기준을 요청하는 메서드는 이 클라이언트에 포함되지 않는다.

| 작업 | 경로 | 조회 인자 | 표시 대상 |
| --- | --- | --- | --- |
| `names` | `/api/v1/catalog/` | `page`, `lang` | 상품 ID, 이름 |
| `catalog` | `/api/v2/catalog/` | `page`, `lang`, `q` | 상품 ID, 이름, 품번 |

[버전별 등록](../supply/src/inventory.rs)은 같은 모델에서 읽기 필드를 명시한다. v1에 검색어를 보내면 요청 전 인자 검사에서 실패한다. 명세의 `x-api-version`과 성공·오류 응답의 `API-Version`이 다르면 연결하지 않는다. 실제 응답의 헤더도 대조한다. 서비스가 `deprecated`를 선언하면 `x-deprecated-since`, `x-sunset` 날짜와 대응하는 HTTP 헤더가 모두 일치해야 한다. 지원 일정이 바뀌면 생성물을 검토해 갱신한다. 이 예제에서 어느 버전에도 종료일을 정하지 않았다.

## Shop 주문과 재전송

[Shop](../shop/README.md#로컬에서-주문-한-건-만들기)에서 구매자 등록과 `seed`를 마치고 서버를 중지한다. 개발할 때는 Shop 디렉터리에서 `NUAGES_ORIGIN=http://127.0.0.1:5173 cargo run --locked -- run`을 실행한다. 별도 터미널의 `examples/react`에서 `npm ci`와 `npm run dev`를 실행한다. 기본 백엔드는 `127.0.0.1:8000`이다. [Shop 화면](http://127.0.0.1:5173/shop.html?lang=ko)에서 조직 ID와 구매자 계정으로 로그인한다.

상품을 여러 번 담으면 행을 따로 수정할 수 있다. [수량과 금액](checkout.js)은 문자열과 `BigInt`로 처리한다. 두 번째 행의 수량 오류 `["lines","1","quantity"]`는 해당 행에 표시한다. 서버가 확정한 영수증에서 수량과 금액을 확인하고, 상품 목록을 다시 조회해 남은 재고를 표시한다. 성공한 주문을 같은 요청 번호로 보내면 새 주문 201과 구별해 원래 영수증 200을 표시한다.

결과를 모르는 주문은 다시 조회하거나 같은 번호·같은 항목으로만 재시도한다. 자동 재전송은 하지 않는다. 미확정 주문은 현재 탭 메모리에만 있다. 탭을 닫거나 사용자를 바꾸기 전에 주문 번호와 내역을 확인한다. [세션과 주문 호출](shop-api.js) · [화면](shop.jsx)

### 주문 승인 상태 확인하기

기존 Shop 서버를 중지한 뒤 같은 프로젝트 디렉터리에서 `NUAGES_ORIGIN=http://127.0.0.1:5173 cargo run --locked --example order_requests -- run`을 실행한다. [승인 상태 화면](http://127.0.0.1:5173/shop.html?tracking=1&lang=ko)에서 상품을 담고 주문한다. `tracking=1`이 있는 화면만 [선택형 클라이언트](orderRequests.generated.js)를 불러온다. 기본 Shop에는 신청 경로가 없으므로 이 화면은 연결을 중단한다. 기본 화면에서는 계속 기존 영수증을 받는다.

1. 신규 접수는 202, 같은 주문의 재전송은 200과 기존 접수 번호를 반환한다. 이때 주문이 승인됐는지는 아직 알 수 없다.
2. [주문 데스크](shop-api.js)가 조직과 접수 번호로 상태를 조회한다. 신청 응답의 URL을 직접 따라가지 않는다. **승인 상태 새로고침**을 누르면 직전에 받은 `ETag`를 `If-None-Match`로 보낸다.
3. 변경이 없으면 304와 같은 태그를 받고 마지막 승인 상태를 표시한다. 승인 후에는 새 본문과 태그를 200으로 받는다. 계정·세션 전환 시 저장한 상태와 진행 중이던 조회를 폐기한다. 같은 세션에서도 조직·주문·언어가 다르면 전에 받은 태그를 보내지 않는다. 탭 메모리에 최근 응답 한 건만 유지한다.

직접 호출하는 [TypeScript 코드](typecheck.ts)에서는 응답 상태로 본문 유무를 구분한다. 아래 예제의 `client`는 로그인한 세션의 `connectGenerated("orderRequests", orderRequests, operations, fetch, csrf)` 결과다. `csrf`는 현재 세션의 토큰을 반환하는 함수다.

```ts
const submission = await client.submit(org, input);
const id = submission.body.id;
const first = await client.progress(org, id);
if (first.status === 200) {
  const checked = await client.progress(org, id, {}, { "If-None-Match": first.headers.ETag });
  const current = checked.status === 304 ? first.body : checked.body;
}
```

저수준 호출은 304의 `body`에 `undefined`를 돌려준다. 이전 본문 재사용은 서버가 같은 태그를 확인하고 조회 주체와 조건이 유지될 때만 한다. [계정 변경과 응답 순서 검사](order-requests.test.js)

## OpenAPI에서 클라이언트 생성하기

[생성기](generate.js)는 [Board의 실제 경로와 스키마](../../crates/nuages/src/spec.rs)에서 이 화면이 호출하는 여섯 작업만 고른다. `--client supply`는 Supply 목록 두 개를 선택한다. `shop`은 조직 경로 인자와 주문을, `agenda`는 비회원 문의를 지원한다. 브라우저에 노출하지 않는 서명 웹훅과 미선택 작업은 생성 범위에서 제외한다. 새 앱을 추가할 때는 [작업 선언](openapi.js)에 앱에서 사용할 별칭과 서버 작업 이름, 메서드, 예상 버전을 지정한다. 요청·응답 유형과 제약, 경로·조회 인자, 메서드와 성공 상태별 처리를 생성한다. 원본 명세를 별도로 복사해 관리할 필요가 없다. 저장소의 생성물이 있으므로 기본 빌드에는 실행 중인 서버가 필요 없다.

앱을 변경한 뒤 `examples/react`에서 실행한다. `describe`는 DB 연결 없이 명세를 내보낸다. `check:api`는 생성 결과가 다르면 실패하며 파일을 수정하지 않는다. 변경을 검토한 뒤 `generate`로 교체한다.

```sh
cargo run --locked --quiet -p board -- describe | npm run --silent check:api
cargo run --locked --quiet -p board -- describe | npm run --silent generate
cargo run --locked --quiet -p supply -- describe | npm run --silent check:api -- --client supply
cargo run --locked --quiet -p supply -- describe | npm run --silent generate -- --client supply
cargo run --locked --quiet -p shop -- describe | npm run --silent check:api -- --client shop
cargo run --locked --quiet -p shop --example order_requests -- describe | npm run --silent check:api -- --client orderRequests
cargo run --locked --quiet -p agenda -- describe | npm run --silent check:api -- --client agenda
npm run check:types
```

이미 내보낸 명세가 있다면 `npm run generate -- /path/to/board.json`과 `npm run check:api -- /path/to/board.json`을 쓴다. 생성과 비교에는 Node.js만 필요하다. 요청의 준비와 화면 동작은 [API 호출부](api.js)와 [React 화면](main.jsx)에 둔다.

브라우저는 로그인 정보를 받기 전에 같은 출처의 `/openapi.json`을 읽는다. [계약 검사](openapi.js)가 OpenAPI 3.1의 `operationId`, 세션 쿠키, 쓰기의 Origin·CSRF 요구 사항을 확인한다. 실행 중인 서버의 경로 접두사나 추가 언어는 달라도 된다. 기존 언어가 없어지거나 메서드·인자·버전·사용 중인 JSON 구조가 생성물과 맞지 않으면 연결을 중단한다. 임의의 OpenAPI 문서, 외부 참조, 다른 인증 방식과 파일 전송은 이 생성기의 범위 밖이다.

Board는 [공개 작업 ID](../../docs/API.md#공개-작업-id)를 기존 `articles_list` 등으로 고정한다. Agenda의 [공백 제거 입력](../../docs/API.md#공백-제거와-요청-명세)은 전송할 원문을 바꾸지 않고 공백 제거 후 길이와 허용값을 검사한다. 이때 명세의 `if`·`else`는 Nuages가 내보내는 공백 조건에 한해 해석한다. 이전 앱은 생성된 JS·타입 파일이 그대로여도 `openapi.js`와 `wire.js`를 함께 갱신해야 새 조건을 읽을 수 있다.

[모델 문자열 규칙](../../docs/WEB.md#모델-문자열의-입력과-저장)을 쓰면 브라우저는 타입·원문 길이·NUL을 검사한다. `x-custom-normalization`이 있는 입력은 정리 후 제약을 `x-normalized-schema`에 보관해 계약 변경을 감지한다. 임의의 Rust 변환, 변환 후의 정규식과 `x-custom-validation` 업무 검사는 서버가 담당한다. 클라이언트는 받은 정규식을 실행하지 않으며 제출한 원문을 그대로 보낸다.

저장소의 생성물은 기본 언어 설정으로 만들었다. `--check`는 지원 언어 목록까지 포함한 정확한 파일 비교다. `--features french`로 추가 언어를 등록하면 기본 생성물과 달라진다. [실행 시 검사](wire.js)는 기존 언어가 유지되는 확장을 허용하며 실제 서버의 `lang` 목록과 경로를 사용한다. 기존 언어가 사라지거나 작업 버전·응답 모양이 달라지면 요청을 보내기 전에 중단한다.

## 새 앱에서 작업 ID만 골라 쓰기

기본 관리자·HTML·API 서버에는 Node.js와 React가 필요 없다. 선택형 브라우저 클라이언트를 만들 때는 서버의 `describe` 결과와 호출할 작업의 ID만 준비한다. 예를 들어 Shop의 승인 요청과 진행 상태 조회만 분리할 수 있다.

```js
import { generatePair } from "./generate.js";

const routes = { send: "shop.request_order", watch: "shop.order_progress" };
const { javascript, types } = generatePair(document, routes);
```

생성한 JS와 타입을 같은 이름으로 `wire.js`·`wire.d.ts` 옆에 두고, 브라우저에서 같은 `routes`를 공유한다.

```js
import { nuages, operations } from "./orders.generated.js";
import { connectGenerated } from "./wire.js";

const client = await connectGenerated(routes, nuages, operations, fetch, () => session.csrf);
const receipt = await client.send(org, order);
const progress = await client.watch(org, receipt.body.id);
```

메서드 이름은 앱이 정한다. 경로, ID, 인자 순서, 본문, 인증 형태와 성공 상태는 서버 명세에서 읽는다. `202`는 처리 접수, `200`은 이 명령의 재전송 결과다. 조회에서 이전 ETag를 보내고 `304`를 받으면 본문을 읽지 않는다. [실행 예와 계약 변경 검사](order-requests.test.js)를 참고한다.

### 스캔 순서와 하위 목록

[Supply 스캐너](../supply/src/stock_check.rs)처럼 같은 이름의 인자가 반복되는 경로도 작업 ID로 선택한다. 다음 두 예는 각각 해당 앱의 명세로 생성한 클라이언트에서 호출한다.

| 앱 | 생성할 메서드 | 호출과 전송 경로 |
|---|---|---|
| Supply | `{ scan: "supply.stock_check" }` | `client.scan({ id: ["2", "1", "2"] })` → `/api/stock-check/?id=2&id=1&id=2` |
| Books | `{ authors: "library.authors" }` | `client.authors("4", { page: 2 })` → `/api/books/4/authors/?page=2` |

경로에 있는 `{id}`는 위치 인자이고 조회 문자열의 `id`는 쿼리 객체의 속성이다. 같은 이름을 두 위치에서 써도 서로 대신할 수 없다. 필수 쿼리가 있으면 TypeScript에서도 쿼리 객체와 해당 속성이 필수다. 반복 값은 하나 이상인 배열로 전달한다. 항목마다 별도의 키를 추가하므로 입력 순서와 중복이 유지된다. 정수 키는 문자열로 보내며, UUID 쿼리 키는 소문자와 하이픈이 포함된 정규 표기를 사용한다. 필수 키 누락, 빈 배열, 잘못된 항목은 해당 API를 호출하기 전에 `InvalidInput`으로 거절한다.

이 생성기는 같은 출처의 세션 기반 JSON을 사용한다. 경로에는 양의 정수 `{org}`와 `{id}`를 각각 한 번까지 사용할 수 있다. 추가 경로 키가 있는 Books의 `/api/books/{id}/authors/{credit}/`는 지원하지 않는다. 반복 쿼리는 Nuages의 `style: form`, `explode: true`, `minItems: 1`인 스칼라 배열을 받는다. 지원하지 않는 스키마나 여러 개의 추가 성공 상태는 생성을 중단한다. 기존 이름 기반 프로필은 화면이 전제하는 인자 위치·상태·버전을 유지한다. 잘못된 선언은 생성할 때, 배포된 명세 변경은 연결할 때 확인한다.

[생성과 호출 검사](service-query.test.js)는 로컬에서 예제 계약을 사용한다. 후보 검사에서는 기존 Supply 카탈로그 검사에 쓴 `describe` 출력을 `NUAGES_SUPPLY_SCHEMA`로 전달해 스캐너도 대조한다.

## 타입스크립트와 비회원 문의

브라우저에서 요청하는 함수는 `*.generated.js`에 있고 대응하는 타입은 `*.generated.d.ts`에 있다. [생성기](generate.js)는 두 결과를 모두 계산한 뒤 교체한다. 지원하지 않는 스키마는 작업과 필드 위치를 표시하고 중지한다. 교체 중 일반 파일 오류가 발생하면 이전 파일로 복구한다. 프로세스를 강제로 종료한 경우에는 `--check`로 다시 대조한다.

```ts
import { agenda, operations } from "./agenda.generated.js";
import type { Input } from "./agenda.generated.js";
import { connectGenerated } from "./wire.js";

let csrf: string | undefined;
const client = await connectGenerated("agenda", agenda, operations, fetch, () => csrf);
csrf = (await client.session()).csrf;
const data: Input<"inquiry"> = { subject: "일정", message: "언제 시작하나요?" };
const receipt = await client.inquiry(data);
```

이 코드는 Agenda와 같은 출처에서 실행한다. 비회원도 세션 쿠키와 CSRF 검사를 거친다. [타입 검사 예제](typecheck.ts)는 누락과 NULL, 금액과 키의 문자열, 페이지, 권한 오류, 버전 충돌과 작업별 응답을 구분한다. 문자열 범위·개별 행 권한 등은 실행 때도 확인한다. [React용 훅](react-client.js)은 세션 변경 감지와 조회 상태만 관리한다. `connectGenerated`와 생성된 클라이언트에는 React를 가져오지 않는다.

## 세션과 중복 제출

- [공통 클라이언트](wire.js)는 429 또는 503 오류 응답의 `Retry-After` 헤더가 있으면 `Problem.retry_after`에 문자열로 전달한다. 초 단위 지연 시간(`"0"` 포함)이나 HTTP 날짜가 올 수 있다. 값이 없으면 `undefined`다. 앱에서 안내할 때 값을 확인한다. 로그인과 저장 요청을 자동으로 재전송하지 않는다. 응답이 유실되거나 오류 형식이 잘못된 쓰기는 `OutcomeUnknown`으로 처리한다. [로그인과 저장 검사](api.test.js)
- 로그인과 로그아웃을 마치면 세션을 다시 읽는다. 변경 요청은 세션의 `X-CSRF-Token`과 같은 출처의 쿠키를 보낸다. 브라우저가 Origin 헤더를 설정한다. 응답을 다른 출처로 따라가지 않는다.
- 같은 글의 수정 요청은 응답이 오기 전까지 하나만 진행한다. 로그인과 로그아웃도 세션 갱신까지 한 번에 하나만 처리한다. 브라우저 탭과 프로세스가 달라지면 각각 별도 요청을 보낼 수 있으므로 최종 충돌 검사는 서버가 맡는다.
- 다른 React 탭에서 로그인 또는 로그아웃하면 `BroadcastChannel`로 변경 사실만 알린다. 다른 HTML 화면에서 이 탭으로 돌아올 때도 세션을 확인한다. 진행 중인 요청이 있으면 끝나는 대로 한 번 확인한다. 계정이 바뀌면 이전 요청의 응답을 버리고 글과 저장하지 않은 입력을 화면에서 지운다. **다시 연결**로 현재 사용자 화면을 연다.
- 수정 성공 후 읽기 범위를 벗어난 글은 서버가 204로 응답한다. 화면에서 사본을 제거한 뒤 목록을 다시 읽는다. 연결이 끊기거나 `commit_unknown`이 오면 다시 쓰지 않고 **최신 글 확인**을 제공한다.

## 충돌 확인

두 탭에서 같은 초안을 연다. 첫 탭에서 제목을 바꾸고 저장한 뒤 두 번째 탭에서 본문만 수정해 저장하면 서버가 `409 stale_version`으로 응답한다. 두 번째 탭은 입력한 내용을 유지하고 최신 글을 다시 읽어 보여 준다. **새 버전에서 내 수정 계속**을 누르면 첫 탭의 제목과 두 번째 탭의 본문이 편집기에 함께 표시된다. 확인 후 **변경 사항 저장**을 눌러야 서버에 반영된다.

두 탭이 같은 항목을 서로 다르게 수정했다면 충돌한 항목마다 **서버 값 유지** 또는 **내 수정 사용**을 선택해야 한다. **선택한 내용으로 편집 계속**을 누른 뒤 필요한 부분을 더 수정하고 저장한다. 내 수정 전체를 버리려면 **수정 취소 후 최신 글 열기**를 누른다.

글 수정 요청에는 편집을 시작한 버전과 해당 버전에서 실제로 바뀐 제목 또는 본문만 담는다. 권한에 따라 생략된 필드를 기본값으로 바꿔 저장하지 않는다. ID는 JavaScript 정수 범위를 넘어도 보존하도록 문자열로 처리한다.

## 검사와 배포

`npm test`는 Node.js의 테스트 실행기로 [생성물과 계약 변경](generate.test.js), [세션 전환, 중복 요청과 충돌](api.test.js)을 검사한다. 예시 응답을 사용하므로 실제 앱과의 일치는 `check:api`와 실행 중인 앱에서 확인한다. `npm run check:types`는 네 기본 클라이언트와 Shop의 선택형 주문 신청 클라이언트를 함께 검사한다. `npm run build`는 `dist/index.html`, `dist/supply.html`, `dist/shop.html`과 관련 자산을 만든다. 정적 파일과 해당 앱의 API·명세를 같은 출처에서 제공한다. 함께 생성한 `LICENSE-MIT`, `LICENSE-APACHE`, `THIRD-PARTY-NOTICES.md`, `VITE-LICENSE.md`도 포함한다. 빌드 뒤에는 Vite나 Node.js 서버가 필요 없다. Nuages 기본 HTML과 관리자, API 서버도 이 예제 없이 실행된다.
