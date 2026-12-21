use super::{BodyKind, Method, Output, Registry, Route, SchemaFn};
use crate::{Context, Error, Form, Response, Result, Values, web::response};
use serde_json::{Value, json};
use std::{pin::Pin, sync::Arc};

type Submit =
    dyn Fn(Context, Values) -> Pin<Box<dyn Future<Output = Result<Response>> + Send>> + Send + Sync;

/// A session-backed form action. The same declaration drives HTML controls,
/// JSON input, field errors and the request portion of OpenAPI.
pub struct FormView {
    name: &'static str,
    form: Form,
    output: SchemaFn,
    submit: Arc<Submit>,
    page: Option<(&'static str, &'static str)>,
    api: Option<&'static str>,
}
impl FormView {
    pub fn new<F, Fut>(name: &'static str, form: Form, output: SchemaFn, submit: F) -> Self
    where
        F: Fn(Context, Values) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self {
            name,
            form,
            output,
            submit: Arc::new(move |ctx, values| Box::pin(submit(ctx, values))),
            page: None,
            api: None,
        }
    }
    pub fn page(mut self, path: &'static str, title: &'static str) -> Self {
        self.page = Some((path, title));
        self
    }
    pub fn api(mut self, path: &'static str) -> Self {
        self.api = Some(path);
        self
    }

    pub(crate) fn bind(self, registry: &mut Registry) -> Result<()> {
        if self.name.is_empty() || self.api.is_none() && self.page.is_none() {
            return Err(Error::Schema(
                "a standalone form requires a name and at least one path".into(),
            ));
        }
        let schema = self.form.schema()?;
        let this = Arc::new(self);
        if let Some(path) = this.api {
            let action = this.clone();
            let mut api = Route::view(
                this.name,
                path,
                Method::POST,
                None,
                Output::Json(this.output),
                move |ctx| action.clone().run(ctx),
            );
            api.body = BodyKind::Json;
            api.contract.input = Some(schema);
            api.bind(registry, std::convert::identity)?;
        }
        if let Some((path, _)) = this.page {
            let view = this.clone();
            Route::page(&format!("page_{}", this.name), path, move |ctx| {
                let view = view.clone();
                async move { ctx.render("form.html", view.layout(&ctx), 200) }
            })
            .bind(registry, std::convert::identity)?;
            let action = this.clone();
            let mut html = Route::view(
                &format!("submit_{}", this.name),
                path,
                Method::POST,
                None,
                Output::Html,
                move |ctx| action.clone().run(ctx),
            );
            html.body = BodyKind::Form;
            html.bind(registry, std::convert::identity)?;
        }
        Ok(())
    }

    fn layout(&self, ctx: &Context) -> Value {
        let mut layout = ctx.base();
        layout["kind"] = "standalone".into();
        layout["heading"] = json!(self.page.map(|(_, title)| title));
        layout["action"] = ctx.path.clone().into();
        layout["fields"] = self.form.widgets().collect::<Vec<_>>().into();
        layout
    }

    async fn run(self: Arc<Self>, mut ctx: Context) -> Result<Response> {
        let fields = std::mem::take(&mut ctx.data);
        let values = self.form.bind(&fields, ctx.form);
        if !ctx.form {
            return (self.submit)(ctx, values?).await;
        }
        // Preserve only declared, non-secret values, including for errors
        // returned by the application's asynchronous business checks.
        let state = ctx.state.clone();
        let ko = ctx.ko;
        let mut layout = self.layout(&ctx);
        let outcome = match values {
            Ok(values) => (self.submit)(ctx, values).await,
            Err(e) => Err(e),
        };
        match outcome {
            Err(e @ Error::Validation(_)) => {
                layout["values"] = Value::Object(
                    fields
                        .into_iter()
                        .filter(|(name, _)| {
                            self.form
                                .fields
                                .iter()
                                .any(|i| i.field.readable && i.field.name == name)
                        })
                        .collect(),
                );
                layout["errors"] = response::fields(&e, ko);
                state.render("form.html", &layout, e.status())
            }
            other => other,
        }
    }
}
impl Context {
    /// True on the HTML submission of a standalone form.
    pub fn is_form(&self) -> bool {
        self.form
    }
}
