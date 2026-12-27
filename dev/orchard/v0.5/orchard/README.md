# Orchard 0.5 수리 접수와 예상 수리비

신청자는 수리를 접수할 때 장비 번호, 희망 방문일과 예상 수리비를 함께 남길 수 있다. 담당자는 [수리비 대장](src/tickets/costs.rs)에서 비용을 입력한 건과 확인이 필요한 건을 구분한다. 입력한 금액으로 청구나 결제가 이루어지지 않는다. 희망일도 확정된 예약을 뜻하지 않는다.

## 신청자에게 필요한 입력

`POST /api/repairs/` 또는 `/repairs/new/`에서 다음과 같이 입력한다.

```json
{
  "subject": "출입문 점검",
  "location": "1층 로비",
  "details": "문이 닫힐 때 걸립니다.",
  "asset_tag": " pr-209 ",
  "follow_up": "2032-02-29",
  "estimated_cost": "25.30"
}
```

- 예상 수리비는 USD 기준으로 소수점 아래 두 자리까지 받는다. JSON은 십진 문자열을 쓴다. `"25.3"`은 대장에서 `"25.30"`으로 보인다. 금액을 모르면 생략하거나 `null`을 보낸다. `"0"`은 비용이 없다고 명시한 값이다.
- HTML, 관리자, JSON이 [같은 입력 규칙](src/tickets.rs)을 적용한다. `Decimal<12, 2>`로 정밀도와 자릿수를 확인한 뒤 신청 단계에서 음수를 거절한다. 소수점 아래 세 자리, 100억 달러 이상과 음수는 422다. 이 업무 규칙은 앱에서 검사한다.
- 세 선택 필드는 생성할 때만 받는다. 입력하는 동안 보이는 일반 값이지만 `omit_from_response()`로 기존 접수 응답에서 뺀다. 잘못 제출한 경우 이 값들은 다시 입력한다. 신청자는 자기 요청만 본다. 완료된 요청은 수정할 수 없다.

## 읽기 권한과 호환성

| 경로 | 동작 |
| --- | --- |
| `GET /api/repairs/{id}/` | 기존 접수 응답을 유지한다. 장비 번호, 희망일과 금액은 표시하지 않는다. |
| `GET /api/repair-assets/{id}/` | 허용된 접수의 장비 번호를 `PR-209`처럼 정리해 반환한다. |
| `GET /api/repair-visits/?follow_up=2032-02-29` | 희망일로 조회한다. 완료한 접수도 대장에 남는다. |
| `GET /api/repair-schedule/?page=1` | 희망일이 있는 미완료 건을 날짜별로 집계한다. `days`에 전체·긴급 건수를 십진 문자열로 표시한다. |
| `GET /api/repair-costs/?page=1` | 담당자만 최근 등록순으로 다섯 건씩 조회한다. 이전 버전에서 접수한 건과 비용 미입력 건은 `estimated_cost`가 `null`이다. |
| `/admin/repair-costs/` | 같은 담당자 권한으로 확인하는 읽기 전용 대장이다. `/admin/repair-costs/pages/estimates/?page=1`에서 같은 페이지를 JSON으로 내려받는다. |

[비용 목록](src/tickets/costs.rs)은 `orchard.resolve` 권한이 있는 직원만 볼 수 있다. JSON 경로는 비로그인 방문자에게 401, 일반 신청자와 권한 없는 직원에게 403을 돌려준다. `read_as`로 관리자가 읽을 필드를 정하고, 인증된 트랜잭션과 관리자 화면에서 같은 `ReadScope<Ticket>`에 `page_as`를 적용한다. `projection!`이 선택한 열의 Rust 타입을 가져온다. `Route::get_typed`는 `Page<Estimate>`에서 응답 명세를 만든다.

```json
{
  "items": [
    {"id": "1", "subject": "출입문 점검", "status": "open", "estimated_cost": "25.30"}
  ],
  "page": 1,
  "has_next": false
}
```

기존 [처리 현황](../../v0.4/orchard/src/tickets/queue.rs)과 [희망일 집계](../../v0.4/orchard/src/tickets/visits.rs)는 원래의 작업 이름과 응답 키를 유지한다. 긴급 지정과 완료는 `/admin/repairs/`에서 처리한다. 완료할 때 로컬 알림이 대기열에 들어간다.

## 이전 버전에서 옮기기

[기존 이력 5건에 여섯 번째 변경](migrations/)을 추가한다. `estimated_cost`는 기본값이 없는 선택 열로 PostgreSQL에서는 `NUMERIC(12,2)`, MySQL에서는 `DECIMAL(12,2)`, SQLite에서는 센트 단위 정수로 저장한다. 기존 방문일·메모·[회원별 연락 기록](../../v0.4/requests-log/README.md)의 저장 형식은 유지한다. 구형 앱이 새 열을 모른 채 같은 건을 수정하거나 긴급으로 바꿔도 입력한 금액이 남는지 [전환과 별도 복원 실습](../../README.md)에서 확인한다.
