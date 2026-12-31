# Nuages 로컬 개발과 DB 테스트

[첫 앱](../README.md#run-your-first-app)은 로컬 Rust와 SQLite로 실행한다. 개발은 최신 stable을 권장한다. `Cargo.toml`의 [rust-version](https://doc.rust-lang.org/cargo/reference/rust-version.html) 1.95는 이 소스를 사용할 수 있는 최소 Rust 버전이다. `rustup update stable`로 개발 도구를 최신화해도 이 값은 유지한다. Linux ARM64에서 1.95.0, Apple Silicon Mac에서 1.100.1로 확인했다. [CLI 설치](../crates/nuages-cli/README.md) · [기존 앱 전환](UPGRADING.md) OrbStack은 PostgreSQL이나 MySQL이 필요한 개발을 위한 선택 도구다.

## 같은 소스에서 검사를 묶는 방법

여러 담당자가 같은 체크아웃의 같은 기능으로 확인할 항목을 모았다면 저장소 루트에서 한 번 실행한다. `--plan`을 붙이면 빌드 없이 선택을 확인한다.

```sh
./dev/verify nuages/storage=resource_reads:: nuages/storage=routes:: nuages/storage=query_flow::on_local_sqlite
./dev/verify --features shop/html shop/commerce=shop_on_project_sqlite
```

- 형식은 `패키지/검사대상=테스트필터`다. 필터는 Rust 테스트 이름의 부분 문자열이다. 빼면 해당 실행 파일의 기본 테스트 전체를 실행한다. 같은 실행 파일은 한 번만 실행한다. 필터를 여럿 주면 각각 통과한 테스트가 하나 이상 있어야 한다. 무시된 검사와 잘못된 이름은 통과로 세지 않는다.
- 기본 기능의 조합이 호환되는 검사만 묶는다. 기능을 합치면 의미가 달라지는 API 전용 앱 등은 해당 명령을 따로 유지한다. 서버 DB는 격리와 초기화가 필요한 [기존 DB 도구](../db)를 사용한다. 소스와 설정이 다르면 결과를 재사용하지 않는다.
- `dev/verify`, 로컬 PR 검사와 `db verify`의 공통 Cargo 빌드는 macOS·Linux에서 같은 Git 작업 공간의 연결된 작업 트리끼리 순서를 조율한다. 컴파일이 끝나면 실행 파일별 테스트는 독립적이다. 일반 `cargo`, 다른 clone, 외부 VM에는 적용되지 않는다. 로컬 기본 Cargo 작업 수는 2이며 `CARGO_BUILD_JOBS`로 선택한다. 외부에서 지정한 공용 출력 경로는 격리하지 않으므로 비교용 앱에서 같은 경로를 지정하지 않는다.
- 변경이 작으면 한 담당자가 같은 소스 트리와 출력 경로에서 반복한다. 검사 직전의 `cargo check`나 별도 `cargo build`를 생략한다. 필요할 때만 캐시 소유자와 대상 경로를 확인하고 정리한다. 공간 회수와 누적 쓰기는 별개다.

### 런타임과 매크로가 함께 바뀌는 병렬 개발

경로 의존성이 같은 여러 작업 트리가 하나의 `CARGO_TARGET_DIR`를 사용하면 빌드 잠금만으로 소스가 구분되지는 않는다. A–E 작업에서 한 브랜치의 derive가 다른 브랜치의 런타임에 아직 없는 `INTEGER_RANGE`와 `__integer_bounds`를 참조했다. 실패한 빌드는 검증 결과에 포함하지 않았다.

- 권장 방식은 기능을 각자 편집하고 같은 조합의 로컬 실행은 한 통합 트리에서 모으는 것이다. 검토 가능한 개별 브랜치는 PR의 깨끗한 실행 환경도 사용할 수 있다.
- 독립 실행이 필요하면 작업별 출력 경로를 쓰거나 macOS에서 사용 중이지 않은 공통 의존성 캐시를 APFS 복제한 뒤 로컬 경로 의존성을 다시 컴파일한다. 공통 경로를 지정한 채 작업 디렉터리만 바꾸는 방법은 피한다.
- 이번에는 Cargo의 패키지별 프로필 설정으로 두 로컬 패키지의 산출물을 구분하고, 실제 빌드 로그에 표시되는 컴파일 경로와 실행 파일을 확인했다. 이렇게 해도 테스트 실행 파일과 로컬 런타임이 각각의 설정마다 쌓인다. 임시 디렉터리와 그 사용자를 먼저 확인하고 작업이 끝나면 해당 작업이 만든 산출물만 정리한다. 소스가 다른 브랜치에서 테스트 바이너리를 가져와 실행하지 않는다.
- 테스트 필터가 0건을 선택하면 그 경로를 통과로 기록하지 않는다. 같은 소스로 만들어진 실행 파일에서 올바른 필터를 다시 지정한다. 코드가 달라졌을 때만 새로 컴파일한다.

A–E의 기능 PR이 합쳐진 시점에 이번 작업 전용 임시 Cargo 출력에서 하드링크는 한 번만 세고 파일별 할당 블록을 합산했다. 22.76 GiB 중 `storage` 실행 파일 23개가 9.27 GiB, 공통 의존성 디렉터리들이 1.27 GiB였다. 이 값은 한 시점의 보관 용량이다. 덮어쓴 산출물이 있거나 파일시스템이 블록을 공유할 수 있으므로 물리 SSD의 누적 쓰기량이나 정리 후 회수량으로 환산할 수 없다. 작업을 마친 뒤 이 임시 출력 경로를 사용하는 프로세스가 없음을 확인하고 해당 디렉터리만 제거했다. 같은 볼륨의 사용 가능 공간은 직전과 직후에 각각 44.99 GB와 68.95 GB였다. 볼륨 전체 수치에는 다른 프로세스 활동도 포함된다.

다음 병렬 개발에서는 실행 파일이 큰 `storage`를 작업 트리마다 빌드하기 전에 로컬에서만 확인할 변경을 고른다. 한 소스의 여러 필터는 `./dev/verify`로 함께 돌리고, 이미 해당 조합을 실행하는 PR이 있으면 그 결과를 먼저 사용한다. 다른 브랜치가 만든 매크로와 런타임의 조합을 검증 근거로 쓰지 않는다.

### P43 로컬 빌드 비교

macOS ARM64, Cargo 1.100.1, 작업 수 2, `verify`, 기본 SQLite, 네트워크 없이 위 첫 명령의 세 필터를 비교했다. [실측표](reference/p43-builds.csv)는 같은 P42 제품 소스와 잠금 파일 기준이다. 최초 의존성 준비와 복제는 제외했다. 독립 방식은 기존 `db.build_tests`를 필터마다 호출했다. 같은 캐시를 APFS로 복제한 별도 출력 세 곳과 통합 출력 한 곳을 사용했다. 두 조건에서 런타임 소스의 수정 시간만 갱신해 공통 의존성은 다시 만들지 않았다. 각 조건이 통과한 테스트 28개의 이름과 중복 여부를 대조했다.

| 실행 | Nuages 패키지 재빌드 | 경과 시간 | 호스트 쓰기량 |
| --- | ---: | ---: | ---: |
| 독립 | 3회 | 203.006초 | 5.684 GB |
| 통합 | 1회 | 60.463초 | 2.220 GB |
| 통합 후 소스 변경 없이 같은 테스트 | 0회 | 12.873초 | 0.083 GB |

통합은 Cargo 대상 2개를 빌드하고 228개를 재사용했다. 변경 없는 실행은 230개 모두 재사용했다. 같은 실행에 중복 필터를 추가해도 28개만 실행하고, 없는 필터를 섞으면 실패했다. 두 작업 트리에서 빌드 잠금의 획득과 해제도 대조했다.

시간은 빌드와 테스트가 끝날 때까지다. [NVMe 데이터 단위](https://learn.microsoft.com/en-us/windows/win32/api/nvme/ns-nvme-nvme_health_info_log)의 차이에 512,000을 곱해 장치 전체 호스트 쓰기 바이트를 구했다. 늦은 반영을 위해 종료 후 약 4초까지 포함했고 내장 장치 블록 쓰기와 스왑아웃 카운터를 별도로 관찰했다. 동시 작업과 스왑을 포함한 단일 비교다. 관찰된 약 61%의 차이를 전체 개발 시간의 개선율, 특정 프로세스의 쓰기나 NAND 마모율로 해석하지 않는다. 측정값은 CI 통과 조건이 아니다.

### P51 서버 DB 검사의 실행 위치 비교

[같은 소스 9b364de7c7b3](https://github.com/progresshans/nuages/tree/9b364de7c7b342d3ccb63514728a7229d5348879)에서 `./db candidate servers`를 한 번은 Mac에서, 한 번은 [원격 러너](https://github.com/progresshans/nuages/actions/runs/52155198045)에서 실행했다. PostgreSQL 17.12와 MySQL 8.4.13에서 각각 격리된 검사 27개가 성공했다. 엔진·검사 범위·테스트 이름을 짝지어 비교했다. 백필 재개의 하위 프로세스 출력은 다른 검사로 세지 않았다.

| 실행 | Cargo 새 대상 / 재사용 | 완료까지 | Mac 호스트 쓰기 | Mac 스왑아웃 증가 |
| --- | ---: | ---: | ---: | ---: |
| macOS ARM64, Rust 1.100.1 | 23 / 362 | 199.893초 | 20.192 GB | 0 |
| Ubuntu x86_64, Rust 1.101.0 | 385 / 0 | 335.024초 | 0.579 GB | 0 |

[측정값](reference/p51-servers.csv)은 P43과 같은 장치 카운터 기준이다. 로컬은 OrbStack이 실행 중인 상태에서 새 두 서버를 준비하기 직전부터 검사와 서버 정지를 거쳐 4초 뒤까지다. 원격은 요청 직전부터 러너 대기, 빌드·검사 및 상태 확인을 거쳐 4초 뒤까지다. 그동안 Mac에서는 Cargo와 서버 DB를 실행하지 않았다. 원격 컴파일과 가상 디스크의 쓰기량은 측정하지 않았다.

이 비교에서는 Mac 호스트 쓰기가 약 19.61 GB 줄었고(97.1%) 완료 대기는 약 135초 길어졌다. 로컬은 이미 준비한 의존성을 재사용했다. 서로 다른 하드웨어·Rust 버전·부하의 단일 관찰이다. 개발 전체의 절감률이나 SSD 수명으로 환산하지 않는다. 작은 SQLite 검사는 로컬에 남기고, 서버 조합은 독립 작업 중에 원격으로 확인한다.

[첫 시도](https://github.com/progresshans/nuages/actions/runs/52153477013)에서는 PostgreSQL의 계정 참조 타입 전환 후 일부 연결에 이전 실행 계획이 남아 실패했다. 같은 연결에서 변경 전후를 읽도록 재현해 [마이그레이션 전용 연결](../crates/nuages/src/db/connection.rs)의 계획 재사용을 막았다. 앱 요청의 캐시는 유지했다. 수정 전 결과는 표에 포함하지 않았다.

### P59 이후 75분 동안 관찰한 쓰기

2026-12-28 macOS ARM64에서 같은 장치 카운터로 측정했다. [관측 구간](reference/p59-host.csv)의 GB는 10억 바이트다. 아래 수치를 서로 더하지 않는다. 앱과 OS가 동시에 실행되고 있으며 작업량을 고정한 실험과 차이가 있다.

| 구간 | 장치 전체 호스트 쓰기 | 해석 |
| --- | ---: | --- |
| P50 개발 중 약 75분 | 124.265 GB | 서버 DB 검사를 원격으로 옮기기 전 관찰이다. |
| P58 개발 75분 | 34.102 GB | 원격 서버 검사와 로컬 외부 앱·클라이언트·브라우저 확인이 함께 있었다. |
| P59 이후 개발 4,500.006초 | 28.139 GB | 장치 단위 54,959개 증가. 블록 드라이버로도 28.139 GB를 관찰했다. 스왑아웃은 218,340페이지 증가했다. |
| 위 구간 중 시작과 끝을 표시한 로컬 Rust 작업 5회 | 5.805 GB | 3회의 쿼리·소비 앱 검사, 실제 주문 명세 생성, 독립 수리 앱 빌드 구간이다. 실패 재현을 포함한다. |
| 위 구간 중 [원격 패키지 검사](https://github.com/progresshans/nuages/actions/runs/52234149261) | 0.213 GB | 요청부터 종료 후 4초까지 약 105초. 스왑아웃 증가는 없었다. |

P58과 이번 관측값의 차이는 약 5.96 GB(17.5%)다. 각 구간의 작업과 다른 프로세스 활동이 달라 이 차이를 최적화의 인과 효과로 환산할 수 없다. 스왑아웃 페이지는 압축·메모리 동작을 포함할 수 있어 SSD 기록량과 일치하지 않는다. 앱별 논리 쓰기, 장치 카운터, 빌드 디렉터리의 파일 크기는 각각 다른 값이다.

같은 맥에서 첫 ORM 검사는 277개 대상을 빌드했다. 중첩 취소 회귀를 재현할 때는 8개를 빌드하고 265개를 재사용했다. 수정 후 같은 조합으로는 2개만 빌드하고 271개를 재사용했다. 이와 별개로 다른 브랜치가 먼저 병합된 뒤 로컬에서 최신 main과 두 끝점을 직접 비교해 불필요한 빌드가 시작된 사례도 있었다. 바로 중지했고 이 작업은 75분 총량에 포함된다. 이제 [변경 선택기](../dev/pr-check)는 공통 조상부터 현재 브랜치 변경만 고른다. `python3 dev/pr-check origin/main --plan`으로 실행 대상을 먼저 볼 수 있다.

다음 원칙으로 로컬 부하를 줄인다.

- 작업 트리마다 편집용 빌드를 시작하지 않는다. 같은 기능 설정의 재현에는 한 임시 대상 디렉터리와 `verify` 프로필을 재사용한다. 오류를 고치기 전에 같은 대상을 다시 컴파일하지 않는다.
- 서버, 패키지, 독립 앱과 클라이언트는 [필요한 후보](DELIVERY.md#공개-api와-설치-후보)에서 실행한다. 브라우저의 실제 차이를 디버깅할 때는 이미 만든 앱 실행 파일과 격리된 DB를 우선한다.
- 완성된 소스에는 검증한 커밋과 함께 결과를 보관한다. 용량을 줄이려고 공유 Cargo 캐시를 정기 삭제하면 다음 빌드의 쓰기가 늘 수 있다. 다른 프로젝트와 기존 개발 DB의 저장소를 건드리지 않는다.

### 전면 리팩토링에서 관찰한 쓰기

2026-12-28 macOS ARM64에서 소스 변경, 소비 앱, 로그인 측정, 브라우저 사용이 함께 있었던 첫 구간이다. [측정 경계](reference/refactor-storage.csv)에 UTC와 `IOBlockStorageDriver`의 쓰기 바이트 증가량을 남겼다. 75분 직전과 직후에 각각 읽어 정확히 75분에 해당하는 값의 범위를 구했다. 이 값에 표 아래의 세부 구간을 더하지 않는다.

| 관찰 구간 | 기기 전체 쓰기 | 스왑아웃 증가 |
| --- | ---: | ---: |
| 4,499초 | 22.292 GB | 0페이지 |
| 4,501초 | 22.299 GB | 0페이지 |
| Shop 명세, Agenda와 CLI, 최초 Lantern 빌드, Agenda 최적화 빌드 구간 합 | 4.611 GB | 0페이지 |
| Lantern 표시 문구 편집 3회와 준비 구간 | 0.480 GB | 0페이지 |
| [실제 로그인 측정](LOAD.md#개발판의-로그인-비용)의 세 구간 합 | 3.158 GB | 0페이지 |

같은 블록 계층의 [이전 75분](reference/p59-host.csv) 28.139 GB보다 약 5.84 GB 작았다. 이전과 실행한 업무, 다른 프로세스와 스왑 활동이 달랐다. **Nuages가 22.3 GB를 썼다는 의미도, 변경만으로 20.8%를 절약했다는 의미도 아니다.** 75분 이후의 통합 실패 진단과 재검사는 포함하지 않았다.

- 로컬은 한 임시 `CARGO_TARGET_DIR`에 증분 빌드를 끄고, 같은 설정의 가까운 사례와 실제 문서 생성에 필요한 실행 파일을 묶었다. Agenda와 CLI를 함께 만들 때 Cargo 산출물 238개 중 222개를 재사용했다. 독립 Lantern은 별도 잠금 파일로 233개 중 143개를 재사용했다. 표시 문구 편집 시에는 앱 라이브러리와 실행 파일만 빌드했다.
- 최적화 조합은 239개를 한 번 빌드하고 같은 실행 파일로 39회와 별도 복구 검사를 진행했다. 임시 계정·세션·DB 생성도 디스크에 기록되므로 반복 수만 늘리지 않는다. 일상 개발에는 일반 PR의 선택 검사를 사용한다.
- 원격은 작업 공간과 서버 DB 검사, 각각 실행 조건이 다른 설치와 브라우저 계약을 분리했다. 동일한 `target`만 지정해도 소스 경로가 다르면 Cargo가 다른 패키지로 인식한다. [Orchard 설치 도구](../dev/orchard/check.py)는 후보 런타임의 실제 경로를 고정하고 동일한 공용 모듈만 공유한다. 이력별 앱 실행 파일은 별도로 보존한다.

### QuerySet 재설계 때의 로컬 메모리와 쓰기

2026-12-30에 ARM64 Mac의 장치 전체 쓰기와 macOS 스왑아웃을 함께 기록했다. [구간별 원시 카운터](reference/queryset-storage.csv)의 장치 단위당 512,000바이트, VM 페이지당 16,384바이트로 환산했다. 두 수치를 더하지 않는다.

| 개발 구간 | 경과 | 장치 전체 쓰기 | 분당 쓰기 | 스왑아웃 페이지 환산량 |
| --- | ---: | ---: | ---: | ---: |
| 공유 RAM 대상에서 로컬 컴파일과 SQLite 실행 | 44분 26초 | 27.93 GB | 0.629 GB | 19.18 GB |
| 로컬 컴파일 종료 후 원격 검사와 코드 편집 | 75분 2초 | 17.07 GB | 0.228 GB | 2.04 GB |

첫 구간에는 한 번에 한 컴파일만 실행하고 Cargo 대상과 소스 경로를 공유했다. 컨테이너의 직접 블록 쓰기 기록은 0이었다. 하지만 빌드 중 메모리 사용량이 컨테이너에서 최대 약 5.65 GiB에 이르렀고 호스트에서는 스왑아웃이 증가했다. RAM 파일 시스템으로 대상을 옮겨도 호스트의 쓰기가 사라지는 것은 아니다. 두 구간을 합친 약 119분 동안 장치 전체 쓰기는 45.00 GB였다. 분당 쓰기는 두 번째 구간에서 약 64% 낮았다. 작업 내용과 다른 프로세스의 부하가 달라 이 차이를 빌드 최적화만의 효과로 단정할 수 없다.

- 동시에 여러 작업자가 코드를 수정해도 한 사람이 호환되는 테스트를 모아서 실행한다. 같은 소스의 별도 체크아웃마다 라이브러리를 빌드하지 않는다.
- 메모리 압박과 스왑 증가가 함께 관측되면 RAM 대상의 크기를 늘리기 전에 대기 중인 추가 빌드를 검토한다. 로컬에서는 포맷·소스·실패 재현에 집중하고 컴파일과 DB 테스트는 해당 PR의 실행을 활용한다.
- [관계 비용 측정](../dev/workloads.py)은 수동 후보에서 이미 빌드한 테스트 실행 파일로 수행한다. 새 프로세스를 쓰는 이유는 초기 데이터 삽입과 다른 비교 대상의 최고 메모리가 섞이지 않게 하기 위해서다.

### 모델과 관리자 개발 중 관찰한 로컬 비용

[기록한 구간](reference/ad-storage.csv)은 같은 Mac의 내장 장치 블록 쓰기와 시스템 스왑아웃을 비교한다. 원격 검사 중에는 NVMe의 Data Units Written 증가분도 따로 읽었다. 첫 구간의 전체 길이에 맞는 NVMe 시작값이 없어 두 구간의 비교에는 같은 블록 카운터를 사용한다. 용량 단위는 GB다.

| 구간 | 경과 | 블록 쓰기 | 분당 쓰기 | 스왑아웃 증가(페이지) |
|---|---:|---:|---:|---:|
| 기능 개발, 공유 Cargo 검사, 원격 PR | 75분 1초 | 49.66 | 0.662 | 707,367 |
| 통합 후보 첫 10분, 로컬 Rust 컴파일 없이 결과 검토·문서 편집 | 10분 | 2.28 | 0.228 | 0 |

첫 구간은 하나의 임시 작업 트리에서 호환되는 대상만 묶어 `cargo check`를 실행했다. 같은 대상 디렉터리에서 증분 빌드를 끄고 로컬 컴파일 작업자를 한 명으로 제한했다. 통합 후보 시작 전에 측정한 임시 산출물의 디스크 점유는 310 MiB였다. 서버 DB, 최적화 실험, 전체 기능 빌드와 독립 설치는 원격에 맡겼다. 마지막 조합 검사에서 트레이트 가져오기가 빠진 것을 찾아 수정했다. 변경 후 [해당 소스의 테스트](https://github.com/progresshans/nuages/actions/runs/52912824813/job/163814112609)는 원격에서 확인했다. 첫 구간의 스왑아웃은 16 KiB 페이지 기준 11.59 GB에 해당한다. 압축과 다른 앱의 작업이 포함되므로 이 값을 장치 쓰기에 더하거나 장치 쓰기에서 빼지 않는다.

두 번째 구간의 NVMe 호스트 쓰기는 2.27 GB였다. 원격 러너의 쓰기는 이 수치에 들어가지 않는다. 두 구간 모두 Mac 전체에 대한 관측이며 작업 내용과 동시 실행 앱이 다르다. 산출물 크기, 호스트 쓰기, NAND 기록량을 구분하고 이 수치에서 Nuages의 기여율을 계산하지 않는다.

- 개발 도중 스왑아웃이 늘면 병렬 소스 작업은 유지하되 추가적인 로컬 전역 컴파일을 중단한다. 아직 확인하지 않은 조합은 기능별 CI나 한 번의 통합 검사에서 확인한다.
- 작업 트리마다 새 대상을 만들지 않는다. 검사가 끝나면 이 작업의 임시 산출물만 정리한다. 평소 작업 경로의 캐시를 일괄 삭제하면 이후 재빌드가 늘어난다.

## 앱을 실행할 때

- 저장소의 `cargo build --locked -p nuages-cli`는 프로젝트 생성 도구를 준비한다. `export PATH="$PWD/target/debug:$PATH"`를 적용하고 `nuages new ../my-board`로 생성한다. CLI가 참조할 소스 위치가 바뀌었다면 생성 시 `NUAGES_SOURCE`에 Nuages 저장소 루트를 지정한다.
- **생성한 앱 디렉터리**에서 [마이그레이션](API.md#첫-프로젝트에서-사용할-명령)을 만들고 적용한다. 변경 이력인 `migrations/*.json`은 모델과 함께 관리하고 `.local/nuages.sqlite3`, `.local/media/`, `.local/files/`, `.local/mail/`은 로컬에만 둔다. 기존 이력과 DB가 다르면 시작 단계에서 멈춘다.
- `nuages run`은 `http://127.0.0.1:8000`을 사용한다. 포트를 이미 쓰고 있다면 `NUAGES_BIND=127.0.0.1:0 nuages run`으로 OS가 할당한 주소를 사용한다. `NUAGES_ORIGIN`을 설정하면 그 출처가 `App::origin`과 로컬 기본값보다 우선한다. 프록시를 쓸 때는 브라우저가 보는 출처와 Host를 맞춘다. [React와 Vite](../examples/react/README.md)
- 프레임워크 작업은 **이 저장소 루트**에서 [관련 검사](DELIVERY.md#변경별-검사-고르기)만 실행한다. Board 통합 테스트가 각자 임시 SQLite 파일을 준비한다. 앱의 CLI는 `DATABASE_URL`이 설정돼 있으면 해당 DB를 사용한다. 로컬 파일을 쓰려면 먼저 다른 프로젝트의 설정이 남아 있지 않은지 확인한다.
- 별도 앱을 생성하지 않고 예제를 확인하려면 `examples/board`에서 `cargo run --locked -- migrations make`, `cargo run --locked -- migrations apply`, `cargo run --locked -- run`을 사용한다. 이때 예제 아래에 변경 이력이 생긴다. 테스트용으로만 만든 이력은 프로젝트 변경에 섞지 않는다.

## 서버 자동 재시작과 오류 확인

애플리케이션 패키지에서 `nuages dev`를 실행한다. macOS·Linux에서 Cargo 메타데이터로 현재 패키지와 실행 파일을 찾는다. 실행 대상이 여러 개면 `[package]`의 `default-run`을 지정한다. `nuages run`은 한 번만 실행한다.

- `src/`, `templates/`, `assets/`, `static/`, `build.rs`, `Cargo.toml`과 앱의 실행 진입점을 감시한다. 변경이 안정된 뒤 Cargo에 해당 실행 파일을 한 번 요청한다. 형제 경로 모듈이나 심볼릭 링크 대상의 수정은 자동 감시하지 않는다. 다른 크레이트만 수정했다면 호스트에서 다시 실행한다.
- 컴파일에 실패하면 이전 서버를 유지한다. 성공하면 기존 프로세스를 종료하고 새 실행 파일에 `run`만 전달한다. 새 프로세스 자체가 시작에 실패하면 오류를 확인하고 수정한다. 무중단 배포를 보장하지 않는다. 종료 신호는 자식 프로세스까지 전달한다.
- 마이그레이션과 작업자를 자동 시작하지 않는다. [React Fast Refresh](WEB.md#프런트엔드-개발과-배포)는 별도 Vite 프로세스에서 수행한다.
- `nuages migrations make --help`, `nuages help testing`, `nuages help troubleshooting`은 프로젝트나 DB 없이 읽는다. `nuages app --help`는 현재 앱이 제공한다. Rust 분석기는 앱 루트에서 실행하고 IDE와 터미널의 기능 조합과 대상을 맞춘다. `cargo check`로 타입 오류를 확인하고 `nuages check`로 실제 경로와 모델 조합을 점검한다. 에디터 설정만 확인하는데 이 둘을 반복할 필요는 없다.

## 반복 개발과 여러 DB 검증의 캐시

- 자주 수정하는 앱은 평소처럼 같은 작업 공간에서 `cargo test --locked -p nuages --test storage resource_reads::` 등으로 좁힌다. 개발·일반 테스트에는 증분 컴파일과 줄 번호를 남긴다.
- `./db verify`와 `./db rehearse`는 [verify 프로필](../Cargo.toml)을 쓴다. 테스트 프로필을 상속하고 증분 컴파일과 디버그 정보 생성을 끈다. 디버그 단언, 오버플로 검사, DB·기능·테스트 선택은 유지한다. 소스 변경 후 재컴파일이 느려지고 스택의 파일·줄 정보가 줄어든다. 실패 위치가 필요하면 해당 테스트만 기본 프로필로 실행한다.
- 같은 엔진과 기능을 함께 확인할 수 있으면 `./db verify sqlite pg mysql --queries --migrations=columns`처럼 묶는다. 새 조합마다 의존성 빌드가 달라질 수 있다. 화면 없는 빌드처럼 실제 동작이 다른 구성은 별도로 유지한다. 확인용 수동 빌드에도 같은 프로필·패키지·기능을 맞춘다. `cargo test --profile verify --locked -p nuages --test storage --features postgres,mysql resource_reads::`가 한 예다.
- 같은 소스에서 같은 구성을 검사하는 담당자마다 빌드하지 않는다. 통합 담당자가 공통 출력이 필요할 때만 절대 경로의 `CARGO_TARGET_DIR`를 지정하고, 한 번 빌드한 실행 파일을 **별도 임시 DB**에서 사용한다.
- **서로 다른 사본을 비교할 때는 출력 경로를 분리한다.** 두 프로젝트의 패키지 이름과 버전이 같다면 기본 `target`을 각각 쓰거나, 동시에 보존할 기준본과 후보에만 다른 경로를 지정한다. 다른 프로젝트에도 적용되는 셸 설정이 있는지 확인한다. 같은 이름의 실행 파일은 다음 빌드에서 바뀔 수도 있다.
- P34 복원 실습에서 서로 다른 수리 접수 앱 사본이 같은 이름·버전·출력 경로를 썼을 때 새 앱의 `migrations check`가 이전 모델을 읽었다. macOS ARM64의 Cargo 1.100.1에서 외부 의존성 없는 두 앱으로도 재현했다. 두 소스를 먼저 만든 뒤 같은 경로로 빌드하니 두 번째가 `fresh=true`로 표시됐고 첫 앱의 문구를 출력했다. 두 번째 앱의 출력 경로만 분리하니 의도한 문구가 나왔다. 이력 파일을 고치기 전에 각 실행 파일과 그 버전의 선언·이력을 대조한다.
- 개발 캐시와 별도로 검증 캐시가 생기므로 첫 빌드 비용과 기본 의존성의 중복이 있다. 대규모 기능 검증을 마쳤거나 공간이 부족하면 실행 중인 빌드와 테스트를 먼저 확인한다. 전용 프로필의 크기와 삭제 예정 범위를 보고 필요할 때만 정리한다. 프로젝트의 기본 캐시와 다른 프로젝트, Cargo의 전역 의존성 캐시를 자동 삭제하지 않는다.

```sh
du -sh "${CARGO_TARGET_DIR:-target}/verify"
cargo clean --profile verify --dry-run
# 보관할 실행 파일이 없고 검증을 끝낸 경우에만
cargo clean --profile verify
```

사용자 지정 빌드 디렉터리나 공유 대상이 있다면 해당 Cargo 설정과 정리 범위도 확인한다. 디렉터리별 사용량을 따로 더하면 하드링크가 중복 집계된다. [실험 결과와 비용](DELIVERY.md#검증-프로필의-디스크-비용) · [Cargo 프로필](https://doc.rust-lang.org/cargo/reference/profiles.html#custom-profiles) · [정리 범위](https://doc.rust-lang.org/cargo/commands/cargo-clean.html)

## 서버 DB를 사용하는 앱

기본 Board는 `sqlite`, `html`, `images`를 켠다. `minimal`과 `api`는 SQLite로 시작하며 `minimal`만 Nuages의 HTML 기능을 사용한다. 아래의 `html`·`images` 예시는 Board에 해당한다. PostgreSQL만 사용하는 앱은 `Cargo.toml`에서 `default = ["postgres", "html", "images"]`로 바꾼다. MySQL은 `mysql`을 선택한다. 추가 기능을 포함한 빌드는 실행할 때 URL로 한 DB를 선택한다. 예를 들어 앱 디렉터리에서 관리자가 제공한 TLS 연결을 현재 셸의 `DATABASE_URL`로 설정한 뒤 다음처럼 사용한다.

```sh
cargo run --features postgres -- migrations plan
cargo run --features postgres -- migrations apply
cargo run --features postgres -- run
```

기본 드라이버를 끄고 HTML과 이미지까지 제외하는 신규 앱은 `cargo run --no-default-features --features postgres -- migrations make`처럼 첫 변경부터 같은 설정을 쓴다. 기존 앱의 표시 경로만 닫으려면 `app().api_only()`로 저장 이력을 유지한다. [연결 설정과 TLS](DATABASES.md#1-연결과-기능-선택)

## 1. 필요한 것만 켜기

다음부터는 저장소 루트의 개발 도구 `./db`를 설명한다. 첫 줄로 SQLite 명령줄 환경을 확인할 수 있다. 서버 DB를 쓰지 않는 변경에는 이 검사도 필요 없다.

```sh
./db test sqlite

./db status
./db up pg
./db test pg
./db shell pg
./db stop pg
```

- `./db` 또는 `./db help`로 사용법을 본다. `shell`은 컨테이너의 클라이언트를 사용한다. PostgreSQL은 `\q`, MySQL은 `exit`로 빠져나온다.
- `./db up mysql`은 MySQL만 추가로 시작한다. `./db up pg mysql`처럼 여러 개도 선택할 수 있다. 이미 실행 중인 동일 구성은 재사용한다. 시작 명령은 앱 계정의 TLS 쿼리가 성공할 때까지 기다린다.
- `./db stop mysql`은 선택한 서버만 멈춘다. `./db stop all`은 **이 작업 폴더에서 만든 프로젝트의 서버 전부**를 멈춘다. 다른 작업이 같은 폴더를 쓴다면 `status`에서 확인한 뒤 자신이 시작한 서비스만 종료한다. 중지는 컨테이너와 볼륨을 보존한다.
- 대상을 생략한 시작·종료는 거부한다. 모든 버전을 한꺼번에 켜는 기본 동작은 없다. `./db test pg`는 꺼진 서버를 자동으로 시작하지 않는다.

| 이름 | 이미지 | Mac에서 접속할 기본 주소 | 포트 변경 변수 |
| --- | --- | --- | --- |
| `pg16` | `postgres:16.16-alpine` | `127.0.0.1:15432` | `RWF_PG16_PORT` |
| `pg` 또는 `pg17` | `postgres:17.12-alpine` | `127.0.0.1:15433` | `RWF_PG17_PORT` |
| `pg18` | `postgres:18.7-alpine` | `127.0.0.1:15434` | `RWF_PG18_PORT` |
| `mysql` 또는 `mysql84` | `mysql:8.4.13` | `127.0.0.1:13306` | `RWF_MYSQL84_PORT` |
| `mysql97` | `mysql:9.7.4` | `127.0.0.1:13307` | `RWF_MYSQL97_PORT` |

버전은 재현할 개발 표본이다. 출시 지원 범위와 최신 버전 보장은 별도 결정이다. 포트가 겹치면 예를 들어 `RWF_PG17_PORT=25433 ./db up pg`를 사용한다. 다음 시작에도 같은 값을 쓰려면 현재 셸에서 해당 변수를 export한다. 이미 사용 중인 호스트의 PostgreSQL이나 MySQL을 중지할 필요는 없다.

## 2. 개발 환경

| 작업 | 기본 실행 위치 | 이유 |
| --- | --- | --- |
| Rust·Cargo·IDE, 빠른 유형 검사 | Mac 네이티브 | 로컬 편집·디버깅과 기존 빌드 캐시를 재사용 |
| SQLite | Mac의 SQLite, 앱에서는 선택한 드라이버 | 서버 기동 없이 기본 CRUD와 파일 기반 변경 이력 확인 |
| PostgreSQL·MySQL | OrbStack의 Linux 컨테이너 | 앱 환경과 계정을 분리하고 원하는 버전으로 같은 사례를 재현 |
| Linux 호환성 | 해당 Linux 환경이나 CI | macOS 실행만으로 다른 플랫폼의 동작을 보장하지 않음 |
| 성능 비교 | 앱과 DB의 위치·네트워크 조건을 통일한 환경 | 로컬 포트 전달 비용과 드라이버 비용을 구분. 최종 수치는 배포 대상에서 재확인 |

개발에는 네이티브 Rust·Cargo가 필요하다. `./db`는 Python 3 표준 라이브러리를 사용하며 패키지 설치가 없다. 기본 SQLite 확인에는 `sqlite3`가 필요하다. 서버는 OrbStack의 `orbstack` Docker 컨텍스트, Compose의 프로필·`--wait`·시작 간격 지원과 `openssl`을 사용한다. 첫 기동 때만 누락된 이미지가 내려받아진다. 별도 네이티브 PostgreSQL·MySQL 서버나 클라이언트는 필요 없다.

```sh
rustc -Vv
cargo -V
docker --context orbstack compose version
```

제어 도구는 Docker의 전역 컨텍스트를 바꾸지 않는다. Compose 정의는 `dev/compose.yaml`, 초기화와 TLS 처리는 `dev/db/`에 있다. 서비스별 프로필을 두고 지정한 서비스만 시작한다. [Compose 프로필](https://docs.docker.com/compose/how-tos/profiles/) · [준비 완료 대기](https://docs.docker.com/reference/cli/docker/compose/up/)

## 3. 개발 데이터와 접속 정보

서버 DB 개발 도구의 기본 DB 이름과 일반 사용자명은 `rwf`다. `rwf`, Compose 프로젝트 식별자와 `RWF_*_PORT`는 기존 데이터와 설정을 유지하기 위한 로컬 도구의 이름이다. 별도 실험이나 서버 DB 클라이언트에서 쓸 연결 문자열은 `./db url pg` 또는 `./db url mysql`로 얻는다. **출력에는 비밀번호가 있으므로 로그·커밋·메신저에 남기지 않는다.** 한 프로세스에서만 필요하면 아래처럼 사용한다. `my-app`은 실제 실행 파일로 바꾼다.

```sh
url="$(./db url pg)" && DATABASE_URL="$url" ./my-app
unset url
```

- `url`은 실행 중인 서비스의 실제 포트를 읽는다. 과거에 쓰던 기본 `DATABASE_URL`이나 호스트 DB로 임의 연결하지 않는다. 앱의 일반 사용자에게 서버 관리자 암호를 제공하지 않는다.
- 각 작업 폴더의 `.local/db/`에 고유 Compose 프로젝트 식별자, 버전별 난수 암호와 로컬 서버 인증서가 생긴다. Git에서 제외되며 시스템 신뢰 저장소는 바꾸지 않는다. 연결 문자열은 로컬 CA 경로를 가리키고 서버 주소를 검증한다. 다른 컴퓨터·프로덕션용으로 재사용하지 않는다.
- 폴더 이름이나 위치가 바뀌면 `.local/db/`를 그대로 둔다. 새 루트에서 `./db status`를 확인하고, 다음 사용 시 `./db up pg`처럼 필요한 서버만 시작한다. Compose는 파일 마운트 경로가 바뀐 컨테이너를 다시 만들면서 기존 데이터 볼륨을 사용한다. CA 경로가 바뀌므로 이전에 저장한 연결 문자열은 `./db url pg` 등으로 다시 얻는다.
- DB 원본 파일은 서비스별 Docker named volume에 저장한다. PostgreSQL 16·17은 `/var/lib/postgresql/data`, 18은 `/var/lib/postgresql`, MySQL은 `/var/lib/mysql`을 사용한다. 다른 주 버전의 데이터 폴더를 그대로 재사용하지 않는다. [OrbStack 볼륨](https://docs.orbstack.dev/docker/file-sharing) · [PostgreSQL 이미지](https://hub.docker.com/_/postgres)
- 프로젝트의 `.local/db/`는 단순 캐시가 아니다. 삭제하면 볼륨이 남아도 기존 프로젝트와 자격 증명을 잃을 수 있다. 다른 체크아웃에 복사하면 같은 DB를 제어하게 된다. 데이터가 필요하면 별도 백업한다. `stop`은 삭제나 백업을 수행하지 않는다. [Compose 중지](https://docs.docker.com/reference/cli/docker/compose/stop/)

### 공개 파일과 로컬 설정

- [`.gitignore`](../.gitignore)는 `.local/`, 실제 `.env` 설정과 환경별 파일, 키·인증서, SQLite DB와 저널, 빌드 출력과 로컬 로그를 제외한다. `.env.example`, `.env.sample`, `.env.template`에는 가짜 값이나 빈 값만 넣는다. 예제 파일은 커밋할 수 있다.
- 스키마 변경을 공유할 때는 검토한 마이그레이션 소스를 올린다. 실제 데이터나 DB 파일은 각자 로컬에서 만든다. 재현용 CSV를 추가한다면 개인 경로나 접속 정보가 없는지 확인한다.
- `.gitignore`는 이미 추적 중인 파일이나 이력을 지우지 않는다. 공개 전에는 `git diff --cached`로 제출할 내용을 확인한다. `./db url`의 출력에는 비밀번호와 로컬 CA 경로가 포함되므로 이슈나 PR에 붙이지 않는다. [GitHub 파일 제외 안내](https://docs.github.com/en/get-started/git-basics/ignoring-files)

## 4. 테스트와 마이그레이션

Nuages 코드의 이식성을 확인할 때는 아래처럼 제품 검사를 선택한다. 테스트에 쓸 서버가 이미 실행 중이면 그대로 사용하고 자신이 시작한 서버만 종료한다.

```sh
./db status
./db up pg mysql
./db verify sqlite pg mysql
./db stop pg mysql
```

소셜 로그인 저장 경로가 바뀌면 `./db verify pg mysql --social`로 GitHub와 Google·Microsoft OIDC의 기존 계정 연결·로그인·해제와 [소셜 가입·주소 확인·수단 관리와 복구](../crates/nuages/src/auth/social/oidc_tests/enrollment.rs)를 함께 확인한다. 각 엔진의 별도 임시 DB와 로컬 인증 제공자를 사용하며 실제 서비스 자격 증명은 필요 없다. `--accounts --social`을 같이 주면 두 묶음이 공유하는 GitHub 검사는 한 번만 실행한다.

계정 저장이나 인증기 변경은 `./db verify pg mysql --accounts`로 확인한다. UUID 신규 설치, 정수 참조 전환, 직원 인증기·복구, 비밀번호 없는 직원의 MFA 도입·재시도와 로컬 GitHub 테스트 제공자를 각각 새 DB에서 실행한다. 이 묶음은 `mfa`와 `github` 기능을 켠다. 이전 도중의 실패와 재개를 확인하려면 같은 호출에 `--migrations=foreign`을 추가한다. 필요한 실행 파일을 한 번 빌드하고 엔진별 작업을 병렬로 진행한다.

`verify`는 필요한 드라이버를 켜고 Cargo가 출력한 실제 실행 파일을 사용한다. DB별로 같은 Board와 Shop 앱을 실행해 이력 적용·업그레이드, 관계·조회, 계정·권한·동시 편집, 감사·알림, 첨부 교체와 재시작을 확인한다. 서버의 동시 설치·중단 복구는 별도의 임시 DB로 격리한다. 하나의 엔진만 확인하려면 `./db verify mysql`처럼 사용한다. 업무 변경에는 `./db verify pg mysql --shop`, 행사 앱의 타입별 저장 변경에는 `./db verify sqlite pg mysql --types`, 조건·연관 조회에는 `./db verify sqlite pg mysql --queries`, 저장 이력 변경에는 `./db verify mysql --migrations`처럼 대상을 좁힐 수 있다. 이 명령은 프로젝트 루트에서 DB를 지우거나 개발 계정을 덮어쓰지 않는다.

[Books](../examples/books/README.md#8-실행-예제에서-출판사-연결하기)의 출판사 이전은 `./db verify sqlite pg mysql --books`로 선택한다. ORM과 함께 바뀌면 `--queries`, 실제 주문 보고서가 관련되면 `--shop`을 같은 명령에 붙인다. Books의 130번째 행 실패와 파일 복구만 확인할 때는 `cargo test --locked --profile verify -p books --test library books_on_project_sqlite`를 사용한다.

[Supply 상품별 재고 이동](../examples/supply/README.md#상품별-재고-이동-읽기)은 `./db verify sqlite pg mysql --supply`로 선택한다. 상품 수정과 이동 기록의 동시 롤백, 권한 변경과 페이지를 넘는 순서·누계를 확인한다. 관련 ORM 검사도 필요하면 같은 호출에 `--queries`를 붙인다.

### 작업·파일·캐시 검사 선택

로컬 앱은 SQLite와 프로세스 안의 워커·메일함, 로컬 파일만으로 시작할 수 있다. [Agenda 전달 예제](../examples/agenda/README.md#첨부와-확정-메일)는 `cargo test --locked -p agenda --features delivery --test delivery`로 실행한다. 실제 전송이 필요한 경우에만 [격리된 SMTP 수신기](MAIL.md#검증-범위)를 사용한다.

- 저장소 루트에서 작업 선점은 `./db verify pg --tasks`, 문서 연결은 `./db verify mysql --files`, 캐시 세대는 `./db verify pg mysql --cache`로 선택한다. 공통 저장 경계를 함께 바꿨을 때는 `./db verify pg mysql --tasks --files --cache` 한 번으로 필요한 기능과 실행 파일을 준비한다. 각 시나리오는 별도 DB에서 실행한다.
- 이 명령의 파일과 캐시는 로컬 공급자를 사용한다. [S3](FILES.md#용량과-공급자-선택)와 [Redis 호환 서버](CACHE.md#redis-호환-저장소)는 해당 프로토콜 검사를 선택했을 때만 필요하다. 테스트 전용 버킷·저장소와 외부 중계가 꺼진 수신기를 루프백에 격리한다. 앱의 운영 접속 정보는 사용하지 않는다.

### 마이그레이션 검사 선택

마이그레이션의 한 동작만 바꾸면 더 짧은 이력으로 해당 시나리오를 실행할 수 있다. 예를 들어 `./db verify sqlite pg mysql --migrations=keys --migrations=checks`는 두 묶음을 한 번 빌드하고 각각 별도 임시 DB에서 확인한다. 서버별로 병렬 실행하며, 같은 서버에서는 순서대로 실행한다.

| 선택 | 확인하는 경로 |
| --- | --- |
| `--migrations=modules` | 기존 작업 모듈 이력과 데이터 보존, 인덱스 변경 도중 실패·재개 |
| `--migrations=inspect` | 카탈로그 초안·일반 SELECT·읽기 전용 모델, 타입과 NULL, 관계와 구조 변경 감지 |
| `--migrations=baseline` | 이력 없는 DB의 기준점 등록과 거부 사유, 기존 행과 다음 키. 서버는 비교용 DB를 별도 제공 |
| `--migrations=merge` | 분기와 독립 제약의 순서 병합, 충돌 시 원본 보존과 중단 후 재실행 |
| `--migrations=squash` | 기존 파일 재생과 빈 DB 압축 설치, 중간 상태와 후속 변경. 서버에서는 두 설치에 별도 DB 사용 |
| `--migrations=graph` | 앱별 선행 변경과 선택 적용, 독립 이력을 유지한 역적용, 과거 행·지문 보존과 중단 후 재개 |
| `--migrations=targets` | 네 단계 이력에서 지정한 번호까지 적용·복귀, 잘못된 방향과 비가역 구간 거부, 값 보존과 재실행 |
| `--migrations=keys` | 정수·UUID 인덱스와 단일·복합 고유 제약, 충돌 정리와 역적용 |
| `--migrations=foreign` | 참조 추가·교체·제거, 고아 행, 조직별 복합 FK와 인덱스 보존 |
| `--migrations=checks` | 모델 검사식 추가·교체·제거와 여러 테이블 연속 복귀 |
| `--migrations=columns` | 정수 하한·기본값, 날짜·금액·시각 단위 전환, 이름 변경과 중단 후 재개 |
| `--migrations=identity` | 모델·테이블 이름 변경, 기존 참조와 파일 소유, 중단 후 재개 |
| `--migrations=data` | v7 과거 모델, 다중 테이블 변환, 실패 시 롤백과 역적용, SQLite 재작성 시 즉시 참조 검사 |
| `--migrations=backfill` | 구간 복사·계산, 체크포인트 재개, 늦게 들어온 UUID와 불일치 대사, 필수 열 전환 |
| `--migrations` | 전체 이력과 신규 설치 경합, 이력 간 상호작용, 수동 변경 감지 |

선택 묶음을 모두 실행해도 하나의 DB에서 전체 이력을 이어가는 검사와 범위가 다르다. 전체 이력과 특정 묶음을 한 번에 요청하지 않는다. 공용 컴파일러나 이력 판정·복구 경로가 바뀌었다면 필요한 엔진에 `--migrations`를 사용한다.

[복원 훈련](OPERATIONS.md#이전-버전으로-복원하는-연습)은 별도 선택이다. `./db rehearse sqlite pg mysql`은 선택한 드라이버와 이미지 기능을 한 번 빌드하고, 엔진별로 임시 원본과 복원 대상을 만든다. SQLite만 연습할 때는 Python 표준 `sqlite3` 모듈을 사용한다. 서버 DB 덤프와 복원은 각 컨테이너 안의 클라이언트가 수행한다.

**개발 DB와 테스트 DB를 분리한다.** 기본 검사는 빈 테스트 DB에서 테이블 생성 → 기존 행 삽입 → 열 추가와 값 채움 → 수정 후 롤백 → 원래 이름과 새 열 값 재조회까지 확인한다. 이 검사는 원시 SQL을 사용한다. 제품의 모델 파생·ORM·마이그레이션 구현은 [첫 Tag 앱](ROADMAP.md)에서 별도로 확인한다.

| 명령 | 격리 단위와 확인 범위 |
| --- | --- |
| `./db test sqlite` | Mac의 임시 파일 하나. Docker나 서버 연결이 필요 없다. |
| `./db test pg` 또는 `./db test mysql` | 준비된 서버에 새 DB와 계정을 만들고 컨테이너 내부 클라이언트로 기초 SQL을 확인한다. |
| `./db test pg -- 명령 인자...` | 같은 격리 방식으로 자식 프로세스의 `DATABASE_URL`을 설정한다. 지정한 명령만 실행하고 종료 코드를 돌려준다. |
| `./db test sqlite -- 명령 인자...` | 독립 파일용 SQLx URL을 전달한다. 실제 열기와 초기화는 지정한 프로그램이 맡는다. |

서버 버전 이름도 그대로 쓴다. 아래는 같은 작업을 두 MySQL 버전에서 비교할 때의 예다. 한 번 빌드한 제품 검사를 여러 버전에서 실행하려면 `./db verify mysql84 mysql97`을 사용한다. 기본 검사와 제품 테스트를 매번 모두 실행할 필요는 없다.

```sh
./db up mysql84 mysql97
./db test mysql84
./db test mysql97
./db stop mysql84 mysql97
```

- 호출마다 별도 DB 또는 파일을 사용한다. **한 번의 호출 안에서** v1 적용·데이터 추가·v2 적용·재조회까지 끝낸다. 재호출하면 빈 환경이다. 여러 테스트를 한 프로세스로 실행할 때는 그 안에서 데이터 충돌을 막아야 한다.
- 지정한 프로그램은 전달된 URL을 사용해야 한다. 실행 도구는 URL을 무시하는 프로그램까지 격리하지 못한다. 테스트가 끝나기 전에 풀과 하위 작업을 닫고, 개발용 `url` 결과에 데이터 삭제·마이그레이션 테스트를 실행하지 않는다.
- 정상 완료나 명령 실패 시 임시 DB와 계정을 정리한다. 강제 종료나 DB 장애로 정리하지 못하면 `rwft`로 시작하는 임시 항목이 남을 수 있다. 다른 테스트가 사용 중인지 확인 없이 일괄 삭제하지 않는다.
- 빠른 단위 검사는 DB를 켜지 않는다. 공통 SQL·저장 의미가 바뀌면 구현된 세 엔진에서 해당 경로만 실행한다. 단일 엔진 차이는 해당 엔진, 버전별 차이는 관련 버전만 고른다. 플랫폼 조합을 반복하지 않는다. [CI와 검증 범위](DELIVERY.md)

### ORM 비용을 확인할 때

- [실행 계획과 계측](MODELS.md#sql-실행-횟수와-계획-확인하기)의 반환값·권한은 `--queries`와 평소 PR의 `resource_reads`가 맡는다. 쿼리 경로 자체를 수정했다면 관련 검사를 선택한다.
- [실제 앱별 비용](ORM_PERFORMANCE.md#필요한-측정만-다시-실행하기)은 필요할 때만 측정한다. Shop 주문과 보고서는 `--workload`, Agenda는 `talks::volume::directory::profile`, SQLite의 대량 메모리는 `./dev/bulk --release`로 확인한다. 여러 버전의 결과는 프로필·드라이버 기능·데이터·권한·세션 조건을 맞춘다.
- 독립 프로젝트의 빌드 시간은 빈 전용 출력 디렉터리에서 시작한다. 평소 작업 중인 `target`을 지우지 않는다. 의존성 내려받기, 새 빌드, 변경 없는 재실행과 앱만 수정한 재빌드를 구분한다.

### 기존 DB와 공용 모듈 검사 선택

- `./db verify sqlite pg mysql --migrations=inspect --migrations=baseline`은 외부 DB 대조와 첫 이력 등록을 함께 다룬다. 운영 연결을 쓰지 않는다. MySQL 테스트 클라이언트도 드라이버와 같은 `utf8mb4`를 사용하며, `./db test mysql`은 한글의 실제 저장 바이트를 확인한다.
- `./db verify sqlite pg mysql --migrations=merge --migrations=squash`는 파일 순서, 실제 데이터와 두 가지 설치 방식을 확인한다. 데이터 변환의 선행 조건도 바꾸면 `--migrations=data`를 더한다.
- `./db verify sqlite pg mysql --books --desk`는 기존 서재, 직접 설치, 압축 설치와 Board·Supply 각각의 업그레이드·압축 설치를 독립된 임시 DB에서 확인한다. 공용 기능은 두 호스트가 같은 코드로 검사한다. [앱별 SQL 대조](RELEASE.md#p25-기존-프로젝트와-장기-유지)
- 같은 변경으로 여러 경로를 다룰 때만 선택지를 합친다. 문서 수정이나 개별 조회 변경에 일괄 실행할 필요가 없다.

### 동시 쓰기만 확인하기

[잠금과 재시도](DATABASES.md#행-잠금과-재시도)는 `./db verify sqlite pg mysql --queries`로 확인한다. PostgreSQL·MySQL에서는 두 연결이 반대 순서로 같은 행을 잠그며 서로 기다리도록 만든다. SQLite는 쓰기 예약과 지원하지 않는 행 잠금 방식, 실패 시 처리 범위를 확인한다.

주문·재고·좌석도 함께 변경한 경우에만 같은 명령에 `--shop --supply --types`를 더한다. `--books`는 기존 DB 전환, 직접 설치와 압축 설치를 같은 실행 파일로 각각 독립된 DB에서 검사한다. `--migrations=columns`는 [명시적 삭제와 중단 복구](RECOVERY.md#p24-쓰기-충돌과-스키마-변경-복구)를 포함한다.

### 백필 프로세스 중단 검사

[작업 프로세스를 종료하는 복구 연습](RECOVERY.md#p23-구간-복사-중단과-재개)은 Unix에서 선택해 실행한다. 평소에는 `--migrations=backfill`만으로 구간 동작을 확인한다. 중단을 재현하려면 같은 소스와 드라이버로 빌드한 `storage` 검사 파일을 재사용한다. 실행 파일이 없을 때만 저장소 루트에서 한 번 준비한다.

```sh
cargo test --locked --profile verify -p nuages --features sqlite,postgres,mysql --test storage --no-run
```

Cargo가 출력한 `Executable tests/storage/main.rs`의 실제 실행 파일 경로를 `STORAGE_BINARY`에 지정한다. 아래에서는 `./db test`가 매번 새 DB를 제공한다. 서버는 [필요한 것만 시작](#1-필요한-것만-켜기)하고 SQLite만 확인할 때는 목록에 `sqlite`만 남긴다.

```sh
(
  set -e
  for engine in sqlite pg mysql; do
    ./db test "$engine" -- env NUAGES_TEST_ENGINE="$engine" \
      "${STORAGE_BINARY:?storage 테스트 실행 파일 경로를 지정하세요}" \
      --ignored --exact backfill_process::kill_and_resume --nocapture
  done
)
```

엔진마다 `backfill_process::kill_and_resume` 한 건이 통과했는지 확인한다. 자식 프로세스는 같은 실행 파일을 다시 호출하므로 DB별 빌드가 추가되지 않는다.

### 여러 작업을 함께 진행할 때

[P6 병렬 분담](DELIVERY.md#p6부터-나누는-작업)에서 폼과 경로를 작업하는 동안 서버 DB를 켤 필요가 없다. 공통 DDL처럼 여러 영역이 서버를 써야 하면 한 담당이 대상과 검사 묶음을 모아 `./db verify`를 호출한다. 예를 들어 `./db verify sqlite pg mysql --queries --supply --types`는 공통 조회, Supply 재고 이동, [Agenda](../examples/agenda/README.md)의 타입별 저장 검사를 묶는다. Agenda의 SQLite 앱 검사 전체는 `cargo test --locked -p agenda --test agenda`로 실행한다.

- 화면·폼·이미지 작업은 예시 입력이나 임시 폴더만으로 진행할 수 있다. 앱 통합은 로컬 SQLite 파일부터 연결한다. 여러 담당이 같은 개발 DB를 초기화하거나 같은 임시 파일·메일함을 공유하지 않는다.
- 별도 작업 폴더에서 서버 DB가 꼭 필요하면 작업별로 비어 있는 호스트 포트를 고른다. 한 폴더에서 같은 DB 서버를 사용하는 경우 `./db test`를 별도로 호출해 테스트마다 다른 DB와 계정을 받는다. 다른 작업이 쓰는 서비스를 중지하지 않는다.
- 공통 DB 동작을 검증할 사람과 대상 버전을 먼저 정한다. 같은 테스트를 담당자마다 다시 빌드하지 않는다. 서로 다른 소스 폴더의 Cargo 출력 파일을 섞지 않고 통합 담당이 합친 소스에서 필요한 실행만 맡는다. [병렬 분담](DELIVERY.md)
- [테스트 클라이언트](../crates/nuages/src/client.rs)는 쿠키를 클라이언트별로 관리한다. 테스트마다 다른 프로젝트 디렉터리로 SQLite 파일과 로컬 저장소를 격리한다. 기본 통합에 실제 메일 발송, 외부 스토리지 계정이나 React 개발 서버를 요구하지 않는다.

## 5. 문제가 생겼을 때

- **서비스가 없거나 중지됨** · OrbStack을 실행하고 `./db status`와 대상 이름을 확인한 뒤 `./db up pg`처럼 시작한다. 일반 Docker Desktop이나 원격 컨텍스트로 자동 전환하지 않는다.
- **포트 사용 중** · 다른 프로세스를 내리지 말고 표의 변수로 비어 있는 포트를 선택한다. 포트 변경으로 컨테이너가 다시 만들어질 수 있으므로 진행 중인 테스트부터 끝낸다.
- **인증서 또는 인증 실패** · 이전에 저장한 URL 대신 현재 `url` 출력을 사용하고, 원래 `.local/db/`의 프로젝트와 인증 파일이 맞는지 확인한다. 인증서 확인을 끄거나 데이터 볼륨을 지우지 않는다.
- **기동 실패 원인 조회** · 프로젝트 루트에서 아래 명령의 마지막 서비스명만 바꾼다. 로그를 공유하기 전에 민감한 내용을 제거한다.

```sh
docker --context orbstack compose --env-file /dev/null \
  -p "$(cat .local/db/project)" -f dev/compose.yaml logs --tail 40 pg17
```

## 후보의 Linux 전체 검사

[Candidate workspace](../.github/workflows/candidate.yml)는 GitHub에서 수동으로 실행한다. 원격의 기존 브랜치나 태그를 선택하고 실행 기록에서 실제 소스 커밋과 `rustc -vV`를 확인한다. 검증할 범위로 한 번만 실행한다.

```sh
gh workflow run candidate.yml --ref main -f scope=full
gh workflow run candidate.yml --ref my-feature -f scope=servers
gh workflow run candidate.yml --ref main -f scope=release
gh workflow run candidate.yml --ref my-feature -f scope=release-workspace
gh workflow run candidate.yml --ref my-feature -f scope=orchard
gh workflow run candidate.yml --ref my-feature -f scope=apps
gh workflow run candidate.yml --ref my-feature -f scope=packages
gh workflow run candidate.yml --ref my-feature -f scope=interfaces
```

- **full**은 최소 Rust 버전으로 일반 테스트·문서 예제와 서버 DB 검사를 한 번에 준비한다. Cargo의 같은 실행이 보고한 테스트 실행 파일을 이어서 사용한다. 파일·캐시·이력 병합·구간별 백필·열 변경과 SQLite·PostgreSQL·MySQL의 Gallery 백업 복원도 확인한다. SMTP·S3·Redis와 장시간 부하는 해당 환경이 필요할 때 별도로 확인한다.
- **orchard**는 [독립 수리 접수 앱](../dev/orchard/README.md)을 별도의 러너에서 세 DB로 이전·복원한다. 고정한 P50·P58과 대상 커밋에서 소스를 준비하고 동일한 외부 의존성을 재사용한다. **release**에도 이 독립 작업을 포함한다.
- **apps**는 macOS 소스·Git 설치와 Linux 단일 서버 드라이버 앱을, **packages**는 Linux 패키지와 사설 레지스트리 실습을 확인한다. **interfaces**는 기본 앱의 다섯 명세와 JS·TypeScript·Vite 및 Rust 문서 링크를 확인한다. **rustdoc**은 앱과 명세가 그대로이고 Rust 문서 링크만 수정한 경우 같은 전체 기능 문서 검사만 실행한다. `gh workflow run candidate.yml --ref main -f scope=rustdoc`으로 실행하며, 생략한 인터페이스 검사의 결과는 기존 소스와 함께 구분해서 기록한다.
- **release**는 위 독립 검사와 [업무별 부하](LOAD.md#p66에서-측정한-조회와-동시성)를 포함한다. full에 더해 같은 빌드에서 [선택형 공급자 검사](PROVIDER_TESTS.md)를 실행한다. 이전 DB 기준점, 적용 대상, 새 설치와 이전 이력에서 시작하는 압축, 공용 모듈, 검사 제약과 데이터 프로그램도 같은 마이그레이션 실행 파일로 확인한다. 각 경로는 독립 DB를 사용하며 기준점 대조는 별도의 참조 DB도 만든다. 설치 경쟁에서 최종 변형 감지까지 하나의 DB에 이어 쓰는 장기 시나리오는 필요할 때 `./db verify pg mysql --migrations`로 선택한다. SMTP는 실제 메일을 보내지 않고 같은 러너에서 수신한다. 임시 캐시와 객체 저장소는 러너에서만 생성한다. 배포·패키지 발행 단계가 없고 사용자의 외부 서비스 계정을 요구하지 않는다.
- **release-workspace**는 `release`의 Linux 작업 공간만 다시 실행한다. 전체 기능, 최소 Rust, 세 DB, 공급자·복원·부하, 각 서버 드라이버 전용 앱을 그대로 확인한다. 독립 패키지, macOS 설치, 클라이언트와 Orchard 작업은 실행하지 않는다. 별도 작업의 결과를 참조할 때는 소스와 차이를 명시한다. 런타임이나 해당 소비자 입력이 바뀌었다면 바뀐 대상을 새로 검사한다. 별도 작업이 실행되지 않은 리비전을 전체 통과로 표시하지 않는다.
- **servers**는 전체 작업 공간 검사 없이 stable Rust로 PostgreSQL 17과 MySQL 8.4의 공통 검사만 실행한다. Board·Shop·Agenda·Books·Supply, Desk Kit 업그레이드와 압축, 쿼리·작업, 키·외래키·기존 열·이름 변경, 계정과 시험용 소셜 인증을 포함한다. 입력마다 다른 임시 DB와 계정을 쓰며 두 서버는 같은 실행 파일을 공유한다. 이전 앱과 새 열 공존, 권한 이전 및 백필 도중 프로세스 중단·재개도 검사한다.
- Ubuntu의 일회용 러너에서는 기본 Docker 데몬에 임시 프로젝트를 만들고 종료 시 두 서비스를 멈춘다. 개발용 볼륨과 인증 파일을 업로드하지 않는다. 서버 인증서와 임시 비밀번호는 해당 실행에서 준비하고 실제 서비스 주소나 자격 증명을 받지 않는다.

일상적인 PR과 main 병합에는 위 작업이 자동으로 붙지 않는다. 실패한 엔진을 진단할 때만 Mac에서 `./db up pg` 다음 `./db verify pg --queries` 등 좁은 경로를 실행한다. 두 DB의 공통 범위 자체를 대조하려면 `./db up pg mysql` 후 `./db candidate servers`를 사용한다. 기존에 가동 중이던 서비스는 그대로 두고 이번에 직접 시작한 서비스만 멈춘다.
