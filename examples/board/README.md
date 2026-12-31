# Board · 게시판과 댓글, 태그

[기본 Board](src/lib.rs)는 글 작성·편집·게시와 대표 이미지를 제공한다. [새 앱 만들기](../../README.md)에서 CLI로 생성하는 게시판과 같은 소스를 쓴다. [댓글 앱](examples/discussion/comments.rs)은 이 게시판에 모델과 화면을 추가하는 선택 예제다. 기존 글과 계정, [React 예제](../react/README.md)가 사용하는 API는 유지한다. 새로 생성한 프로젝트에는 댓글이 자동으로 설치되지 않는다.

[앱 구성](../../docs/API.md#게시판-구성)에서 `posts()`는 HTML과 게시 승인·관리자를, `cards()`는 게시 글의 읽기 전용 API를 등록한다. 기본 경로는 리소스 이름의 마지막 부분으로 정한다. 카드의 URL은 `/api/cards/`이고 [내 글](src/views.rs)은 직접 지정한 `/api/mine/`이다.

내 글 API는 기본 10건씩 반환한다. `GET /api/mine/?page=2&size=5`로 이번 조회만 다섯 건씩 두 번째 페이지를 요청할 수 있다. 0·음수·10을 넘는 크기는 HTTP 400으로 거절한다. [작성자 조건과 페이지 검사](tests/flows/policy.rs) · [페이지와 범위](../../docs/MODELS.md#등록한-크기-안에서-페이지-선택하기)

[계정 설정](src/lib.rs)에서 `.login_failure_limit(10, 300)`을 선택해 같은 식별자의 비밀번호 로그인 실패를 5분에 10건으로 제한한다. 앱 설정을 직접 교체하면 이 선택도 다시 지정해야 한다. [실패 한도와 외부 위임](../../docs/SECURITY.md#로그인-실패와-서버-과부하)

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

`CARGO_TARGET_DIR`을 지정한 환경에서는 실행 파일 경로를 조정한다. **이미 데이터가 있는 Board에서 시도할 때**는 먼저 기존 앱을 중지하고 복사한 프로젝트의 이력·DB·미디어를 사용한다. 기본 앱과 같은 Cargo 기능을 유지한다. 댓글 앱으로 `migrations make` 후 `migrations plan`에서 댓글, 태그, 글과 태그의 연결, 공지 테이블과 인덱스 추가를 확인하고 적용한다. 이후 서버와 관리 명령도 댓글 앱 실행 파일을 사용한다.

1. [회원가입](http://127.0.0.1:18790/auth/signup/) 후 글을 작성한다. 초안에는 댓글을 달 수 없다.
2. 다른 브라우저에서 `reviewer` 계정을 만든다. 별도 터미널에서 같은 저장소 루트를 기준으로 아래 명령을 실행한다. 이 예제의 `editors` 그룹 전체에 게시 권한이 부여된다.

   ```sh
   BOARD="$PWD/target/debug/examples/discussion"
   cd .local/discussion
   "$BOARD" manage staff reviewer --group editors --grant board.publish
   ```

3. `reviewer`로 [다시 로그인](http://127.0.0.1:18790/auth/login/)하고 [글 관리](http://127.0.0.1:18790/admin/articles/)에서 글을 게시한다. 작성자는 [글 목록](http://127.0.0.1:18790/articles/)에서 글을 다시 열고 본문 아래에 댓글을 쓴다. **댓글 보기**로 해당 글의 댓글을 읽거나 [전체 댓글](http://127.0.0.1:18790/comments/)에서 본문을 검색한다.
4. [댓글 관리](http://127.0.0.1:18790/admin/comments/)에서 댓글을 숨긴 뒤 일반 사용자의 검색 결과를 확인한다. [숨긴 댓글](http://127.0.0.1:18790/admin/comments/?hidden=true)에서 복원할 수 있다.
5. `reviewer`로 [태그 관리](http://127.0.0.1:18790/admin/tags/)에서 태그를 만든 다음 [게시글 태그](http://127.0.0.1:18790/admin/article-tags/)에서 게시글 ID와 태그 ID를 입력한다. 다른 글에도 같은 태그를 연결할 수 있다.
6. 작성자와 `reviewer`가 각각 [토론 모아보기](http://127.0.0.1:18790/discussions/)를 연다. 최신 게시글부터 한 번씩 보인다. 각 글에 최근 댓글 두 개와 먼저 연결한 태그 다섯 개까지 표시한다. 더 읽을 때는 글마다 연결된 전체 댓글이나 태그 목록을 연다. 관리자만 숨긴 댓글을 볼 수 있다.

### 토론 모아보기의 조회 방식

댓글 미리보기와 전체 수는 [같은 스냅샷에서 읽는다](../../docs/API.md#부모별-미리보기와-전체-통계). 작성자에게는 숨긴 댓글이 미리보기와 전체 수 양쪽에서 빠지고 관리자는 숨긴 댓글도 볼 수 있다. 표시한 댓글이 두 개여도 링크에는 볼 수 있는 모든 댓글 수가 나온다.

[태그와 모아보기](examples/discussion/tags.rs)는 로그인한 사용자의 `ctx.snapshot()`으로 게시글 카드 한 페이지를 먼저 읽는다. `load_page`가 권한을 확인한 글의 키를 보관한다. `prefetch_with`는 `DigestReply::preview(2)`로 최근 댓글 두 개의 작성자·본문·숨김 여부를 읽고, 별도로 보이는 댓글 전체 수를 구한다. `prefetch`는 `DigestTag::preview(5)`로 글마다 태그를 다섯 개까지 붙인다. 두 미리보기 모두 글의 키로 권한을 확인하고 응답에서는 연결용 키와 버전을 생략한다. [묶음 조회](../../docs/API.md#등록한-리소스를-보고서에서-읽기)는 관계별로 SQL을 실행한다. 한 글에 댓글과 태그가 여러 개여도 글이 반복되거나 다음 글이 밀리지 않는다. 연결이 없는 글도 남는다. 글마다 요청을 새로 보내지 않으며, 중첩한 글과 태그의 조회 범위 및 공개 필드는 등록한 리소스가 결정한다. 원본 모델을 직접 읽을 권한은 필요 없다.

## 관리 홈에서 공지와 댓글을 함께 관리하기

[직원용 내보내기](src/admin.rs)는 목록에서 선택한 글, 필터에 맞는 글 전체 또는 상세 화면 한 건의 제목과 게시 여부만 JSON으로 내려준다. 본문·관리자 메모와 작성자 키는 파일에 싣지 않는다.

[게시 정책](src/articles.rs)은 `board.publish`가 있는 사용자에게 초안 검토와 API 게시를 허용한다. 관리 화면과 글 이력을 열려면 직원 자격도 필요하다. [권한·감사 검사](tests/flows/policy.rs)에서 한쪽 조건만 가진 계정과 이력 기록 실패 시 변경 취소를 확인할 수 있다.

[관리 홈](http://127.0.0.1:18790/admin/)은 권한에 따라 글·댓글·직원 공지를 표시한다. 기본 Board에는 글 관리와 이력이 있다. 댓글 앱에서만 [Desk Kit](../desk-kit/README.md)를 설치한다. `board.publish`를 가진 직원도 공지 권한은 따로 받는다. `"$BOARD" manage rights reviewer desk.Notice view,add,change`로 부여한 뒤 다시 로그인해서 공지를 작성한다. [공지 현황](http://127.0.0.1:18790/admin/notices/pages/summary/)과 `"$BOARD" app desk.summary reviewer`에서 같은 집계를 확인한다.

## 앱에서 정한 규칙

- 로그인한 사람은 게시된 글에만 댓글을 단다. `POST /api/comments/`에는 `{"post_id":"1","body":"잘 읽었습니다"}`를 보낸다. [기본 게시판의 세션·CSRF 규칙](../../docs/WEB.md)이 적용된다. 작성자 정보는 서버가 지정한다.
- 게시 전인 글은 작성자나 관리자도 연결할 수 없다. 게시 여부는 한 방향으로만 바뀐다. 게시 취소나 외부 데이터 이관을 추가하면 자식 댓글의 조회 범위도 함께 검토한다.
- `GET /api/articles/{id}/comments/`는 해당 글에 접근 가능한 댓글만 페이지별로 반환한다. 표시할 댓글이 없으면 빈 목록이다. `post`에는 게시글 ID와 제목만 담고 관리자 메모는 제외한다.
- [댓글 피드](examples/discussion/comments.rs)는 `GET /api/articles/{id}/comments/feed/`로 두 개씩 이어 읽는다. `next`가 있으면 같은 주소에 `?after={next}`를 붙인다. 글이나 로그인 계정이 바뀌면 처음부터 요청한다. [로컬 실행 파일](examples/discussion/main.rs)은 시작할 때마다 새 키를 만든다. 여러 서버에서 이어 읽으려면 `with_feed`에 [같은 커서 키](../../docs/MODELS.md#커서로-다음-페이지-읽기)를 전달한다.
- 작성자는 본인의 보이는 댓글을 수정·삭제할 수 있다. 게시판 관리자만 댓글을 숨기거나 복원하고 변경 이력을 볼 수 있다. 관리자는 다른 사람의 댓글을 삭제할 수 있으나 본문을 대신 수정할 수 없다.
- 게시판 관리자는 `POST /api/tags/`에 `{"name":"Rust"}`, `POST /api/article-tags/`에 `{"post_id":"1","tag_id":"1"}`을 보낸다. 태그 이름과 글별 태그 연결은 각각 고유하다. 초안 연결은 거부한다. `GET /api/articles/{id}/tags/`는 게시된 글에 연결한 태그를 페이지별로 돌려준다.
- 태그 이름을 수정하면 연결된 모든 글에 반영된다. 연결만 해제할 때는 해당 연결의 ID와 현재 버전으로 `DELETE /api/article-tags/{id}/?version=1`을 호출한다. 다른 글의 연결과 태그 자체는 유지된다. 태그와 연결의 변경 이력은 관리자가 각각 볼 수 있다.
- 댓글이나 태그 연결이 남은 글은 외래키가 삭제를 막는다. 글을 삭제하려면 숨긴 댓글을 포함해 연결된 댓글과 태그 연결을 먼저 삭제한다.

저장소 루트에서 `cargo test --locked -p board --test flows discussion::`을 실행하면 [기존 앱 확장 시나리오](tests/flows/discussion.rs)가 이전 글·계정·API를 유지하면서 댓글의 등록·편집·숨김·복원, 태그 연결·해제와 감사 이력, 모아보기의 권한과 글별 표시 결과를 확인한다.
