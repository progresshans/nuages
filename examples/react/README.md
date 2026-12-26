# Board와 Supply의 React 클라이언트

Board의 같은 계정과 글을 별도 화면에서 사용한다. [생성된 클라이언트](board.generated.js)로 세션 조회·로그인·로그아웃·게시글 목록·상세·부분 수정을 호출한다. 이 예제에서는 본인이 작성한 초안만 수정하며 게시된 글은 읽기 전용으로 보여 준다. 실제 권한과 버전은 서버가 검사한다.

[Supply 카탈로그](#supply-카탈로그)는 같은 생성기와 HTTP 호출기를 쓰는 공개 조회 화면이다. 두 화면은 같은 Vite 프로젝트에 있고 각각 해당 앱의 API 서버에 연결한다. 한 서버에 두 앱의 URL을 함께 마운트할 필요가 없다.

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

## OpenAPI에서 클라이언트 생성하기

[생성기](generate.js)는 [Board의 실제 경로와 스키마](../../crates/nuages/src/spec.rs)에서 이 화면이 호출하는 여섯 작업만 고른다. `--client supply`는 Supply 목록 두 개를 선택한다. 새 앱을 추가할 때는 [작업 선언](openapi.js)에 앱에서 사용할 별칭과 서버 작업 이름, 메서드, 예상 버전을 지정한다. 요청·응답 유형과 제약, 경로·조회 인자, 메서드와 성공 상태별 처리를 생성한다. 원본 명세를 별도로 복사해 관리할 필요가 없다. 저장소의 생성물이 있으므로 기본 빌드에는 실행 중인 서버가 필요 없다.

앱을 변경한 뒤 `examples/react`에서 실행한다. `describe`는 DB 연결 없이 명세를 내보낸다. `check:api`는 생성 결과가 다르면 실패하며 파일을 수정하지 않는다. 변경을 검토한 뒤 `generate`로 교체한다.

```sh
cargo run --locked --quiet -p board -- describe | npm run --silent check:api
cargo run --locked --quiet -p board -- describe | npm run --silent generate
cargo run --locked --quiet -p supply -- describe | npm run --silent check:api -- --client supply
cargo run --locked --quiet -p supply -- describe | npm run --silent generate -- --client supply
```

이미 내보낸 명세가 있다면 `npm run generate -- /path/to/board.json`과 `npm run check:api -- /path/to/board.json`을 쓴다. 생성과 비교에는 Node.js만 필요하다. 요청의 준비와 화면 동작은 [API 호출부](api.js)와 [React 화면](main.jsx)에 둔다.

브라우저는 로그인 정보를 받기 전에 같은 출처의 `/openapi.json`을 읽는다. [계약 검사](openapi.js)가 OpenAPI 3.1의 `operationId`, 세션 쿠키, 쓰기의 Origin·CSRF 요구 사항을 확인한다. 실행 중인 서버의 경로 접두사나 추가 언어는 달라도 된다. 기존 언어가 없어지거나 메서드·인자·버전·사용 중인 JSON 구조가 생성물과 맞지 않으면 연결을 중단한다. 임의의 OpenAPI 문서, 외부 참조, 다른 인증 방식과 파일 전송은 이 생성기의 범위 밖이다.

저장소의 생성물은 기본 언어 설정으로 만들었다. `--check`는 지원 언어 목록까지 포함한 정확한 파일 비교다. `--features french`로 추가 언어를 등록하면 기본 생성물과 달라진다. [실행 시 검사](wire.js)는 기존 언어가 유지되는 확장을 허용하며 실제 서버의 `lang` 목록과 경로를 사용한다. 기존 언어가 사라지거나 작업 버전·응답 모양이 달라지면 요청을 보내기 전에 중단한다.

## 세션과 중복 제출

- 로그인과 로그아웃을 마치면 세션을 다시 읽는다. 변경 요청은 세션의 `X-CSRF-Token`과 같은 출처의 쿠키를 보낸다. 브라우저가 Origin 헤더를 설정한다. 응답을 다른 출처로 따라가지 않는다.
- 같은 글의 수정 요청은 응답이 오기 전까지 하나만 진행한다. 로그인과 로그아웃도 세션 갱신까지 한 번에 하나만 처리한다. 브라우저 탭과 프로세스가 달라지면 각각 별도 요청을 보낼 수 있으므로 최종 충돌 검사는 서버가 맡는다.
- 다른 React 탭에서 로그인 또는 로그아웃하면 `BroadcastChannel`로 변경 사실만 알린다. 다른 HTML 화면에서 이 탭으로 돌아올 때도 세션을 확인한다. 진행 중인 요청이 있으면 끝나는 대로 한 번 확인한다. 계정이 바뀌면 이전 요청의 응답을 버리고 글과 저장하지 않은 입력을 화면에서 지운다. **다시 연결**로 현재 사용자 화면을 연다.
- 수정 성공 후 읽기 범위를 벗어난 글은 서버가 204로 응답한다. 화면에서 사본을 제거한 뒤 목록을 다시 읽는다. 연결이 끊기거나 `commit_unknown`이 오면 다시 쓰지 않고 **최신 글 확인**을 제공한다.

## 충돌 확인

두 탭에서 같은 초안을 연다. 첫 탭에서 제목을 바꾸고 저장한 뒤 두 번째 탭에서 본문만 수정해 저장하면 서버가 `409 stale_version`으로 응답한다. 두 번째 탭은 입력한 내용을 유지하고 최신 글을 다시 읽어 보여 준다. **새 버전에서 내 수정 계속**을 누르면 첫 탭의 제목과 두 번째 탭의 본문이 편집기에 함께 표시된다. 확인 후 **변경 사항 저장**을 눌러야 서버에 반영된다.

두 탭이 같은 항목을 서로 다르게 수정했다면 충돌한 항목마다 **서버 값 유지** 또는 **내 수정 사용**을 선택해야 한다. **선택한 내용으로 편집 계속**을 누른 뒤 필요한 부분을 더 수정하고 저장한다. 내 수정 전체를 버리려면 **수정 취소 후 최신 글 열기**를 누른다.

글 수정 요청에는 편집을 시작한 버전과 해당 버전에서 실제로 바뀐 제목 또는 본문만 담는다. 권한에 따라 생략된 필드를 기본값으로 바꿔 저장하지 않는다. ID는 JavaScript 정수 범위를 넘어도 보존하도록 문자열로 처리한다.

## 검사와 배포

`npm test`는 Node.js의 테스트 실행기로 [생성물과 계약 변경](generate.test.js), [세션 전환, 중복 요청과 충돌](api.test.js)을 검사한다. 예시 응답을 사용하므로 실제 앱과의 일치는 `check:api`와 실행 중인 Board에서 확인한다. `npm run build`는 `dist/index.html`과 `dist/supply.html`의 정적 파일을 함께 만든다. 배포 시 동일 출처에서 정적 파일과 Board의 API·명세 경로를 제공한다. 빌드 뒤에는 Vite나 Node.js 서버가 필요 없다. Nuages 기본 HTML과 관리자, API 서버도 이 예제 없이 실행된다.
