# Orchard 연락 기록 모듈

사용자별 비공개 기록을 [독립 모듈](src/lib.rs)로 제공한다. [호스트 앱](../orchard/src/lib.rs)이 계정과 DB, 감사, 마이그레이션을 관리한다. 두 패키지는 같은 버전의 Nuages를 상대 경로로 참조한다.

- 로그인 뒤 `/requests-log/`에서 개인 기록을 관리한다.
- `GET /api/requests-log/`와 `POST /api/requests-log/`는 목록 조회와 생성에 사용한다.
- `GET /api/requests-log/{id}/`와 `PATCH /api/requests-log/{id}/`는 상세 조회와 수정에 사용한다. 수정에는 현재 `version`이 필요하다.
- `operation_prefix("requests_log.entries")`로 공개 작업 이름을 0.2 때와 동일하게 고정한다.

이 모듈은 단독 서버나 자체 이력 디렉터리를 만들지 않는다. 다른 사용자와 기록이 섞이지 않는지 [업그레이드 실습](../../README.md)에서 확인한다.
