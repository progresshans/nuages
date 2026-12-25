# Nuages CLI

CLI는 [개발판 소스 묶음](https://github.com/progresshans/nuages/blob/main/docs/PACKAGING.md)을 풀거나 Nuages를 체크아웃한 뒤 루트에서 설치한다.

```sh
cargo install --path crates/nuages-cli --locked --root "$PWD/.local/cli"
export PATH="$PWD/.local/cli/bin:$PATH"
nuages new ../my-board
cd ../my-board
nuages check
nuages migrations make
nuages migrations plan
nuages migrations apply
nuages run
```

`nuages new`는 기존 경로를 덮어쓰지 않는다. Board 템플릿과 두 라이선스 원문은 CLI에 포함된다. 생성 후 의존성을 해석한 앱의 `Cargo.lock`과 마이그레이션을 함께 보관한다.

## Nuages 소스 선택

**Git 커밋으로 고정** · `nuages new my-board --rev <전체-커밋-ID>`는 로컬 소스 디렉터리 없이 앱을 만든다. [Nuages](https://github.com/progresshans/nuages)의 검토한 커밋 ID 40자리를 지정한다. 브랜치명이나 축약 ID는 받지 않는다. `NUAGES_SOURCE`와 함께 지정할 수 없다. 생성 시 네트워크를 사용하지 않고 이후 Cargo가 런타임과 매크로를 해당 커밋에서 가져온다. CLI와 런타임 버전이 다르면 의존성 해석이 실패한다. 같은 개발 버전 안에서도 공개 API가 달라질 수 있으므로 CLI와 같은 커밋을 권장한다.

**로컬 개발** · `nuages new my-board`가 만드는 `Cargo.toml`은 로컬 `crates/nuages`에 상대 경로로 의존한다.

[DB 작업](https://github.com/progresshans/nuages/blob/main/docs/TASKS.md)을 등록한 앱에서는 `nuages tasks list`와 `nuages tasks history <id>`로 현재 상태와 이력을 확인한다. `nuages tasks run`은 처리 가능한 작업을 한 번 비우고, `nuages tasks worker`는 계속 처리한다. `nuages jobs`는 기존 로컬 알림에 쓴다.

체크아웃은 `NUAGES_SOURCE`, CLI를 빌드한 체크아웃, 현재 디렉터리와 상위 디렉터리 순서로 찾는다. `NUAGES_SOURCE`를 지정하면 해당 경로만 검사한다. 로컬 패키지에서 설치했거나 저장소를 옮겼다면 새 앱을 만들기 전에 `NUAGES_SOURCE`를 Nuages 저장소 루트로 설정한다. 이미 만든 앱의 상대 위치가 바뀌면 해당 앱의 `Cargo.toml`을 수정한다.

개발 체크아웃은 원본 Board 소스와 라이선스를 상대 심볼릭 링크로 참조한다. [Cargo 패키징](https://doc.rust-lang.org/cargo/commands/cargo-package.html#description) 시에는 각 대상의 파일 내용이 들어간다. Windows에서 Git이 링크를 일반 텍스트로 저장했다면 심볼릭 링크를 만들 수 있도록 설정하고 `core.symlinks=true`로 새로 체크아웃한 뒤 CLI를 다시 설치한다.
