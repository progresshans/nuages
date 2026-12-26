# Board · 게시판과 댓글

[기본 Board](src/lib.rs)는 글 작성·편집·게시와 대표 이미지를 제공한다. [새 앱 만들기](../../README.md)에서 CLI로 생성하는 게시판과 같은 소스를 쓴다. [댓글 앱](examples/discussion/comments.rs)은 이 게시판에 모델과 화면을 추가하는 선택 예제다. 기존 글과 계정, [React 예제](../react/README.md)가 사용하는 API는 유지한다. 새로 생성한 프로젝트에는 댓글이 자동으로 설치되지 않는다.

## 댓글 앱 시작하기

저장소 루트에서 SQLite 예제용으로 별도 디렉터리를 만든다. 다른 앱의 `DATABASE_URL`이나 `NUAGES_ORIGIN`이 설정되어 있다면 이 터미널에서 먼저 해제한다.

```sh
cargo build --locked -p board --example discussion
BOARD="$PWD/target/debug/examples/discussion"
mkdir -p .local/discussion
cd .local/discussion
"$BOARD" migrations make
"$BOARD" migrations apply
NUAGES_BIND=127.0.0.1:18790 "$BOARD" run
```

`CARGO_TARGET_DIR`을 지정한 환경에서는 실행 파일 경로를 조정한다. **이미 데이터가 있는 Board에서 시도할 때**는 먼저 기존 앱을 중지하고 복사한 프로젝트의 이력·DB·미디어를 사용한다. 기본 앱과 같은 Cargo 기능을 유지한다. 댓글 앱으로 `migrations make` 후 `migrations plan`에서 댓글 테이블·인덱스와 공지 테이블 추가를 확인하고 적용한다. 이후 서버와 관리 명령도 댓글 앱 실행 파일을 사용한다.

1. [회원가입](http://127.0.0.1:18790/auth/signup/) 후 글을 작성한다. 초안에는 댓글을 달 수 없다.
2. 다른 브라우저에서 `reviewer` 계정을 만든다. 별도 터미널에서 같은 저장소 루트를 기준으로 아래 명령을 실행한다. 이 예제의 `editors` 그룹 전체에 게시 권한이 부여된다.

   ```sh
   BOARD="$PWD/target/debug/examples/discussion"
   cd .local/discussion
   "$BOARD" manage staff reviewer board.publish
   ```

3. `reviewer`로 [다시 로그인](http://127.0.0.1:18790/auth/login/)하고 [글 관리](http://127.0.0.1:18790/admin/articles/)에서 글을 게시한다. 작성자는 [글 목록](http://127.0.0.1:18790/articles/)에서 글을 다시 열고 본문 아래에 댓글을 쓴다. **댓글 보기**로 해당 글의 댓글을 읽거나 [전체 댓글](http://127.0.0.1:18790/comments/)에서 본문을 검색한다.
4. [댓글 관리](http://127.0.0.1:18790/admin/comments/)에서 댓글을 숨긴 뒤 일반 사용자의 검색 결과를 확인한다. [숨긴 댓글](http://127.0.0.1:18790/admin/comments/?hidden=true)에서 복원할 수 있다.

## 관리 홈에서 공지와 댓글을 함께 관리하기

[관리 홈](http://127.0.0.1:18790/admin/)은 권한에 따라 글·댓글·직원 공지를 표시한다. 기본 Board에는 글 관리와 이력이 있다. 댓글 앱에서만 [Desk Kit](../desk-kit/README.md)를 설치한다. `board.publish`를 가진 직원도 공지 권한은 따로 받는다. `"$BOARD" manage rights reviewer desk.Notice view,add,change`로 부여한 뒤 다시 로그인해서 공지를 작성한다. [공지 현황](http://127.0.0.1:18790/admin/notices/pages/summary/)과 `"$BOARD" app desk.summary reviewer`에서 같은 집계를 확인한다.

## 앱에서 정한 규칙

- 로그인한 사람은 게시된 글에만 댓글을 단다. `POST /api/comments/`에는 `{"post_id":"1","body":"잘 읽었습니다"}`를 보낸다. [기본 게시판의 세션·CSRF 규칙](../../docs/WEB.md)이 적용된다. 작성자 정보는 서버가 지정한다.
- 게시 전인 글은 작성자나 관리자도 연결할 수 없다. 게시 여부는 한 방향으로만 바뀐다. 게시 취소나 외부 데이터 이관을 추가하면 자식 댓글의 조회 범위도 함께 검토한다.
- `GET /api/articles/{id}/comments/`는 해당 글에 접근 가능한 댓글만 페이지별로 반환한다. 표시할 댓글이 없으면 빈 목록이다. `post`에는 게시글 ID와 제목만 담고 관리자 메모는 제외한다.
- 작성자는 본인의 보이는 댓글을 수정·삭제할 수 있다. 게시판 관리자만 댓글을 숨기거나 복원하고 변경 이력을 볼 수 있다. 관리자는 다른 사람의 댓글을 삭제할 수 있으나 본문을 대신 수정할 수 없다.
- 댓글이 남은 글은 외래키가 삭제를 막는다. 글을 삭제하려면 숨긴 댓글을 포함해 연결된 댓글을 먼저 삭제한다.

저장소 루트에서 `cargo test --locked -p board --test flows discussion::`을 실행하면 [기존 앱 확장 시나리오](tests/flows/discussion.rs)가 이전 글·계정·API를 유지하면서 댓글의 등록·편집·숨김·복원 과정을 확인한다.
