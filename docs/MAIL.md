# 메일 보내기

[메일 API](../crates/nuages/src/mail.rs)는 한 번에 한 수신자에게 보낸다. 앱에서 수신자와 첨부를 읽을 권한을 확인하고, 업무 변경을 커밋한 뒤 전송한다. 수신자가 여러 명이면 각 사람에게 허용된 내용으로 메일을 따로 만든다.

## 로컬에서 확인하기

`Mailer::local()`은 네트워크를 사용하지 않는다. 복제한 핸들은 같은 메모리 메일함을 공유한다. `take()`로 가장 오래된 한 건을 꺼내며 프로세스 종료 시 비워진다. 개발 중에도 메시지와 첨부에 비밀이 포함될 수 있으므로 메일함을 웹에 공개하지 않는다.

```rust
use nuages::mail::{Attachment, Mail, Mailer};

async fn check_booking() -> Result<(), Box<dyn std::error::Error>> {
    let inbox = Mailer::local();
    let ticket = Attachment::new("ticket.txt", "text/plain", b"Seat A12".to_vec())?;
    let mail = Mail::new("guest@example.test", "예약 확정", "A12석을 예약했습니다.")?
        .delivery_id("booking.42")?
        .html("<p><strong>A12</strong>석을 예약했습니다.</p>")
        .attach(ticket);
    inbox.clone().send(mail).await?;

    let captured = inbox.take().expect("예약 안내");
    assert_eq!(captured.id(), Some("booking.42"));
    assert_eq!(captured.attachments()[0].bytes(), b"Seat A12");
    Ok(())
}
```

- 주소는 [이메일 로그인](SECURITY.md#확인된-이메일로-로그인하기)과 같은 ASCII 형식을 쓴다. 일반 메일은 대소문자를 보존한다. 표시 이름, 여러 주소와 임의 헤더는 받지 않는다. 제목은 비어 있지 않은 한 줄이며 일반 텍스트 본문은 필수다. HTML을 추가할 때 사용자 입력은 템플릿에서 이스케이프한다.
- 첨부에는 경로가 없는 파일명, 매개변수가 없는 구체적인 미디어 유형과 허가된 바이트를 넣는다. `../`, 경로 구분자, 따옴표, 콜론, 제어 문자나 `multipart/*`는 거부한다. 메일과 MIME 결과를 메모리에 구성하므로 파일을 읽기 전에 앱과 공급자의 크기 한도를 적용한다. 메시지 구성 오류는 전송 전에 반환한다.
- `delivery_id`에는 발신 도메인 안에서 고유한 공개 가능 식별자를 넣는다. 점으로 나눈 각 부분은 영문자·숫자·`-`·`_`로 구성하고 빈 부분은 허용하지 않는다. SMTP `Message-ID`의 로컬 부분으로 쓰도록 64바이트까지 허용한다. 위 예에서 발신자가 `sender@example.test`라면 `<booking.42@example.test>`가 된다. 토큰이나 개인정보는 넣지 않는다.

## SMTP 선택하기

앱에서 `nuages/smtp` 기능을 켜면 [SMTP 어댑터](../crates/nuages/src/mail/smtp.rs)가 [lettre](https://docs.rs/crate/lettre/0.11.26/features)로 MIME 인코딩과 SMTP·TLS를 처리한다. 설정을 만들 때는 네트워크에 연결하지 않는다.

```rust
use nuages::mail::{Mailer, Smtp};
use std::time::Duration;

fn outbound(user: String, password: String) -> nuages::Result<Mailer> {
    let relay = Smtp::relay("smtp.example.test").credentials(user, password);
    Mailer::smtp("sender@example.test", relay)?.timeout(Duration::from_secs(30))
}
```

| 설정 | 연결 조건 |
| --- | --- |
| `Smtp::relay(host)` | 기본 465번 포트로 처음부터 TLS를 사용한다. |
| `Smtp::starttls(host)` | 기본 587번 포트에서 STARTTLS가 성공한 뒤에만 인증과 전송을 계속한다. |
| `Smtp::local(port)` | 개발용 수신기가 있는 `127.0.0.1`에만 평문으로 연결한다. 자격 증명을 지정하면 설정 오류다. |

`port`를 바꿔도 TLS 조건은 같다. 운영 서버에는 도메인과 인증서 검증을 적용한다. 자격 증명은 앱이 비밀 저장소에서 공급한다. SMTP 인증 정보나 본문이 드러날 수 있는 전송 라이브러리의 상세 로깅은 켜지 않는다. 별도 공급자를 붙일 때는 `Mailer::provider`에 `Mail`을 받아 `Result<(), DeliveryError>`를 반환하는 비동기 함수를 전달한다. 공급자도 같은 수락 기준과 비밀 보호를 지켜야 한다.

## 작업에서 전송 결과 처리하기

`send`는 한 번만 시도한다. 기본 제한 시간은 60초이며 `timeout`으로 조정한다. [SMTP DATA의 최종 응답](https://www.rfc-editor.org/rfc/rfc5321#section-4.2.5)을 기준으로 인수 여부를 판단한다.

| 결과 | 의미와 다음 행동 |
| --- | --- |
| `Ok(())` | 로컬에 저장했거나 다음 SMTP 서버가 메시지를 인수했다. 이후 QUIT 응답이 끊겨도 다시 보내지 않는다. 최종 수신함 도착과 열람은 별도다. |
| `DeliveryError::Temporary` | 연결 준비 중 일시적 장애 또는 명시적 4xx 거절이다. 작업 정책에 따라 지연 후 수신자·권한과 첨부를 다시 확인한다. |
| `DeliveryError::Permanent` | 5xx 거절, 잘못된 메시지, 인증서나 설정 문제 등이다. 운영자가 원인을 수정한다. |
| `DeliveryError::Unknown` | SMTP 제출 도중 연결이나 응답을 잃었거나 결과를 확정하지 못했다. 일반 사용자 지정 공급자의 시간 초과도 여기에 해당한다. 자동 재전송을 멈추고 발송 기록과 공급자 측 식별자를 대조한다. |

작업을 시작한 뒤 프로세스가 종료되거나 전송 중 실행을 취소해도 공급자가 이미 받았을 수 있다. 업무용 작업에는 영속적인 이벤트 식별자를 두고 대조 결과를 기록한다. `Message-ID`만으로 공급자가 중복을 제거한다고 가정하지 않는다. 승인 취소나 권한 회수로 이미 보낸 첨부를 회수할 수 없으므로 열람 때마다 권한을 확인해야 하는 자료는 보호된 다운로드 경로로 안내한다.

## 가입·주소 변경·복구에 연결하기

[계정 설정](../crates/nuages/src/auth/mod.rs)에서 `Accounts::email().signup().mailer(mailer.clone())`을 사용하면 가입과 주소 변경, 소셜 계정의 주소 확인, 비밀번호 재설정에 같은 전송기를 사용한다. 사용자명 로그인에서도 `Accounts::username().mailer(mailer)`로 확인한 주소에 복구 메일을 보낼 수 있다.

1. `App::origin`에 신뢰하는 공개 출처를 설정한다. 요청의 Host를 사용하지 않는다. API 전용 앱은 `verification_url`과 `reset_url` 중 필요한 페이지를 지정한다. 원격 SMTP와 사용자 지정 공급자에 전달하는 링크는 HTTPS여야 한다. `Mailer::local()`과 `Smtp::local`은 개발용 HTTP 루프백 주소도 허용한다.
2. [계정 메일 처리](../crates/nuages/src/auth/recovery.rs)는 발급 정보를 커밋하고 외부 전송을 별도로 한 번 시도한다. HTTP 응답은 공급자의 지연과 거절을 기다리지 않는다. 존재하지 않거나 정지된 계정의 복구 요청도 정상 요청과 같은 응답을 받는다. 기존 사용자명 계정에 발송 형식과 맞지 않는 주소가 있다면 전환 전에 소유 확인 후 수정한다.
3. 외부 서비스 지연이나 대기열 상태로 계정 유무를 알 수 없도록, 정상 처리한 요청은 수신자가 없어도 `Mailer::timeout`에 설정한 시간 동안 같은 용량을 사용한다. 기본값은 인스턴스당 60초 동안 16건이다. 실제 메일 공급자의 응답 시간과 예상 요청량에 맞춰 시간과 `Accounts::mail_capacity`를 함께 정한다. 한도가 차면 수신자 조회와 기존 토큰 교체 전에 503을 반환한다. `Application::close`는 진행 중인 시도만 기다린다. 비정상 종료 시 메일이 유실될 수 있다.
4. 계정 링크 원문을 작업 테이블에 저장하거나 자동으로 재전송하지 않는다. 실패 시 운영 로그에는 결과 분류만 남긴다. 메일을 받지 못했다면 사용자가 다시 요청한다. 늦게 도착한 이전 메일도 DB의 대체·일회 사용·만료 검사와 [소셜 인증의 브라우저 조건](SECURITY.md#신규-가입과-같은-이메일의-계정-연결)을 통과해야 한다.

기존 `local_mailbox()`와 `mailbox_dir(path)`도 계속 사용할 수 있다. [개발용 복구 메일함](SECURITY.md#개발용-비밀번호-복구)의 `Auth::take_mail()`은 기존 메모리 메일함 전용이다. `Accounts::mailer`를 선택한 앱은 따로 계정 메일 사본을 보관하지 않는다. `Mailer::local()`을 연결했다면 같은 핸들의 `take()`로 확인한다.

## 검증 범위

[로컬 전송과 계정 테스트](../crates/nuages/src/mail/tests/accounts.rs)는 발급 롤백, 교체한 링크, 전송 중 포화와 성공 응답을 확인한다. [SMTP 테스트](../crates/nuages/src/mail/smtp/tests.rs)는 루프백 서버에서 발신자·수신자, MIME 본문·첨부, TLS 강제, 거절과 최종 응답 유실을 구분한다.

```sh
cargo test --locked -p nuages --lib --features smtp,github -- mail:: account_delivery_reports_only_its_disposition mailer_keeps_the_social_provider
```

실제 SMTP 수신기로 확인할 때만 별도 테스트를 실행한다. 외부로 중계하지 않는 격리된 개발용 수신기의 루프백 포트를 지정한다. 아래 명령은 예시 포트로 예약 안내와 테스트 계정의 복구 메일 두 건을 보낸다. 확인 뒤 테스트 메일함을 폐기하고 원문은 로그에 남기지 않는다.

```sh
NUAGES_TEST_SMTP_PORT=1025 cargo test --locked -p nuages --lib --features smtp -- --ignored isolated_smtp_accepts_multipart_and_account_mail
```

이 검사로 운영 공급자의 인증과 실제 수신함 도착, 반송 처리까지 판단할 수 없다. 배포할 공급자의 도메인·인증서·발신자 정책과 장애 대응은 해당 환경에서 따로 확인한다.
