use super::{Client, Mock, ORIGIN, Result, SESSION, callback, start, token};
use crate::TestResponse;

pub(super) const LOGIN: &str = "/auth/login/";
pub(super) const HTML_CONFIRM: &str = "/auth/github/confirm/";
const METHODS: &str = "/auth/methods/";
const RECOVER: &str = "/auth/recover/";
const USERNAME: &str = "FestivalGuest";

pub(super) fn attribute<'a>(html: &'a str, prefix: &str) -> &'a str {
    html.split_once(prefix)
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0
}

// Submit the actual page's CSRF token. Fetching a new one via Client::post_form
// would miss a signup response rendered with the old anonymous session.
pub(super) async fn submit(
    browser: &mut Client,
    page: &TestResponse,
    inputs: &[(&str, &str)],
) -> Result<TestResponse> {
    let form = page
        .text()?
        .split("<form ")
        .skip(1)
        .filter_map(|part| part.split_once("</form>").map(|(form, _)| form))
        .find(|form| {
            inputs
                .iter()
                .all(|(name, _)| form.contains(&format!(r#"name="{name}""#)))
        })
        .expect("no matching form");
    assert!(form.contains(r#"method="post""#));
    let action = attribute(form, "action=\"").replace("&#x2f;", "/");
    let csrf = attribute(form, "name=\"csrf\" value=\"");
    let body = crate::web::encode(std::iter::once(("csrf", csrf)).chain(inputs.iter().copied()));
    browser
        .raw(
            "POST",
            &action,
            &[
                ("origin", ORIGIN),
                ("content-type", "application/x-www-form-urlencoded"),
            ],
            body.as_bytes(),
        )
        .await
}

fn issued_key(response: &TestResponse) -> Result<&str> {
    assert_eq!(response.header("cache-control"), Some("private, no-store"));
    let html = response.text()?;
    let code = html
        .split_once("<code ")
        .unwrap()
        .1
        .split_once('>')
        .unwrap()
        .1;
    let key = code.split_once("</code>").unwrap().0;
    assert!(!key.is_empty() && html.matches(key).count() == 1);
    Ok(key)
}

async fn sign_in(browser: &mut Client, password: &str) -> Result<()> {
    let page = browser.get(LOGIN).await?.expect_status(200);
    let next = submit(
        browser,
        &page,
        &[("username", USERNAME), ("password", password)],
    )
    .await?
    .expect_status(303);
    assert_eq!(next.header("location"), Some(METHODS));
    assert_eq!(
        browser.get(SESSION).await?.json()?["user"]["username"],
        USERNAME
    );
    Ok(())
}

async fn recover(browser: &mut Client, key: &str, password: &str) -> Result<TestResponse> {
    let page = browser.get(RECOVER).await?.expect_status(200);
    submit(
        browser,
        &page,
        &[
            ("recovery_key", key),
            ("password", password),
            ("password_confirm", password),
        ],
    )
    .await
}

pub(super) async fn begin(server: &Mock, browser: &mut Client) -> Result<TestResponse> {
    let login = browser.get(LOGIN).await?.expect_status(200);
    assert!(login.text()?.contains(r#"name="action" value="login""#));
    let next = submit(browser, &login, &[("action", "login")])
        .await?
        .expect_status(200);
    let url = attribute(next.text()?, "rel=\"noreferrer\" href=\"")
        .replace("&#x2f;", "/")
        .replace("&amp;", "&");
    let path = server.approve(&url).await?;
    callback(browser, &path, HTML_CONFIRM).await?;
    Ok(browser.get(HTML_CONFIRM).await?.expect_status(200))
}

#[tokio::test]
async fn social_signup_can_add_a_password_and_recover_through_the_rendered_forms() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = start(root.path(), server.accounts().social_signup(), true).await?;
    let mut browser = app.client();
    let page = begin(&server, &mut browser).await?;
    assert!(page.text()?.contains(r#"name="action" value="signup""#));
    assert!(!page.text()?.contains(r#"name="password""#));
    let ticket = attribute(page.text()?, "name=\"ticket\" value=\"");
    let joined = submit(
        &mut browser,
        &page,
        &[
            ("action", "signup"),
            ("ticket", ticket),
            ("username", USERNAME),
        ],
    )
    .await?
    .expect_status(201);
    let first = issued_key(&joined)?;
    let save = joined
        .text()?
        .split_once(r#"aria-labelledby="save-key""#)
        .unwrap()
        .1;
    assert!(save.split_once("</section>").unwrap().0.contains(USERNAME));
    assert_eq!(
        browser.get(SESSION).await?.json()?["user"]["username"],
        USERNAME
    );
    let methods = browser.get(METHODS).await?.expect_status(200);
    assert!(!methods.text()?.contains(first));

    let password = token()?;
    let added = submit(
        &mut browser,
        &joined,
        &[("password", &password), ("password_confirm", &password)],
    )
    .await?
    .expect_status(303);
    assert!(added.header("location") == Some(LOGIN));
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    let login = browser.get(LOGIN).await?.expect_status(200);
    assert!(
        login
            .text()?
            .replace("&#x2f;", "/")
            .contains(&format!(r#"href="{RECOVER}""#))
    );
    let replacement = token()?;
    let invalid = recover(&mut browser, first, &replacement)
        .await?
        .expect_status(422);
    assert!(!invalid.text()?.contains(first) && !invalid.text()?.contains(&replacement));

    sign_in(&mut browser, &password).await?;
    let methods = browser.get(METHODS).await?.expect_status(200);
    let issued = submit(&mut browser, &methods, &[("password", &password)])
        .await?
        .expect_status(200);
    let key = issued_key(&issued)?;
    assert!(key != first);
    browser
        .post_form("/auth/logout/", &[])
        .await?
        .expect_status(303);
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    let reset = recover(&mut browser, key, &replacement)
        .await?
        .expect_status(303);
    assert!(reset.header("location") == Some(LOGIN));
    sign_in(&mut browser, &replacement).await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn a_failed_admission_check_redisplays_only_public_fields_for_the_same_ticket() -> Result<()>
{
    use crate::{Error, Form, Input};
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let form = Form::new()
        .field(Input::text("invitation").secret().required())
        .field(Input::text("team").required())
        .validate_with(|values| {
            if values.text("team")? == "Orchestra" {
                Ok(())
            } else {
                Err(Error::field("team", "invalid_input"))
            }
        });
    let app = start(
        root.path(),
        server.accounts().social_signup_form(form),
        true,
    )
    .await?;
    let mut browser = app.client();
    let initial = begin(&server, &mut browser).await?;
    let ticket = attribute(initial.text()?, r#"name="ticket" value=""#);
    let secret = token()?;
    let data = |team| {
        [
            ("username", USERNAME),
            ("action", "signup"),
            ("ticket", ticket),
            ("team", team),
            ("invitation", secret.as_str()),
        ]
    };
    let failed = submit(&mut browser, &initial, &data("Festival"))
        .await?
        .expect_status(422);
    let page = failed.text()?;
    assert!(page.contains("Festival") && page.contains(USERNAME) && page.contains(ticket));
    assert!(!page.contains(&secret));
    let created = submit(&mut browser, &failed, &data("Orchestra"))
        .await?
        .expect_status(201);
    assert!(!created.text()?.contains(&secret));
    app.close().await;
    Ok(())
}
