use super::{
    BodyKind, Context, Endpoint, Format, Method, Operation, Response, Result, cookie_value, input,
    password,
};
use crate::spec::MethodStep;
use serde_json::json;

pub(in crate::web) fn register_methods(routes: &mut Vec<Endpoint>) {
    for (step, name, path) in [
        (MethodStep::List, "methods", "/auth/methods/"),
        (
            MethodStep::SetPassword,
            "set_password",
            "/auth/password/set/",
        ),
        (MethodStep::IssueKey, "recovery_key", "/auth/recovery-key/"),
        (MethodStep::Recover, "recover", "/auth/recover/"),
    ] {
        let (method, body) = if matches!(step, MethodStep::List) {
            (Method::GET, BodyKind::Empty)
        } else {
            (Method::POST, BodyKind::Json)
        };
        routes.push(Endpoint::new(
            name,
            method,
            format!("/api{path}"),
            Format::Api,
            body,
            Some(Operation::Methods(step)),
            move |ctx| handle(ctx, step),
        ));
    }
}

async fn handle(ctx: Context, step: MethodStep) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    let access = ctx.auth()?.access(&ctx.state.origin, ctx.session()?);
    let required = |name| input::required(&ctx.data, name);
    match step {
        MethodStep::List => return ctx.json(access.methods().await?),
        MethodStep::IssueKey => {
            input::only(&ctx.data, &["password"])?;
            let key = access.rotate_key(password(&ctx)?).await?;
            return ctx.json(json!({"recovery_key":key}));
        }
        MethodStep::SetPassword => {
            input::only(&ctx.data, &["password", "password_confirm"])?;
            access
                .set_password(required("password")?, required("password_confirm")?)
                .await?;
        }
        MethodStep::Recover => {
            input::only(&ctx.data, &["recovery_key", "password", "password_confirm"])?;
            access
                .recover(
                    required("recovery_key")?,
                    required("password")?,
                    required("password_confirm")?,
                )
                .await?;
        }
    }
    Response::empty().cookie(&cookie_value(None, ctx.state.secure))
}
