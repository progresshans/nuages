//! Disposable current-schema fixtures, without the CLI's environment loading.
use super::{App, Application, Database, Error, Path, PathBuf, Result};
use crate::{Permission, client::Client, resource::Policy};

/// A real running application backed by a private temporary SQLite project.
/// Borrows as [Application] for `client()`, `test_user()`, `test_staff()`,
/// query and audit helpers. Use [Self::close] to finish async cleanup and
/// surface filesystem errors. Drop only provides best-effort file cleanup.
#[must_use = "keep the fixture alive until all clients have finished"]
pub struct TestApp {
    application: Application,
    database: PathBuf,
    root: tempfile::TempDir,
}

impl App {
    /// Build fresh migrations from the current declarations, apply them in
    /// a new temporary project and start the normal router. The configured
    /// database and the CLI's DATABASE_URL are never opened. Use an explicit
    /// [crate::Project] instead for history, restart or server-engine tests.
    ///
    /// This does not sandbox custom handlers. Use test doubles for any
    /// external services they call, including background task providers.
    pub async fn test(self) -> Result<TestApp> {
        if let Some(accounts) = &self.accounts {
            accounts.check_test_delivery()?;
            if accounts.social_access_enabled() {
                return Err(Error::Schema(
                    "App::test requires accounts without external login providers".into(),
                ));
            }
        }
        #[cfg(feature = "s3")]
        if self.registry.files.options.is_remote() {
            return Err(Error::Schema(
                "App::test requires local file storage".into(),
            ));
        }
        let app = self.database(Database::sqlite());
        #[cfg(feature = "cache")]
        let app = if let Some(cache) = &app.cache {
            let empty = cache.for_test()?;
            app.cache(empty)
        } else {
            app
        };
        let mut temporary = tempfile::Builder::new();
        temporary.prefix("nuages-test-").rand_bytes(24);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            temporary.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let root = temporary.tempdir()?;
        let project = app.project(root.path())?;
        let database = project
            .database_path()
            .filter(|path| path.starts_with(root.path()))
            .ok_or(Error::Internal)?;
        project.migrations().make()?;
        project.migration_command("apply").await?;
        Ok(TestApp {
            application: project.start().await?,
            database,
            root,
        })
    }
}

impl std::ops::Deref for TestApp {
    type Target = Application;

    fn deref(&self) -> &Self::Target {
        &self.application
    }
}

impl TestApp {
    /// Create a new username account and sign a fresh browser in through
    /// the real login endpoint. Use [Application::test_user] for multiple
    /// sessions or explicit setup before login.
    pub async fn user(&self, username: &str) -> Result<Client> {
        self.test_user(username).await?.login().await
    }

    /// Create and sign in a new account using [Application::test_staff].
    /// Grants apply to this model only. No organization membership is added.
    pub async fn staff<M: Policy>(&self, username: &str, grants: &[Permission]) -> Result<Client> {
        self.test_staff::<M>(username, grants).await?.login().await
    }

    /// The disposable file, for independent SQLite assertions. Finish any
    /// external connections and outstanding transactions before closing.
    pub fn database_path(&self) -> &Path {
        &self.database
    }

    /// Drain the application, close its pool and remove its private tree.
    pub async fn close(self) -> Result<()> {
        self.application.close().await;
        self.root.close()?;
        Ok(())
    }
}
