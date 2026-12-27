# P58 후보의 메일·캐시·파일 검사

[후보 워크플로](../.github/workflows/candidate.yml)에서 검토한 브랜치를 고르고 `scope=release`로 수동 실행한다. `full`은 서버 DB와 복구를 포함한 작업 공간 검사까지만, `servers`는 서버 DB 검사만 수행한다. PR마다 추가 서비스를 띄우지 않는다.

```sh
gh workflow run candidate.yml --ref main -f scope=release
```

[검사 도구](../dev/providers.py)는 전체 작업 공간을 한 번 컴파일할 때 Cargo가 알려 준 `nuages` 라이브러리와 `storage`·Agenda `delivery` 테스트 실행 파일을 다시 쓴다. 아래 다섯 건은 평소 외부 서비스가 필요해 건너뛰는 테스트다. 각각 이름을 정확히 지정해 한 건이 통과한 것을 확인한다. 테스트가 사라지거나 다른 기능 조합으로 빠져 0건이 되면 실패한다.

| 검사 | 실행하는 동작 | 확인 범위 |
| --- | --- | --- |
| [프레임워크 메일](../crates/nuages/src/mail/smtp/tests.rs) | `isolated_smtp_accepts_multipart_and_account_mail` | 예약 메일의 일반 텍스트·HTML·PDF 바이트, 계정 복구 링크가 있는 두 번째 메일 |
| [Agenda 예약](../examples/agenda/tests/delivery.rs) | `isolated_smtp_confirmation` | 예약 확정 후 워커가 보낸 메일 한 건, 좌석·날짜·시각과 안내 파일 두 개의 내용 |
| [보고서 캐시](../crates/nuages/tests/storage/cache.rs) | `cache::isolated_redis` | Redis 호환 서버에서 캐시를 공유해도 접근 권한과 갱신이 적용되는지 |
| [문서 첨부](../crates/nuages/tests/storage/attachments.rs) | `attachments::s3_documents` | S3 호환 버킷에서 비공개 첨부의 저장·조회·삭제와 접근 제한 |
| [키 충돌](../crates/nuages/src/attachments/tests.rs) | `attachments::tests::s3_collision` | 여러 파일 중 나중에 충돌하면 새로 쓴 객체를 정리하고 기존 바이트를 보존하는지 |

## 격리와 해석

- GitHub에서 제공하는 일회성 Ubuntu 실행기에 한정한다. 테스트 프로세스에는 새 임시 홈과 필요한 환경만 전달한다. 기존 인증 정보, 클라우드 프로필, DB URL, 프록시와 공급자 주소를 가져오지 않는다.
- SMTP는 실행기 안에서 Python 수신기가 `127.0.0.1`의 임시 포트를 열어 `example.test` 테스트 봉투만 받는다. 본문과 첨부는 메모리에서 검사하고 전달하거나 파일로 남기지 않는다. 실제 수신함 도착, TLS와 업체의 전달·재시도 정책은 별도 확인이 필요하다.
- [Valkey 9.2.2-alpine](https://hub.docker.com/r/valkey/valkey/tags?name=9.2.2-alpine)과 [RustFS 1.1.0](https://hub.docker.com/r/rustfs/rustfs/tags?name=1.1.0) 이미지는 태그와 다이제스트를 함께 고정한다. Docker 기본 컨텍스트에 새 컨테이너를 만들고 호스트에는 루프백 임시 포트만 공개한다. Valkey는 디스크 저장을 끄고, RustFS는 [익명 볼륨과 일회용 키](https://docs.rustfs.com/en/installation/container/docker)를 사용한다.
- [실행기에 설치된 AWS CLI](https://github.com/actions/runner-images/blob/main/images/ubuntu/Ubuntu2404-Readme.md)는 방금 연 RustFS 주소에만 요청해 준비 상태를 확인하고 비공개 버킷을 만든다. AWS 계정이나 운영용 키가 필요하지 않다. 운영 Redis 구성, 실제 S3 사업자의 접근 정책·버전 관리·복제까지 확인하는 범위는 아니다.
- 테스트나 준비가 실패해도 이번 실행에서 만든 컨테이너 ID로 해당 컨테이너와 익명 볼륨을 제거한다. 강제 종료 시에는 일회성 실행기 폐기가 최종 정리 경계다. 공개 로그에는 검사 이름과 결과만 남기고 서비스 출력, 메일과 작업 영수증은 남기지 않는다. 워크플로 실행은 발행이나 실서비스 배포를 수행하지 않는다.
