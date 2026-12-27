//! Optional, one-to-one application data for a newly created account.
//! The authenticated service owns the existing DB transaction until the
//! final profile write. A failed write rolls back the proof and the account.
use super::{Accounts, Actor, Auth};
use crate::{
    Context, Error, Form, Policy, Resource, Result, app::ModelAccess, data::Transaction, db::Tx,
    input::Fields,
};
use std::pin::Pin;

type Writer = for<'a> fn(
    &'a Context,
    &'a Actor,
    Transaction,
    &'static str,
    Fields,
) -> Pin<Box<dyn Future<Output = Result<Transaction>> + Send + 'a>>;

#[derive(Clone)]
pub(super) struct Profile {
    name: &'static str,
    form: Form,
    duplicate: bool,
    validate: fn(&ModelAccess, &Profile) -> Result<()>,
    write: Writer,
}

fn resource<'a, M: Policy>(storage: &'a ModelAccess, name: &str) -> Result<&'a Resource<M>> {
    storage
        .resources
        .get(name)
        .and_then(|r| r.downcast_ref::<Resource<M>>())
        .ok_or_else(|| {
            Error::Schema(format!(
                "{name}: mount the matching signup profile resource"
            ))
        })
}

impl Accounts {
    /// Create a profile in the same transaction as each public signup.
    /// The named resource must have a unique, non-null `from_actor` owner.
    /// Supply its writable scalar inputs using their response aliases.
    /// Email signup asks for these values at confirmation, never in the
    /// initial mail request. Existing accounts, linking, and trusted local
    /// provisioning are unaffected. Omit this option to defer profile entry.
    #[must_use]
    pub fn signup_profile<M: Policy>(mut self, name: &'static str, form: Form) -> Self {
        self.profile = Some(Profile {
            name,
            form,
            duplicate: self.profile.is_some(),
            validate: |storage, profile| {
                resource::<M>(storage, profile.name)?.validate_signup_profile(&profile.form)
            },
            write: |ctx, actor, tx, name, values| {
                Box::pin(async move {
                    resource::<M>(&ctx.state.storage, name)?
                        .stage_signup(tx, ctx, actor, &values)
                        .await
                })
            },
        });
        self
    }

    pub(crate) fn profile_form(&self) -> Option<&Form> {
        self.profile.as_ref().map(|p| &p.form)
    }

    pub(super) fn validate_profile(&self) -> Result<()> {
        let Some(profile) = &self.profile else {
            return Ok(());
        };
        #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
        let admission = self.social_form();
        #[cfg(not(any(feature = "github", feature = "google", feature = "microsoft")))]
        let admission: Option<&Form> = None;
        if profile.duplicate || (!self.signup_enabled() && admission.is_none()) {
            return Err(Error::Schema(
                "declare one profile on an enabled public signup".into(),
            ));
        }
        profile.form.validate(&[])?;
        for input in &profile.form.fields {
            let key = input.field.name;
            if !input.stores_scalar() {
                return Err(Error::Schema(format!(
                    "{key}: a profile input must supply one stored scalar"
                )));
            }
            if matches!(
                key,
                "action"
                    | "ticket"
                    | "id"
                    | "username"
                    | "email"
                    | "password"
                    | "password_confirm"
                    | "recovery_key"
                    | "factor"
                    | "token"
                    | "staff"
                    | "is_staff"
                    | "groups"
                    | "permissions"
                    | "active"
                    | "auth_version"
            ) || admission.is_some_and(|form| form.accepts(key))
            {
                return Err(Error::Schema(format!(
                    "reserved signup profile input {key}"
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn check_profile_resource(&self, storage: &ModelAccess) -> Result<()> {
        if let Some(profile) = &self.profile {
            (profile.validate)(storage, profile)?;
        }
        Ok(())
    }
}

pub(super) struct Submission<'a> {
    ctx: &'a Context,
    profile: &'a Profile,
    values: Fields,
}

impl Auth {
    // No direct signup API, unconfigured route or malformed submission can
    // bypass a required profile. Email changes take a separate path.
    pub(super) fn prepare_profile<'a>(
        &'a self,
        input: Option<(&'a Context, &Fields)>,
    ) -> Result<Option<Submission<'a>>> {
        let Some(profile) = &self.config.profile else {
            return if input.is_some_and(|(_, fields)| !fields.is_empty()) {
                Err(Error::Forbidden)
            } else {
                Ok(None)
            };
        };
        let (ctx, fields) = input.ok_or(Error::Forbidden)?;
        let mut values = profile.form.bind(fields, ctx.form, None)?.0;
        // Input::json_u32 yields a number, whereas resource binding accepts
        // canonical i64 decimal strings. Do not reinterpret other wire types.
        for input in &profile.form.fields {
            if input.field.kind == crate::data::Kind::Integer
                && let Some(value) = values.get_mut(input.field.name)
                && let Some(number) = value.as_u64()
            {
                *value = number.to_string().into();
            }
        }
        Ok(Some(Submission {
            ctx,
            profile,
            values,
        }))
    }
}

pub(super) async fn finish(tx: Tx, actor: &Actor, profile: Option<Submission<'_>>) -> Result<()> {
    let Some(Submission {
        ctx,
        profile,
        values,
    }) = profile
    else {
        return tx.commit().await.map_err(|_| Error::CommitUnknown);
    };
    let tx = Transaction::from_signup(tx, ctx.state.storage.clone());
    #[cfg(feature = "images")]
    let tx = {
        let mut tx = tx;
        tx.media = ctx.state.media.values().next().cloned();
        tx
    };
    let staged = (profile.write)(ctx, actor, tx, profile.name, values)
        .await
        .map_err(|e| {
            // A profile conflict is not a duplicate username or an email race.
            if matches!(e, Error::Duplicate) {
                Error::Conflict("duplicate_profile")
            } else {
                e
            }
        })?;
    staged.commit().await
}
