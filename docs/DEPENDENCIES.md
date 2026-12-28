# 의존성 공지와 재배포 조건

배포할 파일에 따라 확인할 라이선스와 고지가 달라진다. [P34 후보의 소스와 고지](#p34-후보의-소스와-고지)에서 Rust 실행 파일, 생성 프로젝트, 브라우저 번들과 개발 도구를 구분한다. [재배포 전 확인](#재배포-전에-확인할-것) · [지원 범위](SUPPORT.md#p34-후보별-지원-범위)

[공개 공지와 대조한 이력](#검사-범위와-갱신-방법)은 P5의 잠금 버전 기준이다. P34 후보에 대해 여기서 확인한 범위는 소스의 의존성 변경과 고지 파일이다.

## 현재 소스에서 다시 확인한 의존성

2026-12-28에 [잠금 파일](../Cargo.lock)과 `cargo metadata --locked --all-features`, 아래 공개 공지를 대조했다. 이 항목은 전환에 영향을 주는 패키지를 다시 확인한 결과다. 전체 공급망의 새 감사나 과거 라이선스 목록의 갱신을 뜻하지 않는다.

- `ring 0.17.14`가 PBKDF2를 위해 런타임의 직접 의존성에 추가됐다. [Orchard 전환](../dev/orchard/check.py)에서는 이미 고정한 같은 버전을 재사용한다. 각 앱의 잠금 파일은 독립적으로 해결된다. 원래의 버전과 출처가 불필요하게 바뀌지 않았는지 확인한다.
- `chrono 0.4.46`에는 [유지보수 중단 공지](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)가 있다. 영향 경로는 첨부와 이미지에 쓰는 `object_store`, GitHub 로그인에 쓰는 [oauth2 5.0.0](https://docs.rs/crate/oauth2/5.0.0/source/Cargo.toml), Google·Microsoft 로그인에 쓰는 [고정 openidconnect](https://github.com/ramosbugs/openidconnect-rs/blob/9edc936b331641cf3e4841bd192c9268ad70e004/Cargo.toml)와 그 OAuth 의존성이다. 해당 기능을 사용하는 앱은 업스트림의 전환 계획과 의존성 변경을 추적한다. 유지보수 중단 공지와 특정 보안 결함의 수정 버전은 별도로 판단한다.
- [공개 OIDC 4.1.0의 의존성](https://docs.rs/crate/openidconnect/4.1.0/source/Cargo.toml)은 여전히 `rsa ^0.9.2`다. [공식 릴리스 요청](https://github.com/ramosbugs/openidconnect-rs/issues/269)을 추적한다. 현행 고정 커밋과 같은 수정 범위를 포함한 레지스트리 버전이 나오면 최소 버전부터 다시 결정한다. [Cargo의 여러 출처 규칙](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#multiple-locations)에 따라 Git 의존성에 현재 공개 버전을 붙이면 발행본은 다른 소스를 선택하게 된다.

따라서 개발판은 당분간 검토한 소스나 Git 커밋으로 설치한다. 선택 기능이라도 발행할 매니페스트에 남는 의존성을 확인한다. 전환 때는 기존 잠금 파일과 새로 해결한 잠금 파일에서 모두 Git 재지정 없이 의도한 출처와 최소 버전이 선택되는지 검사한다. Google과 Microsoft의 시험 제공자, 재배포 고지와 실제 원본 패키지 설치도 다시 확인한다. [격리 레지스트리 실습](PACKAGING.md#로컬-레지스트리에서-새-앱-설치-검토)은 런타임 복사본의 출처를 임시로 바꾼다.

## 이미지와 일반 첨부를 사용할 때

`nuages/images` → `object_store 0.14.3` (`fs`) → `chrono 0.4.46`이 [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)에 해당한다. 당시 대조한 공지에는 수정 버전이 없었다. P13의 `nuages/files`와 `nuages/s3`도 같은 `object_store`를 사용한다. 이미지나 일반 첨부 저장소를 배포할 때는 `object_store`의 의존성 변경과 유지보수되는 대체 경로를 다시 확인한다.

- Board는 기본으로 이미지를 켠다. 이미지가 필요 없으면 `--no-default-features --features sqlite,html`로 제외할 수 있다. Shop은 주문 첨부를 위해 항상 켠다.
- `nuages` 기본 구성(`sqlite,html`), 각 DB 기능만 선택한 구성, `nuages-cli`와 `nuages-derive` 자체에는 이 경로가 없다. CLI가 생성한 Board 앱에는 Board의 설정이 적용된다.

## P7에서 추가한 Rust 의존성

P5의 잠금 파일과 비교해 기존 외부 패키지 272개의 버전과 체크섬을 보존하고 7개를 추가했다. 아래는 P7에서 새로 들어간 항목이다. 패키지 원본의 SHA-256과 선언된 라이선스를 확인했다.

| 패키지 | 용도 | 원본에 선언한 라이선스 |
| --- | --- | --- |
| `jiff`, `jiff-core`, `jiff-static` 1.1.1, `jiff-tzdb` 1.0.0 | 날짜·시각, IANA 규칙 | Unlicense OR MIT |
| `portable-atomic` 1.15.0, `portable-atomic-util` 0.2.8 | Jiff의 플랫폼별 의존성 | Apache-2.0 OR MIT |
| `uuid` 1.29.3 | UUID 구성·파싱·표기 | Apache-2.0 OR MIT |

2026-12-21에 [RustSec 데이터](https://github.com/RustSec/advisory-db/tree/6fe4086e32f60eab01f048dee05c271c9b681994) 1,647건과 [OSV의 crates.io 공개 자료](https://google.github.io/osv.dev/data/) 3,336건을 로컬에서 대조했다. 이번에 추가한 일곱 이름과 일치하는 공지는 없었다. 아래의 배포 후보 전체 검사와 라이선스 CSV는 해당 검토 시점의 기록이다.

## P8과 P9의 의존성 변경

P8·P9 시작 전과 비교했을 때 [Cargo.lock](https://github.com/progresshans/nuages/blob/c433febb1771a11759a1e902e5e39a98123260e0/Cargo.lock)의 외부 패키지 279개는 이름·버전·체크섬이 같다. [Agenda](../examples/agenda/Cargo.toml)는 발표 등록과 입장 영수증의 JSON 표현 및 공개 명세에 기존 `serde`와 `schemars`를 직접 사용한다.

P9 커서에는 잠금 파일에 있던 `hmac` 0.13.0과 `sha2` 0.11.3을 직접 사용한다. 이전 SHA-256 지문은 같은 입력에 같은 값으로 유지한다. 기한이 끝난 연결의 폐기와 행 단위 조회에는 기존 잠금 파일의 `sqlx-core`와 `futures-util`을 직접 사용한다.

## P10과 P11 초기 의존성 변경

[P9 기준](https://github.com/progresshans/nuages/blob/c433febb1771a11759a1e902e5e39a98123260e0/Cargo.lock)과 [P10과 P11 초기 잠금 파일](https://github.com/progresshans/nuages/blob/e0990a8eb786fdd39e969e9c7558acaf37584bd9/Cargo.lock)의 외부 패키지 279개는 이름·버전·체크섬이 같다. [정적 파일 수집](../crates/nuages/src/assets/collect.rs)은 macOS·Linux에서 HTML을 선택할 때 `rustix`의 파일 시스템 API를 직접 사용한다. [Agenda 초대](../examples/agenda/src/workshops/bookings.rs)는 기존 `sha2`와 `hex`를 직접 참조한다. 이번 비교는 외부 패키지 변경 확인에 한정한다.

## P11 선택 인증 기능과 P12 관리자

[이번 잠금 파일](https://github.com/progresshans/nuages/blob/916066dd56a449576ed9df3f10dd62eb6d3de2c0/Cargo.lock)에는 기존 외부 Rust 패키지 279개의 버전과 체크섬을 유지한 채 23개가 추가됐다. `Cargo.lock`의 SHA-256은 `d5104ce3efc843e857e728322291c20390298a9acd64dd2f67d3115b52bb9ada`다. 모든 잠금 항목이 각 실행 파일에 포함되지는 않는다.

| 기능 | 사용하는 라이브러리 | 원본의 라이선스 확인 |
| --- | --- | --- |
| `mfa` | [totp-rs 6.0.0](https://crates.io/crates/totp-rs/6.0.0)으로 인증 코드와 등록 URI를 처리한다. 기존 잠금 항목인 `ring`과 `zeroize`도 직접 선택한다. | `totp-rs`는 MIT다. `ring`의 추가 원문은 아래 재배포 항목을 따른다. |
| `github` | [oauth2 5.0.0](https://crates.io/crates/oauth2/5.0.0)과 [reqwest 0.12.28](https://crates.io/crates/reqwest/0.12.28)의 rustls 구성을 사용한다. | 두 패키지는 MIT OR Apache-2.0이다. |
| 관리 화면 | 기존 HTML 렌더러와 Rust 모델·쿼리를 사용한다. | 추가 클라이언트 런타임이나 npm 패키지가 없다. |

2026-12-21 UTC에 추가 23개에 한해 로컬 패키지 원본의 SHA-256과 Cargo 메타데이터의 라이선스 선언을 확인했다. [RustSec 원본](https://github.com/RustSec/advisory-db/tree/6fe4086e32f60eab01f048dee05c271c9b681994) 1,647건과 [OSV crates.io 자료](https://storage.googleapis.com/osv-vulnerabilities/crates.io/all.zip) 3,336건을 내려받아 이름과 수정·비영향 범위, 버전 목록과 해당 SemVer 구간을 대조했다. OSV 파일의 마지막 수정 시각은 2026-12-20 22:33 UTC다. 추가 버전에 일치한 공지는 없었다. 전체 의존성 재검사와 배포물별 고지 목록 갱신은 별도다. [기존 검토 기록](reference/dependency-licenses.csv)은 P5 기준이다.

## OpenID Connect 의존성

[공식 저장소의 고정 커밋](https://github.com/ramosbugs/openidconnect-rs/commit/9edc936b331641cf3e4841bd192c9268ad70e004)을 사용한다. [crates.io의 4.1.0](https://docs.rs/crate/openidconnect/4.1.0)에는 [RSA 의존성 갱신](https://github.com/ramosbugs/openidconnect-rs/pull/259)이 포함되지 않았다. 해당 커밋은 [RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071.html) 수정 범위인 `rsa 0.10.0`을 사용한다. Nuages 서버는 로그인 시 공개키로 제공자의 서명을 검증한다. 로컬 테스트 제공자만 그 실행에서 생성한 임시 키로 응답에 서명한다.

버전 문자열만으로 레지스트리의 4.1.0과 구별할 수 없으므로 `Cargo.lock`에서 Git 출처와 커밋도 확인한다. 체크아웃이나 OIDC 기능을 선언한 앱의 첫 의존성 해석에는 해당 Git 원본이 필요하다. 오프라인 환경에서는 미리 `cargo fetch --locked`로 준비한다. 공개 크레이트 발행 전에 수정이 포함된 레지스트리 버전으로 교체하고 라이선스와 선택 기능 구성을 다시 검토한다.

Google과 Microsoft는 같은 `openidconnect`와 `oauth2 5.0.0`을 공유한다. GitHub만 선택한 앱은 OIDC 코드와 RSA 의존성을 컴파일하지 않는다. `microsoft`는 테넌트 후보를 읽을 때, `google`은 검증한 토큰의 Workspace 도메인과 이메일을 대조할 때 OIDC가 사용하는 `base64 0.22`를 직접 참조한다. 실제 신원은 [서명 검증 후에만](../crates/nuages/src/auth/social/oidc.rs) 사용한다.

2026-12-21 UTC에 [변경 전](https://github.com/progresshans/nuages/blob/916066dd56a449576ed9df3f10dd62eb6d3de2c0/Cargo.lock)의 레지스트리 패키지 302개가 모두 같은 버전·체크섬임을 확인했다. 추가 레지스트리 패키지 58개의 SHA-256과 라이선스 선언을 확인하고 앞 절과 같은 RustSec·OSV 자료에서 버전 범위에 일치하는 공지를 찾지 못했다. Git 원본 1개는 별도로 커밋과 MIT 선언을 확인했다. [갱신된 잠금 파일](https://github.com/progresshans/nuages/blob/1e6403f8787a199b154311788e1e2f0a93b4489c/Cargo.lock)의 SHA-256은 `b89526881c1cba26b6519ae38e51497362868aaca273e25467ae42ad0249de7b`다.

## P13 선택 기능과 의존성

[변경 전 잠금 파일](https://github.com/progresshans/nuages/blob/1e6403f8787a199b154311788e1e2f0a93b4489c/Cargo.lock)의 레지스트리 패키지 360개가 같은 버전·체크섬으로 유지됐다. P13의 [Cargo.lock](https://github.com/progresshans/nuages/blob/568a35aa8762c6fd3378fef8de42eca9a003d830/Cargo.lock)에는 레지스트리 패키지 418개와 기존 Git 의존성 한 개가 있다. SHA-256은 `e3b7321b8a671f8200cbb13a90364f8be47030d9cf80237700c962af8a5c5a77`이다.

| 선택 기능 | 추가 또는 재사용한 구현과 고지 |
| --- | --- |
| `files`, `s3` | 기존 `object_store 0.14.3`의 로컬·AWS 기능. S3 경로는 `reqwest 0.13.5`(MIT OR Apache-2.0)를 사용한다. 큰 첨부의 조건부 PUT은 `object_store`의 서명과 원래 고정된 `reqwest`의 rustls·stream 기능을 직접 사용한다. `s3`를 선택할 때만 이 직접 의존성을 켠다. 소셜 로그인 경로의 0.12 계열을 유지한다. |
| `smtp` | `lettre 0.11.26`(MIT)로 MIME과 SMTP를 처리한다. 테스트에서 `quoted_printable 0.5.2`(0BSD)로 수신 내용을 해석한다. |
| `cache`, `redis` | 메모리 캐시는 기존 `hashlink`를 재사용한다. 외부 연결에는 `redis 1.8.5`(BSD-3-Clause)를 선택한다. |
| `i18n` | `icu_datetime`, `icu_decimal`, `icu_plurals` 2.4.0(Unicode-3.0)과 로케일 데이터를 사용한다. 재배포 시 포함된 데이터의 고지도 확인한다. |

2026-12-25 UTC에 **추가한 58개**의 원본 아카이브 해시와 패키지 라이선스 선언을 대조했다. [RustSec 자료](https://github.com/RustSec/advisory-db/tree/bc59f0e1a3b483937cc168f612e1fee83e0216ec)와 [OSV의 crates.io 자료](https://storage.googleapis.com/osv-vulnerabilities/crates.io/all.zip)에서 이 58개 버전에 해당하는 공지를 찾지 못했다. 당시 OSV 파일의 SHA-256은 `29c7227de3a137f46ff7c30c778e337ee50fa648abc3b7a6952ee7f1b9f7d831`이다. 기존 패키지 전체를 재검사하거나 운영 배포물별 고지를 확정한 결과는 아니다.

재배포 시 `aws-lc-rs`와 `aws-lc-sys`의 복합 조건과 포함된 원본 고지, `xxhash-rust`의 BSL-1.0, `webpki-root-certs`의 CDLA-Permissive-2.0도 실제 포함 여부에 따라 확인한다. [기존 목록](reference/dependency-licenses.csv)은 P5 기준으로 보존한다.

## P14 소스 묶음과 고지

P13의 [잠금 파일](https://github.com/progresshans/nuages/blob/568a35aa8762c6fd3378fef8de42eca9a003d830/Cargo.lock)과 비교해 외부 패키지의 이름·버전·출처·체크섬은 유지됐다. Agenda의 개발 의존성에 기존 `tracing`과 `tracing-subscriber`를 직접 연결했다. [새 잠금 파일](https://github.com/progresshans/nuages/blob/f58f4dff63569158766bc629f6531a413cb0fb0b/Cargo.lock)의 SHA-256은 `0752073c0a0fbda6cd6a0bc9d241131a8f640b88cbf939b130ff2ab5917c7ce2`다.

[패키지 도구](PACKAGING.md)로 작성한 `source.json`을 기준으로 레지스트리 패키지 418개 전부의 원본 아카이브를 SHA-256으로 대조하고 Git 원본 한 개의 실제 커밋을 확인했다. 모든 항목에 라이선스 선언이 있었다. 이 목록은 선택 기능과 개발 의존성도 포함한다. 개별 실행 파일의 링크 결과·필수 고지 원문이나 최신 보안 공지 전체를 대체하지 않는다. JS 패키지는 [React 예제의 잠금 파일](../examples/react/package-lock.json)을 기준으로 구분한다.

## P15 수동 API의 JSON 스키마

[jsonschema 0.67.0](https://docs.rs/jsonschema/0.67.0/jsonschema/)으로 앱이 작성한 JSON 선언을 실행한다. `default-features = false`, `arbitrary-precision`을 선택했다. 참조 해석기는 외부 문서를 가져오지 않는다. Nuages 공개 타입에는 검증 라이브러리의 타입을 노출하지 않는다. 폼과 자동 리소스 입력에는 기존 변환기를 적용한다. [계약과 예외](WEB.md#직접-작성한-json-경로의-계약)

기존 잠금 버전을 유지하면서 [Cargo.lock](https://github.com/progresshans/nuages/blob/16d0ece812d3f4eda715b928a146fbd9823be696/Cargo.lock)에 외부 패키지 33개가 추가됐다. 새로 빌드하는 환경에서는 초기 컴파일 비용이 든다. `jsonschema` 0.67 계열은 MIT이고 패키지 메타데이터에 Rust 1.85를 명시한다. 새 항목의 라이선스 표기는 MIT, Apache-2.0, 두 조건 중 선택, MIT-0, Unlicense 또는 MIT를 포함한다. 이 기록은 메타데이터 확인 범위다. 배포 시 해당 선택의 고지를 다시 확인한다.

## P16 선택형 CSV 응답

`csv` 기능을 선택한 앱은 [csv 1.4.0](https://docs.rs/csv/1.4.0/csv/)과 `csv-core 0.1.13`으로 행을 인코딩한다. 두 패키지의 라이선스 표기는 Unlicense/MIT다. [Supply 예제](../examples/supply/README.md#재고-현황-내려받기)는 이미 허용된 열과 행만 전달하고 스프레드시트에 표시할 값을 앱에서 정한다. 일반 바이트 전송과 JSON은 이 기능을 요구하지 않는다.

## P18 잠금 파일과 고지

[P17 기준](https://github.com/progresshans/nuages/blob/a6aaa195c9c55044ea52c4194c1900826fd2f749/Cargo.lock)과 [P18 작업 조회 시점](https://github.com/progresshans/nuages/blob/86a832031d070b207476f4bf6df3b7301ac069b2/Cargo.lock)의 Rust 잠금 파일은 바이트까지 같다. 외부 항목은 레지스트리 453개와 [OpenID Connect Git 커밋](#openid-connect-의존성) 1개다. SHA-256은 `f5ea0650e57a9a7f2dd3dfe32d4e7f7326156ab189de20d7de1d57b99bc0a425`다. [P18 React 잠금 파일](https://github.com/progresshans/nuages/blob/86a832031d070b207476f4bf6df3b7301ac069b2/examples/react/package-lock.json)의 외부 항목은 45개이며 아래 P5 시점과 파일 지문이 같다.

로컬에 있는 레지스트리 패키지 453개의 원본 압축 파일을 잠금 파일의 체크섬과 대조하고 패키지별 라이선스 선언을 확인했다. React 예제의 외부 항목 45개에도 라이선스 선언이 있다. 최소 Rust 버전을 선언한 372개 중 가장 높은 값은 1.95다. `object_store`, `lock_api`, `parking_lot`, `parking_lot_core`가 해당한다. 나머지 81개는 최소 버전을 적지 않았다. Git으로 고정한 `openidconnect`의 선언은 Rust 1.88과 MIT다. [실제 빌드 범위](RELEASE.md)는 사용한 기능과 환경별로 확인한다. 이번 대조에는 최신 보안 공지 조회가 포함되지 않았다.

[소스 묶음 도구](../dev/package)는 소스 전체와 독립 크레이트 두 개의 압축 파일을 구분한다. 런타임의 Git 의존성을 보존하려면 [묶음 설치 방법](PACKAGING.md)을 따른다. `source.json`은 작업 공간의 Rust 잠금 항목을 다룬다. P18 당시 [CLI](../crates/nuages-cli/src/new.rs)가 생성한 앱의 `licenses/nuages/NOTICE.md`와 두 라이선스는 Board 템플릿에 대한 고지다. 생성 앱에서 확정한 `Cargo.lock`과 실제 배포할 네이티브 라이브러리·JS 번들의 고지는 별도로 확인한다.

## P27 입력과 스키마 생성

[선택 기능 `dto`](../crates/nuages/Cargo.toml)는 기존 앱에서 사용하던 `schemars` 1.2.3을 활용한다. `nuages`의 일반 의존성 트리에서 `sqlite`만 선택하면 포함되지 않는다. `serde_path_to_error` 0.1.20을 직접 사용해 역직렬화 오류의 위치를 읽는다. [기존 잠금 파일](https://github.com/progresshans/nuages/blob/75f1e15fe5ea463bab199a46f5f07b11086f1f46/Cargo.lock)과 [기능 병합본](https://github.com/progresshans/nuages/blob/bb6ab54eef352f2569a4fc2ad058d55d20adf152/Cargo.lock)을 비교했다. `nuages`의 직접 의존성 목록 두 줄만 바뀌었고 외부 패키지 454개의 이름·버전·출처는 같다. 새 보안 공지 점검이나 재배포 승인을 뜻하지 않는다.

## P34 후보의 소스와 고지

[기준 커밋 P30](https://github.com/progresshans/nuages/tree/970dd77cd384d5ec42695a7f5debdf1d7f5d0ffd)과 [P34 후보](https://github.com/progresshans/nuages/tree/e9dac033623a3eda3a1730922f15593c3e2294b9) 사이의 변경을 소스 수준에서 대조했다. 아래 수치는 잠금 파일과 로컬 패키지의 선언을 기준으로 한다. 실제 후보의 커밋·파일 지문은 [묶음의 `source.json`과 `SHA256SUMS`](PACKAGING.md)에서, 설치와 실행 범위는 [검증 기록](RELEASE.md)에서 확인한다. P5의 공지 대조와 P18의 라이선스 확인은 각각 당시 잠금 파일에 대한 기록이다.

### Rust 의존성의 변경

[Cargo.lock](../Cargo.lock)의 외부 패키지 중 레지스트리 453개와 Git 1개는 P30과 이름·버전·출처가 같고 레지스트리 체크섬도 같다. [Shop](../examples/shop/Cargo.toml)과 [CLI](../crates/nuages-cli/Cargo.toml)가 직접 사용하는 패키지가 달라졌으므로 배포 대상별로 의존성을 다시 구분한다.

| 대상 | 달라진 사용 경로 | 로컬 패키지의 라이선스 선언 |
| --- | --- | --- |
| Shop | [배송 요청 처리](../examples/shop/src/delivery.rs)에 `hmac 0.13.0`을 추가하고 주문·승인에도 쓰는 `sha2`를 0.10.9에서 0.11.3으로 변경했다. 잠금 파일에는 두 `sha2` 버전이 모두 남는다. | 두 패키지 모두 `MIT OR Apache-2.0` |
| macOS·Linux용 CLI | `nuages dev`가 `rustix 1.1.6`으로 프로세스 그룹을 관리하고 `tokio 1.54.2`로 신호와 대기를 처리한다. Cargo 메시지는 `serde_json 1.0.157`으로 읽는다. | `rustix`는 `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT`, `tokio`는 `MIT`, `serde_json`은 `MIT OR Apache-2.0` |
| 모든 CLI 대상 | 기존 `tempfile 3.27.0`을 사용한다. 생성 앱은 별도의 Cargo 작업 공간에서 자체 의존성을 결정한다. | `MIT OR Apache-2.0` |

표에 나온 직접 의존성 여섯 개의 로컬 패키지에서 라이선스 파일과 최소 Rust 버전 선언을 확인했다. 이 중 가장 높은 선언은 `sha2 0.11.3`의 Rust 1.88이다. 앱 전체의 최소 버전은 간접 의존성까지 포함해 확인한다. 잠금 파일에 있는 패키지 중 실제로 어떤 코드를 함께 전달하는지는 선택한 기능, 운영체제, 빌드 도구와 최종 산출물에 따라 달라진다. [Git으로 고정한 OpenID Connect](#openid-connect-의존성)의 출처도 보존한다.

### 브라우저 코드와 개발 도구

[React 예제의 잠금 파일](../examples/react/package-lock.json)에서 루트 프로젝트를 제외한 68개 항목에 `license`와 `integrity`가 있다. P30의 45개 항목에 React 플러그인 1개, TypeScript 1개와 플랫폼별 TypeScript 패키지 21개를 더했다. 기존 항목의 버전은 유지했다. 이 대조에 사용한 P32 잠금 파일의 SHA-256은 `9bfe2b46c5db0f2b10feca54afd305b9752a5fbb63c352c4ee1370890354f57c`다.

| 구분 | 잠금 파일에서 확인한 범위 | 배포할 때 확인할 파일 |
| --- | --- | --- |
| 브라우저용 실행 의존성 3개 | `react 19.3.1`, `react-dom 19.3.1`, `scheduler 0.28.0` 모두 MIT다. 세 로컬 패키지의 `LICENSE` 원문은 동일하다. | 실제 JS에 포함된 코드와 저작권·허가 고지 |
| 개발 의존성 65개 | 플랫폼별 선택 항목 50개를 포함한다. `vite 8.4.4`와 `@vitejs/plugin-react 6.4.0`은 MIT, `typescript 7.1.2`와 플랫폼별 패키지는 Apache-2.0으로 표기한다. | 개발 환경까지 전달할 때는 설치한 패키지별 원문과 추가 고지를 확인한다. 로컬 TypeScript와 macOS ARM64용 컴파일러에는 각각 `NOTICE.txt`가 있다. |

[빌드 설정](../examples/react/vite.config.js)은 Board·Supply·Shop의 정적 파일과 함께 `dist/THIRD-PARTY-NOTICES.md`, `dist/VITE-LICENSE.md`, `dist/LICENSE-MIT`, `dist/LICENSE-APACHE`를 내보내도록 구성한다. Vite가 브라우저 코드에 삽입하는 모듈 사전 로딩 코드처럼 패키지의 `dev` 표시만으로 구분할 수 없는 부분이 있다. 제3자 고지의 패키지 이름·버전을 최종 번들과 대조하고 Vite의 라이선스 원문과 Nuages의 두 원문도 정적 배포본에 함께 보관한다. `node_modules` 전체를 전달하는 경우에는 `lightningcss`와 네이티브 도구의 별도 고지도 확인한다.

[클라이언트 생성기](../examples/react/generate.js)는 앱별로 `*.generated.js`와 `*.generated.d.ts`를 쓴다. 이 파일들만 다른 앱으로 옮기면 `dist`의 고지가 자동으로 따라가지 않는다. 함께 쓰는 호출 코드와 명세 해석 코드, `wire.d.ts`와 원본 라이선스를 별도로 챙긴다. React를 선택하지 않은 앱의 배포 목록에는 실제로 포함한 코드만 기록한다.

### 소스 묶음과 생성 프로젝트

- [전체 소스 묶음](PACKAGING.md)에는 저장소에 기록된 예제 소스·잠금 파일과 Nuages의 [MIT](../LICENSE-MIT)·[Apache-2.0](../LICENSE-APACHE) 원문이 들어간다. 로컬 `node_modules`, 프런트엔드 빌드 결과, 외부 크레이트 원본은 포함하지 않는다. `source.json`의 의존성 목록은 Rust 작업 공간 기준이다.
- [패키지 도구](../dev/package)가 만드는 개별 `.crate`는 CLI와 파생 매크로 두 개다. CLI에서는 Board·Notes·재사용 모듈 템플릿의 포함 여부와 내용을 확인하고, 풀어 설치한 CLI에서도 생성한 파일을 확인한다.
- `nuages new`의 `board`, `minimal`, `api`와 `nuages new-module`은 [생성 프로젝트](../crates/nuages-cli/src)의 `licenses/nuages/`에 `LICENSE-MIT`, `LICENSE-APACHE`, 템플릿별 `NOTICE.md`를 둔다. 해당 표기는 원본 템플릿에 적용된다. 앱 관리자는 추가 코드에 적용할 라이선스를 정하고, 함께 배포할 의존성의 고지는 해당 패키지의 조건에 맞춰 준비한다.

## P58 후보의 의존성

[검사한 아카이브](PACKAGING.md#p58-후보의-식별자)는 P50과 같은 작업 공간 잠금 파일을 사용한다. 2026-12-27 19:54 UTC에 [공개 레지스트리](https://crates.io/api/v1/crates/openidconnect)의 안정 버전 4.1.0과 [직접 의존성](https://crates.io/api/v1/crates/openidconnect/4.1.0/dependencies)의 `rsa ^0.9.2`를 다시 확인했다. 기존 [고정 소스](#openid-connect-의존성)와 레지스트리의 입력이 다르다. [임시 레지스트리](PACKAGING.md#로컬-레지스트리에서-새-앱-설치-검토)에서는 고정한 소스로만 동작을 확인했다. 발행 판단에는 대체할 레지스트리 버전과 원래 런타임 매니페스트로 다시 확인해야 한다.

## P50 후보의 의존성

[검증한 소스](PACKAGING.md#p50-후보의-식별자)는 P42와 같은 작업 공간 잠금 파일을 쓴다. 소스 목록의 외부 항목 454개에 라이선스 선언이 있다. 453개는 레지스트리, `openidconnect`는 [고정 Git 커밋](https://github.com/ramosbugs/openidconnect-rs/commit/9edc936b331641cf3e4841bd192c9268ad70e004)이다. 독립 앱의 잠금 파일은 앱별로 보관한다.

2026-12-27 15:18 UTC에 확인한 [레지스트리의 4.1.0 의존성](https://crates.io/api/v1/crates/openidconnect/4.1.0/dependencies)은 여전히 `rsa ^0.9.2`다. 같은 버전 문자열만 보고 고정 소스를 바꾸지 않는다. [앞서 확인한 발행 조건](#p42-후보의-의존성과-발행-조건)이 남아 있다. 세 이름을 다시 조회해 모두 404를 받았고 예약이나 발행은 하지 않았다.

## P42 후보의 의존성과 발행 조건

[후보의 잠금 파일](https://github.com/progresshans/nuages/blob/69202e7cdb577806a8de1c1a632d92a80f3f880f/Cargo.lock)은 P34 이후 그대로다. 레지스트리 아카이브 453개의 SHA-256과 한 개의 Git 출처, 모든 잠금 항목의 라이선스 선언을 검사했다. 선택형 React 예제의 패키지 68개에도 라이선스 선언이 있었다. 이는 의존성 목록과 실제 입력의 대조다. 배포처별 고지 의무의 판단, 별도 위험 평가나 외부 서비스 연동 승인까지 포함하지 않는다.

2026-12-27에 레지스트리에서 확인한 [openidconnect 4.1.0의 의존성](https://crates.io/api/v1/crates/openidconnect/4.1.0/dependencies)은 `rsa ^0.9.2`다. 잠금 파일은 [상위 저장소의 고정 커밋](https://github.com/ramosbugs/openidconnect-rs/commit/9edc936b331641cf3e4841bd192c9268ad70e004)을 사용한다. 두 소스의 버전 문자열이 같아도 대체 가능하다고 판단하지 않는다. [Cargo의 의존성 출처 규칙](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#multiple-locations)에 따라 발행 전에 수정이 포함된 레지스트리 의존성으로 전환하고 선택 로그인 기능을 다시 검사해야 한다. `nuages`, `nuages-cli`, `nuages-derive` 조회는 당시 모두 404였다. 이름의 사용 권한을 확인하거나 예약한 결과가 아니다. 세 패키지는 `publish = false`를 유지한다.

## P34 이후 라이브러리 채택 판단

2026-12-27에 [Rust 후보 30개](reference/p34-crates.csv)의 공개 저장소, 버전·라이선스·최소 Rust 선언과 최근 변경을 비교했다. 마지막 열은 macOS ARM64에서 SQLite·PostgreSQL·MySQL·HTML·DTO를 켠 실험 앱의 232개 패키지에 후보를 하나씩 더할 때 늘어난 고유 이름·버전 수다. 선택 기능에 따라 달라지고, 빈 값은 이 비교를 하지 않은 경우다. 최근 커밋 수는 관리 활동의 참고값이다. 채택할 때는 필요한 공개 기능이 배포판에서 동작하는지, 지원 버전·고지·문제 대응·교체 비용을 확인한다.

| 필요한 동작 | 조사와 결정 |
| --- | --- |
| 서버 실행과 DB | Axum·Tower와 SQLx를 유지한다. SeaQuery·SeaORM·Diesel의 관계 로더, 타입 선택과 SQL 표현은 참고한다. 두 번째 모델 정의나 별도 마이그레이션 이력을 요구하지 않는다. Refinery나 SeaORM Migration을 함께 설치해도 기존 두 배포 이력의 합류가 자동 해결되지 않는다. |
| 기존 DB 분석 | SeaSchema 0.18.1, sqlparser 0.64.0, Garde 0.23.0을 Nuages와 함께 컴파일했다. SeaSchema는 [세 DB의 20개 테이블](reference/p34-catalog.csv)을 모두 발견했다. 테이블 1→20개에서 연결 준비 포함 SQLx 이벤트가 SQLite 11→116, PostgreSQL 5→62, MySQL 8→65였다. 기존 발견은 각각 5·7·11회였다. 타입 정밀도와 부호를 비교하는 도구로 활용하고 SQLite의 선언형이나 DDL은 필요한 명령에서만 분석한다. 파서로 실제 행 값과 설치된 제약을 증명할 수 없다. |
| 입력과 전송 | Garde·validator는 앱 업무 검증의 선택지다. 같은 필드의 제한을 모델·폼·검증기에 반복하지 않는다. Schemars, Serde 경로 진단, JSON Schema 표준 검증과 필요시 utoipa·aide 연동을 검토한다. 정규화 순서와 공개 작업 이름은 프레임워크가 유지한다. |
| 진단과 테스트 | proptest는 값 경계·조합에, trybuild는 매크로 오용에 필요할 때 쓴다. 전체 화면이나 오류 문구를 고정하는 스냅숏은 기본 CI에 넣지 않는다. CLI 출력 도구의 타입과 진단의 안정적인 코드를 분리한다. |
| 공통 기반 | 수치·날짜 처리, HTML 템플릿, HTTP, 파일·이미지는 지원 동작이 맞는 외부 구현을 우선한다. DB의 정밀도·시간대·권한·보상 처리 등 실제 앱이 의존하는 의미는 Nuages가 보장한다. |

일반 의존성은 작은 내부 어댑터로 감싼다. 개발용 비교와 선택 명령은 기본 앱의 비용에서 분리한다. 단기 포크는 실제 재현과 필요한 최소 수정, 기준 커밋·고지와 종료 조건을 함께 검토한다. 소스 내장은 재배포 조건과 향후 수정 책임을 맡을 수 있을 때만 선택한다. 후보 조사만으로 기본 의존성이나 라이선스 목록을 바꾸지 않는다.

## 검사 범위와 갱신 방법

아래 지문과 기능별 선택 목록은 [P5 검토 시점](RELEASE.md)의 기록이다. 2026-12-19 15:20 UTC에 받은 공개 공지를 [잠금 버전별 목록](reference/dependency-licenses.csv)의 외부 의존성 317개와 로컬에서 대조했다. 그때의 자료에서는 취약점 공지와 일치한 버전이 없었고 유지보수 중단 공지 한 건이 일치했다. 검사 뒤에 공개된 문제나 애플리케이션 자체의 안전성은 이 결과로 판단할 수 없다.

P6에서 로컬 예제 `agenda`를 추가해 Cargo.lock 파일 지문은 달라졌다. 외부 Rust 의존성 272개의 잠금 항목은 그대로다. 이 비교에 새 보안 공지 대조는 포함하지 않았다.

| 잠금 파일 | 외부 패키지·버전 수 | 파일 SHA-256 |
| --- | ---: | --- |
| [P5 Cargo.lock](https://github.com/progresshans/nuages/blob/ed9d3fc61187ff6b5ac170289f49d685e4e430a1/Cargo.lock) | 272 | `25babf77ad8c893600c44ec8eb928062e5e15f8ca1d0899914afed42a2dd91a1` |
| [P5 React 예제의 package-lock.json](https://github.com/progresshans/nuages/blob/ed9d3fc61187ff6b5ac170289f49d685e4e430a1/examples/react/package-lock.json) | 45 | `23f896690907c7248cead2f0a6608a82ec8c658fecfc2d94652aaefa5eacb48a` |

[당시 RustSec 자료](https://github.com/RustSec/advisory-db/tree/c5d0516f42507460e57f18636b3dccc07e4344cb) 1,643건과 [OSV 생태계별 자료](https://google.github.io/osv.dev/data/#per-ecosystem-downloads) 중 crates.io 3,328건과 npm 234,594건을 사용했다. OSV 파일의 마지막 변경 시각은 각각 12월 18일 23:18, 19일 10:34 UTC였다. 대조 과정에서 외부 서비스에 의존성 목록을 보내지 않았다.

철회된 공지를 제외하고 생태계와 패키지 이름을 맞춘 뒤 RustSec의 수정·비영향 범위와 OSV의 버전 목록·SemVer 구간을 잠금 버전별로 비교했다. 같은 공지 ID는 한 번만 셌다. 파싱 오류와 해석하지 못한 후보 범위는 없었다. 잠금 파일이나 배포 구성이 바뀌면 새 공개 자료로 다시 대조하고, 해석하지 못한 항목은 따로 확인한다.

CSV에는 패키지 버전마다 원본 주소와 라이선스 선언을 기록했다. 라이선스 표기는 원본을 유지했다.

- `macos_arm64_all`과 `linux_arm64_all`은 아래 명령으로 확인한 워크스페이스 전체 기능의 선택 여부다. 개발 의존성을 포함해 각각 232개와 230개, 중복을 빼면 233개다. 나머지 39개도 잠금 파일 기준 공지 검사에 포함했다.
- `macos_arm64_defaults`는 각 패키지의 기본 기능에서 해당 의존성을 사용하는 워크스페이스 패키지 이름을 `|`로 나열한다. 일반·빌드 의존성을 포함하므로 최종 실행 파일에 들어갈지는 별도로 확인한다.
- Cargo 메타데이터에 없는 39개는 [crates.io 공개 자료](https://static.crates.io/db-dump.tar.gz)에서 이름·버전과 압축 파일 SHA-256을 맞춰 라이선스를 확인했다. 전체 272개 중 271개가 이 자료와 일치했다. 자료에 없던 `smallvec 1.16.7`은 로컬 원본의 SHA-256과 Cargo 메타데이터로 확인했다.
- npm은 잠금 파일의 `license`, `dev`, `optional`을 사용했다. 실행 의존성은 MIT 조건의 `react`, `react-dom`, `scheduler` 3개다. 나머지 42개는 플랫폼별 선택 패키지를 포함한 개발 의존성이다.

```sh
cargo metadata --offline --locked --format-version 1 --all-features --filter-platform aarch64-apple-darwin
cargo metadata --offline --locked --format-version 1 --all-features --filter-platform aarch64-unknown-linux-gnu
cargo tree --offline --locked --target aarch64-apple-darwin -e normal,build -p board
```

마지막 명령의 `-p`에 `nuages`, `nuages-cli`, `nuages-derive`, `shop`을 각각 지정하면 해당 패키지의 기본 구성을 볼 수 있다.

## 재배포 전에 확인할 것

[후보별 자료](#p34-후보의-소스와-고지)와 실제로 전달할 압축 파일·실행 파일·JS 번들·의존성 원본을 대조한다. [기존 CSV](reference/dependency-licenses.csv)는 P5의 기록이다. 생성 앱의 잠금 파일이나 현재 실행 파일의 고지 목록으로 사용하지 않는다.

1. `OR`는 적용할 조건을 선택하고 `AND`는 양쪽을 충족한다. 과거의 `/` 표기나 선언과 동봉 파일의 차이는 원본을 확인한다. 예를 들어 `object_store`의 선언은 `MIT/Apache-2.0`이며 `LICENSE.txt`와 `NOTICE.txt`에는 Apache 조건과 humantime 출처가 있다. [Apache-2.0 제4조](https://www.apache.org/licenses/LICENSE-2.0#redistribution)와 각 의존성의 저작권·허가·변경 고지를 적용한다.
2. `matchit`의 `LICENSE.httprouter`, `encoding_rs`의 `LICENSE-WHATWG`, [Unicode-3.0](https://spdx.org/licenses/Unicode-3.0.html) 조건이 붙은 데이터처럼 별도 고지가 있는 부분을 확인한다.
3. SQLite 구성의 `libsqlite3-sys`는 SQLite를 함께 빌드한다. 서버 DB의 TLS 구성은 `ring`의 ISC·BoringSSL 등 별도 원문과 `webpki-roots` 인증서 데이터의 [CDLA-Permissive-2.0](https://cdla.dev/permissive-2-0/) 조건도 확인한다.
4. Vite 개발 의존성인 `lightningcss`와 플랫폼별 패키지를 함께 배포한다면 [MPL-2.0 제3조](https://www.mozilla.org/en-US/MPL/2.0/)에 따라 해당 소스 제공과 안내 방법을 확인한다. CSV만으로 최종 배포본의 고지 의무를 충족할 수는 없다.
