# Desk Kit · 두 앱에서 재사용하는 직원 공지

[Supply](../supply/README.md)와 [Board의 댓글 앱](../board/README.md)이 공유하는 소비자 모듈이다. [공지 모델과 등록 코드](src/lib.rs)는 계정, 조직, ERP 테이블 없이 호스트의 계정과 DB를 사용한다. 각 앱이 따로 실행되면 공지와 권한도 각 DB에 따로 저장된다.

## 호스트에 연결하기

호스트가 `nuages`의 DB 기능을 선택하고 기본 정수 키 계정을 등록한다. `desk-kit`에 `html`을 켜면 관리자, 전용 요약 화면, CSS가 포함된다. API 전용 구성에서는 `desk-kit`의 기본 기능을 끈다. 앱을 구성할 때 한 번 설치한다.

```rust
let app = App::new("Office").accounts(Accounts::username());
let app = desk_kit::install(app).admin_site("/admin/");
```

관리 홈은 호스트에서 한 번만 등록한다. 최초 설치 시 해당 앱의 작업 디렉터리에서 `migrations make`와 `migrations plan`으로 변경을 확인한 뒤 `migrations apply`를 실행한다.

## 권한과 작업

[기본 직원 권한](../../crates/nuages/src/resource/permission.rs)을 선택한 모델은 `desk.Notice`다. 직원 자격과 `desk.Notice.view`가 필요하다. 다음 권한 중 맡은 작업만 추가한다.

| 권한 | 허용되는 작업 |
| --- | --- |
| `desk.Notice.view` | 공지 열람, 목록 검색, 게시 여부 필터, 상세 변경 이력과 요약 |
| `desk.Notice.add` | 새 공지 작성 |
| `desk.Notice.change` | 본문 수정과 게시 여부 변경 |
| `desk.Notice.delete` | 공지 삭제 |

게시한 공지도 열람 권한이 있는 직원에게만 보인다. 기본 게시값은 `false`다. 생성·수정·삭제 시 변경 기록이 같은 트랜잭션에 남는다.

- `/admin/notices/`에서 공지를 관리한다. [공지 현황](src/summary.html) 경로는 `/admin/notices/pages/summary/`다. 전체·게시 중·초안 수를 누르면 해당 목록으로 돌아간다.
- `/api/notices/`에 `{"title":"점검 안내","body":"금요일에 점검합니다.","published":false}`를 POST한다. 변경 시 현재 `version`을 보낸다. API에도 동일한 권한을 적용한다.
- 신뢰하는 터미널에서 실행 파일에 `app desk.summary --help` 또는 `app desk.summary <username>`을 전달한다. 명령은 DB에서 기존 계정의 현재 권한을 확인하며 새 권한을 부여하지 않는다. 예를 들어 게시된 공지 1건과 초안 1건이면 `total=2 published=1 drafts=1`이 출력된다.

## 공용 프랑스어 문구

`desk-kit/french`를 선택하고 `/admin/notices/pages/summary/?lang=fr`을 열면 [같은 번역 팩](src/french.rs)이 두 앱의 현황 화면과 기본 버튼·필드·오류·비밀번호 재설정 메일에 적용된다. 직접 지정한 한국어 그룹 이름과 별도 도움말 등 일부 문구는 유지된다. 같은 앱에 `fr`을 두 번 등록하지 않는다.
