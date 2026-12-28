use super::{BodyKind, Method, Output, Registry, Route, SchemaFn};
use crate::{
    Context, Error, Form, Response, Result, Values,
    data::{Assignment, Column, Kind, Model},
    web::response,
};
use serde_json::{Value, json};
use std::{pin::Pin, sync::Arc, time::Duration};

type Submit =
    dyn Fn(Context, Values) -> Pin<Box<dyn Future<Output = Result<Response>> + Send>> + Send + Sync;

/// A session-backed form action. The same declaration drives HTML controls,
/// JSON input, field errors and the request portion of OpenAPI.
pub struct FormView {
    pub(crate) name: &'static str,
    form: Form,
    output: SchemaFn,
    submit: Arc<Submit>,
    html: Option<&'static str>,
    page_title: Option<&'static str>,
    api: Option<&'static str>,
    duplicate: bool,
    guest: bool,
    body_limit: Option<usize>,
    read_timeout: Option<Duration>,
    rate_limit: Option<(u32, Duration)>,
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
            guest: false,
            body_limit: None,
            read_timeout: None,
            rate_limit: None,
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

    /// Open the form to visitors with a valid browser session. Origin and
    /// CSRF checks remain mandatory. JSON clients obtain both a cookie and
    /// the CSRF value from GET /api/session/ before submitting.
    pub fn guest(mut self) -> Self {
        self.guest = true;
        self
    }

    /// Cap each HTML or JSON request body within the application's limit.
    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = Some(bytes);
        self
    }

    /// Lower the time budget for receiving either submission format.
    pub fn read_timeout(mut self, duration: Duration) -> Self {
        self.read_timeout = Some(duration);
        self
    }

    /// Limit submissions per account, or per browser session on a guest
    /// form. Guest HTML and JSON share a counter for this application instance.
    pub fn rate_limit(mut self, requests: u32, window: Duration) -> Self {
        self.rate_limit = Some((requests, window));
        self
    }

    fn submission_route(&self, mut route: Route) -> Route {
        route.contract.guest = self.guest.then_some(self.name);
        route.contract.body_limit = self.body_limit;
        route.contract.read_timeout = self.read_timeout;
        route.contract.rate_limit = self.rate_limit;
        route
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
        if self.guest
            && registry
                .endpoints
                .iter()
                .any(|ep| ep.service().is_some_and(|c| c.guest == Some(self.name)))
        {
            return Err(Error::Schema(format!("duplicate guest form {}", self.name)));
        }
        if self.api.is_none() {
            self.form.validate_standalone()?;
        }
        #[cfg(feature = "i18n")]
        let first = registry.endpoints.len();
        let this = Arc::new(self);
        if let Some(path) = this.api {
            let action = this.clone();
            let api = Route::post(
                this.name,
                path,
                this.form.clone(),
                this.output,
                move |mut ctx| {
                    // The JSON route has already applied the form exactly once.
                    let values = action.form.validated_values(std::mem::take(&mut ctx.data));
                    let action = action.clone();
                    async move { action.invoke(ctx, values).await }
                },
            );
            this.submission_route(api)
                .bind(registry, std::convert::identity)?;
        }
        if let Some(path) = this.html {
            if this.page_title.is_some() {
                registry.detail_templates.extend(this.form.templates());
                let view = this.clone();
                let page = Route::page(&format!("page_{}", this.name), path, move |ctx| {
                    let view = view.clone();
                    async move {
                        let mut layout = view.layout(&ctx);
                        view.form
                            .layout_rows(&mut layout, &Default::default(), ctx.actor());
                        ctx.render("form.html", layout, 200)
                    }
                });
                let page = if this.guest { page.public() } else { page };
                page.bind(registry, std::convert::identity)?;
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
            this.submission_route(html)
                .bind(registry, std::convert::identity)?;
        }
        #[cfg(feature = "i18n")]
        {
            if this.page_title.is_some() {
                registry.translations.heading("form", this.name);
            }
            this.form
                .translation_keys(this.name, &mut registry.translations);
            let scope = Arc::new(crate::i18n::Scope {
                name: this.name,
                children: this.form.translation_rows(this.name),
            });
            for endpoint in &mut registry.endpoints[first..] {
                endpoint.translation_scope = Some(scope.clone());
            }
        }
        Ok(())
    }

    fn layout(&self, ctx: &Context) -> Value {
        let mut layout = ctx.base();
        layout["kind"] = "standalone".into();
        let heading = self.page_title;
        #[cfg(feature = "i18n")]
        let heading = heading.map(|label| {
            ctx.locale()
                .lookup(&format!("form.{}", self.name))
                .unwrap_or(label)
        });
        layout["heading"] = json!(heading);
        layout["action"] = ctx.path.clone().into();
        layout["fields"] = self.form.widgets(ctx.actor()).collect::<Vec<_>>().into();
        layout
    }

    async fn invoke(&self, mut ctx: Context, values: Values) -> Result<Response> {
        if self.guest {
            let input = self.form.submission_values(&values);
            let message = serde_json::to_vec(&(self.name, &ctx.params, input))?;
            ctx.guest_submission = Some(ctx.session()?.submission_key(&message)?);
        }
        (self.submit)(ctx, values).await
    }

    async fn run(self: Arc<Self>, mut ctx: Context) -> Result<Response> {
        let fields = std::mem::take(&mut ctx.data);
        let values = self.form.bind(&fields, true, ctx.actor());
        if self.page_title.is_none() {
            return self
                .invoke(ctx, values?)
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
            Ok(values) => self
                .invoke(ctx, values)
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
    /// Insert a guest form into an application storage model at most once.
    /// The required unique text column must hold a 64-character receipt.
    /// Keep this column private. The form's name, path arguments, current
    /// session and validated fields identify a retry across HTML and JSON.
    /// Missing and empty optional controls count alike. Array order matters.
    ///
    /// Returns true for a committed insert and false for an existing receipt.
    /// Complete business checks before calling. A retry after an uncertain
    /// commit is safe in the same session while the row is retained. This
    /// operation does not open access to mounted or audited resources.
    pub async fn insert_once<M: Model>(
        &self,
        receipt: Column<M, String>,
        values: Vec<Assignment<M>>,
    ) -> Result<bool> {
        let key = self.guest_submission.ok_or(Error::Forbidden)?;
        let field = receipt.field();
        if M::SCOPE.is_some()
            || field.kind != Kind::Text
            || field.nullable
            || field.max_len.is_some_and(|limit| limit < 64)
        {
            return Err(Error::Invalid(
                "expected an unscoped model and a required guest receipt column",
            ));
        }
        let mut tx = self.state.transaction().await?;
        self.auth()?
            .form_session_on(tx.connection_mut(), self.session()?)
            .await?;
        // The ORM verifies the declared unique key and resolves a concurrent
        // insert by that key alone. Other uniqueness failures stay errors.
        let (_, inserted) = tx
            .get_or_create([receipt.set(hex::encode(key))], values)
            .await?;
        tx.commit().await?;
        Ok(inserted)
    }

    /// True on the HTML submission of a standalone form.
    pub fn is_form(&self) -> bool {
        self.form
    }
}
