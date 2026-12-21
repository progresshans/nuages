//! A tenant-independent key and a tenant-specific key have different
//! scopes. The same subject in another issuer denotes a different person.
use super::*;

const TENANT: &str = "00000000-0000-4000-8000-000000000002";
const OTHER: &str = "00000000-0000-4000-8000-000000000003";
const OTHER_ISSUER: &str =
    "https://login.microsoftonline.com/00000000-0000-4000-8000-000000000003/v2.0";

pub(super) const MICROSOFT: Provider = Provider {
    slug: "microsoft",
    authorization: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
    issuer: MICROSOFT_ISSUER,
    tenant: Some(TENANT),
    key_issuer: Some("https://login.microsoftonline.com/{tenantid}/v2.0"),
    configure: |accounts, secret, base| {
        accounts
            .microsoft(CLIENT, secret)
            .social_test_origin(Kind::Microsoft, base)
    },
};

fn another_tenant() -> Reply {
    Reply::Claims(json!({"tid":OTHER,"iss":OTHER_ISSUER}))
}

#[tokio::test]
async fn identical_subjects_under_two_valid_tenants_retain_distinct_accounts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let server = Mock::new(MICROSOFT).await?;
    let app = start(dir.path(), server.enable(Accounts::username()), None, false).await?;
    let password = token()?;
    let north = app.auth()?.create_user("North", &password).await?;
    let south = app.auth()?.create_user("South", &password).await?;
    server.link(&app, "North", &password).await?;
    let mut guest = app.client();
    // The common endpoint accepts either tenant. Once it has the signed
    // token, its issuer must still match the specific authorization response.
    let path = server.begin(&mut guest, "login", Reply::Valid).await?;
    let before = server.exchanges();
    server
        .denied(&mut guest, &format!("{path}&iss={OTHER_ISSUER}"))
        .await?;
    assert_eq!(server.exchanges(), before + 1);
    let path = server.begin(&mut guest, "login", another_tenant()).await?;
    server.denied(&mut guest, &path).await?;

    let confirm = server.api("confirm");
    let mut browser = local(&app, "South", &password).await?;
    let mut proof = server
        .proof_for(&mut browser, "link", another_tenant())
        .await?;
    proof["password"] = password.into();
    browser.post_json(&confirm, proof).await?.expect_status(204);
    let proof = server
        .proof_for(&mut guest, "login", another_tenant())
        .await?;
    let user = guest
        .post_json(&confirm, proof)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(user["user"], json!(south));
    assert_eq!(server.login(&mut app.client()).await?, json!(north));
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn tenant_claim_signing_key_and_configured_directory_must_agree() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let single = Provider {
        authorization: "https://login.microsoftonline.com/00000000-0000-4000-8000-000000000002/oauth2/v2.0/authorize",
        configure: |accounts, secret, base| {
            accounts
                .microsoft(CLIENT, secret)
                .microsoft_tenant(TENANT)
                .social_test_origin(Kind::Microsoft, base)
        },
        ..MICROSOFT
    };
    let server = Mock::new(single).await?;
    let app = start(dir.path(), server.enable(Accounts::username()), None, false).await?;
    let password = token()?;
    app.auth()?.create_user("Owner", &password).await?;
    let mut owner = local(&app, "Owner", &password).await?;
    for reply in [
        another_tenant(),
        Reply::Claims(json!({"tid":OTHER})),
        Reply::Claims(json!({"tid":null})),
        Reply::Claims(json!({"iss":OTHER_ISSUER})),
        Reply::Claims(json!({"ver":"1.0"})),
    ] {
        let path = server.begin(&mut owner, "link", reply).await?;
        server.denied(&mut owner, &path).await?;
    }
    server.proof(&mut owner, "link").await?;
    app.close().await;

    // Recreate the client so each case sees its own actual JWKS. Everything
    // except the key's issuer is identical, including a valid signature.
    for key_issuer in [None, Some(OTHER_ISSUER), Some(MICROSOFT.issuer)] {
        let server = Mock::new(Provider {
            key_issuer,
            ..MICROSOFT
        })
        .await?;
        let app = start(dir.path(), server.enable(Accounts::username()), None, false).await?;
        let mut owner = local(&app, "Owner", &password).await?;
        if key_issuer == Some(MICROSOFT.issuer) {
            server.proof(&mut owner, "link").await?;
        } else {
            let path = server.begin(&mut owner, "link", Reply::Valid).await?;
            server.denied(&mut owner, &path).await?;
        }
        app.close().await;
    }
    Ok(())
}

#[cfg(feature = "google")]
#[tokio::test]
async fn provider_callbacks_and_pending_tickets_cannot_be_interchanged() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let google = Mock::new(GOOGLE).await?;
    let microsoft = Mock::new(MICROSOFT).await?;
    let accounts = google.enable(microsoft.enable(Accounts::username()));
    let app = start(dir.path(), accounts, None, false).await?;
    let password = token()?;
    let first = app.auth()?.create_user("First", &password).await?;
    let second = app.auth()?.create_user("Second", &password).await?;
    google.link(&app, "First", &password).await?;
    microsoft.link(&app, "Second", &password).await?;

    // Both mock providers have the same client ID, key, subject and display
    // name. A mix-up cannot consume a legitimate code or its confirmation.
    let mut guest = app.client();
    let path = google.begin(&mut guest, "login", Reply::Valid).await?;
    let before = microsoft.exchanges();
    microsoft
        .denied(&mut guest, &path.replacen("/google/", "/microsoft/", 1))
        .await?;
    assert_eq!(microsoft.exchanges(), before);
    callback(&mut guest, &path, &google.api("pending")).await?;
    let pending = guest
        .get(&google.api("pending"))
        .await?
        .expect_status(200)
        .json()?;
    let login = json!({"action":"login","ticket":pending["ticket"]});
    guest
        .post_json(&microsoft.api("confirm"), login.clone())
        .await?
        .expect_status(422);
    let user = guest
        .post_json(&google.api("confirm"), login)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(user["user"], json!(first));
    assert_eq!(microsoft.login(&mut app.client()).await?, json!(second));
    app.close().await;
    Ok(())
}

#[test]
fn tenant_settings_are_validated_before_installation_and_do_not_depend_on_builder_order()
-> Result<()> {
    for bad in [
        "",
        "common",
        "not-a-guid",
        "00000000-0000-0000-0000-000000000000",
        "https://example.test/",
    ] {
        assert!(
            Accounts::username()
                .microsoft(CLIENT, token()?)
                .microsoft_tenant(bad)
                .validate()
                .is_err()
        );
    }
    assert!(
        Accounts::username()
            .microsoft_tenant(TENANT)
            .validate()
            .is_err()
    );
    let directory = "ABCDEFAB-1234-4000-8000-000000000003";
    let account = Accounts::username()
        .microsoft_tenant(directory)
        .microsoft(CLIENT, token()?);
    account.validate()?;
    let provider = account.provider(Kind::Microsoft).unwrap();
    let start =
        super::super::oidc::authorize(provider, "https://example.test/auth/microsoft/callback/")?;
    assert!(start.url.starts_with(&format!(
        "https://login.microsoftonline.com/{}/oauth2/v2.0/authorize?",
        directory.to_ascii_lowercase()
    )));
    Ok(())
}
