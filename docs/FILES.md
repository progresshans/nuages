# Nuages 대표 이미지와 문서 첨부

[일반 문서와 여러 첨부](#p13-파일과-외부-저장소)는 `files` 기능으로 등록한다.

P0의 [Board](../examples/board/src/lib.rs)는 글 한 건에 **현재 대표 이미지 한 장**을 연결한다. 서버에는 화면용 이미지와 축소본을 저장한다. 업로드 원문은 공개하거나 영구 보관하지 않는다. 이미지 조회는 해당 글의 읽기 권한을, 교체와 해제는 글의 편집 권한을 따른다.

## 기존 파일을 선택하는 입력

이미 등록한 인쇄용 템플릿에서 하나를 선택할 때는 `FilePath`와 `FileChoices`를 사용할 수 있다. 파일의 내용이나 서버의 전체 경로를 응답에 포함하지 않는다.

```rust
#[derive(Model)]
#[model(name = "print.Layout", table = "print_layout")]
#[schema(fields(id, template))]
struct Layout {
    id: Key<Self>,
    #[column(max_len = 60)]
    template: FilePath,
}

let files = FileChoices::read_dir("templates")?
    .matching(|path| path.ends_with(".html"));
let input = Input::for_create(Layout::TEMPLATE).file_choices(files.clone());
let form = Form::new().field(input);
let editor = FieldOptions::new().file_choices(files);
let app = App::new("Print").accounts(Accounts::username()).admin(|admin| {
    admin.register::<Layout>().field(Layout::TEMPLATE, editor);
});
```

- 목록은 앱을 시작할 때 신뢰하는 폴더에서 한 번 읽는다. 직속 일반 파일을 모으고 숨김 파일·하위 폴더·심볼릭 링크는 건너뛴다. 정렬한 상대 경로만 보유하며 폼마다 디렉터리를 다시 열지 않는다. 직접 만든 목록에는 `FileChoices::new`를 쓴다. 비어 있거나 필드 조건에 맞지 않는 목록은 구성 오류다.
- 파일명은 상위 경로·절대 경로·역슬래시를 허용하지 않는다. [폼·리소스·관리자](../crates/nuages/tests/storage/forms/file_paths.rs)에서 제출값이 해당 목록에 있는지 확인한다. 공개 명세에는 파일 목록을 넣지 않는다. 사용 주체마다 목록이 다르면 기존 `choices_for`를 쓴다.
- `FilePath` 자체는 이름의 표현만 검사한다. 파일을 열 권한, 디렉터리 변경, 삭제·교체와 심볼릭 링크 처리는 실제 파일을 사용하는 서비스 책임이다. 업로드와 저장소의 수명 주기는 아래 파일·이미지 필드에서 관리한다.
- `FieldOptions`는 카탈로그를 공유하기 위해 Clone을 구현한다. 같은 설정을 여러 열에 넘길 때는 두 번째 사용 전까지 `.clone()`한다.

## 모델에서 파일과 이미지를 선언하기

[Board 게시글](../examples/board/src/articles.rs)의 대표 이미지와 [Agenda 예약](../examples/agenda/src/reservations.rs)의 문서처럼 소유 모델에 필드를 선언한다. 문서는 `files`, 이미지는 `images` 기능을 선택한다. 아래 문서는 한 번에 두 개까지, 파일당 2 MiB까지 받는 앱의 예다.

```rust
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "desk.Manual", table = "desk_manual", audit = Required)]
#[schema(fields(id, title, version))]
struct Manual {
    id: Key<Self>,
    title: String,
    #[image]
    cover: Image<Self>,
    #[file(max_bytes = 2 * 1024 * 1024, max_count = 2, label = "설명서")]
    downloads: File<Self>,
    version: Revision,
}

impl Policy for Manual {
    const STAFF_PERMISSIONS: bool = true;
}

let manuals = Resource::<Manual>::new()
    .api("/api/manuals/")
    .pages("/manuals/")
    .model_media();
let app = App::new("Manuals")
    .accounts(Accounts::username())
    .file_storage(FileStorage::local())
    .mount(manuals);
```

- `model_media()`는 **선택한 리소스**에만 모델의 파일과 이미지 처리를 등록한다. 같은 모델의 요약 목록, 별도 API와 중첩 응답에는 자동으로 파일 경로를 추가하지 않는다. 직접 저장을 허용하면 삭제 시 정리를 보장할 수 없으므로 소유자는 `App::mount`로 등록한다.
- `row.downloads.owner()`는 원래 모델의 키 타입을 유지한다. `row.downloads.field().name()`과 `Manual::DOWNLOADS.name()`은 같은 첨부 이름을 가리킨다. 이 참조는 파일의 존재나 읽기 권한을 보증하지 않는다. 일반 조회와 관계 조회는 파일 전송을 시작하지 않는다. 허용된 파일은 해당 리소스의 목록과 내려받기 경로에서 확인한다.
- 가상 필드는 소유 테이블의 SQL 열, 일반 JSON 입력·출력, `read_all`, 정렬·검색 조건에서 제외한다. 기존 행을 저장한 뒤 multipart로 파일을 교체하고 해제한다. 파일 처리 모듈이 이미 설치된 앱에서 같은 저장 테이블과 기존 첨부 이름으로 선언을 옮길 때는 원본 파일을 다시 올리지 않는다.
- `#[file]`에는 앱에 맞춘 `max_bytes`가 필요하다. `max_count`의 기본값은 1이다. `slot = "documents"`를 쓰면 Rust 필드 이름을 바꿔도 저장된 연결과 multipart 이름을 유지할 수 있다. `read`와 `write`는 소유 행의 권한을 추가로 좁히며 `validate`와 `validate_reader`는 각각 바이트와 스트림을 검사한다. [행사 포스터와 신청서](../examples/agenda/src/lib.rs)는 같은 소유 행에서도 서로 다른 공개 범위를 사용한다.
- 한 모델에는 대표 이미지 한 장을 선언한다. `#[image(options = image_options)]`처럼 `fn() -> ImageOptions`를 지정할 수 있다. 이미지 필드의 Rust 이름을 바꿔도 기존 `cover` 경로와 multipart의 `file` 이름은 유지된다. 파일의 실제 저장 경로와 객체 이름은 저장소가 관리한다.

## 소유 레코드의 공개 범위

공개 화면과 관리자 모두 리소스가 소유 행의 ID와 버전을 보여 줄 때만 첨부·미리보기·교체 메뉴를 표시한다. 행별 접근 규칙으로 둘 중 하나가 가려지면 해당 행의 파일 목록·다운로드·이미지·교체·연결 해제 요청도 404다. 문서는 각 첨부 항목의 읽기·쓰기 규칙을 추가로 확인한다.

교체 시 업로드를 처리하기 전에 한 번, 저장 직전 잠근 행에서 한 번 더 권한과 버전을 확인한다. 새 버전에서 소유 행이나 ID·버전, 교체한 문서 중 하나의 읽기 권한이 사라질 수 있다. 이때 [허용된 변경과 감사 기록은 유지하고](../crates/nuages/tests/storage/attachments/visibility.rs) API는 파일 이름·주소·버전 없이 204를 반환한다. HTML 폼은 해당 화면의 목록으로 돌아간다.

## 앱에서 켜기

[Nuages 크레이트](../crates/nuages/Cargo.toml)의 `images` 기능을 켠 뒤 버전 필드가 있는 리소스에 모델의 대표 이미지를 연결한다. 모델에 가상 필드를 두지 않는 앱은 기존 `.cover(ImageOptions::default())` 등록도 사용할 수 있다. Board 예제는 `html`과 `images`를 기본으로 켠다. HTML 없이 JSON API와 이미지만 사용하는 구성도 가능하다. `images`를 끄면 이미지 코덱이 빠지고 `files`도 끄면 객체 저장소 의존성이 빠진다. `tempfile`은 마이그레이션과 개발용 메일함에도 사용한다.

등록에 따라 이미지 스키마가 달라진다. 첫 설치 전에 저장 기능을 정하고 [마이그레이션](DATABASES.md)을 적용한다. 이미 운영 중인 DB에서 기능을 끄는 것만으로 기존 테이블이나 파일이 삭제되지는 않는다. 기존 모듈 제거에는 별도 이전 계획이 필요하다.

## Board 경로와 권한

대표 이미지의 소유 기준은 모델 저장 테이블과 행 키다. 같은 글에 두 리소스를 연결하면 각각의 접근 정책을 지키면서도 동일한 대표 이미지를 참조한다. 경로나 리소스 이름이 바뀌어도 기존 연결이 유지되고, 업로드 기능이 없는 리소스에서 글을 삭제해도 그 글의 이미지가 함께 정리 대상이 된다.

| 경로 | 요청과 성공 응답 |
| --- | --- |
| `POST /api/articles/{id}/cover/` | multipart에 `file` 한 개와 기대 `version`을 보낸다. 저장 후 읽을 수 있으면 200과 새 메타데이터를 반환한다. 읽기 권한이 사라지면 204다. |
| `GET /api/articles/{id}/cover/` | 200과 현재 연결의 메타데이터를 반환한다. 연결이 없으면 404다. |
| `DELETE /api/articles/{id}/cover/?version=3` | 현재 연결을 해제한다. 204 응답 후 다음 변경 전 글 버전을 다시 읽는다. |
| `GET /articles/{id}/cover/{file_id}/display/` | 현재 연결된 화면용 이미지를 반환한다. |
| `GET /articles/{id}/cover/{file_id}/thumb/` | 같은 권한으로 축소본을 반환한다. |
| `POST /articles/{id}/cover/` | HTML 업로드 폼이 multipart로 `file`, `version`, `csrf`를 보낸다. 성공하면 글 상세로 303 이동한다. |
| `POST /articles/{id}/cover/delete/` | HTML 삭제 폼은 `version`과 `csrf`만 URL 인코딩해 보낸다. 성공하면 글 상세로 303 이동한다. |

[직원 화면](ADMIN.md#직원-전용-파일과-표지-관리)은 관리자의 기본 경로 아래에 별도 업로드·해제·미리보기 주소를 만든다. 직원 전용 등록은 공개 이미지 URL이나 API 명세를 추가하지 않는다.

표의 이미지 주소는 화면 경로를 등록한 Board 기준이다. 화면 경로를 선언하지 않으면 바이너리 조회 주소도 API 기본 경로 아래에 만든다. 클라이언트는 경로를 조립하지 않고 응답의 `display_url`과 `thumbnail_url`을 사용한다. 메타데이터의 `id`는 글 ID와 별개로 발급한 32자리 16진수 문자열이고, `version`은 글의 현재 버전이다.

본문 저장과 첨부는 별도 명령이다. 일반 글 PATCH에 파일·저장 키·임의 URL을 섞어 보낼 수 없다. 작성자가 버전 2인 초안에 이미지를 붙이면 버전이 3이 된다. 버전 2로 다시 교체하면 편집 권한이 있는 동안은 409다. 편집자가 글을 승인한 뒤에는 독자가 현재 이미지를 볼 수 있고, 게시 권한이 없는 작성자의 교체는 403이 된다. 교체·연결 해제·글 삭제 후 이전 파일 URL은 404다. [Board 권한](SECURITY.md)과 [첨부 명령](../crates/nuages/src/resource/covers.rs)을 함께 적용한다.

## 수신과 변환 비용

[업로드 처리기](../crates/nuages/src/web/upload.rs)는 원래 요청에 경로별 한도를 적용한다. [Axum의 multipart 필드](https://docs.rs/axum/0.8.9/axum/extract/multipart/struct.Field.html#method.chunk)를 한 번 순회하며 실제 받은 바이트를 세고 [NamedTempFile](https://docs.rs/tempfile/latest/tempfile/struct.NamedTempFile.html)의 핸들에 기록한다. 파일명을 경로로 사용하지 않는다. 누락·중복·알 수 없는 필드와 잘못된 버전을 거부한다.

세션과 Origin을 먼저 검사한다. API는 본문을 읽기 전에 `X-CSRF-Token`을 확인한다. HTML은 크기를 제한해 임시 파일과 폼을 읽은 뒤 `csrf`를 확인한다. 글의 범위·편집 권한·기대 버전 검사를 통과해야 고비용 변환과 영구 저장을 시작한다. 변환 중에는 DB 연결과 쓰기 잠금을 잡지 않는다.

[ImageOptions 기본값](../crates/nuages/src/media/mod.rs)은 압축 파일, 디코딩한 픽셀과 두 출력의 비용을 따로 제한한다. 다음 값은 로컬 예제의 출발점이며 실제 장비의 처리량 보증은 아니다.

| 설정 | 기본값 | 적용 범위와 이유 |
| --- | --- | --- |
| `max_upload_bytes` | 8 MiB | 원본 파일 한 개의 수신량이다. 전체 요청에는 multipart 헤더·경계·폼 입력용 64 KiB를 추가한다. 일반 본문의 2 MiB 기본값과 별개다. |
| `App::read_timeout` | 30초 | 본문을 읽을 수 있는 시간이다. 이미지 변환과 커밋 시간은 포함하지 않는다. |
| `max_width`, `max_height`, `max_pixels` | 각 변 8,192 px, 총 16,000,000 px | 한쪽으로 지나치게 긴 이미지와 전체 픽셀 수를 각각 확인한다. |
| `max_decoded_bytes` | 128 MiB | 1,600만 픽셀 RGBA16 버퍼 하나는 128,000,000바이트다. 실제 색상 형식의 바이트 수를 디코딩 전에 검사한다. |
| `display_edge`, `thumb_edge` | 1,600 px, 320 px | 상세 화면과 미리보기에 맞춰 긴 변을 제한한다. 종횡비를 유지하고 작은 이미지는 확대하지 않는다. |
| `jpeg_quality`, `max_output_bytes` | 85, 파생본당 12 MiB | JPEG 품질과 인코딩 결과 크기를 제어한다. 재인코딩한 PNG가 원본보다 커져도 출력 한도를 넘으면 거부한다. |
| `max_concurrent`, `max_queued` | 처리 2건, 추가 대기 4건 | 한 리소스의 변환·저장 작업이 동시에 보유하는 버퍼와 대기량을 제한한다. 여유가 없으면 503이다. |
| `staging_ttl_secs` | 3,600초 | 중단된 쓰기, 미연결 파일과 중단된 삭제를 정리 대상으로 다시 판단하는 기한이다. |

[변환 코드](../crates/nuages/src/media/transform.rs)는 실제 바이트로 정적 JPEG·PNG를 판별하고 종료 표시와 디코딩 결과를 검사한다. PNG는 [애니메이션 여부](https://docs.rs/image/0.25.10/image/codecs/png/struct.PngDecoder.html#method.is_apng)도 검사한다. EXIF 방향을 적용한 뒤 새 인코더에 픽셀만 넘긴다. PNG 투명도는 유지하고 원본 EXIF·위치·기기 정보는 복사하지 않는다.

디코더의 [추가 할당 제한](https://docs.rs/image/0.25.10/image/struct.Limits.html)은 일부 코덱에서 최선 노력 방식이다. 128 MiB는 프로세스 전체 메모리 상한이 아니다. 압축 입력, 방향 변환, 리사이즈와 출력 버퍼가 더 필요하다. 변환 대기 제한은 업로드를 임시 파일로 받은 뒤 적용하므로 서버 전체의 임시 디스크 할당량도 별도로 관리해야 한다. 이미 시작된 [Tokio 블로킹 작업](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)은 요청 취소 뒤에도 끝까지 실행될 수 있다. 계산이 끝날 때까지 작업 슬롯을 유지하고, 취소된 요청이 변환 결과를 자동으로 글에 연결하지는 않는다.

## 저장·교체와 장애 복구

개발 서버는 `.local/media/objects/`를 사용한다. 서버가 발급한 임의의 저장 키와 공개 파일 ID는 서로 다르다. Unix에서는 저장 루트에 그룹·타인의 쓰기 권한이 있거나 객체 디렉터리에 그룹·타인 권한이 있으면 시작을 거부한다. 두 디렉터리 자체가 심볼릭 링크여도 거부한다. [LocalFileSystem](https://docs.rs/object_store/latest/object_store/local/struct.LocalFileSystem.html#symlinks)은 내부 심볼릭 링크를 따라갈 수 있으므로 저장 트리는 다른 사용자가 변경할 수 없게 하고 정적 웹 루트로 제공하지 않는다.

[SQLite 기록](../crates/nuages/src/media/schema.sql)과 [객체 저장](../crates/nuages/src/media/storage.rs)은 다음 순서로 연결한다.

1. 변환 후 `writing` 상태와 두 객체의 키·형식·치수·길이·SHA-256을 DB에 먼저 커밋한다. 각 키에 대응하는 전용 `.part` 파일을 새로 만들고 잠근다. 쓰기를 마치면 임시 소유 표식을 제거하고 파일을 디스크에 동기화한 뒤 [조건부 이동](https://docs.rs/object_store/0.14.3/object_store/trait.ObjectStoreExt.html#method.rename_if_not_exists)으로 기존 키를 덮어쓰지 않고 게시한다. 두 객체를 저장하면 `staged`로 바꾼다. 이때까지는 조회할 수 없다.
2. [글 변경 트랜잭션](../crates/nuages/src/resource/command.rs)에서 최신 계정·행·작업 권한과 버전을 다시 확인한다. 새 연결을 `linked`로 바꾸고 이전 연결을 `retired`로 표시한다. 변경된 글 버전과 필수 감사도 함께 커밋한다. 연결 해제나 글 삭제도 같은 트랜잭션 안에서 이전 파일을 정리 대상으로 표시한다.
3. 거부나 롤백이 확정되면 기존 글·버전·이미지를 유지하고 미연결 새 파일만 정리 대상으로 돌린다. 일부 객체만 저장된 경우와 프로세스 중단으로 남은 만료 건도 다시 확인할 수 있다. `commit_unknown`이면 즉시 삭제하거나 쓰기를 재시도하지 않는다. 먼저 글 버전, 현재 연결과 감사를 대조한다.
4. 커밋 후 정리를 시도한다. 실패했거나 작업이 중단됐으면 프로젝트에서 `cargo run -- cleanup`으로 재시도할 수 있다. 만료됐거나 정리를 기다리는 파일 중 현재 참조가 없는 건만 `deleting`으로 바꾼다. 이미 사라진 객체는 건너뛴다. 저장된 길이·해시가 다르면 객체를 제공하거나 지우지 않고 오류로 남긴다. 전체 디렉터리를 훑어 등록되지 않은 파일을 지우지 않는다.

중단된 쓰기는 DB에 기록된 키로 임시 경로를 다시 계산한다. `cleanup`은 잠금을 얻은 일반 파일 중 미완료 파일의 소유 표식이나 완성된 파일의 길이·해시가 일치할 때만 회수한다. 심볼릭 링크와 디렉터리, 표식을 쓰기도 전에 중단돼 소유를 확인할 수 없는 파일은 남기고 오류를 반환한다. 기존 저장 방식에서 남은 `#1` 같은 접미사의 파일도 이름만으로 지우지 않는다.

읽을 때마다 글의 가시성과 연결된 파일 ID를 검사한다. 객체를 읽은 후에도 현재 연결이 남았는지 확인한다. 응답에는 실제 이미지 형식, `X-Content-Type-Options: nosniff`와 `Cache-Control: private, no-store`를 설정한다.

## 주문과 첨부를 한 번에 저장하기

[Shop의 이미지 주문](../examples/shop/src/routes.rs)은 `.command_images::<Purchase>(ImageOptions::default())`로 연결 대상을 등록한다. `Route::post(...).with_image()`는 `multipart/form-data`로 JSON `data` 한 건과 이미지 `file` 한 건을 받는다. 일반 JSON 본문 제한은 `data`에 적용하고 파일과 전송 형식의 여유분은 따로 계산한다. 이 방식에서는 버전 입력이 필요한 Board용 폼을 쓰지 않는다.

계정과 CSRF를 확인한 뒤 제한된 임시 파일을 만들고, 앱에서 구매 자격을 확인한 뒤 이미지 변환과 준비를 진행한다. `Command::attach`가 실제 주문 트랜잭션에서 소유 행을 다시 검사한다. 링크·주문 내역·재고·감사·이벤트는 함께 반영된다. 취소나 중복으로 남은 준비 파일은 조건부 정리와 만료 시점의 `cleanup` 대상으로 둔다. 결과를 알 수 없는 커밋은 곧바로 삭제하지 않는다. 조회 시 주문 소유자와 현재 연결을 확인하고 DB 연결을 놓은 뒤 이미지를 읽는다.

`command_images::<M>`을 쓰면 M의 행과 파일 연결 해제를 한 트랜잭션에서 처리해야 한다. M이 다른 행을 참조하고 부모를 지울 때 DB가 M까지 자동으로 삭제하면 이 과정이 실행되지 않는다. 그래서 [앱을 구성할 때](../crates/nuages/src/app/access.rs) **이미지 소유 모델 자체의** `on_delete = Cascade`를 진단한다. `Restrict`를 사용해 소유 행을 먼저 명시적으로 삭제하거나, 참조만 비워도 된다면 선택 열에 `SetNull`을 사용한다. [소유 모델을 참조하는 자식](../crates/nuages/tests/storage/uuid_service.rs)의 전파 삭제는 계속 가능하다.

## 오류와 후속 범위

일반 [HTTP 오류 규칙](WEB.md)에 더해 수신 시간 초과는 408, 용량 초과는 413, 미지원 형식과 APNG는 415다. 손상된 이미지·치수나 픽셀 한도·출력 한도는 422로 구분한다. 변환 대기 포화와 일시적인 저장소 장애는 503이다. 이미 커밋한 글의 성공 여부는 이후 파일 정리의 성공 여부와 구분한다.

[라우터 통합 검사](../examples/board/tests/flows/covers.rs), [multipart 검사](../crates/nuages/src/web/upload.rs), [변환·저장 검사](../crates/nuages/src/media/tests.rs)가 서로 다른 실패를 다룬다. 대표 이미지의 외부 저장, 파일 공유, 추가 이미지 포맷, 전송 재개와 전역 디스크 할당량은 지원하지 않는다.

## P13 파일과 외부 저장소

`files`를 켜고 버전 필드가 있으며 쓰기를 허용하는 리소스에 [첨부 항목](../crates/nuages/src/attachments.rs)을 등록한다. 처음 등록하면 `migrations make`와 `migrations apply`로 `attachments` 모듈을 설치한다. `images`는 별도로 선택할 수 있다.

```rust
let events = Resource::<Event>::new()
    .name("agenda.events")
    .api("/api/events/")
    .attachment(Attachment::new("application", 2, 1024 * 1024,
        |_, actor| actor.is_some_and(schedule_staff)).label("신청서"))
    .attachment(Attachment::new("poster", 1, 2 * 1024 * 1024,
        |_, _| true).label("포스터"));
```

위 예에서는 **행사를 볼 수 있는 사람**이 포스터를 받는다. 신청서는 그중 `schedule_staff`를 통과한 사람만 목록과 원문을 볼 수 있다. 변경에는 해당 항목의 읽기 권한과 소유 행의 `Action::Edit`이 모두 필요하다. `.allow_write(...)`로 더 좁힐 수 있다. 조직 경로에는 현재 회원 자격도 필요하다. 한 앱에서 같은 저장 테이블의 한 항목을 여러 리소스가 중복 등록할 수 없다.

| 요청 | 결과 |
| --- | --- |
| `GET /api/events/{id}/files/` | 현재 `version`과 허용된 `files` 목록을 반환한다. 각 파일에는 `id`, `slot`, `name`, 바이트 수 `size`, 내려받기 주소 `url`이 있다. |
| `POST /api/events/{id}/files/` | multipart에 `version`과 한 개 이상의 파일을 보낸다. 신청서 두 개는 `application`을 두 번 보내고 포스터는 `poster`로 보낸다. **전송한 항목의 기존 파일을 모두 교체**하고 생략한 항목은 유지한다. 200 응답은 새 버전과 이번에 저장한 파일만 담는다. 저장한 결과를 읽을 수 없으면 204다. |
| `GET /api/events/{id}/files/{file_id}/` | 현재 연결된 파일을 `application/octet-stream`과 `Content-Disposition: attachment`로 내려받는다. 교체된 주소나 숨겨진 파일은 404다. |
| `DELETE /api/events/{id}/files/{file_id}/?version=2` | 지정한 파일 한 개만 해제한다. 204 응답 후 다음 쓰기 전에 버전을 다시 읽는다. |

API 변경 요청에는 세션, Origin, `X-CSRF-Token`이 필요하다. `.pages()`를 함께 등록하면 기본 상세 화면에서 같은 권한으로 저장과 삭제를 할 수 있다. 파일명 아래에서 항목과 용량을 확인하고 해당 파일의 삭제 메뉴를 열어 확정한다. 화면은 정확히 나누어떨어지는 크기만 MiB나 KiB로 표시하며, API의 크기는 항상 바이트다. [HTTP 처리기](../crates/nuages/src/resource/files.rs)는 다운로드 전후에 계정·조직·행·현재 파일을 확인한다. 공개 포스터도 앱을 거쳐 제공하며, 응답은 `private, no-store`와 `nosniff`를 사용한다. 저장 디렉터리나 버킷을 정적 웹 루트로 열지 않는다.

### 예약 안내와 파일 수명

백그라운드 작업은 수신자의 내부 계정 ID와 업무가 커밋됐을 때의 버전을 사용한다. `app.attachments_for(actor.id, AttachmentRef { resource, owner, version, slot, organization })`는 해당 항목의 파일을 반환한다. 한 파일만 지정할 때는 `app.attachment_for(actor.id, reference, file_id)`를 쓴다. 두 메서드는 비동기다. `owner`와 `organization`에는 경로에서 쓰는 키 문자열을 넣고 조직 경로가 없으면 `None`을 쓴다. 계정 비활성화·권한 회수·버전 변경 후에는 이전 작업이 대체 파일을 가져가지 못한다. 이미 보낸 메일의 사본은 회수할 수 없으므로 발송 후에도 권한 회수가 필요하면 앱의 다운로드 링크를 전달한다.

[저장 기록](../crates/nuages/src/attachments/ledger.rs)은 객체 쓰기 전에 임의의 저장 키와 길이·SHA-256을 기록한다. 파일을 모두 준비한 뒤 잠근 행에서 권한과 버전을 다시 확인한다. 연결·이전 파일 해제·소유 행 버전·모델이 요구한 감사(`files.set`, `files.remove`)를 함께 커밋한다. 다른 리소스에서 소유 행을 삭제해도 연결을 해제한다. 버전 충돌은 409이며 기존 파일을 유지한다. `commit_unknown`이면 재전송 전에 목록과 감사를 확인한다.

정리가 지연돼도 커밋한 변경은 유지한다. `Application::cleanup().await` 또는 앱의 `cleanup` 명령으로 만료된 미연결 파일과 삭제 중단 건을 다시 정리한다. 저장이 확인된 객체가 이미 없으면 삭제를 완료한다. 길이나 해시가 다른 객체는 제공하거나 지우지 않는다. DB와 저장소는 같은 시점에 백업하고 복원한다.

### 용량과 공급자 선택

- 예제의 한도는 신청서 2개에 각각 1 MiB, 포스터 1개에 2 MiB다. [수신 처리기](../crates/nuages/src/attachments/upload.rs)는 실제 받은 바이트와 개수를 검사한다. 요청 한도는 등록한 개수와 크기의 곱을 합한 값에 multipart 헤더·폼용 64 KiB를 더한다. 용량 초과는 413, 개수 초과·빈 파일·잘못된 이름은 422다. 파일명은 경로 문자와 유니코드 줄·문단 구분 문자를 포함하지 않는 UTF-8 255바이트 이내로 받는다. 원본을 변환하지 않으며 MIME이나 확장자로 형식을 보증하지 않는다. 앱이 형식을 제한하려면 `.validate_reader(...)`로 내용을 읽어 검사하거나 작은 파일에 `.validate(...)`를 사용한다.
- `FileStorage::local().memory_threshold_bytes(256 * 1024).max_concurrent(4).staging_ttl_secs(3600)`이 기본값이다. 요청 하나에서 모든 문서가 **합쳐서** 메모리에 보관할 수 있는 원본 버퍼를 정한다. 남은 예산을 넘긴 문서는 익명 임시 파일을 사용하고 0은 항상 임시 파일을 선택한다. 업로드와 다운로드의 동시 처리 자리가 없으면 503이다. 이 설정은 파일 허용 크기나 프로세스 전체 메모리 상한을 정하지 않는다. 수신 시간은 `App::read_timeout`으로 정한다. 중단된 쓰기를 회수하는 유예 시간은 저장소의 최장 전송 지연을 감안해 정한다.
- 기본 저장소는 `.local/files/objects/`이다. 로컬 쓰기는 임시 파일을 잠그고 조건부 하드 링크를 만든다. DB에 저장 성공을 기록할 때까지 임시 링크도 유지한다. `s3` 기능에서는 `app.file_storage(FileStorage::s3(endpoint, bucket, region, access_key, secret_key)?)`로 [S3 호환 저장소](../crates/nuages/src/attachments/provider.rs)를 선택한다. HTTPS를 사용하며 시험용 루프백 IP에서만 HTTP를 허용한다. 전용 비공개 버킷과 경로 방식 주소, 조건부 PUT, 사용자 메타데이터 보존, 단일 객체 GET·DELETE가 필요하다. 메모리에 남은 작은 파일은 기존 조건부 PUT을 쓴다. 임시 파일은 [동일한 저장소의 요청 서명](../crates/nuages/src/attachments/provider/remote.rs)으로 길이·원본 지문·소유 표식과 `If-None-Match: *`를 지정해 한 번의 PUT으로 전송한다. 리디렉션과 자동 재시도를 끄고 자격 증명이나 서명을 URL에 넣지 않는다. 두 경로 모두 PUT 후 다시 읽어 소유 표식과 내용을 검사한다. 자동 데이터 이전, 공개 서명 URL, 분할 전송 재개는 제공하지 않는다.

전송 직전과 처리 기한을 연장할 때마다 모든 파일의 유효한 예약을 확인한다. 하나라도 만료되면 다음 파일을 보내지 않는다. 전송 전 만료된 예약은 DB에서만 지운다. **전송 결과가 불명확하면** 만료 후에도 객체가 없다는 이유로 기록을 지우지 않는다. 파일명은 제거하고 다음 `cleanup`에서 늦게 도착한 객체의 소유권을 대조한다. S3는 객체 메타데이터, Unix 로컬은 잠근 임시 파일과 같은 파일인지 확인한다. 확인할 수 없으면 자동 삭제하지 않으므로 늦은 전송이 없을 때도 기록이 남을 수 있다.

처음 시작할 때 DB를 하나의 저장소와 연결한다. 아직 첨부가 없거나 모두 삭제한 경우도 다른 로컬 디렉터리나 다른 버킷으로 시작할 수 없다. 로컬은 임의 식별자 `.local/files/store-id`를, S3는 엔드포인트와 버킷 이름의 해시를 사용한다. DB에 절대 경로나 자격 증명을 저장하지 않는다. 로컬 백업은 DB와 **식별자를 포함한 `.local/files/` 전체**를 같은 시점에 복사한다. 복원 경로는 바꿀 수 있다. 식별자만 복사해 별개 저장소를 같은 DB에 연결하지 않는다.

[라우터·권한·교체 검사](../crates/nuages/tests/storage/attachments.rs)와 [생성 충돌 검사](../crates/nuages/src/attachments/tests.rs)의 S3 경로는 별도 실행한다. 루프백 시험 서버와 전용 버킷에 `NUAGES_TEST_S3_ENDPOINT`, `NUAGES_TEST_S3_BUCKET`, `NUAGES_TEST_S3_ACCESS_KEY`, `NUAGES_TEST_S3_SECRET_KEY`를 지정한다. 시험 리전은 `us-east-1`이다. 호환 서버 결과를 다른 공급자의 보증으로 확대하지 않는다.

[후속 작업](TASKS.md)에서 [Agenda](../examples/agenda/src/delivery.rs)처럼 `ctx.files(Reservation::INSTRUCTIONS).await?`를 호출하면 모델 타입까지 확인한다. 기존 문자열 슬롯을 쓰는 `ctx.attachments("instructions").await?`도 지원한다. 두 방법 모두 해당 작업을 만든 리소스·레코드·버전과 현재 사용자의 접근 권한으로 그 항목만 읽는다. 새 버전의 파일로 바꿔 보내거나 원래의 권한을 가정하지 않는다. 서버 DB의 저장 동작은 `./db verify pg mysql --files`로 선택한다.

### 큰 첨부를 읽고 검증하기

[수신과 다운로드](../crates/nuages/src/attachments/transfer.rs)는 한 문서를 여러 조각으로 처리한다. 요청 본문을 읽을 때는 파일별 크기와 개수를 계속 검사한다. 문서 하나가 메모리 기준을 넘으면 그 문서의 원본만 임시 파일로 옮긴다. 마지막 핸들이 닫히면 운영체제가 임시 파일을 회수한다. 로컬에 게시할 때는 DB에 먼저 예약한 잠금 파일로 복사한 뒤 기존 조건부 연결과 실패 복구 절차를 사용한다. 큰 업로드에서는 수신용 임시 파일과 게시용 파일이 동시에 존재할 수 있다. 동시 요청 수에 맞춰 임시 볼륨 용량과 열린 파일 수를 계획한다. 임시 디렉터리가 메모리 파일 시스템인 환경은 그 비용도 확인한다.

문서 내용 검사는 행 권한과 기대 버전을 확인한 뒤 DB 연결을 놓고 수행한다. `.validate_reader(...)`는 처음부터 읽을 수 있는 `std::io::BufRead`를 넘긴다. 검사기가 앞부분만 읽어도 게시 직전에 파일 전체를 다시 읽을 수 있다. `.validate(...)`는 기존대로 한 파일의 전체 바이트가 필요하며 두 검사를 모두 등록하면 둘 다 통과해야 한다. [Agenda](../examples/agenda/src/delivery.rs)는 64 KiB를 기준으로 정하고 확정 안내문의 UTF-8과 제어 문자를 줄 단위로 확인한다.

HTTP 다운로드와 `Application::attachment_stream_for`는 전체 길이와 SHA-256이 일치한 뒤 계정·조직·소유 행·버전·파일 접근을 다시 확인한다. 첫 바이트가 나오기 전에 전체 읽기가 한 번 필요하다. 응답 중에 매 조각마다 DB에 재접속하지 않는다. 전송을 시작한 뒤 권한이 바뀌면 이미 승인한 응답을 회수할 수 없다.

- 큰 로컬 객체는 검증한 파일 핸들을 유지한다. 첫 검사에서 64 KiB당 지문 32바이트를 남기고 응답의 각 조각을 다시 비교한다. 다른 프로세스가 내용을 바꿔도 일치하지 않는 조각은 내보내지 않는다. 파일 크기만큼 임시 디스크에 다시 쓰는 대신 두 번 읽는 비용이 든다. 지문 목록도 같은 메모리 기준을 넘으면 임시 파일을 쓴다.
- 큰 외부 객체는 소유 표식을 확인하고 한 번의 GET으로 수신한 뒤 익명 임시 파일에서 응답한다. 전송 중 저장소 장애나 변조를 성공한 짧은 응답으로 처리하지 않는다.
- 요청과 그 요청의 파일 작업이 동시 처리 자리 하나를 공유한다. 응답을 끝까지 읽거나 중간에 닫으면 다음 조각을 읽지 않는다. 진행 중인 임시 파일 쓰기·검증·로컬 복사·동기화·조건부 게시 등은 요청 취소 후에도 작업이 끝날 때까지 자리를 유지한다. 취소된 요청의 파일이 이미 예약됐으면 기존 만료·정리 규칙을 적용한다. [취소와 정리 검사](../crates/nuages/src/attachments/tests.rs)는 실제 파일을 잠근 상태에서 요청을 끊고 쓰기 완료 전후의 처리 자리와 만료 후 회수를 확인한다.
- 서버는 응답을 보내는 동안 DB 연결을 보유하지 않는다. `attachment_for`와 `attachments_for`는 메일처럼 원본 바이트가 필요한 작업을 위해 전체 파일을 반환한다.

```rust
let mut file = app.attachment_stream_for(account_id, reference, file_id).await?;
while let Some(chunk) = file.next_chunk().await? {
    destination.write_all(&chunk).await?;
}
```

위 예시의 `destination`은 `tokio::io::AsyncWriteExt`로 쓰는 대상이다. 응답을 직접 구성할 때는 `Response::stream_attachment("export.bin", file.into_chunks())?`로 조각을 전달할 수 있다. 앱이 파일명과 전달 대상을 결정하며 저장소 키는 노출하지 않는다.

### 첨부 전송 측정값 읽기

[대용량 비교](../crates/nuages/src/client/attachments.rs)는 같은 구현에 전체 보관 설정과 128 KiB 설정을 차례로 적용한다. 4 MiB 문서 두 개를 하나의 요청으로 생성하고 SQLite와 로컬 저장소를 쓴다. `NUAGES_FILES_TRANSFER`의 시간 단위는 마이크로초다.

| 출력 | 측정 범위 |
| --- | --- |
| `retained_buffer_bytes`, `retained_spill_bytes` | 수신 직후 원본 바이트를 가진 벡터들의 할당 용량 합계다. 임시 파일로 옮긴 문서는 0으로 센다. |
| `receive_buffer_us`, `receive_spill_us` | 각 설정에서 multipart 수신 함수를 한 번 호출한다. 조각 생성·파싱·지문 계산과 필요할 때 임시 파일 쓰기를 포함한다. |
| `router_upload_us` | 128 KiB 설정에서 실제 라우터 요청부터 권한과 내용 검사, 수신·게시·DB 반영, 응답 JSON 해석까지 잰다. 게시만의 비용은 따로 재지 않는다. |
| `collected_bytes`, `largest_chunk_bytes` | 한 문서의 전체 반환 길이와 스트림 사용자가 받은 가장 큰 조각의 길이다. |
| `collect_us` | `attachment_for`가 전체 문서를 반환할 때까지 잰다. 호출자의 내용 대조와 지문 계산은 이후에 한다. |
| `verify_us`, `stream_total_us` | 두 값 모두 `attachment_stream_for` 호출부터 시작한다. 첫 값은 권한 재검사와 객체 검증을 거쳐 스트림을 얻을 때까지다. 전체 시간에는 끝까지 읽고 호출자가 각 조각을 해시에 넣는 비용도 포함한다. |
| `restart_us` | 같은 프로세스에서 기존 앱을 닫은 뒤 `Project::start`로 다시 여는 시간이다. |

버퍼와 조각의 크기만으로 프로세스 최대 상주 메모리나 물리 디스크 쓰기량을 알 수 없다. 전체 읽기와 스트리밍은 호출자가 수행하는 작업과 실행 시점이 다르므로 시간 비율을 성능 개선율로 해석하지 않는다. 별도로 실제 라우터에서 전송 중단, 한 개뿐인 DB 연결과 동시 전송 자리의 반환도 확인한다.

```sh
cargo test --locked -p nuages --lib --features files attachments:: -- --nocapture
```

### 로컬 저장소를 다른 경로로 옮기기

같은 앱의 로컬 저장소를 다른 프로젝트 경로로 옮길 때는 [DB 백업과 복원](OPERATIONS.md#백업과-복원)과 [Gallery 복구 연습](RECOVERY.md#경로를-옮길-때-확인할-파일)을 함께 참고한다.

1. 변경 요청과 HTTP 서버의 내장 작업자, 독립 워커 및 정리 명령을 멈추고 진행 중인 쓰기와 외부 전달을 확인한다. DB, 변경 이력, `.local/media/`와 `.local/files/` 전체를 같은 시점에 백업한다. 비공개 디렉터리 권한과 `store-id`를 보존한다.
2. 다른 DB와 분리한 새 위치에 원래 상대 경로를 유지해 복원한다. 이미지에는 표시용과 축소본 두 객체가 필요하다. 첨부 저장소 식별자 검사는 개별 파일 내용까지 보증하지 않는다. 연결이 거부되면 일치하는 DB·저장소 쌍부터 찾는다. 식별자만 복사하거나 DB 값을 수정해 연결하지 않는다.
3. 백업 후 철회된 권한을 대조하고 외부 발송을 막은 상태에서 파일 목록, 기존 URL, 공개·비공개 응답과 원래 바이트를 검사한다. 경로를 바꾸면 서버의 외부 출처가 그대로인지도 확인한다. [이미 전달된 작업](RECOVERY.md#외부에-이미-전달된-작업)은 영수증과 대조한 뒤 대상 서버의 작업자만 재개한다.
4. 새 위치에서 쓰기를 재개한 다음에는 기존 스냅샷에 새 변경이 없다. 되돌릴 때는 먼저 다시 쓰기를 중지하고 이후의 DB·파일·외부 작업을 대조한다. 원본과 복원본이 같은 쓰기 가능한 객체 디렉터리를 공유하지 않도록 한다.

이 절차는 로컬 경로 이동을 다룬다. 다른 버킷이나 공급자로의 자동 전환과 동시 쓰기를 지원하지 않는다.
