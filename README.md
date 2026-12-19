# Rust Web Framework

Rust 모델 하나에서 시작해 HTML 화면, JSON API, 관리자 기능을 함께 만들 수 있는 오픈소스 **풀스택 웹 프레임워크**를 설계한다. 앱은 필요한 화면과 API를 선택한다. 자동 생성한 화면, 직접 작성한 뷰, 관리 명령은 같은 앱의 조회·권한·저장 규칙을 쓴다.

**현재는 설계 단계다.** 이 저장소에는 제품 소스, 설치할 패키지, 실행 중인 CI가 없다. 이전에 만든 게시판은 설계 가설을 확인한 별도 실험이다. 제품의 정식 영어 이름은 보류했다. 문서의 `fw`는 설명용 Rust 경로와 명령 표기다.

**지원할 범위**는 프레임워크로 만든 앱이다. React를 별도로 운영하면서 우리 서버에서 JSON만 제공해도 된다. 기존 Axum 서버에 ORM만 설치하는 방식이나 독립 ORM 패키지는 지원 범위에서 제외한다. [이유와 비용](docs/DECISIONS.md)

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
            .admin(Admin::at("/admin/articles/")),
    )
    .get("/api/mine/", views::mine)
    .run()
```

한 글을 쓰는 세 경로가 있어도 작성자 결정, 필드 접근, 버전 검사와 감사 저장은 한 곳에서 처리한다. 기본 앱의 코드는 DB 드라이버나 HTTP 실행기의 구체 타입을 요구하지 않는다.

## 어디서 시작할까

| 목적 | 읽을 문서 |
| --- | --- |
| 결정된 범위, 미정 항목과 첫 릴리스 목표 | [제품 결정](docs/DECISIONS.md) |
| 다음 개발 세션의 출발점 | [구현 순서와 완료 기준](docs/ROADMAP.md) |
| 사용자 코드와 패키지 경계 | [공개 API](docs/API.md) · [아키텍처](docs/ARCHITECTURE.md) |
| 모델·ORM·스키마·폼 | [모델과 데이터 표현](docs/MODELS.md) |
| PostgreSQL·MySQL·SQLite, 트랜잭션과 마이그레이션 | [다중 DB 설계](docs/DATABASES.md) |
| 라우팅·뷰·HTML·API·관리자·React | [웹 인터페이스](docs/WEB.md) |
| 인증·권한·조직·감사 | [접근 제어와 무결성](docs/SECURITY.md) |
| 개발 중 피드백, PR 검사, 비용과 성능 | [검증과 CI](docs/DELIVERY.md) |
| 이전 실험 결과, 한계와 원자료 | [연구 근거](docs/RESEARCH.md) |

## 개발 원칙

- 첫 모델은 계정이 필요 없는 Tag다. 그다음 게시판과 상품·주문 앱에서 실제 사용을 확인한다. 각 작업에서는 이미 구현한 기능 중 영향받는 경로를 선택한다.
- 작은 변경은 작은 검사로 끝낸다. 수정할 때마다 모든 DB·운영체제·빌드 모드를 실행하지 않는다. 권한 우회, 데이터 손상, 롤백 실패 위험은 해당 실제 환경에서 확인한다.
- 앱 코드, HTTP 동작, 저장 데이터와 운영 방식의 호환성을 함께 본다. 내부 구현은 근거가 있으면 바꾼다.
- 문서상 채택, 실험에서 확인한 동작, 이 저장소에서 구현한 기능, 배포를 서로 구분한다.
