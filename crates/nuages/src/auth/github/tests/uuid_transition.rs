//! Changing public account keys must not orphan credentials bound to
//! the original principal, or carry an old browser's approval across.
use super::{CONFIRM, Error, Mock, Result, SESSION, json, local, proof, start, token};
use crate::{
    Application,
    data::{Entity, Kind},
};
use std::time::{SystemTime, UNIX_EPOCH};
use totp_rs::Totp;

struct Person;
impl Entity for Person {
    const TABLE: &'static str = "festival_person";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
    const KEY_KIND: Kind = Kind::UuidKey;
}

async fn pending_flows(app: &Application) -> Result<i64> {
    Ok(
        crate::db::query_scalar::<i64>("SELECT COUNT(*) FROM nuages_github_flow")
            .fetch_one(&app.auth()?.pool)
            .await?,
    )
}

#[tokio::test]
async fn uuid_activation_retires_browser_approvals_but_keeps_links_and_staff_factors() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let accounts = server
        .accounts()
        .staff_mfa("Festival", crate::auth::random_bytes()?, 900);
    let app = start(root.path(), accounts.clone(), false).await?;
    let password = token()?;
    let auth = app.auth()?;
    // The two GitHub profiles deliberately return the same handle and email.
    for (name, subject) in [("Organizer", 319), ("Guest", 777)] {
        auth.create_user(name, &password).await?;
        server.subject(subject);
        let mut browser = local(&app, name, &password).await?;
        let mut link = proof(&server, &mut browser, "link").await?;
        link["password"] = password.clone().into();
        browser.post_json(CONFIRM, link).await?.expect_status(204);
    }
    let organizer = auth.find_user("Organizer").await?;
    auth.set_staff(organizer.id, true).await?;
    let setup = auth.begin_staff_mfa(organizer.id).await?;
    let device = Totp::from_url(setup.provisioning_uri()?).map_err(|_| Error::Internal)?;
    let enrollment_code = device.generate_current().to_string();
    let recovery = auth.confirm_staff_mfa(setup, &enrollment_code).await?;
    let previous = auth
        .login(&auth.session(None).await?, "Guest", &password)
        .await?;
    let old_approval = proof(&server, &mut app.client(), "login").await?;
    app.close().await;

    let prepared = start(
        root.path(),
        accounts.clone().prepare_uuid_identity::<Person>(),
        false,
    )
    .await?;
    assert!(
        prepared
            .auth()?
            .existing_session(previous.token())
            .await?
            .is_some()
    );
    assert_eq!(pending_flows(&prepared).await?, 1);
    prepared.close().await;

    let active = accounts.uuid_identity::<Person>();
    let app = start(root.path(), active.clone(), false).await?;
    let auth = app.auth()?;
    assert!(auth.existing_session(previous.token()).await?.is_none());
    assert_eq!(pending_flows(&app).await?, 0);
    let mut guest = app.client();
    guest
        .post_json(CONFIRM, old_approval)
        .await?
        .expect_status(422);
    let current = proof(&server, &mut guest, "login").await?;
    let signed_in = guest
        .post_json(CONFIRM, current)
        .await?
        .expect_status(200)
        .json()?;
    let guest_id = auth
        .find_user("Guest")
        .await?
        .uuid_key_for::<Person>()
        .unwrap();
    assert_eq!(signed_in["user"], json!({"username":"Guest","id":guest_id}));

    server.subject(319);
    let mut staff = app.client();
    let linked = proof(&server, &mut staff, "login").await?;
    let denied = staff
        .post_json(CONFIRM, linked)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(denied["errors"][0]["code"], "github_local_mfa");
    assert!(staff.get(SESSION).await?.json()?["user"].is_null());

    let user = auth.find_user("Organizer").await?;
    let id = user.uuid_key_for::<Person>().unwrap();
    assert!(user.is_staff() && user.id == organizer.id && id != guest_id);
    let login = |factor: &str| json!({"username":"Organizer","password":password,"factor":factor});
    let path = "/api/auth/login/";
    staff
        .post_json(path, login(&enrollment_code))
        .await?
        .expect_status(422);
    // Use the next accepted time step; no wait for an authenticator rollover.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let fresh = device.generate(now + 30).to_string();
    let logged_in = staff
        .post_json(path, login(&fresh))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(logged_in["user"], json!({"username":"Organizer","id":id}));
    let backup = &recovery.codes()[0];
    let mut replacement = app.client();
    let restored = replacement
        .post_json(path, login(backup))
        .await?
        .expect_status(200);
    let cookie = restored
        .header("set-cookie")
        .and_then(|s| s.split(';').next())
        .ok_or(Error::Internal)?;
    assert_eq!(restored.json()?["user"], logged_in["user"]);
    assert!(staff.get(SESSION).await?.json()?["user"].is_null());
    app.close().await;

    // An ordinary re-apply leaves the new session and its UUID intact,
    // and cannot restore a spent recovery code.
    let reopened = start(root.path(), active, false).await?;
    let session = reopened
        .client()
        .raw("GET", SESSION, &[("cookie", cookie)], &[])
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(session["user"], logged_in["user"]);
    reopened
        .client()
        .post_json(path, login(backup))
        .await?
        .expect_status(422);
    reopened.close().await;
    Ok(())
}
