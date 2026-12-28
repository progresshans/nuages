//! Adapt handler signatures to the existing JSON pipeline. Both the schema
//! check and the body conversion still run inside the normal guard boundary.
use super::{request, response};
use crate::{Context, Response, Result, Route};
use schemars::JsonSchema;
use serde::{Serialize, de::DeserializeOwned};

/// The application's decision for [Route::create_typed]. Only the enclosed
/// DTO goes on the wire. Nuages does not cache or retry the command.
#[derive(Debug)]
pub enum Creation<T> {
    /// A resource was created (201).
    Created(T),
    /// An earlier result is returned (200).
    Replayed(T),
}

/// Submission result for [Route::accept_typed]. Only the enclosed DTO
/// is serialized. The application records the request and any queued work.
#[derive(Debug)]
pub enum Acceptance<T> {
    /// Processing is still pending (202).
    Accepted(T),
    /// Return the prior receipt (200), irrespective of current progress.
    Replayed(T),
}

macro_rules! typed_write {
    ($name:ident, $method:ident, $doc:literal) => {
        #[doc = $doc]
        pub fn $name<I, O, F, Fut>(name: &str, path: &str, handler: F) -> Self
        where
            I: DeserializeOwned + JsonSchema + 'static,
            O: Serialize + JsonSchema + 'static,
            F: Fn(Context, I) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<O>> + Send + 'static,
        {
            Self::$method(name, path, request::<I>, response::<O>, move |mut ctx| {
                let work = ctx.input::<I>().map(|input| handler(ctx, input));
                async move { Response::json(200, work?.await?) }
            })
        }
    };
}

macro_rules! typed_submission {
    ($name:ident, $with:ident, $declare:ident, $result:ident, $first:ident, $status:literal, $doc:literal) => {
        #[doc = $doc]
        pub fn $name<I, O, F, Fut>(name: &str, path: &str, handler: F) -> Self
        where
            I: DeserializeOwned + JsonSchema + 'static,
            O: Serialize + JsonSchema + 'static,
            F: Fn(Context, I) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<$result<O>>> + Send + 'static,
        {
            Self::$with(name, path, request::<I>, handler)
        }

        #[doc = concat!("Like [Self::", stringify!($name), "], using a [crate::Form] or explicit schema as the sole input contract. The handler receives the deserialized cleaned input. No input JsonSchema implementation is needed.")]
        pub fn $with<I, O, F, Fut>(
            name: &str, path: &str, input: impl Into<crate::JsonInput>, handler: F,
        ) -> Self
        where
            I: DeserializeOwned + 'static,
            O: Serialize + JsonSchema + 'static,
            F: Fn(Context, I) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<$result<O>>> + Send + 'static,
        {
            Self::post(name, path, input, response::<O>, move |mut ctx| {
                let work = ctx.input::<I>().map(|input| handler(ctx, input));
                async move {
                    match work?.await? {
                        $result::$first(value) => Response::json($status, value),
                        $result::Replayed(value) => Response::json(200, value),
                    }
                }
            })
            .$declare()
        }
    };
}

impl Route {
    /// GET returning the serialized output DTO with status 200.
    pub fn get_typed<O, F, Fut>(name: &str, path: &str, handler: F) -> Self
    where
        O: Serialize + JsonSchema + 'static,
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<O>> + Send + 'static,
    {
        Self::get(name, path, response::<O>, move |ctx| {
            let work = handler(ctx);
            async move { Response::json(200, work.await?) }
        })
    }

    typed_write!(
        post_typed,
        post,
        "POST an input DTO and return the output DTO with 200. For 201 or replay use [Self::create_typed]."
    );
    typed_write!(
        patch_typed,
        patch,
        "PATCH a closed input DTO and return the output DTO with 200. See [Self::patch]."
    );
    typed_write!(
        put_replace_typed,
        put_replace,
        "PUT a complete, closed input DTO and return the output DTO with 200. See [Self::put_replace]."
    );

    typed_submission!(
        create_typed,
        create_with,
        created,
        Creation,
        Created,
        201,
        "POST an input DTO and return 201 for creation or 200 for replay. Both outcomes use the same output schema."
    );
    typed_submission!(
        accept_typed,
        accept_with,
        accepted,
        Acceptance,
        Accepted,
        202,
        "POST an input DTO and return 202 for pending work or 200 for replay. Both outcomes use the same output schema."
    );
}
