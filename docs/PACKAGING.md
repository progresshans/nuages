# 개발판 패키지 만들기와 설치

[수동 후보](../.github/workflows/candidate.yml)의 `packages`는 Ubuntu의 새 작업 공간에서 잠긴 의존성을 받고 아래 패키지 생성·해시 검사와 격리된 설치를 수행한다. `release`도 이 작업을 병렬로 실행한다. PR마다 설치하거나 Mac에서 이 전체 빌드를 반복할 필요는 없다. 저장소 읽기 권한만 사용하고 발행하지 않는다.

개발판은 전체 커밋 ID로 구분한다. [설치할 소스 선택](../crates/nuages-cli/README.md#nuages-소스-선택) · [버전 정책](SUPPORT.md) · [기존 앱 이전](UPGRADING.md)

## 새 프로젝트에서 시작하기

원격 후보의 `apps`는 [독립 설치 도구](../dev/standalone.py)를 두 환경에서 실행한다. `release`도 같은 경로를 포함한다.

- macOS에서는 저장소 밖에 새 디렉터리를 만들고 소스와 CLI 아카이브의 지문을 확인한다. 잠금 파일을 포함한 CLI 패키지를 설치한다. 소스의 `minimal`·`board`와 고정 Git의 `api`·`new-module`을 생성한다. 별도로 새 `minimal`에 모델·모듈·진입 라이브러리와 테스트 네 파일을 적용해 [Lantern](FIRST_APP.md)을 실행한다. 같은 이름으로 생성이 거부되는지, 실제 잠금 파일이 선택한 소스를 쓰는지 확인한다.
- Linux에서는 이미 기동한 격리 서버를 재사용하고 API 앱을 PostgreSQL 전용과 MySQL 전용으로 각각 빌드한다. 드라이버 트리와 실제 접속을 함께 확인한다. 다른 서버나 SQLite 드라이버를 함께 켜지 않는다.
- 생성한 메모 앱에서 이력 생성·적용·재적용과 DB 진단을 확인한다. 실제 HTTP 프로세스 두 번으로 가입과 로그인, 다른 계정의 접근 거절, 수정과 오래된 버전 충돌, 정상 종료와 재시작 후 검색을 확인한다. Board는 빌드와 등록한 경로를 확인한다.

세 환경의 의존성 소스가 다르므로 결과를 구분한다. 별도의 레지스트리 시뮬레이션을 공개 패키지 설치 성공으로 표시하지 않는다. Git 앱을 이전할 때는 의존성 변경을 검토하고 앱의 새 잠금 파일을 함께 저장한다.

## 로컬 레지스트리에서 새 앱 설치 검토

개발용 릴리스 담당자가 [소스 묶음](#유지관리자가-로컬-후보-만들기)을 만든 소스에서만 실행한다. Cargo의 [대체 레지스트리](https://doc.rust-lang.org/cargo/reference/registries.html)와 [로컬 레지스트리](https://doc.rust-lang.org/cargo/reference/source-replacement.html#local-registry-sources)를 이용한다. 외부 Rust 의존성을 한 번 준비한 뒤 아래 작업은 오프라인이다.

```sh
python3 dev/registry-check "$bundle"
```

`bundle`은 현재 커밋에서 `dev/package`로 만든 신뢰하는 새 경로다. [검사](../dev/registry-check)는 이번 실행을 위한 임시 Cargo 홈에서 CLI와 매크로 아카이브의 출처와 파일 내용을 확인한다. 독립 CLI를 설치한 뒤 `new --registry rehearsal`로 세 템플릿의 잠금 파일에서 런타임과 매크로의 버전·출처·체크섬을 대조한다. API 앱에 `new-module`로 만든 모듈을 연결해 빌드하고 경로 등록과 초기 DB 적용 및 재적용을 확인한다. 끝나면 임시 산출물을 정리한다.

이때만 런타임 복사본에서 매크로와 고정 Git 의존성이 임시 레지스트리를 가리키게 한다. OpenID Connect는 검토한 Git 커밋을 그대로 묶는다. 같은 이름과 버전을 가진 crates.io 의존성으로 대체하지 않는다. 검사 도구는 발행이나 사용자 Cargo 설정 변경을 수행하지 않는다. 실제 발행 전에는 레지스트리 의존성 결정, 소유 권한 확인, 원래 매니페스트의 설치와 고지 검토가 추가로 필요하다.

## 서버 요청 관리 변경 소스

[소스 5f115c68](https://github.com/progresshans/nuages/tree/5f115c68716d233d3b7357c149bd293fefe7e26f)에서 `python3 -B dev/package <새-폴더>`와 `shasum -a 256 -c SHA256SUMS`로 로컬 네 파일을 대조했다. 런타임 소스, CLI·매크로의 패키지 내용과 의존성 목록을 확인했다. 설치 시험은 [실행 소스별 기록](RELEASE.md#서버-요청-관리와-로그인-정책)을 본다.

| 파일 | 로컬 SHA-256 |
| --- | --- |
| `nuages-0.1.0-dev-5f115c68716d-source.tar.gz` | `88c7dc8910bbcadd68215ad485d9a6ce642bfae7ce374f3f7a0ed335c2bc9693` |
| `nuages-cli-0.1.0-dev.crate` | `6aee8e3b98a88a46d7a99d58bf1f02bd604a598ad70b40d2c8d23164ca6ca164` |
| `nuages-derive-0.1.0-dev.crate` | `2ad1bc1b1879f3a6c7121a66d66d1e90fca9e68155490b0144e48f9381b87387` |
| `source.json` | `28805ad74416b3c371dbe50a469b618036e68731919585af1aeecf50b1a1cb61` |

## 로그인과 앱 구성 변경 소스

[검증 소스 190f2a0c](https://github.com/progresshans/nuages/tree/190f2a0cde8a36f24b589f64cdd02a634bc7b153)에서 `python3 -B dev/package <새-폴더>`로 생성하고 `shasum -a 256 -c SHA256SUMS`로 대조했다. [격리 레지스트리 검사](https://github.com/progresshans/nuages/actions/runs/52339659755/job/161879446288)의 CLI와 매크로 지문이 일치했다. 이 검사는 대체한 OIDC 출처와 임시 레지스트리를 쓴다. 공개 발행은 보류한다.

| 파일 | 로컬 SHA-256 |
| --- | --- |
| `nuages-0.1.0-dev-190f2a0cde8a-source.tar.gz` | `782251c6efd43746af0697f83f97ea48953070320ff84269c76f3d19db97de4b` |
| `nuages-cli-0.1.0-dev.crate` | `950e2a87fd906c08732224c52a708da94ba2e50feca51bfcf8282f0b060207db` |
| `nuages-derive-0.1.0-dev.crate` | `38a165579fb27f7cb798a7209523c6f7916f86776d972075d18f6ea33f455860` |
| `source.json` | `ddb1ba3edd8b67cddb3cdbc5e971816dd7287ceb938ac62819391b5bf91ab895` |

## 전면 리팩토링 개발판 소스

[검증 커밋](https://github.com/progresshans/nuages/tree/b72c8dca96d58dba5eb39964427e0395cc57b7a7)을 체크아웃하고 `python3 -B dev/package <새-폴더>`로 만든 파일이다. 출력 폴더에서 `shasum -a 256 -c SHA256SUMS`로 묶음을 확인한다. 아래 지문은 이 소스 기준이다. 후속 문서 변경을 포함한 커밋으로 다시 묶으면 소스 지문이 달라진다.

| 로컬에서 만든 평가 파일 | SHA-256 |
| --- | --- |
| `nuages-0.1.0-dev-b72c8dca96d5-source.tar.gz` | `5b7a062000f4281dbf3f8d0eb050a5c643b336da8d1a43856eaa4b00413effd7` |
| `nuages-cli-0.1.0-dev.crate` | `39134130823bb5089f08df99c26ccfea2337e79696565d2ee02c5c504b5f98b0` |
| `nuages-derive-0.1.0-dev.crate` | `174fa2ace0e82ed4ee2ab9401078ae00fec2d8d551754e1a4877cd0535ef4dbf` |
| `source.json` | `1b46f7a9eac15d12436198320cc5ab33a91b31749671c50dccd3c7f7c6bd7ef2` |

[원격 패키지 검사](https://github.com/progresshans/nuages/actions/runs/52306959327/job/161767659968)에서 각 파일의 내부 지문을 검증했다. 로그에 공개된 CLI와 매크로의 지문도 로컬 파일과 일치했다. `source.json`은 잠금 파일의 외부 Rust 패키지 454개를 기록한다. [임시 레지스트리](#로컬-레지스트리에서-새-앱-설치-검토)는 실제 발행본과 소스 지정이 다르다.

[macOS의 독립 설치](https://github.com/progresshans/nuages/actions/runs/52306959327/job/161767659484)는 CLI로 새 앱을 만들고, 실행 파일과 소유권 테스트를 함께 빌드한 다음 테스트가 실제 한 건 이상 통과했는지 확인했다.

| 프로젝트 | 입력 | 신규 / 재사용한 산출물 | 빌드 시간(초) |
| --- | --- | ---: | ---: |
| minimal | bundle | 223 / 11 | 66.861 |
| lantern | bundle | 3 / 231 | 4.474 |
| api | git | 6 / 227 | 31.797 |
| board | bundle | 81 / 192 | 63.851 |

새 환경에서 최소 앱을 먼저 빌드했다. 그 다음 같은 런타임과 기능을 쓰는 Lantern에서는 세 항목만 컴파일했다. 설치 순서와 기존 의존성에 영향을 받으므로 앱 간 성능 순위로 해석하지 않는다.

## P66 개발판 패키지

입력 소스는 [`29cf0945c7595afa8d891ede0469893fb46a715d`](https://github.com/progresshans/nuages/tree/29cf0945c7595afa8d891ede0469893fb46a715d)다. 명령 `python3 dev/package`가 만든 소스 내 885개 파일을 같은 커밋의 Git 아카이브와 비교했다. 템플릿·라이선스 링크는 대상의 바이트로 기록했다. 외부 Rust 패키지 454개의 잠금 정보와 라이선스 선언을 `source.json`에 담았다.

| 로컬 평가 파일 | SHA-256 |
| --- | --- |
| `nuages-0.1.0-dev-29cf0945c759-source.tar.gz` | `5310bdfc6630dd0f327d284543083600b915d22a4e964a4337b03f79859d5587` |
| `nuages-cli-0.1.0-dev.crate` | `2dae6035b304e70b8a2852fc942b39784e45df6dd921e835b088b978304a3222` |
| `nuages-derive-0.1.0-dev.crate` | `233f346a73102f0f0d69fd3cb37771dcfcc57f7594345295e5a85b96986de312` |
| `source.json` | `5412100321da3fcef5dfb80e31318801fe734529ee8966088522054424e8988b` |

[macOS ARM64 자동 설치](https://github.com/progresshans/nuages/actions/runs/52245791196/job/161565438574)는 새 디렉터리에 CLI 아카이브를 설치하고 템플릿 세 종류와 모듈을 생성했다. [Linux의 드라이버별 설치](https://github.com/progresshans/nuages/actions/runs/52245791196/job/161565439249)는 API 앱에서 각 드라이버 하나만 활성화했다. 시간은 잠금 파일 생성 후 Cargo 빌드 호출만 측정한 값이다. 의존성이 있는 후속 빌드와 초기 빌드의 차이를 엔진 성능으로 해석하지 않는다.

| 경로 | HTTP 경로 수 | 빌드 초 | 빌드 / 재사용 |
| --- | ---: | ---: | ---: |
| macOS 소스 기본 HTML 앱 | 6 | 74.37 | 219 / 11 |
| macOS 고정 Git API와 공용 모듈 | 8 | 28.94 | 5 / 224 |
| macOS 소스 Board | 15 | 56.61 | 79 / 190 |
| Linux PostgreSQL 단독 API | 6 | 52.85 | 245 / 0 |
| Linux MySQL 단독 API | 6 | 24.34 | 18 / 215 |

메모 앱은 이력 초기 적용 1건과 재적용 0건, 가입, 로그인, 생성 201, 타 계정 상세 404, 오래된 수정 409, 정상 종료 후 재시작과 검색을 확인했다. HTML·API 경로 차이도 검사했다. Board 템플릿은 생성·빌드·경로 검사를 했다.

[격리 레지스트리](https://github.com/progresshans/nuages/actions/runs/52245791196/job/161565439056)에서 CLI와 매크로의 지문이 이 표와 같았다. 세 템플릿의 의존성을 해석하고 `api`와 `visits` 모듈을 연결해 경로 8개와 최초 적용·재적용을 확인했다. Git으로 고정한 OpenID Connect 입력은 같은 커밋을 이 임시 레지스트리에만 적재했다. 실제 crates.io 업로드나 공개 버전 선택은 하지 않았다. [발행 전에 확인할 사항](RELEASE.md#발행하기-전에-남은-결정)

## P58 후보의 식별자

[커밋 `0739850f6add23b4ef46013508f06d4286f271b8`](https://github.com/progresshans/nuages/tree/0739850f6add23b4ef46013508f06d4286f271b8)에서 `python3 dev/package`로 만든 평가용 산출물이다. 소스 아카이브의 파일 843개를 Git과 대조했다. 심볼릭 링크 10개는 참조 대상의 내용으로 보관한다. `source.json`은 외부 의존성 454건을 기록하며 작업 공간의 `Cargo.lock` SHA-256은 `9c409487a43dac6b6586157b49b86af8954ef02d62e07d92f2997d411c0dc726`이다. 다른 소스나 도구 버전에서 만든 파일을 한 후보에 섞지 않는다.

| 파일 | SHA-256 |
| --- | --- |
| `nuages-0.1.0-dev-0739850f6add-source.tar.gz` | `dbb5ff6d440484f3abe46af236993e3ae1f0f8488cb02e5c36d852a16b8f8dc5` |
| `nuages-cli-0.1.0-dev.crate` | `ac925ce2a27a6d49064b25c271da78e0300909d409954407a466f260707991df` |
| `nuages-derive-0.1.0-dev.crate` | `131981ca9c044c794d248f90fa326276d2457a74fade457f83334d3103ef6f75` |
| `source.json` | `01da8ad081fe2cbf13886d1828f26cdd71e38ec1b3c5add81c80f80cf4c54724` |

### 직접 설치해 확인한 경로

macOS ARM64, Rust 1.100.1에서 독립 CLI 아카이브를 풀어 `cargo install --locked --debug`로 설치했다. 네 프로젝트를 새로 생성하고 같은 위치에 다시 생성하면 거절하는 것도 확인했다. 아래 두 앱은 서로 다른 잠금 파일과 DB를 사용한다.

| 설치 경로 | 확인한 동작 |
| --- | --- |
| 소스 묶음 | `NUAGES_SOURCE`로 지정한 로컬 런타임·매크로를 사용하는 최소 HTML 앱에서 명세 경로 6개를 확인했다. 같은 계정의 변경이 서버 렌더링과 JSON에 함께 나타났다. 기본 Board 프로젝트도 생성했다. |
| 고정 Git | 공개 저장소에서 지정 커밋을 받아 Cargo의 격리된 Git 캐시에 준비했다. `--rev`로 API 앱과 공용 모듈을 생성하고 함께 빌드했다. 두 Nuages 패키지의 잠금 파일 출처가 같은 커밋이었다. 경로 8개, 모듈 항목 생성 201, 다른 사용자 상세 404, HTML 경로 404를 확인했다. |
| [격리 레지스트리](#로컬-레지스트리에서-새-앱-설치-검토) | 세 템플릿의 런타임·매크로 출처와 체크섬을 비교했다. API 앱과 모듈을 설치해 경로 8개, 적용 1건과 재적용 0건을 확인했다. |

첫 두 설치에서는 실제 HTTP 서버에서 가입·로그인, 생성 201, 다른 사용자의 상세 조회 404, 수정과 충돌 409, SIGTERM 종료와 재시작 후 마지막 정상 값을 확인했다. 각 DB는 첫 적용 1건, 재적용 0건이었다. 두 앱 모두 명시적으로 상태 확인 경로를 추가하기 전에는 `/ops/live/`와 `/ops/ready/`가 없다. [독립 앱 Orchard](../dev/orchard/README.md)에서는 이 경로를 켜고 검사한다.

실제 발행할 런타임 아카이브와 공개 레지스트리 설치 결과는 없다. [고정 Git 입력](DEPENDENCIES.md#openid-connect-의존성)과 원래 매니페스트는 유지한다. CLI와 매크로가 로컬에서 묶이고 임시 레지스트리의 앱이 실행되더라도 공개 발행은 별도 결정이다.

## P50 후보의 식별자

[소스 `4244ba81652acfc84429de2ea001197af87b52d3`](https://github.com/progresshans/nuages/tree/4244ba81652acfc84429de2ea001197af87b52d3)에서 `python3 dev/package <새-출력-경로>`로 후보를 만들었다. 세 아카이브와 `source.json`의 SHA-256을 대조하고, 독립 앱 두 버전이 사용하는 런타임의 소스 묶음 773개 파일을 각각 대조했다. 검사한 원본은 아래와 같다. 압축 도구가 다를 때는 커밋과 풀어 놓은 파일의 내용도 확인한다.

| 파일 | SHA-256 |
| --- | --- |
| 작업 공간 `Cargo.lock` | `9c409487a43dac6b6586157b49b86af8954ef02d62e07d92f2997d411c0dc726` |
| `nuages-0.1.0-dev-4244ba81652a-source.tar.gz` | `8bad7140753b49380b7b6d1b23211c94771ebb5b6d1302bcb17f9478a41457ef` |
| `nuages-cli-0.1.0-dev.crate` | `725cd66d3be0f9b7d08e49195bbf85b7fa04b0f2c1d1cd866306fd7e4e86e340` |
| `nuages-derive-0.1.0-dev.crate` | `ed34710937d361bca17ccfc231f1cfb4619ec0a1afcc994d94cc401b6ba819c9` |

외부 의존성은 미리 준비했다. 별도 설치 경로에 CLI 아카이브를 풀어 `--locked --offline --debug`로 설치했다. 런타임은 소스 묶음을 사용한다. [독립 설치 결과](RELEASE.md#p50-독립-앱과-배포-판단) · [발행 조건](DEPENDENCIES.md#p50-후보의-의존성)

## P42 후보의 식별자

검증한 소스는 [`69202e7cdb577806a8de1c1a632d92a80f3f880f`](https://github.com/progresshans/nuages/tree/69202e7cdb577806a8de1c1a632d92a80f3f880f)다. 후속 설명 문서의 커밋과 구분한다. 이 후보의 원본 작업 공간 `Cargo.lock` SHA-256은 `9c409487a43dac6b6586157b49b86af8954ef02d62e07d92f2997d411c0dc726`이다. 같은 버전 번호를 쓰는 다른 후보의 산출물과 섞지 않는다. 공개 레지스트리로 발행하지 않았다.

- [패키지 도구](../dev/package)로 소스 744개를 묶고 CLI·파생 매크로 아카이브를 대조했다. 만들어진 `SHA256SUMS`로 세 묶음과 `source.json`을 확인했다. 시험한 소스 묶음의 SHA-256은 `ff7269cf72f742144e8c9dafd816742e959d0a1b83664511a4e32348bc892b11`이다. 다른 도구 버전에서 다시 압축한 파일은 커밋과 파일 내용도 확인한다.
- CLI 아카이브를 풀어 별도 설치 경로에 `--locked --offline --debug`로 설치했다. 생성한 앱은 소스 묶음의 로컬 런타임을 사용했다. [독립 앱 설치와 이전 결과](RELEASE.md#p42-첫-배포-후보-검증)와 [의존성 범위](DEPENDENCIES.md#p42-후보의-의존성과-발행-조건)를 확인한다.
- 소스에서 직접 평가하려면 위 커밋을 체크아웃하고 `python3 dev/package <새-출력-경로>`를 실행한다. 이 도구는 네트워크를 통해 잠금 항목을 새로 선택하지 않는다. 필요한 외부 의존성은 먼저 `cargo fetch --locked`로 준비한다. 설치와 운영 전환은 각각 별도로 판단한다.

## 소스 묶음에서 새 앱 설치하기

신뢰하는 경로에서 받은 한 후보의 파일만 빈 디렉터리에 모은다. 제공자가 알려 준 전체 커밋 ID와 `source.json`의 `git`을 대조한 뒤 체크섬을 확인한다. 다음 예는 macOS 기준이다. Linux에서는 `sha256sum -c SHA256SUMS`를 쓸 수 있다. 확인이 실패하면 압축을 풀기 전에 같은 후보의 파일을 다시 받는다.

```sh
shasum -a 256 -c SHA256SUMS
mkdir source
tar -xzf nuages-*-source.tar.gz -C source
export NUAGES_SOURCE="$(cd source/nuages-* && pwd -P)"
shasum -a 256 "$NUAGES_SOURCE/Cargo.lock"
```

마지막 값과 `source.json`의 `cargo_lock_sha256`이 같아야 한다. 소스 묶음에는 라이선스·매크로·런타임·CLI·예제·설계 문서와 원래의 `Cargo.lock`이 있다. 설치할 때 Git 작업 트리나 심볼릭 링크가 필요 없다. 외부 Rust 의존성 원본은 포함하지 않으므로 인터넷이 없는 환경에서는 먼저 의존성을 준비한다.

같은 디렉터리에서 CLI를 설치하고 소스 트리 밖에 앱을 만든다. 여기서는 로컬 검사용으로 디버그 빌드를 사용한다. 아래 예시는 같은 소스 묶음에서 서로 다른 이름으로 만든 앱의 빌드 디렉터리를 공유한다. [버전 비교나 별도 체크아웃](LOCAL_DEVELOPMENT.md#반복-개발과-여러-db-검증의-캐시)에는 이 설정을 이어 쓰지 않는다. 앱마다 별도의 작업 공간, 잠금 파일, 마이그레이션과 DB를 사용한다.

```sh
export CARGO_TARGET_DIR="$PWD/build"
cargo install --path "$NUAGES_SOURCE/crates/nuages-cli" --locked --debug --root "$PWD/tools"
export PATH="$PWD/tools/bin:$PATH"
nuages new --help
nuages new my-notes --template minimal
nuages new notes-api --template api
nuages new my-board
nuages new-module desk-notes
```

| 생성 경로 | 용도 |
| --- | --- |
| `my-notes` | 개인 메모를 HTML과 JSON으로 읽고 쓴다. |
| `notes-api` | 같은 메모를 JSON으로 처리한다. HTML과 이미지 의존성을 제외한다. |
| `my-board` | 기본 Board 앱에서 게시글, 발행, 관리자와 대표 이미지를 사용한다. |
| `desk-notes` | 여러 앱에 설치할 라이브러리다. 생성한 `README.md`에 따라 호스트에 의존성과 등록 코드를 추가한다. 호스트와 같은 Nuages 소스를 선택하고 각 호스트에서 마이그레이션을 만든다. |

기존 경로에는 새 프로젝트를 만들지 않는다. 위 네 명령 중 필요한 것만 실행해도 된다. 로컬 앱의 `Cargo.toml`이 상대 경로로 소스 묶음을 참조하므로 앱과 소스의 상대 위치를 유지한다.

## CLI 아카이브와 Git으로 설치하기

다른 방법으로, 확인한 `nuages-cli-*.crate`만 풀어 CLI를 설치할 수 있다. 별도의 빈 작업 디렉터리에서 시작한다. `revision`을 실제 저장소에서 읽을 수 있는 후보의 전체 40자리 커밋 ID로 바꾼다. CLI 설치와 앱의 Nuages 의존성을 같은 후보에 맞춘다.

```sh
mkdir cli-source
tar -xzf nuages-cli-*.crate -C cli-source
cargo install --path cli-source/nuages-cli-* --locked --debug --root "$PWD/tools"
export PATH="$PWD/tools/bin:$PATH"
unset NUAGES_SOURCE
revision='<전체-커밋-ID>'
nuages new notes-api --template api --rev "$revision"
nuages new-module desk-notes --rev "$revision"
```

프로젝트를 만들 때는 Git에 접속하지 않는다. 앱에서 처음 의존성을 해결할 때 Cargo가 지정한 커밋을 사용한다. `--rev`와 `NUAGES_SOURCE`는 동시에 지정할 수 없다.

## 독립 앱 확인하기

생성한 앱 디렉터리에서 실행한다. 새 앱의 첫 `nuages check`에서 Cargo가 앱 자체의 `Cargo.lock`을 만든다. 기존 프로젝트를 갱신할 때는 [이전 안내](UPGRADING.md)에 따라 기존 잠금 파일과 적용 이력을 보존한다.

```sh
nuages check
cargo tree --locked -i nuages
cargo tree --locked -i nuages-derive
nuages describe
nuages migrations make --dry-run
nuages migrations make
nuages migrations check
nuages migrations plan
nuages migrations apply
nuages migrations status
nuages run
```

- 두 의존성의 출처를 확인한다. 로컬에서는 압축을 푼 같은 소스의 `crates/nuages`와 `crates/nuages-derive`를 가리켜야 한다. Git에서는 앱의 `Cargo.lock`에서 두 패키지의 `source` 끝에 있는 전체 커밋 ID를 대조한다. 같은 개발 버전 문자열만으로는 출처를 알 수 없다.
- `my-notes`는 [메모 목록](http://127.0.0.1:8000/notes/)에서 가입·로그인 후 메모를 만들고 수정한다. 다른 계정에서 목록과 상세 화면이 분리되는지 확인한다. `notes-api`에서는 생성한 `README.md`의 예제로 같은 동작을 시험한다. `/api/notes/`와 `/openapi.json`은 열리고 `/notes/`는 404다. 같은 포트를 사용할 때는 앞의 서버를 먼저 종료한다.
- 앱과 모듈에 있는 `licenses/nuages/`의 라이선스 원문 두 개와 `NOTICE.md`를 확인한다. 고지 대상은 원본 템플릿이다. 앱의 `Cargo.lock`과 마이그레이션은 앱 소스와 함께 보관한다.

## 유지관리자가 로컬 후보 만들기

깨끗한 체크아웃에서 Python 3.11 이상, Git, Rust와 Cargo를 사용한다. 설치한 앱 자체는 Python에 의존하지 않는다.

```sh
cargo fetch --locked
./dev/package target/preview
```

[패키지 도구](../dev/package)는 새 디렉터리를 사용한다. 기존 결과를 교체하지 않는다. 파일을 만들 때는 Cargo를 오프라인으로 실행한다.

| 결과 | 확인할 내용 |
| --- | --- |
| `nuages-<버전>-<커밋 앞 12자리>-source.tar.gz` | 해당 커밋의 Git 아카이브에서 라이선스와 CLI 템플릿의 저장소 내부 링크를 실제 파일로 변환한다. Git의 자동 줄바꿈 변환을 끄고 묶은 잠금 파일을 커밋의 원본과 대조한다. 로컬 DB·빌드 캐시·미추적 파일은 넣지 않는다. |
| `nuages-cli-*.crate`, `nuages-derive-*.crate` | Cargo가 작성한 두 아카이브다. 커밋, 패키지 이름·버전, 라이선스 선언과 원문, 소스와 CLI 템플릿의 내용, CLI 잠금 파일의 패키지 정보를 확인한다. |
| `source.json` | 전체 커밋 ID, 잠금 파일 SHA-256, Rust 외부 패키지별 버전·출처·레지스트리 체크섬과 라이선스 선언이다. Git 의존성은 출처의 전체 커밋으로 구분한다. |
| `SHA256SUMS` | 위 네 파일의 전송 오류를 확인한다. 파일 출처의 신뢰성과 서명은 별도 확인이 필요하다. |

파일 목록은 후보 커밋이 추적하는 두 크레이트의 `src/`와 CLI의 `templates/`에서 가져온다. Board의 Rust 원본과 Notes·공용 모듈의 소스, 안내문과 별도 고지 파일을 포함한다. 생성기에 직접 들어 있는 고지도 소스와 함께 대조한다. 해당 경로에서 파일이 빠지거나 추가되거나 내용이 다르면 패키지 생성을 중지한다. 줄바꿈 자동 변환이나 링크 처리로 내용이 다르다면 체크아웃 설정을 확인한다. 패키지 생성은 `--no-verify`로 자동 빌드를 생략하므로 [실제 설치와 실행](#독립-앱-확인하기)을 따로 확인한다.

런타임 `nuages`는 현재 [OpenID Connect의 수정 커밋](DEPENDENCIES.md#openid-connect-의존성)에 의존한다. [Cargo의 패키징 규칙](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#multiple-locations)에 따라 Git 의존성에 버전을 추가해도 배포용 매니페스트는 레지스트리를 사용한다. 따라서 수정이 포함된 레지스트리 버전이 나올 때까지 런타임은 원래 Git 의존성을 보존하는 소스 묶음으로 전달한다.

이 명령은 레지스트리 발행, GitHub Release 생성, 운영 배포를 수행하지 않는다. 실행 파일과 프런트엔드 번들을 재배포할 때는 [최종 배포물의 고지](DEPENDENCIES.md#재배포-전에-확인할-것)를 별도로 검토한다.
