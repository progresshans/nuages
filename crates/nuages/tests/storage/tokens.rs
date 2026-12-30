//! A scanner can write attendance only with an explicit operation grant
//! and the account's current application permission.
use nuages::{Client, TestResponse, prelude::*};
use serde::Deserialize;
use serde_json::json;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

const READ: &str = "gate.count";
const WRITE: &str = "gate.scan";
const PATH: &str = "/scanner/";
const SITE: &str = "gate.example";
const ORIGIN: &str = "https://gate.example.test";

#[derive(Model)]
#[model(name = "gate.Scan", table = "gate_scan")]
struct Scan {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    operator: Ref<User>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Default)]
struct Gate {
    pause: AtomicBool,
    ready: Notify,
    resume: Notify,
}

impl Gate {
    async fn after_admission(&self) {
        if self.pause.swap(false, Ordering::SeqCst) {
            self.ready.notify_one();
            self.resume.notified().await;
        }
    }
}

fn routes(app: App, gate: Arc<Gate>, issuer: &str, version: &str) -> App {
    let input = || json!({"type":"object","properties":{},"additionalProperties":false});
    let reader = gate.clone();
    app.api_only()
        .accounts(
            Accounts::email()
                .api_tokens(issuer)
                .local_mailbox()
                .reset_url("/reset"),
        )
        .commands()
        .model::<Scan>()
        .route(
            Route::get(
                READ,
                PATH,
                || json!({"type":"integer"}),
                move |ctx: Context| {
                    let gate = reader.clone();
                    async move {
                        gate.after_admission().await;
                        let mut cmd = ctx.snapshot().await?;
                        let owner = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
                        let count = cmd
                            .count(&QuerySet::new(Scan::OPERATOR.belongs_to(owner)))
                            .await?;
                        cmd.commit().await?;
                        ctx.json(count)
                    }
                },
            )
            .version(version)
            .api_token(),
        )
        .route(
            Route::post(
                WRITE,
                PATH,
                input,
                || json!({"type":"string"}),
                move |mut ctx: Context| {
                    let gate = gate.clone();
                    async move {
                        let _: Empty = ctx.input()?;
                        gate.after_admission().await;
                        let mut cmd = ctx.command().await?;
                        if !cmd.actor().can("gate.enter") {
                            return Err(Error::Forbidden);
                        }
                        let owner = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
                        let scan = cmd
                            .insert(vec![Scan::OPERATOR.set(Ref::new(owner))])
                            .await?;
                        cmd.record(scan.id, "scan", &["operator"], 1, false).await?;
                        cmd.commit().await?;
                        ctx.json(scan.id)
                    }
                },
            )
            .api_token(),
        )
        .route(Route::post(
            "gate.browser",
            "/browser/",
            input,
            || json!({"type":"boolean"}),
            |ctx: Context| async move { ctx.json(ctx.require_user()?.is_staff()) },
        ))
}

async fn request(client: &mut Client, method: &str, token: &str) -> Result<TestResponse> {
    let body = if method == "POST" {
        b"{}".as_slice()
    } else {
        &[]
    };
    client
        .raw(
            method,
            PATH,
            &[
                ("authorization", &format!("Bearer {token}")),
                ("content-type", "application/json"),
            ],
            body,
        )
        .await
}

pub(super) async fn exercise(definition: impl Fn() -> App, root: &Path) -> Result<()> {
    let gate = Arc::new(Gate::default());
    let site = |issuer, version, origin| {
        routes(definition(), gate.clone(), issuer, version)
            .origin(origin)
            .project(root)
    };
    let project = site(SITE, "v1", ORIGIN)?;
    assert!(project.migrations().make()?.is_some());
    project.migration_command("apply").await?;
    let api = project.describe();
    assert_eq!(
        api["components"]["securitySchemes"]["apiToken"]["scheme"],
        "bearer"
    );
    for method in ["get", "post"] {
        let op = &api["paths"][PATH][method];
        assert_eq!(op["security"], json!([{"apiToken":[]}]));
        assert!(
            op["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["in"] != "header")
        );
    }
    assert_eq!(
        api["paths"]["/browser/"]["post"]["security"],
        json!([{"session":[]}])
    );
    let app = project.start().await?;
    let auth = app.auth()?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let id = auth.create_user("scanner", &password).await?.id;
    auth.set_verified_email(id, "scanner@example.test").await?;
    auth.provision_staff(id, "gate_staff", "gate.enter").await?;
    for operations in [
        &[][..],
        &[READ, READ],
        &["gate.browser"],
        &["login"],
        &["*"],
    ] {
        assert!(auth.issue_api_token(id, operations, 60).await.is_err());
    }
    assert!(auth.issue_api_token(id, &[READ], 0).await.is_err());
    let read = auth.issue_api_token(id, &[READ], 300).await?;
    let handle = read.id().to_owned();
    let read = read.into_secret();
    let mut client = app.client();
    let missing = client.get(PATH).await?.expect_status(401);
    assert_eq!(
        missing.header("www-authenticate"),
        Some("Bearer realm=\"Nuages\"")
    );
    request(&mut client, "POST", &read)
        .await?
        .expect_status(403);
    request(&mut client, "GET", &handle)
        .await?
        .expect_status(401);
    let counted = request(&mut client, "GET", &read).await?.expect_status(200);
    assert!(counted.header("set-cookie").is_none());
    assert_eq!(counted.json()?, 0);
    let write = auth.issue_api_token(id, &[WRITE], 300).await?.into_secret();
    let scan = request(&mut client, "POST", &write)
        .await?
        .expect_status(200)
        .json()?;
    let entries = app
        .audit("gate.Scan", scan.as_str().unwrap().parse().unwrap())
        .await?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].actor_id, id.to_string());
    assert_eq!(request(&mut client, "GET", &read).await?.json()?, 1);
    let mut browser = app.client();
    browser
        .post_json(
            "/api/auth/login/",
            json!({"email":"scanner@example.test","password":password}),
        )
        .await?
        .expect_status(200);
    browser
        .post_json("/browser/", json!({}))
        .await?
        .expect_status(200);
    browser.get(PATH).await?.expect_status(403);
    request(&mut browser, "GET", &read)
        .await?
        .expect_status(403);
    let authorization = format!("Bearer {write}");
    let csrf = browser.csrf().await?;
    let headers = [
        ("authorization", authorization.as_str()),
        ("origin", ORIGIN),
        ("content-type", "application/json"),
        ("x-csrf-token", &csrf),
    ];
    for path in [PATH, "/browser/"] {
        browser
            .raw("POST", path, &headers, b"{}")
            .await?
            .expect_status(403);
    }
    for (name, value) in [("origin", ORIGIN), ("x-csrf-token", "unexpected")] {
        client
            .raw(
                "POST",
                PATH,
                &[
                    ("authorization", &authorization),
                    (name, value),
                    ("content-type", "application/json"),
                ],
                b"{}",
            )
            .await?
            .expect_status(403);
    }
    client
        .raw(
            "GET",
            PATH,
            &[
                ("authorization", &authorization),
                ("authorization", &authorization),
            ],
            &[],
        )
        .await?
        .expect_status(400);
    app.close().await;

    for (issuer, version, origin, status) in [
        ("other", "v1", ORIGIN, 401),
        (SITE, "v1", "https://next.example.test", 401),
        (SITE, "v2", ORIGIN, 403),
    ] {
        let foreign = site(issuer, version, origin)?.start().await?;
        request(&mut foreign.client(), "GET", &read)
            .await?
            .expect_status(status);
        foreign.close().await;
    }
    let app = project.start().await?;
    let mut client = app.client();
    let auth = app.auth()?;
    request(&mut client, "HEAD", &read)
        .await?
        .expect_status(200);
    for method in ["GET", "POST"] {
        let token = auth.issue_api_token(id, &[READ, WRITE], 300).await?;
        let handle = token.id().to_owned();
        let secret = token.into_secret();
        gate.pause.store(true, Ordering::SeqCst);
        // Pause inside the admitted handler. Revocation must still win
        // before both the read snapshot and the write transaction.
        let (response, revoked) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(request(&mut client, method, &secret), async {
                gate.ready.notified().await;
                let result = auth.revoke_api_token(&handle).await;
                gate.resume.notify_one();
                result
            })
        })
        .await
        .map_err(|_| Error::Timeout)?;
        revoked?;
        response?.expect_status(401);
    }
    assert_eq!(request(&mut client, "GET", &read).await?.json()?, 1);
    auth.revoke_api_token(&handle).await?;
    request(&mut client, "GET", &read).await?.expect_status(401);
    auth.set_permission("gate_staff", "gate.enter", false)
        .await?;
    request(&mut client, "POST", &write)
        .await?
        .expect_status(401);
    let restricted = auth.issue_api_token(id, &[WRITE], 300).await?.into_secret();
    request(&mut client, "POST", &restricted)
        .await?
        .expect_status(403);
    auth.set_active(id, false).await?;
    assert!(auth.issue_api_token(id, &[READ], 300).await.is_err());
    auth.set_active(id, true).await?;
    request(&mut client, "POST", &restricted)
        .await?
        .expect_status(401);
    let latest = auth.issue_api_token(id, &[READ], 300).await?.into_secret();
    auth.request_reset("scanner@example.test").await?;
    let reset = auth.take_mail().unwrap();
    let changed = UuidKey::<()>::new_v4()?.to_string();
    auth.reset_password(&reset.token, &changed, &changed)
        .await?;
    request(&mut client, "GET", &latest)
        .await?
        .expect_status(401);
    app.close().await;
    Ok(())
}
