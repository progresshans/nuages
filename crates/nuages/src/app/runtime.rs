//! Runtime activation and shutdown. The immutable definition shared by
//! requests has already passed offline registration and dependency checks.
use super::{Definition, Migrations, Model, Open, Pool, Project, private_dir};
use crate::{
    Error, Result,
    auth::Auth,
    client::Client,
    data::{Key, ObjectId, RecordKey},
    effects::{self, Jobs},
    web::{self, Response},
};
use axum::Router;
use serde_json::Value;
use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::Duration};

// Preserve the original app target for both the CLI allowlist and host
// subscribers. Moving lifetime management to this module must not retag it.
const APP_TARGET: &str = "nuages::app";

impl Project {
    pub async fn start(&self) -> Result<Application> {
        self.start_checked(&self.migrations).await
    }

    /// Run a previous model revision after optional scalar columns were added.
    /// Supply the complete newer history, the reviewed source point and the
    /// exact target checksum from [Migrations::rollout_from]. The installed
    /// database must match the new tip. Automatic workers remain stopped.
    /// HTTP writes can still run, so review business compatibility separately.
    pub async fn start_during_expansion(
        &self,
        from: impl Into<crate::data::MigrationPoint>,
        through_checksum: &str,
    ) -> Result<Application> {
        let expanded = self.migrations.expanded(from.into(), through_checksum)?;
        Ok(self.start_checked(&expanded).await?.without_workers())
    }

    async fn start_checked(&self, migrations: &Migrations) -> Result<Application> {
        let pool = self.connect(Open::Start).await?;
        let result = self.activate(migrations, pool.clone()).await;
        if result.is_err() {
            // Opening local storage, the mailbox or the router can still
            // fail after the database checks. Close on every error path.
            pool.close().await;
        }
        result
    }

    async fn activate(&self, migrations: &Migrations, pool: Pool) -> Result<Application> {
        pool.migrate(migrations, "check").await?;
        self.account_identities(&pool, false).await?;
        if self.accounts.is_some() || cfg!(feature = "images") {
            private_dir(&self.root.join(".local"))?;
        }
        let auth = self
            .accounts
            .clone()
            .map(|a| {
                Auth::new(pool.clone(), a).map(|auth| auth.with_resources(&self.definition.storage))
            })
            .transpose()?;
        #[cfg(feature = "images")]
        let media = {
            let mut media = HashMap::new();
            for (&name, options) in &self.image_options {
                media.insert(
                    name,
                    crate::media::Media::new(
                        pool.clone(),
                        self.root.join(".local/media"),
                        options.clone(),
                    )?,
                );
            }
            media
        };
        #[cfg(feature = "files")]
        let files = self
            .files
            .open(&self.root.join(".local/files"), pool.clone())?;
        #[cfg(feature = "files")]
        if let Some(files) = &files {
            files.check_namespace().await?;
        }
        let state = Arc::new(Runtime {
            abort_http: self
                .definition
                .shutdown_timeout
                .map(|_| tokio::sync::watch::channel(false).0),
            admission: self.request_admission().open(&self.routes),
            metrics: pool.metrics().clone(),
            definition: self.definition.clone(),
            pool,
            auth,
            receipts: Default::default(),
            #[cfg(feature = "images")]
            media,
            #[cfg(feature = "files")]
            files,
        });
        let router = web::router(state.clone(), &self.routes)?;
        Ok(Application {
            state,
            router,
            http_workers: true,
        })
    }
}

pub(crate) struct Runtime {
    pub abort_http: Option<tokio::sync::watch::Sender<bool>>,
    pub admission: super::Admission,
    pub metrics: crate::Metrics,
    receipts: std::sync::Mutex<HashMap<ReceiptKey, Receipt>>,
    definition: Arc<Definition>,
    pub pool: Pool,
    pub auth: Option<Auth>,
    #[cfg(feature = "images")]
    pub media: HashMap<&'static str, crate::media::Media>,
    #[cfg(feature = "files")]
    pub files: Option<crate::attachments::Files>,
}
impl std::ops::Deref for Runtime {
    type Target = Definition;
    fn deref(&self) -> &Definition {
        &self.definition
    }
}
impl Runtime {
    pub(crate) fn audit_scope(
        &self,
        selected: Option<(&'static str, ObjectId)>,
    ) -> effects::AuditScope {
        if !self.audit_scopes {
            return effects::AuditScope::Legacy;
        }
        match selected {
            None => effects::AuditScope::Unscoped,
            Some((table, key)) => effects::AuditScope::Organization {
                table: table.into(),
                key,
            },
        }
    }

    #[cfg(feature = "html")]
    pub fn render(&self, name: &str, data: &Value, status: u16) -> Result<Response> {
        let html = self
            .renderer
            .as_ref()
            .ok_or(Error::NotFound)?
            .render(name, data)?;
        Response::html(status, html)
    }
    #[cfg(not(feature = "html"))]
    pub fn render(&self, _: &str, _: &Value, _: u16) -> Result<Response> {
        Err(Error::NotFound)
    }
}

pub struct Application {
    pub(crate) state: Arc<Runtime>,
    router: Router,
    http_workers: bool,
}

impl Application {
    pub fn auth(&self) -> Result<&Auth> {
        self.state.auth.as_ref().ok_or(Error::NotFound)
    }
    /// Operator-side history lookup. Only expose this to a caller after
    /// enforcing the application's policy for audit access.
    pub async fn audit(&self, resource: &str, id: i64) -> Result<Vec<effects::AuditEntry>> {
        effects::history(
            &self.state.pool,
            resource,
            ObjectId::Integer(Key::new(id)?),
            self.state.audit_scopes,
            self.state.auth.as_ref(),
        )
        .await
    }

    /// Operator-side audit lookup for a model-specific integer or UUID key.
    /// The caller must authorize access before exposing these records.
    pub async fn audit_key<M: Model>(
        &self,
        resource: &str,
        id: impl RecordKey<M>,
    ) -> Result<Vec<effects::AuditEntry>> {
        effects::history(
            &self.state.pool,
            resource,
            id.object_id(),
            self.state.audit_scopes,
            self.state.auth.as_ref(),
        )
        .await
    }
    pub fn jobs(&self) -> Option<Jobs> {
        self.state.jobs.then(|| Jobs(self.state.pool.clone()))
    }
    /// Trusted local operations for registered storage-only models. Resources
    /// exposed through HTTP and mandatory audit models cannot be accessed here.
    pub async fn transaction(&self) -> Result<crate::data::Transaction> {
        self.state.transaction().await
    }
    pub fn client(&self) -> Client {
        Client::new(self.router.clone(), &self.state.origin)
    }
    pub async fn close(self) {
        self.state.metrics.drain();
        if let Some(auth) = &self.state.auth {
            auth.close_mail().await;
        }
        self.state.pool.close().await
    }
    pub async fn cleanup(&self) -> Result<usize> {
        let count = Ok(0usize);
        #[cfg(feature = "images")]
        let count = match self.state.media.values().next() {
            Some(media) => media.cleanup().await,
            None => count,
        };
        #[cfg(feature = "files")]
        if let Some(files) = &self.state.files {
            let documents = files.cleanup(None).await?;
            return Ok(documents + count?);
        }
        count
    }

    /// Serve HTTP without automatically draining notifications, scheduling
    /// or claiming tasks in this process. Requests can still write, enqueue
    /// and perform external work. Explicit worker and job calls are unchanged.
    #[must_use]
    pub fn without_workers(mut self) -> Self {
        self.http_workers = false;
        self
    }

    pub async fn serve(self, addr: SocketAddr) -> Result<()> {
        self.serve_on(tokio::net::TcpListener::bind(addr).await?)
            .await
    }

    pub(crate) async fn serve_on(self, socket: tokio::net::TcpListener) -> Result<()> {
        self.serve_with_shutdown(socket, shutdown()).await
    }

    /// Serve a bound listener until the caller signals shutdown. As with
    /// [Application::serve], configure the browser-facing origin on the app.
    pub async fn serve_with_shutdown(
        self,
        socket: tokio::net::TcpListener,
        signal: impl Future<Output = ()>,
    ) -> Result<()> {
        println!(
            "{} listening on http://{}",
            self.state.title,
            socket.local_addr()?
        );
        self.run_until(Some(socket), signal).await
    }

    /// Run only the durable scheduler and worker, then close this application.
    /// Uses the same shutdown policy as the HTTP server.
    pub async fn worker_with_shutdown(self, signal: impl Future<Output = ()>) -> Result<()> {
        if !self.state.tasks.enabled() {
            self.close().await;
            return Err(Error::Schema("no task handlers registered".into()));
        }
        self.run_until(None, signal).await
    }

    async fn run_until(
        self,
        socket: Option<tokio::net::TcpListener>,
        signal: impl Future<Output = ()>,
    ) -> Result<()> {
        let action = if socket.is_some() {
            "server_shutdown"
        } else {
            "worker_shutdown"
        };
        let state = self.state.clone();
        let (stop, done) = tokio::sync::watch::channel(false);
        let mut http_done = done.clone();
        let mut tasks_done = done.clone();
        let http_stop = stop.clone();
        // Only an HTTP server supplies a socket. The explicitly requested
        // dedicated worker must still run, and never drains local notices.
        let jobs = if socket.is_some() && self.http_workers {
            self.jobs()
        } else {
            None
        };
        let run_tasks = (socket.is_none() || self.http_workers) && self.state.tasks.enabled();
        let lifetime = async move {
            let http = async {
                let Some(socket) = socket else {
                    return Ok(());
                };
                let result = axum::serve(socket, self.router.clone())
                    .with_graceful_shutdown(async move {
                        let _ = http_done.wait_for(|stopped| *stopped).await;
                    })
                    .await;
                http_stop.send_replace(true);
                result
            };
            let notices = async {
                if let Some(jobs) = jobs {
                    deliver_pending(jobs, done).await;
                }
            };
            let worker = async {
                if run_tasks {
                    self.tasks()
                        .run_until(async {
                            let _ = tasks_done.wait_for(|stopped| *stopped).await;
                        })
                        .await;
                }
            };
            let result = tokio::join!(http, notices, worker).0;
            self.close().await;
            result.map_err(Error::from)
        };
        tokio::pin!(lifetime);
        tokio::select! {
            biased;
            _ = signal => {}
            result = &mut lifetime => return result,
        }

        // The budget starts here, not at startup. Sharing one clock prevents
        // successive HTTP, worker, mail and pool drains each taking a full grace.
        let start = std::time::Instant::now();
        state.metrics.drain();
        stop.send_replace(true);
        tracing::info!(target: APP_TARGET, action, outcome = "draining", "shutdown requested");
        let result = if let Some(grace) = state.shutdown_timeout {
            match tokio::time::timeout(grace.saturating_sub(start.elapsed()), lifetime).await {
                Ok(result) => result,
                Err(_) => {
                    state.abort_remaining();
                    Err(Error::ShutdownTimeout)
                }
            }
        } else {
            lifetime.await
        };
        let elapsed_us = start.elapsed().as_micros() as u64;
        match &result {
            Ok(()) => tracing::info!(
                target: APP_TARGET,
                action,
                outcome = "drained",
                elapsed_us,
                "shutdown completed"
            ),
            Err(error) => tracing::warn!(
                target: APP_TARGET,
                action,
                outcome = "failed",
                elapsed_us,
                code = crate::operations::log::Failure::from_error(error).0,
                "shutdown incomplete, reconcile outstanding operations and deliveries"
            ),
        }
        result
    }
}

impl Runtime {
    fn abort_remaining(&self) {
        use futures_util::FutureExt as _;
        // Axum runs connections on independent tasks. Dropping just the
        // server future cannot cancel a handler blocked in application code.
        if let Some(abort) = &self.abort_http {
            abort.send_replace(true);
        }
        if let Some(auth) = &self.auth {
            auth.abort_mail();
        }
        // Close admissions synchronously. A caller can still hold an
        // independent transaction, so finish releasing leases asynchronously.
        let pool = self.pool.clone();
        let mut closing = Box::pin(async move { pool.close().await });
        if closing.as_mut().now_or_never().is_none() {
            tokio::spawn(closing);
        }
    }
}

async fn deliver_pending(jobs: Jobs, mut done: tokio::sync::watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = done.changed() => return,
            _ = tick.tick() => {}
        }
        for _ in 0..16 {
            if *done.borrow() {
                return;
            }
            match jobs.deliver_one().await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    tracing::warn!(target: APP_TARGET, code = error.code(), "notification delivery deferred");
                    break;
                }
            }
        }
    }
}

pub(crate) async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {_=tokio::signal::ctrl_c()=>{},_=term.recv()=>{}}
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

type ReceiptKey = (i64, &'static str, Option<ObjectId>);

struct Receipt {
    at: std::time::Instant,
    request: String,
    results: Value,
}
impl Runtime {
    pub fn remember(
        &self,
        actor: &crate::auth::Actor,
        resource: &'static str,
        id: &str,
        results: Value,
    ) -> Result<()> {
        let mut receipts = self.receipts.lock().map_err(|_| Error::Internal)?;
        receipts.retain(|_, v| v.at.elapsed() < Duration::from_secs(300));
        receipts.insert(
            (
                actor.id,
                resource,
                actor.selected_organization().map(|(_, id)| id),
            ),
            Receipt {
                at: std::time::Instant::now(),
                request: id.to_owned(),
                results,
            },
        );
        Ok(())
    }
    pub fn results(
        &self,
        actor: &crate::auth::Actor,
        resource: &'static str,
        id: &str,
    ) -> Result<Value> {
        let receipts = self.receipts.lock().map_err(|_| Error::Internal)?;
        Ok(receipts
            .get(&(
                actor.id,
                resource,
                actor.selected_organization().map(|(_, id)| id),
            ))
            .filter(|v| v.request == id && v.at.elapsed() < Duration::from_secs(300))
            .map(|v| v.results.clone())
            .unwrap_or(Value::Null))
    }
}
