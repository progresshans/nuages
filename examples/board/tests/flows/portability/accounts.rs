//! Run on the already migrated Board application, once per selected engine.
use nuages::{Application, Error, Result};

pub(super) async fn check(app: &Application) -> Result<()> {
    let auth = app.auth()?;
    let secret = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let password = secret
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::Internal)?;

    // Simultaneous registration must fold ASCII without merging Ä and ä.
    let (a, b) = tokio::join!(
        auth.signup("port-Älpha", password, password),
        auth.signup("PORT-ÄLPHA", password, password)
    );
    let user = match (a, b) {
        (Ok(user), Err(Error::Duplicate)) | (Err(Error::Duplicate), Ok(user)) => user,
        (Err(e), _) | (_, Err(e)) => return Err(e),
        _ => panic!("both spellings were registered"),
    };
    assert_eq!(auth.find_user(" port-ÄLPHA ").await?.id, user.id);
    let other = auth.create_user("port-älpha", password).await?;
    assert_ne!(user.id, other.id);

    let address = "port-Ä@example.test";
    auth.set_verified_email(user.id, address).await?;
    assert!(matches!(
        auth.set_verified_email(other.id, "PORT-Ä@example.test")
            .await,
        Err(Error::Duplicate)
    ));
    auth.set_verified_email(other.id, "port-ä@example.test")
        .await?;
    auth.clear_verified_email(other.id).await?;

    const TEAM: &str = "port-team";
    const ACTION: &str = "port.approve";
    auth.provision_staff(user.id, TEAM, ACTION).await?;
    auth.set_membership(other.id, TEAM, true).await?;
    let peer = auth.find_user("port-älpha").await?;
    assert!(peer.can(ACTION) && !peer.is_staff());
    let anon = auth.session(None).await?;
    let signed = auth.login(&anon, "port-ÄLPHA", password).await?;
    assert!(auth.existing_session(anon.token()).await?.is_none());
    assert!(
        signed
            .actor()
            .is_some_and(|a| a.is_staff() && a.can(ACTION))
    );
    auth.provision_staff(user.id, TEAM, ACTION).await?;
    // Setting an already granted permission is not a security change.
    assert!(auth.existing_session(signed.token()).await?.is_some());
    auth.set_permission(TEAM, ACTION, false).await?;
    assert!(auth.existing_session(signed.token()).await?.is_none());
    assert!(!auth.find_user("port-älpha").await?.can(ACTION));

    let signed = auth
        .login(&auth.session(None).await?, "port-Älpha", password)
        .await?;
    auth.request_reset("PORT-Älpha").await?;
    let mail = auth.take_mail().expect("verified recipient");
    assert_eq!(mail.to, address);
    let replacement = format!("{password}-next");
    let (a, b) = tokio::join!(
        auth.reset_password(&mail.token, &replacement, &replacement),
        auth.reset_password(&mail.token, &replacement, &replacement)
    );
    match (a, b) {
        (Ok(()), Err(Error::Validation(fields))) | (Err(Error::Validation(fields)), Ok(())) => {
            assert!(fields.iter().any(|f| f.code == "invalid_reset_token"));
        }
        (Err(e), _) | (_, Err(e)) => return Err(e),
        _ => panic!("the reset link was consumed twice"),
    }
    assert!(auth.existing_session(signed.token()).await?.is_none());
    let fresh = auth
        .login(&auth.session(None).await?, "port-Älpha", &replacement)
        .await?;
    auth.set_active(user.id, false).await?;
    assert!(auth.existing_session(fresh.token()).await?.is_none());

    // One shared slot remains in the default ten-attempt window. No Argon2
    // work is necessary to exercise contention on the nonexistent user.
    for _ in 0..9 {
        auth.request_reset("port-absent").await?;
    }
    let (a, b) = tokio::join!(
        auth.request_reset("PORT-ABSENT"),
        auth.request_reset("port-absent")
    );
    assert!(matches!(
        (a, b),
        (Ok(()), Err(Error::RateLimited(1..=300))) | (Err(Error::RateLimited(1..=300)), Ok(()))
    ));
    assert!(auth.take_mail().is_none());
    Ok(())
}
