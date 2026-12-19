# Rust Web Framework

Rust 모델 하나에서 시작해 HTML 화면, JSON API, 관리자 기능을 함께 만들 수 있는 오픈소스 **풀스택 웹 프레임워크**를 설계한다. 앱은 필요한 화면과 API를 선택한다. 자동 생성한 화면, 직접 작성한 뷰, 관리 명령은 같은 앱의 조회·권한·저장 규칙을 쓴다.

**현재는 프레임워크 설계 단계다.** 로컬 DB 도구 `./db`는 지금 실행할 수 있다. 프레임워크 본체와 Cargo 패키지, 제품 CLI와 원격 CI는 아직 없다. 이전 게시판은 별도 실험이다. 정식 영문 이름은 보류했으며 `fw`는 목표 API의 예시용 별칭이다.

**지원할 범위**는 프레임워크로 만든 앱이다. React를 별도로 운영하면서 우리 서버에서 JSON만 제공해도 된다. 기존 Axum 서버에 ORM만 설치하는 방식이나 독립 ORM 패키지는 지원 범위에서 제외한다. [이유와 비용](docs/DECISIONS.md)

## 첫 목표는 작동하는 게시판

**작성자가 웹 폼에서 글을 만들고, 직원이 관리자 화면에서 승인한 글을 다른 사용자가 JSON으로 읽는다.** 같은 프로젝트에서 CLI·마이그레이션·ORM·인증·폼·API·관리자를 함께 연결한다. 작성자 없는 `Tag`의 스키마 변경도 병행한다. 대표 이미지, 비밀번호 복구 메일, 번역과 React 예제는 준비된 부분부터 같은 앱에 붙인다.

[첫 데모와 초기 구현 범위](docs/ROADMAP.md) · [AI 병렬 분담과 합류 순서](docs/DELIVERY.md) · [파일과 이미지 처리](docs/FILES.md)

## 로컬에서 바로 시작하기

기본은 Mac의 Rust·Cargo와 SQLite다. 서버 DB가 필요한 경우에만 OrbStack에서 해당 버전을 켠다. 기존 PostgreSQL `5432`와 MySQL `3306`은 사용하지 않는다.

```sh
./db test sqlite          # 서버 없이 바로 확인

./db up pg               # PostgreSQL 17만 시작
./db test pg             # 임시 DB에서 테이블 변경과 롤백 확인
./db status
./db stop pg             # 개발 데이터 보존
```

MySQL 8.4는 `pg` 대신 `mysql`을 사용한다. 둘 다 필요하면 `./db up pg mysql`로 시작하고 `./db stop all`로 이 프로젝트의 서버만 종료한다. [버전 선택·접속·격리 테스트](docs/LOCAL_DEVELOPMENT.md) · [첫 풀스택 앱](docs/ROADMAP.md)

## 사용자가 작성하게 될 코드

다음은 목표 문법의 일부다. [회원가입과 게시판 전체 흐름](docs/API.md)에는 모델, 폼, 쿼리, 사용자별 권한, 직접 작성한 뷰, 게시 승인과 관리 화면을 연결해 두었다.

```rust
App::new("Board")
    .accounts(Accounts::username().signup().password_confirmation())
    .mount(
        Resource::<Article>::new()
            .name("board.articles")
            .pages("/articles/")
            .api("/api/articles/")
            .action(PUBLISH, "publish", publish)
            .admin(Admin::at("/admin/articles/").action(PUBLISH)),
    )
    .get("/api/mine/", views::mine)
    .run()
```

한 글을 쓰는 세 경로가 있어도 작성자 결정, 필드 접근, 버전 검사와 감사 저장은 한 곳에서 처리한다. 기본 앱의 코드는 DB 드라이버나 HTTP 실행기의 구체 타입을 요구하지 않는다.

## 어디서 시작할까

| 목적 | 읽을 문서 |
| --- | --- |
| 결정된 범위, 미정 항목과 첫 릴리스 목표 | [제품 결정](docs/DECISIONS.md) |
| 개발 준비와 서버 DB 선택, 테스트 명령 | [로컬 개발 환경](docs/LOCAL_DEVELOPMENT.md) |
| 다음 개발 세션의 출발점 | [구현 순서와 완료 기준](docs/ROADMAP.md) |
| 사용자 코드와 패키지 경계 | [공개 API](docs/API.md) · [아키텍처](docs/ARCHITECTURE.md) |
| 모델·ORM·스키마·폼 | [모델과 데이터 표현](docs/MODELS.md) |
| PostgreSQL·MySQL·SQLite, 트랜잭션과 마이그레이션 | [다중 DB 설계](docs/DATABASES.md) |
| 라우팅·뷰·HTML·API·관리자·React | [웹 인터페이스](docs/WEB.md) |
| 첨부 권한·저장·이미지 변환과 정리 | [파일과 이미지](docs/FILES.md) |
| 인증·권한·조직·감사 | [접근 제어와 무결성](docs/SECURITY.md) |
| 병렬 작업, 변경별 검사와 CI 비용 | [개발과 CI](docs/DELIVERY.md) |
| 이전 실험 결과, 한계와 원자료 | [연구 근거](docs/RESEARCH.md) |

## 개발 원칙

- 한 앱의 실제 사용 흐름을 작게 연결한다. 독립된 작업은 병행하고 공유하는 타입·권한·저장 의미의 담당은 한 곳으로 정한다. 두 번째 앱인 상품·주문에서 범용성을 확인한다.
- 작은 변경은 작은 검사로 끝낸다. 수정할 때마다 모든 DB·운영체제·빌드 모드를 실행하지 않는다. 권한 우회, 데이터 손상, 롤백 실패 위험은 해당 실제 환경에서 확인한다.
- 앱 코드, HTTP 동작, 저장 데이터와 운영 방식의 호환성을 함께 본다. 내부 구현은 근거가 있으면 바꾼다.
- 문서상 채택, 실험에서 확인한 동작, 이 저장소에서 구현한 기능, 배포를 서로 구분한다.
