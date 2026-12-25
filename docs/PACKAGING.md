# 개발판 패키지 만들기와 설치

개발판은 전체 커밋 ID로 구분한다. [설치할 소스 선택](../crates/nuages-cli/README.md#nuages-소스-선택) · [버전 정책](SUPPORT.md) · [기존 앱 이전](UPGRADING.md)

## 소스 묶음에서 새 앱 설치하기

신뢰하는 경로에서 받은 한 후보의 파일만 빈 디렉터리에 모은다. 제공자가 알려 준 커밋 ID와 `source.json`을 대조한다. 다음 예는 macOS 기준이다. Linux에서는 `sha256sum -c SHA256SUMS`를 쓸 수 있다.

```sh
shasum -a 256 -c SHA256SUMS
tar -xzf nuages-*-source.tar.gz
cd nuages-*/
export NUAGES_SOURCE="$PWD"
cargo install --path crates/nuages-cli --locked --root "$PWD/.local/cli"
export PATH="$PWD/.local/cli/bin:$PATH"
cd ..
nuages new my-board
cd my-board
nuages check
nuages migrations make
nuages migrations plan
nuages migrations apply
nuages run
```

소스 묶음에는 라이선스·매크로·런타임·CLI·예제·설계 문서와 원래의 `Cargo.lock`이 있다. Git 작업 트리와 심볼릭 링크는 필요 없다. 외부 Rust 의존성 원본은 포함하지 않는다. 인터넷이 없는 환경에서는 해당 의존성을 미리 준비한다. 새 앱은 별도 작업 공간이다. 앱의 자체 `Cargo.lock`을 소스와 함께 관리한다. 상대 경로로 연결했으므로 소스 디렉터리도 보관한다.

CLI 아카이브만 받은 경우에는 해당 `.crate`를 풀고 그 안에서 `cargo install --path . --locked`를 실행한다. `NUAGES_SOURCE`를 해제하고 `nuages new my-board --rev <전체-커밋-ID>`를 사용하면 Cargo가 해당 Git 커밋에서 런타임과 매크로를 함께 가져온다. 이 경로에는 저장소에서 읽을 수 있는 커밋이 필요하다.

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
| `nuages-cli-*.crate`, `nuages-derive-*.crate` | Cargo가 작성한 두 아카이브다. 커밋·라이선스 원문·템플릿을 확인한다. 자동 빌드는 생략하고 설치할 후보를 실제로 사용하는 앱에서 확인한다. |
| `source.json` | 전체 커밋 ID, 잠금 파일 SHA-256, Rust 외부 패키지별 버전·출처·레지스트리 체크섬과 라이선스 선언이다. Git 의존성은 출처의 전체 커밋으로 구분한다. |
| `SHA256SUMS` | 위 네 파일의 전송 오류를 확인한다. 파일 출처의 신뢰성과 서명은 별도 확인이 필요하다. |

런타임 `nuages`는 현재 [OpenID Connect의 수정 커밋](DEPENDENCIES.md#openid-connect-의존성)에 의존한다. [Cargo의 패키징 규칙](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#multiple-locations)에 따라 Git 의존성에 버전을 추가해도 배포용 매니페스트는 레지스트리를 사용한다. 따라서 수정이 포함된 레지스트리 버전이 나올 때까지 런타임은 원래 Git 의존성을 보존하는 소스 묶음으로 전달한다.

이 명령은 레지스트리 발행, GitHub Release 생성, 운영 배포를 수행하지 않는다. 실행 파일과 프런트엔드 번들을 재배포할 때는 [최종 배포물의 고지](DEPENDENCIES.md#재배포-전에-확인할-것)를 별도로 검토한다.
