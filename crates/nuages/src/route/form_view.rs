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
    html: Option<&'static str>,
    page_title: Option<&'static str>,
    api: Option<&'static str>,
    duplicate: bool,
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
            html: None,
            page_title: None,
            api: None,
            duplicate: false,
        }
    }
    pub fn page(mut self, path: &'static str, title: &'static str) -> Self {
        self.page_title = Some(title);
        self.submit_at(path)
    }
    /// Accept an HTML form POST without generating a GET or redisplaying
    /// submitted values on errors. Pair with a [Route::page] handler that
    /// authorizes and renders the current object. Recheck permission when
    /// submitting. Choose one of this and [Self::page] and optionally add
    /// [Self::api] to share the same validation and handler with JSON.
    pub fn submit_at(mut self, path: &'static str) -> Self {
        self.duplicate |= self.html.replace(path).is_some();
        self
    }
    pub fn api(mut self, path: &'static str) -> Self {
        self.duplicate |= self.api.replace(path).is_some();
        self
    }

    pub(crate) fn bind(self, registry: &mut Registry) -> Result<()> {
        if self.duplicate {
            return Err(Error::Schema(format!(
                "{}: declare at most one API path and one HTML path (page or submit_at)",
                self.name
            )));
        }
        if self.name.is_empty() || self.api.is_none() && self.html.is_none() {
            return Err(Error::Schema(
                "a standalone form requires a name and at least one path".into(),
            ));
        }
        if self.api.is_none() {
            self.form.validate_standalone()?;
        }
        let this = Arc::new(self);
        if let Some(path) = this.api {
            let action = this.clone();
            Route::post(
                this.name,
                path,
                this.form.clone(),
                this.output,
                move |mut ctx| {
                    // The JSON route has already applied the form exactly once.
                    let values = Values(std::mem::take(&mut ctx.data));
                    (action.submit)(ctx, values)
                },
            )
            .bind(registry, std::convert::identity)?;
        }
        if let Some(path) = this.html {
            if this.page_title.is_some() {
                registry.detail_templates.extend(this.form.templates());
                let view = this.clone();
                Route::page(&format!("page_{}", this.name), path, move |ctx| {
                    let view = view.clone();
                    async move {
                        let mut layout = view.layout(&ctx);
                        view.form
                            .layout_rows(&mut layout, &Default::default(), ctx.actor());
                        ctx.render("form.html", layout, 200)
                    }
                })
                .bind(registry, std::convert::identity)?;
            }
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
            html.repeated.include("", &this.form);
            html.bind(registry, std::convert::identity)?;
        }
        Ok(())
    }

    fn layout(&self, ctx: &Context) -> Value {
        let mut layout = ctx.base();
        layout["kind"] = "standalone".into();
        layout["heading"] = json!(self.page_title);
        layout["action"] = ctx.path.clone().into();
        layout["fields"] = self.form.widgets(ctx.actor()).collect::<Vec<_>>().into();
        layout
    }

    async fn run(self: Arc<Self>, mut ctx: Context) -> Result<Response> {
        let fields = std::mem::take(&mut ctx.data);
        let values = self.form.bind(&fields, true, ctx.actor());
        if self.page_title.is_none() {
            return (self.submit)(ctx, values?)
                .await
                .map_err(|e| self.form.row_positions(&fields, e));
        }
        // Preserve only declared, non-secret values, including for errors
        // returned by the application's asynchronous business checks.
        let state = ctx.state.clone();
        let ko = ctx.ko;
        let actor = ctx.actor().cloned();
        let mut layout = self.layout(&ctx);
        let outcome = match values {
            Ok(values) => (self.submit)(ctx, values)
                .await
                .map_err(|e| self.form.row_positions(&fields, e)),
            Err(e) => Err(e),
        };
        match outcome {
            Err(e @ Error::Validation(_)) => {
                layout["errors"] = response::fields(&e, ko);
                self.form.layout_rows(&mut layout, &fields, actor.as_ref());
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
