//! Account fixtures use trusted provisioning, but sign in and read through
//! the same checked browser and operator paths used by real applications.
use super::{Client, Error, Result};
use crate::auth::AccountKey;

#[derive(Clone, Copy)]
enum Setup<'a> {
    User,
    Staff(&'a str, &'a [crate::Permission]),
    #[cfg(feature = "sqlite")]
    Verified(&'a str),
}

#[cfg(feature = "sqlite")]
impl crate::TestApp {
    /// Create an account with an already verified synthetic address.
    /// Exercise normal signup to test ownership verification itself.
    /// Duplicate usernames or addresses leave no partial account. Login
    /// follows the configured username or verified-email mode.
    pub async fn test_verified_user(&self, username: &str, address: &str) -> Result<TestUser<'_>> {
        self.fixture_user(username, Setup::Verified(address)).await
    }
}

/// A new account in the running test application's database.
/// Creating a fixture is a real write, and login sends a real request.
/// The generated password is never exposed through Debug or serialization.
pub struct TestUser<'app> {
    app: &'app crate::Application,
    id: i64,
    account: AccountKey,
    identifier: String,
    password: String,
}

impl crate::Application {
    /// Create a basic account for use in an isolated test database. No
    /// credentials, groups or permissions from existing accounts are reused.
    /// Email-only and multifactor scenarios should exercise their own flows.
    pub async fn test_user(&self, username: &str) -> Result<TestUser<'_>> {
        self.fixture_user(username, Setup::User).await
    }

    /// Create a new staff account with direct grants for one mounted model
    /// in an isolated test database. Nonempty grants must include
    /// [crate::Permission::View]. No shared group or existing user is changed.
    /// Account creation, promotion, grants and their audit entries commit
    /// together. Login and organization membership remain explicit.
    pub async fn test_staff<M: crate::data::Model>(
        &self,
        username: &str,
        grants: &[crate::Permission],
    ) -> Result<TestUser<'_>> {
        self.auth()?.check_staff_policy::<M, ()>()?;
        self.fixture_user(username, Setup::Staff(M::NAME, grants))
            .await
    }

    /// Create a test staff account using the host's mounted policy for a
    /// shared model. Check the policy before creating the account.
    pub async fn test_staff_for<M: crate::Policy<Site>, Site: 'static>(
        &self,
        username: &str,
        grants: &[crate::Permission],
    ) -> Result<TestUser<'_>> {
        self.auth()?.check_staff_policy::<M, Site>()?;
        self.fixture_user(username, Setup::Staff(M::NAME, grants))
            .await
    }

    async fn fixture_user(&self, username: &str, setup: Setup<'_>) -> Result<TestUser<'_>> {
        let auth = self.auth()?;
        let identifier = if auth.config().email_login() {
            match setup {
                #[cfg(feature = "sqlite")]
                Setup::Verified(email) => email,
                Setup::User => return Err(Error::Invalid("test_user requires username login")),
                Setup::Staff(..) => {
                    return Err(Error::Invalid("test_staff requires username login"));
                }
            }
        } else {
            username
        };
        let mut password = crate::UuidKey::<()>::new_v4()?.to_string();
        let minimum = auth.config().minimum_password_chars();
        password
            .try_reserve(minimum.saturating_sub(password.len()))
            .map_err(|_| Error::Invalid("test password length"))?;
        while password.len() < minimum {
            password.push_str(&crate::UuidKey::<()>::new_v4()?.to_string());
        }
        let (id, account) = match setup {
            Setup::Staff(model, grants) => {
                auth.create_test_staff(username, &password, model, grants)
                    .await?
            }
            #[cfg(feature = "sqlite")]
            Setup::Verified(email) => {
                auth.create_test_verified(username, &password, email)
                    .await?
            }
            Setup::User => {
                let actor = auth.create_user(username, &password).await?;
                (actor.id, actor.account_key())
            }
        };
        Ok(TestUser {
            app: self,
            id,
            account,
            identifier: identifier.to_owned(),
            password,
        })
    }
}

impl TestUser<'_> {
    /// Local account ID for explicit test setup, e.g. Auth::provision_staff.
    pub fn id(&self) -> i64 {
        self.id
    }

    pub fn public_id(&self) -> crate::ObjectId {
        self.account.public_id()
    }

    /// Open a read-only report using the fixture's public account key,
    /// including UUID identities. [crate::Application::snapshot_for] checks
    /// current account status and grants again for every new report.
    /// This report does not enable or require [crate::App::commands].
    pub async fn snapshot(&self) -> Result<crate::Command> {
        self.app.snapshot_for(self.account).await
    }

    /// Return a fresh browser signed in through the regular session and
    /// CSRF endpoints. Never fabricate session cookies or skip a login check.
    pub async fn login(&self) -> Result<Client> {
        let mut client = self.app.client();
        let field = self.app.auth()?.config().login_field();
        let result = client
            .post_json(
                "/api/auth/login/",
                serde_json::json!({(field):self.identifier,"password":self.password}),
            )
            .await?;
        if result.status() != 200 || result.json()?["user"]["id"] != self.public_id().to_string() {
            return Err(Error::LoginRequired);
        }
        Ok(client)
    }
}
