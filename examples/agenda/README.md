# Agenda · 행사 안내와 편집

[행사 모델과 앱](src/lib.rs) 하나로 직원용 일반 폼, 관리자, JSON API와 방문자용 [공개 안내](src/guide.html)를 만든다. P6의 예제는 행사 등록·수정과 공개 조회까지 제공한다. 참여 신청·결제·좌석 예약은 후속 단계다.

## 빈 프로젝트에서 실행하기

저장소 루트에서 시작한다. 이 예제는 로컬 SQLite를 사용한다. 다른 앱의 `DATABASE_URL`과 `NUAGES_ORIGIN`이 설정되어 있다면 이 터미널에서 해제한다. 이미 만든 이력이 있다면 `make`는 같은 파일을 다시 만들지 않는다.

```sh
cd examples/agenda
cargo run --locked -- migrations make
cargo run --locked -- migrations plan
cargo run --locked -- migrations apply
NUAGES_BIND=127.0.0.1:18788 cargo run --locked -- run
```

1. [회원가입](http://127.0.0.1:18788/auth/signup/)에서 개발용 계정 `organizer`를 만든다. 같은 저장소의 새 터미널에서 아래 명령으로 해당 계정에 직원 자격과 편집 권한을 준다. `editors` 그룹 전체에 이 권한이 부여되므로 격리된 예제 DB에서 실행한다.

   ```sh
   cd examples/agenda
   cargo run --locked -- manage staff organizer agenda.manage
   ```

2. [로그인](http://127.0.0.1:18788/auth/login/)한 뒤 [항목 추가](http://127.0.0.1:18788/events/new/)에서 행사명 `Sunset live quartet`, 분야 코드 `jazz`, 장소 `소극장`을 입력한다. 좌석 수·내부 메모는 비우고 승인 여부는 미결정으로 저장한다.
3. 수정 화면에서 제목만 바꾸고 다시 연다. 좌석 수와 메모는 값 없음, 승인 여부는 미결정으로 유지된다. 좌석 수 0과 거절은 각각 값 없음과 구별된다. 빈 메모는 입력란 아래의 선택기로 값 없음 또는 빈 문자열을 지정할 수 있다. [입력 규칙](../../docs/MODELS.md#p6-선택-입력의-저장-의미)
4. [관리자](http://127.0.0.1:18788/admin/events/)에서 승인 여부를 **예**로 변경한다. [분야별 안내](http://127.0.0.1:18788/guide/jazz/)와 [JSON 목록](http://127.0.0.1:18788/api/guide/jazz/)은 로그인 없이도 볼 수 있다. 제목에 소문자 `live`를 남겼다면 [검색](http://127.0.0.1:18788/guide/jazz/?q=live)에도 나온다. 검색은 대소문자를 구분한다.
5. 미결정 또는 아니요로 바꾼 뒤 같은 주소를 다시 연다. 직원이 공개 안내를 보더라도 해당 행사가 표시되지 않는다.

## 어떤 경로를 누가 읽는가

| 주소 | 동작 |
| --- | --- |
| `/events/`, `/api/events/` | 방문자는 승인된 항목을 읽는다. 직원 자격과 `agenda.manage` 권한을 모두 가진 사람만 전체 항목과 내부 메모를 보고 작성·수정·삭제할 수 있다. |
| `/admin/events/` | 같은 편집자만 관리 화면에 들어간다. 일반 폼과 같은 권한·버전·감사 규칙을 사용한다. |
| `/guide/{slug}/`, `/api/guide/{slug}/` | 모든 방문자에게 같은 승인 범위와 조회 스키마를 제공한다. 공개 JSON에는 ID·행사명·장소·좌석 수만 담는다. 선택 검색어 `q`와 양의 페이지 번호 `page`를 받는다. |
| `/performances/`, `/api/performances/`, `/admin/performances/` | 편집자가 행사에 [공연](src/performances.rs)을 등록한다. 행사 ID, 공연일 `2028-02-29`, 현지 입장 시각 `17:50`을 입력하고 선택 시작 일시에는 `2028-02-29T18:30:00+09:00`처럼 오프셋을 붙인다. 응답은 UTC다. `fee_usd`는 티켓당 USD 요금 조정이다. `-1.50`은 1달러 50센트 할인이다. [좌석 배치](../../docs/DATABASES.md#json-문서와-없는-값) 폼에는 `{"row":"A"}`, API에는 `"seating":{"value":{"row":"A"}}`를 사용한다. |
| `/openapi.json` | 명시적으로 등록한 JSON API의 경로·인증·입출력이다. HTML 안내와 내부 메모가 공개 안내 응답에 포함되지 않는다. |

분야 코드는 안내 주소에서 영문자·숫자·하이픈·밑줄을 허용하는 `slug`다. 예제의 저장 열은 일반 문자열이므로 주소에 맞는 코드를 입력한다. 임의의 한글 경로 인자를 받는 방법은 [문자열 경로와 쿼리](../../docs/WEB.md#p6-공개-경로와-입력-선언)를 참고한다.

## API 전용 앱

저장한 SQLite 데이터와 이력은 그대로 두고 기본 서버를 중지한 뒤 `examples/agenda`에서 실행한다. HTML·관리 화면은 등록되지 않는다. 기본 서버와 API 전용 서버 모두 Node.js가 필요 없다.

```sh
NUAGES_BIND=127.0.0.1:18788 cargo run --locked --no-default-features --features sqlite -- run
```

[사용자 흐름 검사](tests/agenda.rs)는 임시 SQLite 파일과 실제 앱 라우터를 사용한다. 해당 동작만 확인할 때는 `cargo test --locked -p agenda --test agenda`를 사용한다.
