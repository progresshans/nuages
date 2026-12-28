# Nuages CLI

CLI는 [개발판 소스 묶음](https://github.com/progresshans/nuages/blob/main/docs/PACKAGING.md)을 풀거나 Nuages를 체크아웃한 뒤 루트에서 설치한다.

```sh
cargo install --path crates/nuages-cli --locked --root "$PWD/.local/cli"
export PATH="$PWD/.local/cli/bin:$PATH"
nuages new ../my-board
cd ../my-board
cargo test --test ownership
nuages check
nuages migrations make --dry-run
nuages migrations make
nuages migrations check
nuages migrations plan
nuages migrations apply
nuages run
```

`nuages new`는 기존 경로를 덮어쓰지 않는다. 템플릿과 두 라이선스 원문은 CLI에 포함된다. 생성 후 의존성을 해석한 앱의 `Cargo.lock`과 마이그레이션을 함께 보관한다.

모든 시작 앱의 `tests/ownership.rs`는 임시 SQLite에서 서로 다른 두 사용자의 접근 범위와 이전 버전으로 수정할 때의 충돌을 확인한다. 별도 서버와 초기 이력 파일 없이 `cargo test --test ownership`으로 실행한다. 실제 DB 업그레이드는 대표 데이터가 있는 복원본에서 별도로 확인한다.

일반 로그인 실패 횟수 제한은 선택 사항이다. Board 템플릿은 `.login_failure_limit(10, 300)`을 지정한다. 생성한 앱의 `README.md`와 `nuages check --deploy`에서 설정을 확인한다. 앱이나 외부 서비스에서 비밀번호 로그인을 제한할 때는 모든 진입점을 보호하는지 확인한 뒤에만 `.external_login_limit()`을 선택한다.

## 시작 앱 선택하기

| 명령 | 생성되는 앱 |
| --- | --- |
| `nuages new my-board` | 기본 Board. 게시글, 발행, 직원용 관리 화면과 이미지 기능을 제공한다. `--template board`도 같다. |
| `nuages new my-notes --template minimal` | 계정별 개인 메모. `/notes/`에서 등록·조회·수정하고 같은 메모를 `/api/notes/`에서도 읽고 쓴다. |
| `nuages new notes-api --template api` | 같은 개인 메모 모델과 JSON API. HTML 기능을 의존성에서 제외하고 `.api_only()`로 실행한다. |

두 메모 앱은 SQLite로 시작한다. 별도 프런트엔드 빌드가 필요 없다. `src/lib.rs`에 `notes.Note` 모델과 소유자 정책, 경로 등록이 있다. 로그인한 사용자는 제목과 내용을 작성하며 소유자는 세션에서 정해진다. 기존 메모를 변경할 때는 서버가 반환한 `version`을 함께 보낸다. 생성된 `README.md`에 화면 또는 API 사용 예시가 있다.

`nuages new --help`로 앱을 만들기 전에 선택지를 확인한다. 모든 템플릿에서 [로컬 소스·Git 리비전·레지스트리](#nuages-소스-선택)을 선택할 수 있다. 예를 들어 `nuages new notes-api --template api --rev <전체-커밋-ID>`는 해당 커밋을 고정한다.

`nuages check`는 앱 선언, `nuages migrations check`는 저장 선언과 이력 파일의 일치를 확인한다. `nuages migrations make --dry-run`은 파일을 쓰거나 DB를 열지 않고 다음 변경 목록을 JSON으로 보여 준다. 변경이 없으면 `null`이다. 실제 DB에 적용할 변경은 `nuages migrations plan`으로 검토한다. [개인 서재 실습](../../examples/books/README.md#6-기존-책을-유지하며-출판사-추가하기)에서 저장한 책을 유지하며 선택 열을 추가해 볼 수 있다.

일반 열의 이름을 변경했다면 `nuages migrations make --dry-run --rename agenda.Event visible approved`처럼 등록한 모델 이름과 이전·이후 필드명을 지정한다. 변경할 열마다 `--rename`을 반복할 수 있다. 검토 후 `--dry-run`을 빼고 같은 명령을 실행하면 파일을 기록한다. [지원하는 열과 기존 앱 전환](../../docs/DATABASES.md#일반-열-이름-변경)

모델 이름이나 물리 테이블을 바꾸려면 `nuages migrations make --dry-run --rename-model stock.Item stock.Product`로 이전·이후 모델과 테이블을 확인한다. 테이블만 바꾸면 두 인자에 같은 모델 이름을 사용한다. [기존 데이터와 파일 연결 보존](../../docs/DATABASES.md#모델과-테이블-이름-변경)

기존 열의 외래키를 추가·교체·해제하려면 `nuages migrations make --dry-run --foreign-key example.Event venue_id`처럼 실제 열 이름을 지정한다. 한 파일에 한 관계만 기록하며 교체 시 이전·이후 대상 테이블을 보여 준다. [외래키 대상 교체와 중단 복구](../../docs/DATABASES.md#외래키-대상-교체)

사용자 정의 데이터 변환을 앱에 등록한 뒤 `nuages migrations make --dry-run --data billing.copy_rates 1`로 적용할 이전을 선택한다. 미리보기는 DB에 연결하거나 앱의 변환 함수를 호출하지 않는다. [과거 모델과 트랜잭션 범위](../../docs/DATABASES.md#과거-모델로-데이터-옮기기)

`nuages manage staff reviewer`는 해당 사용자에게 직원 자격만 부여한다. `nuages manage staff reviewer --group editors --grant board.publish`는 직원을 `editors`에 가입시키고 그룹의 모든 구성원에게 게시 권한을 부여한다. [기존 명령 전환](../../docs/UPGRADING.md#직원-자격과-그룹-권한을-구분하는-명령)을 확인한다.

`manage rights`는 `Policy::STAFF_PERMISSIONS`를 켜고 전역 관리자에 등록한 모델에 사용한다. [Supply 예제](../../examples/supply/README.md#여러-직원에게-다른-역할-맡기기)에서는 가입한 계정에 `nuages manage staff clerk`로 직원 자격을 주고 `nuages manage rights clerk supply.Product view`로 재고 조회 권한을 부여한다. [개인 서재](../../examples/books/README.md#5-담당자-화면을-선택한-경우)는 등록자와 담당자에 따라 접근이 달라져 별도의 `library.manage` 권한을 사용한다. [개별 권한 설정](../../docs/SECURITY.md#직원별-권한을-지정하는-방법)

## 명령이 실패했을 때

- 인자 오류부터 고친다. 예를 들어 앱 변경을 되돌릴 때는 `nuages migrations plan --unapply library.joined`로 검토한다. `revert --target N`은 번호 파일 N을 남기는 별도의 복귀 방식이다. 인자 형식과 파일만 확인하는 명령에는 DB 접속 정보가 필요 없다.
- `nuages migrations check`로 현재 선언과 파일이 일치하는지 검사하고, `nuages migrations status --json`으로 실제 적용 위치와 중단 단계를 확인한다. `recovery`가 있으면 쓰기를 멈추고 백업과 같은 배포 파일을 확인한다. `plan`과 `resume`은 중단된 한 작업을 가리킨다. 복구 후 원래 대상의 계획을 다시 확인한다.
- JSON 출력과 진단은 별도로 받는다. `nuages check --format json > checks.json`이 실패하더라도 보고서에 수정할 항목이 있을 수 있다. 명령의 종료 상태와 보고서를 함께 확인한다.
- 수신 주소가 이미 사용 중이면 기존 서버를 종료하거나 `NUAGES_BIND`를 비어 있는 주소와 포트로 변경한다. 다른 공개 주소를 사용하는 경우 `NUAGES_ORIGIN`도 확인한다.

## 검사 결과 읽기

`nuages check --help`는 프로젝트 밖에서도 동작한다. 앱 디렉터리에서 필요한 검사만 선택한다.

```sh
nuages check
nuages check --deploy --format json
nuages check --database
```

기본 검사는 여러 독립 오류와 선언 위치, 조치 방법을 함께 표시한다. `--deploy`는 수신 주소·공개 출처·계정 메일·종료 설정과 배포 전용 앱 검사를 더한다. 두 명령 모두 DB가 필요하지 않다. `--database`를 추가하면 선언 검사가 성공한 뒤 선택한 DB의 설치 이력과 키·인덱스를 변경 없이 확인한다. `migrations check`는 로컬 이력 파일을 검사한다. 설치된 DB의 상세 결과가 필요하면 `nuages migrations constraints --verify`를 쓴다.

`--format json`은 표준 출력에 `ok`, `database`, `engine`과 `issues`를 포함한 보고서 한 건을 쓴다. 경고만 있으면 성공하고, 오류가 있으면 실패 코드로 종료한다. [보고서의 범위와 모듈별 검사 추가](../../docs/OPERATIONS.md#앱-선언과-배포-설정-검사)

## 모듈과 개발 서버

`nuages new-module stock-notes`는 새 디렉터리에 재사용 라이브러리를 만든다. 명령 출력과 만든 라이브러리의 README에 의존성 예제와 `.module("stock_notes", stock_notes::install)` 등록 방법이 있다. [두 앱에 설치하기](https://github.com/progresshans/nuages/blob/main/docs/API.md#재사용-모듈을-두-앱에-추가하기)를 참고한다. 기존 앱 파일은 직접 고치고 각 앱의 변경 이력을 별도로 만든다.

macOS와 Linux에서 `nuages dev`를 사용하면 앱을 수정할 때 빌드하고 성공한 실행 파일로 서버를 교체한다. 빌드 중에는 이전 서버가 계속 응답한다. 기본 `nuages run`은 파일 변경을 감시하지 않는다. `dev`는 마이그레이션을 자동 적용하지 않으며 자식 서버를 기본 `run`으로 시작한다. 상세 범위는 `nuages dev --help`에서 확인한다.

`nuages run --no-workers`는 해당 HTTP 서버에서 자동 로컬 알림 전달, 예약과 DB 작업 처리를 끈다. 요청에 의한 변경과 외부 전송은 가능하므로 복원 연습에서는 외부 연결도 별도로 격리한다. [작업자 분리와 정상 종료](../../docs/RUNTIME.md#자동-작업자-없이-http-실행하기)

- `nuages help testing`은 생성한 앱의 `tests/reader.rs`에 넣을 예제를 보여 준다. 기본 `sqlite` 기능에서 `board_app::app().test().await?`를 호출하면 독립된 임시 DB에 현재 모델을 설치한다. [테스트 계정과 브라우저 준비](../../docs/API.md#테스트-계정과-브라우저-준비)에서 직원 권한·메일·정리 범위를 확인한다.
- `nuages migrations make --help`는 계정이나 DB 연결 없이 `--fill`과 이력 생성 방법을 보여 준다. `--dry-run`은 이력을 쓰지 않는다.
- `nuages help troubleshooting`은 빌드·등록·이전 오류를 구분한다. `nuages check`가 중복 등록을 보고하면 표시된 두 파일명과 줄 번호를 함께 살핀다. 이 위치는 외부 API 응답에 포함하지 않는다.

## 기존 DB와 변경 이력

- `nuages inspectdb legacy_book legacy_publisher`는 기존 테이블에서 Rust 모델 초안을 만든다. [지원 타입과 읽기 전용 연결](../../docs/EXISTING_DATABASES.md)을 확인한다.
- `nuages migrations baseline`은 첫 모델 이력과 실제 설치를 비교한다. `--write`로 등록하기 전에 쓰기를 멈추고 복원할 백업을 준비한다. 서버 DB는 별도의 비교용 설치가 필요하다.
- `nuages migrations branch ../other/migrations --at 5`로 이력을 나눈다. 상대 이력을 `nuages migrations merge ../other/migrations --ordered`로 미리 보고 `--write`로 필요한 파일만 추가한다. [분기·충돌](../../docs/DATABASES.md#이력-분기와-순서를-보존하는-병합)
- `nuages migrations squash 7`로 압축 명세를 검토한 뒤 `--write`로 작성한다. 원본 파일과 함께 보관한다. [빈 DB의 설치](../../docs/DATABASES.md#빈-db에-압축-이력-적용하기)에만 `migrations plan --squashed`와 `migrations apply --squashed`를 선택한다.

## 앱 명령

기본 도움말은 `nuages --help`로 확인한다. `nuages app --help`는 현재 프로젝트의 실행 파일에 등록한 명령과 인자 목록을 표시한다. CLI는 인자를 재해석하지 않고 Cargo를 통해 프로젝트에 전달한다. 프로젝트 루트의 `Cargo.toml`과 실행할 앱이 필요하다. 도움말과 인자 수 검사에서는 DB를 열지 않는다.

```sh
nuages app --help
nuages app viewer --help
nuages app viewer reviewer
```

`viewer`는 [Agenda](https://github.com/progresshans/nuages/tree/main/examples/agenda)에서 등록한 명령이다. 실행할 때는 실제 계정과 대상 DB를 먼저 확인한다. 앱 바이너리로 같은 명령을 호출하려면 `cargo run --locked -- app viewer reviewer`를 쓴다. 명령 인자는 프로세스 목록에 나타날 수 있으므로 비밀번호나 토큰을 넘기지 않는다. [모듈과 명령 등록](https://github.com/progresshans/nuages/blob/main/docs/API.md#모듈과-관리-명령)

관리 명령의 성공 결과를 JSON으로 전달하려면 [Shop의 예시](../../examples/shop/src/commands.rs)처럼 `App::management_json`을 사용한다. 업무 함수가 반환한 직렬화 가능한 값 하나를 표준 출력으로 보낸다. 콜백 안에서 별도 출력을 섞지 않는다. 대화형 입력이나 연속 출력이 필요한 경우 기존 `App::management`를 사용한다.

```rust
app.management_json(
    "seed",
    &["username"],
    "Add a buyer and initialize the demo catalog",
    async |app, args| crate::catalog::seed(app, args[0]).await,
)
```

두 방식 모두 앱 실행 범위에서 동작한다. 명령을 실행한 사람이 HTTP의 로그인 사용자가 되는 것은 아니다. 필요한 주체를 직접 선택하고 권한과 업무 범위를 확인한다. 업무 처리가 끝나고 결과 직렬화나 표준 출력이 실패할 수도 있으므로 변경 명령을 다시 실행하기 전에는 실제 처리 결과부터 확인한다.

## Nuages 소스 선택

**명시한 레지스트리** · `nuages new notes --template api --registry staging`과 `nuages new-module notes-log --registry staging`은 Cargo에 설정한 동일한 레지스트리에서 CLI와 정확히 같은 버전의 Nuages를 사용한다. `--registry crates-io`는 기본 레지스트리 의존성을 기록한다. 개발판은 crates.io에 발행하지 않았다. 실제 이름과 버전의 제공 여부를 먼저 확인한다. 이름에 URL·토큰을 넣지 않는다. 생성은 네트워크를 사용하지 않으며 의존성을 해결하는 순간에 Cargo가 해당 소스를 확인한다. `--rev`나 `NUAGES_SOURCE`와 함께 쓰지 않는다. 기본 소스 탐색 실패 시 외부 패키지로 조용히 전환하지 않는다.

**Git 커밋으로 고정** · `nuages new my-board --rev <전체-커밋-ID>`는 로컬 소스 디렉터리 없이 앱을 만든다. [Nuages](https://github.com/progresshans/nuages)의 검토한 커밋 ID 40자리를 지정한다. 브랜치명이나 축약 ID는 받지 않는다. `NUAGES_SOURCE`와 함께 지정할 수 없다. 생성 시 네트워크를 사용하지 않고 이후 Cargo가 런타임과 매크로를 해당 커밋에서 가져온다. CLI와 런타임 버전이 다르면 의존성 해석이 실패한다. 같은 개발 버전 안에서도 공개 API가 달라질 수 있으므로 CLI와 같은 커밋을 권장한다.

**로컬 개발** · `nuages new my-board`가 만드는 `Cargo.toml`은 로컬 `crates/nuages`에 상대 경로로 의존한다.

[DB 작업](https://github.com/progresshans/nuages/blob/main/docs/TASKS.md)을 등록한 앱에서는 `nuages tasks backlog`로 대기·실행·중단·미확정 수와 지연을 JSON으로 읽는다. `nuages tasks list`와 `nuages tasks history <id>`로 현재 상태와 이력을 확인한다. `nuages tasks run`은 처리 가능한 작업을 한 번 비우고, `nuages tasks worker`는 계속 처리한다. `nuages jobs`는 기존 로컬 알림에 쓴다.

체크아웃은 `NUAGES_SOURCE`, CLI를 빌드한 체크아웃, 현재 디렉터리와 상위 디렉터리 순서로 찾는다. `NUAGES_SOURCE`를 지정하면 해당 경로만 검사한다. 로컬 패키지에서 설치했거나 저장소를 옮겼다면 새 앱을 만들기 전에 `NUAGES_SOURCE`를 Nuages 저장소 루트로 설정한다. 이미 만든 앱의 상대 위치가 바뀌면 해당 앱의 `Cargo.toml`을 수정한다.

개발 체크아웃은 원본 Board 소스와 라이선스를 상대 심볼릭 링크로 참조한다. [Cargo 패키징](https://doc.rust-lang.org/cargo/commands/cargo-package.html#description) 시에는 각 대상의 파일 내용이 들어간다. Windows에서 Git이 링크를 일반 텍스트로 저장했다면 심볼릭 링크를 만들 수 있도록 설정하고 `core.symlinks=true`로 새로 체크아웃한 뒤 CLI를 다시 설치한다.
