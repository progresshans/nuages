//! Switch username signup from a later badge to a badge at registration on
//! the existing Agenda database, including staff and accounts without badges.
use nuages::{Application, Client, Error, Result};
use serde_json::{Value, json};

const SIGNUP: &str = "/api/auth/signup/";
const PROFILES: &str = "/api/profiles/";

fn credentials(name: &str, password: &str) -> Value {
    json!({"username":name, "password":password, "password_confirm":password})
}

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    let user = app.auth()?.find_user(name).await?;
    let account = json!({"id": user.public_id(), "username":name});
    let signed_in = client
        .post_json(
            "/api/auth/login/",
            json!({
                "username":name,"password":password
            }),
        )
        .await?
        .expect_status(200)
        .json()?;
    let session = client
        .get("/api/session/")
        .await?
        .expect_status(200)
        .json()?;
    for body in [signed_in, session] {
        assert_eq!(body["user"], account);
        for key in ["profile", "badge_name", "introduction"] {
            assert!(body.get(key).is_none());
        }
    }
    Ok(client)
}

pub(super) async fn before(
    app: &Application,
    planner: &mut Client,
    password: &str,
) -> Result<Value> {
    // An old client sends just the account inputs. This user waits until
    // after the switch to fill in the badge. The planner already has one.
    let mut guest = app.client();
    guest
        .post_json(SIGNUP, credentials("returning", password))
        .await?
        .expect_status(201);
    let profile = planner
        .post_json(
            PROFILES,
            json!({"badge_name":"  Crew  ","introduction":"  Existing private bio  "}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(profile["badge_name"], "Crew");
    assert_eq!(profile["introduction"], "  Existing private bio  ");
    Ok(profile)
}

async fn returning(app: &Application, password: &str, existing: &Value) -> Result<Client> {
    let mut guest = app.client();
    let mut collision = credentials("planner", password);
    collision["badge_name"] = "Replacement".into();
    guest.post_json(SIGNUP, collision).await?.expect_status(409);
    let staff = app.auth()?.find_user("planner").await?;
    assert!(staff.is_staff() && staff.can("agenda.manage"));
    let mut planner = login(app, "planner", password).await?;
    let rows = planner.get(PROFILES).await?.expect_status(200).json()?;
    assert_eq!(rows["items"], json!([existing]));

    let mut old = login(app, "returning", password).await?;
    assert_eq!(old.get(PROFILES).await?.json()?["items"], json!([]));
    #[cfg(feature = "html")]
    assert_eq!(
        old.get("/profile/")
            .await?
            .expect_status(303)
            .header("location"),
        Some("/profiles/new/")
    );
    old.post_json(PROFILES, json!({"badge_name":"　\t  "}))
        .await?
        .expect_status(422);
    #[cfg(feature = "html")]
    old.post_form("/profiles/new/", &[("badge_name", "  ")])
        .await?
        .expect_status(422);
    assert_eq!(old.get(PROFILES).await?.json()?["items"], json!([]));
    let created = old
        .post_json(PROFILES, json!({"badge_name":"  Visitor  "}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(created["badge_name"], "Visitor");
    assert_eq!(created["introduction"], Value::Null);
    Ok(planner)
}

#[cfg(feature = "html")]
async fn form(app: &Application, password: &str) -> Result<()> {
    let mut guest = app.client();
    let path = "/auth/signup/";
    let page = guest.get(path).await?.expect_status(200);
    let html = page.text()?;
    assert!(html.contains(r#"name="badge_name""#) && html.contains(r#"name="introduction""#));
    assert!(!html.contains(r#"name="owner""#));
    let too_long = "가".repeat(49);
    let draft = |badge| {
        [
            ("username", "delegate"),
            ("password", password),
            ("password_confirm", password),
            ("introduction", "Jazz <ensemble>"),
            ("badge_name", badge),
        ]
    };
    let invalid = guest
        .post_form(path, &draft(too_long.as_str()))
        .await?
        .expect_status(422);
    let html = invalid.text()?;
    assert!(html.contains(r#"data-path="badge_name""#));
    assert!(html.contains("Jazz &lt;ensemble&gt;") && !html.contains(password));
    assert!(matches!(
        app.auth()?.find_user("delegate").await,
        Err(Error::NotFound)
    ));

    let signup = guest
        .post_form(path, &draft("  봄  "))
        .await?
        .expect_status(303);
    assert_eq!(signup.header("location"), Some("/auth/login/"));
    let mut member = login(app, "delegate", password).await?;
    let profiles = member.get(PROFILES).await?.expect_status(200).json()?;
    assert_eq!(profiles["items"].as_array().unwrap().len(), 1);
    let saved = &profiles["items"][0];
    assert_eq!(saved["badge_name"], "봄");
    assert_eq!(saved["introduction"], "Jazz <ensemble>");
    let edit = format!("/profiles/{}/edit/", saved["id"].as_str().unwrap());
    assert_eq!(
        member
            .get("/profile/")
            .await?
            .expect_status(303)
            .header("location"),
        Some(edit.as_str())
    );
    let path = format!("{PROFILES}{}/", saved["id"].as_str().unwrap());
    let invalid = member
        .post_form(
            &edit,
            &[
                ("version", "1"),
                ("badge_name", "  "),
                ("introduction", "not saved"),
            ],
        )
        .await?
        .expect_status(422);
    assert!(invalid.text()?.contains(r#"data-path="badge_name""#));
    assert_eq!(&member.get(&path).await?.json()?, saved);
    let badge = "가".repeat(48);
    member
        .post_form(
            &edit,
            &[
                ("version", "1"),
                ("badge_name", &format!("  {badge}  ")),
                ("introduction", "Jazz <ensemble>"),
            ],
        )
        .await?
        .expect_status(303);
    let updated = member.get(&path).await?.expect_status(200).json()?;
    assert_eq!(updated["badge_name"], badge);
    assert_eq!(updated["version"], 2);
    Ok(())
}

pub(super) async fn exercise(app: &Application, password: &str, existing: Value) -> Result<()> {
    let mut planner = returning(app, password, &existing).await?;
    let mut guest = app.client();
    let spec = guest
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let request =
        &spec["paths"][SIGNUP]["post"]["requestBody"]["content"]["application/json"]["schema"];
    let fields = &request["properties"];
    assert_eq!(fields["badge_name"]["else"]["maxLength"], 48);
    assert_eq!(fields["badge_name"]["x-trim"], true);
    for (url, method) in [(PROFILES, "post"), ("/api/profiles/{id}/", "patch")] {
        let badge = &spec["paths"][url][method]["requestBody"]["content"]["application/json"]["schema"]
            ["properties"]["badge_name"];
        assert_eq!(badge["x-trim"], true);
        assert_eq!(badge["else"]["maxLength"], 48);
    }
    assert_eq!(fields["introduction"]["type"], json!(["string", "null"]));
    assert!(fields.get("owner").is_none());
    assert!(
        request["required"]
            .as_array()
            .unwrap()
            .contains(&json!("badge_name"))
    );

    let mut data = credentials("presenter", password);
    let missing = guest
        .post_json(SIGNUP, data.clone())
        .await?
        .expect_status(422);
    assert_eq!(missing.json()?["errors"][0]["path"], json!(["badge_name"]));
    data["badge_name"] = "  Mina  ".into();
    data["introduction"] = Value::Null;
    for (name, bad) in [("badge_name", json!("   ")), ("introduction", json!(123))] {
        let mut invalid = data.clone();
        invalid[name] = bad;
        let problem = guest.post_json(SIGNUP, invalid).await?.expect_status(422);
        assert_eq!(problem.json()?["errors"][0]["path"], json!([name]));
        assert!(!problem.text()?.contains(password));
    }
    let mut invalid = data.clone();
    let owner = app.auth()?.find_user("planner").await?.public_id();
    invalid["owner"] = json!(owner);
    guest.post_json(SIGNUP, invalid).await?.expect_status(403);
    assert!(matches!(
        app.auth()?.find_user("presenter").await,
        Err(Error::NotFound)
    ));

    let signup = guest
        .post_json(SIGNUP, data.clone())
        .await?
        .expect_status(201)
        .json()?;
    let user = app.auth()?.find_user("presenter").await?;
    assert!(!user.is_staff() && !user.can("agenda.manage"));
    assert_eq!(
        signup,
        json!({"id":user.public_id(),"username":"presenter"})
    );
    assert_eq!(
        guest.get("/api/session/").await?.json()?["user"],
        Value::Null
    );
    data["badge_name"] = "Retry".into();
    guest.post_json(SIGNUP, data).await?.expect_status(409);
    let mut member = login(app, "presenter", password).await?;
    let rows = member.get(PROFILES).await?.expect_status(200).json()?;
    assert_eq!(rows["items"].as_array().unwrap().len(), 1);
    let profile = &rows["items"][0];
    assert_eq!(profile["badge_name"], "Mina");
    assert_eq!(profile["introduction"], Value::Null);
    assert!(profile.get("owner").is_none());
    let path = format!("{PROFILES}{}/", profile["id"].as_str().unwrap());
    planner.get(&path).await?.expect_status(404);
    planner
        .patch_json(&path, json!({"version":1,"badge_name":"Other"}))
        .await?
        .expect_status(404);
    for invalid in ["  ".to_string(), "가".repeat(49)] {
        let error = member
            .patch_json(&path, json!({"version":1,"badge_name":invalid}))
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(error["errors"][0]["path"], json!(["badge_name"]));
    }
    assert_eq!(&member.get(&path).await?.json()?, profile);
    let corrected = member
        .patch_json(&path, json!({"version":1,"badge_name":"  Mina K.  "}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(corrected["badge_name"], "Mina K.");
    assert_eq!(corrected["version"], 2);
    member
        .patch_json(&path, json!({"version":1,"badge_name":"Old form"}))
        .await?
        .expect_status(409);
    assert_eq!(member.get(&path).await?.json()?, corrected);
    #[cfg(feature = "html")]
    form(app, password).await?;
    Ok(())
}
