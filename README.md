# Nuages

**The full-stack web framework Rust deserves.**

*Inspired by Django. Built for Rust.*

Nuages is an independent, open-source web framework for Rust. Start with a Rust model and use it to build HTML pages, a JSON API, and an admin site that share validation and permissions.

Nuages는 Django의 모델 중심 개발 방식에서 영감을 받은 **Rust 풀스택 웹 프레임워크**다. Rust 구조체에 필드와 관계를 한 번 정의하고, 같은 모델에 폼과 API, 관리 화면을 연결한다. 앱이 커지면 필요한 화면이나 동작만 직접 작성할 수 있도록 설계한다.

> **Design stage** · The design and local database tools are available. The framework and CLI have not been released.
>
> **설계 단계** · 지금 실행할 수 있는 도구는 저장소의 `./db`다. 아래 Rust 코드와 `nuages` CLI는 목표 API다. 프레임워크 본체, Cargo 패키지, 원격 CI와 릴리스는 아직 없다.

[공개 API 예시](docs/API.md) · [구현 로드맵](docs/ROADMAP.md) · [로컬 개발](docs/LOCAL_DEVELOPMENT.md) · [제품 결정](docs/DECISIONS.md) · [License](#license)

## Start with a model. Build the whole app.

첫 앱은 게시판이다. **작성자가 HTML 폼으로 초안을 저장하고, 직원이 관리 화면에서 승인하면 독자가 JSON API로 글을 읽는다.** 세 경로가 모두 `Article` 모델과 같은 접근 정책을 쓴다.

다음은 [게시판 앱](docs/API.md)의 등록 코드를 줄인 예다. `Article`에는 모델과 접근 정책이, `publish`에는 게시 승인 절차가 정의되어 있다.

```rust
mod articles;
mod views;

use nuages::prelude::*;
use articles::{Article, PUBLISH, publish};

fn main() -> Result<()> {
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
}
```

`/api/mine/`은 개발자가 직접 작성한 뷰다. 자동으로 만든 목록과 같은 조회 권한을 적용한 뒤 내 글만 고른다. 일반 독자에게는 초안과 검토 메모가 보이지 않는다. 게시 권한이 있는 직원이 승인하면 글의 변경과 감사 기록을 같은 트랜잭션에 저장한다.

## Build more. Repeat less.

| 개발자가 정할 것 | Nuages가 연결할 것 |
| --- | --- |
| Rust 모델의 타입, 키, 관계와 제약 | 타입이 있는 ORM 쿼리와 검토 가능한 마이그레이션. SQLite·PostgreSQL·MySQL을 지원 목표로 둔다. |
| 공개할 필드와 생성·수정 시의 예외 | HTML 폼, JSON 입력·출력과 OpenAPI. 새 DB 열을 추가해도 기존 응답에 저절로 노출되지 않는다. |
| 계정, 접근 정책과 업무 명령 | 기본 화면, 직접 만든 뷰, 관리자와 관리 명령이 공유하는 권한 검사와 저장 절차 |
| 필요한 사용자 경험 | 서버에서 렌더링하는 HTML과 기본 관리자, JSON 전용 앱 또는 두 방식의 조합. React는 선택 사항이다. |

기본 HTML 앱과 관리자에는 Node.js가 필요 없도록 설계한다. 별도 프런트엔드가 있다면 같은 Nuages 앱에서 JSON API만 열 수 있다. ORM과 마이그레이션은 앱의 설정과 등록 정보를 공유하며 독립 ORM 배포는 지원 범위에서 제외한다. [지원 범위와 이유](docs/DECISIONS.md#어디까지-지원할까)

첫 게시판에서는 작성자가 없는 `Tag` 모델로 스키마 변경 뒤의 데이터 보존도 확인한다. 대표 이미지, 비밀번호 복구 메일, 번역과 React 예제는 같은 앱에서 병행한다. [첫 데모와 초기 구현 범위](docs/ROADMAP.md) · [병렬 개발](docs/DELIVERY.md) · [파일과 이미지](docs/FILES.md)

## 이름의 유래

[Django](https://docs.djangoproject.com/en/6.1/faq/general/)는 재즈 기타리스트 장고 라인하르트의 이름을 땄다. Nuages는 그가 연주한 곡 [*Nuages*](https://catalogue.bnf.fr/ark:/12148/cb38072431s)에서 이름을 가져왔다. 프랑스어로 [구름들](https://www.larousse.fr/dictionnaires/francais-anglais/nuage/54792)이라는 뜻이다. Django에서 익숙한 개발 경험을 Rust의 타입, 컴파일 진단과 비동기 실행 방식에 맞게 설계하는 독립 프로젝트다.

## 지금 실행할 수 있는 로컬 DB 도구

Nuages 저장소 루트에서 실행한다. 기본 개발 환경은 Mac의 Rust·Cargo와 SQLite다. 서버 DB가 필요한 경우에만 OrbStack에서 해당 버전을 켠다. 기존 PostgreSQL `5432`와 MySQL `3306`은 사용하지 않는다.

```sh
./db test sqlite          # 서버 없이 바로 확인

./db up pg               # PostgreSQL 17만 시작
./db test pg             # 임시 DB에서 테이블 변경과 롤백 확인
./db status
./db stop pg             # 개발 데이터 보존
```

MySQL 8.4는 `pg` 대신 `mysql`을 사용한다. 둘 다 필요하면 `./db up pg mysql`로 시작하고 `./db stop all`로 이 프로젝트의 서버만 종료한다. [버전 선택·접속·격리 테스트](docs/LOCAL_DEVELOPMENT.md)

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

## License

Nuages is dual-licensed under the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).

Nuages 프로젝트의 코드·문서·예제는 두 라이선스 중 하나를 선택해 사용할 수 있다. 제3자 자료에는 해당 자료의 라이선스와 고지가 적용된다. [적용 범위와 패키지 배포](docs/DECISIONS.md#라이선스와-기여)

## Contributing

Unless you explicitly specify different terms, contributions you intentionally submit for inclusion in Nuages are offered under both licenses so users can choose either one. Please identify any third-party material and its terms in your pull request.

다른 조건을 명시하지 않는 한 프로젝트에 포함할 목적으로 제출하는 기여에도 위의 두 라이선스를 적용한다. 외부 코드나 자료를 포함하면 출처와 이용 조건을 함께 적는다. PR에는 변경 이유, 직접 확인한 동작과 남은 한계를 간단히 적으면 된다. [개발과 검증](docs/DELIVERY.md) · [로컬 환경과 공개 파일](docs/LOCAL_DEVELOPMENT.md#공개-파일과-로컬-설정)
