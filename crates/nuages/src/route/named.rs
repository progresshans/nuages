//! An application can share typed parameters between several named links.
//! The existing catalog remains responsible for matching, encoding and
//! checking query requirements on every reverse lookup.
use super::{Context, JsonBody, Method, Output, PathKind, Response, Result, Route, SchemaFn};
use crate::data::{Key, Model, UuidKey};
use std::marker::PhantomData;

#[doc(hidden)]
pub trait RouteKey {
    const UUID: bool;
}
impl<M: Model<Id = Key<M>>> RouteKey for Key<M> {
    const UUID: bool = false;
}
impl<M: Model<Id = UuidKey<M>>> RouteKey for UuidKey<M> {
    const UUID: bool = true;
}

/// Derive on a struct with one model key per named path component. The
/// exact set of names is checked when registering a [NamedRoute].
pub trait RouteParams: Sized + Send + 'static {
    #[doc(hidden)]
    const KEYS: &'static [(&'static str, bool)];
    #[doc(hidden)]
    fn from_path(ctx: &Context) -> Result<Self>;
    #[doc(hidden)]
    fn path_pairs(&self) -> Vec<(&'static str, String)>;
}

/// A typed reference to a named GET endpoint. Resolving a link neither
/// reads the referenced rows nor grants access to them.
///
/// ```
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name="library.Book", table="library_book")]
/// struct Book { id: UuidKey<Self> }
/// #[derive(RouteParams)]
/// struct BookPage { id: UuidKey<Book> }
/// const BOOK: NamedRoute<BookPage> = NamedRoute::new("library.book", "/books/{id}/");
/// let _route = BOOK.page(|ctx, book| async move {
///     ctx.template("book.html", BOOK.url(&ctx, &book)?)
/// });
/// ```
pub struct NamedRoute<P> {
    name: &'static str,
    pattern: &'static str,
    _keys: PhantomData<fn(P)>,
}

impl<P: RouteParams> NamedRoute<P> {
    pub const fn new(name: &'static str, pattern: &'static str) -> Self {
        Self {
            name,
            pattern,
            _keys: PhantomData,
        }
    }
    pub fn url(&self, ctx: &Context, params: &P) -> Result<String> {
        self.url_with(ctx, params, &[])
    }
    pub fn url_with(&self, ctx: &Context, params: &P, query: &[(&str, &str)]) -> Result<String> {
        let owned = params.path_pairs();
        let pairs: Vec<_> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
        ctx.url_for_query(self.name, &pairs, query)
    }

    fn bind<F, Fut>(&self, output: Output, handler: F) -> Route
    where
        F: Fn(Context, P) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        let mut route = Route::view(
            self.name,
            self.pattern,
            Method::GET,
            None,
            output,
            move |ctx| {
                let work = P::from_path(&ctx).map(|params| handler(ctx, params));
                async move { work?.await }
            },
        );
        route.contract.typed_keys = Some(P::KEYS.len());
        route.contract.path.extend(
            P::KEYS
                .iter()
                .map(|&(name, uuid)| (name, if uuid { PathKind::Uuid } else { PathKind::Key })),
        );
        route
    }

    /// HTML handler with already parsed keys.
    pub fn page<F, Fut>(&self, handler: F) -> Route
    where
        F: Fn(Context, P) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        self.bind(Output::Html, handler)
    }
    /// JSON handler with an explicit response schema.
    pub fn get<F, Fut>(&self, output: SchemaFn, handler: F) -> Route
    where
        F: Fn(Context, P) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        self.bind(Output::Json(JsonBody::declared(output)), handler)
    }
    /// JSON handler with an inferred response schema.
    #[cfg(feature = "dto")]
    pub fn get_typed<O, F, Fut>(&self, handler: F) -> Route
    where
        O: serde::Serialize + schemars::JsonSchema + 'static,
        F: Fn(Context, P) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<O>> + Send + 'static,
    {
        self.get(crate::dto::response::<O>, move |ctx, params| {
            let work = handler(ctx, params);
            async move { Response::json(200, work.await?) }
        })
    }
}
