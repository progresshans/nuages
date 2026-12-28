use super::{
    App, Application, Error, PathBuf, Result, configured_app, execute, extensions, operator_log,
};

pub(super) fn run(app: App, args: &[&str], custom: Option<extensions::Handler>) -> Result<()> {
    let app = if custom.is_some() || args.first() == Some(&"tasks") {
        configured_app(app)?
    } else {
        app
    };
    operator_log();
    execute(async {
        let project = app.for_cli(PathBuf::from(".local/mail")).project(".")?;
        let application = project.start().await?;
        let result = match custom {
            Some(run) => application.scope(run(&application, args)).await,
            None if args == ["tasks", "worker"] => {
                return application
                    .worker_with_shutdown(crate::app::shutdown())
                    .await;
            }
            None => manage(&application, args).await,
        };
        application.close().await;
        result
    })
    .inspect_err(crate::operations::log::management_failure)
}

async fn manage(application: &Application, args: &[&str]) -> Result<()> {
    match args {
        #[cfg(feature = "mfa")]
        ["manage", "mfa", username] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            let pending = auth.begin_staff_mfa(actor.id).await?;
            println!(
                "Private. Add this account in your authenticator and enter the current code.\n{}",
                pending.provisioning_uri()?
            );
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let codes = auth.confirm_staff_mfa(pending, input.trim()).await?;
            println!(
                "Previous sessions revoked. Keep the following single-use recovery codes offline."
            );
            for code in codes.codes() {
                println!("{code}");
            }
        }
        #[cfg(not(feature = "mfa"))]
        ["manage", "mfa", _] => {
            return Err(Error::Schema(
                "enable the mfa feature and configure staff_mfa first".into(),
            ));
        }
        ["manage", "staff", username] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            auth.set_staff(actor.id, true).await?;
            println!("Staff status enabled. Group memberships unchanged.");
        }
        ["manage", "rights", username, model, value] => {
            application.manage_rights(username, model, value).await?;
            println!("Staff permissions saved. Group grants unchanged.");
        }
        [
            "manage",
            "staff",
            username,
            "--group",
            group,
            "--grant",
            permission,
        ] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            auth.provision_staff(actor.id, group, permission).await?;
            println!("Staff status enabled. Permission granted to the entire named group.");
        }
        ["manage", "verify", username, email] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            auth.set_verified_email(actor.id, email).await?;
            println!("Recovery address verified.");
        }
        ["tasks", options @ ..] => application.tasks().manage(options).await?,
        ["jobs"] => {
            let jobs = application
                .jobs()
                .ok_or_else(|| Error::Schema("local notifications are disabled".into()))?;
            let mut count = 0u64;
            while jobs.deliver_one().await? {
                count += 1;
            }
            println!("Delivered {count} notification(s).");
        }
        ["cleanup"] => println!("Cleaned up {} file(s).", application.cleanup().await?),
        _ => return Err(Error::Invalid("unknown management command")),
    }
    Ok(())
}
