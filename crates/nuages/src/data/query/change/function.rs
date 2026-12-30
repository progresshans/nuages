//! Application-declared SQL functions. The macro fixes one identifier and
//! signature. Arguments retain their own kind, traversal and bind semantics.
use super::*;

#[doc(hidden)]
#[derive(Clone, Copy, PartialEq)]
pub struct SqlFunction {
    name: &'static str,
    backends: &'static [&'static str],
}

impl SqlFunction {
    // Only the macro needs to construct this. Validate at the type boundary
    // so direct use of its hidden helper cannot inject a SQL fragment.
    pub const fn checked(name: &'static str, backends: &'static [&'static str]) -> Option<Self> {
        let bytes = name.as_bytes();
        if bytes.is_empty() || bytes[0].is_ascii_digit() {
            return None;
        }
        let mut i = 0;
        while i < bytes.len() {
            if !bytes[i].is_ascii_alphanumeric() && bytes[i] != b'_' {
                return None;
            }
            i += 1;
        }
        let mut i = 0;
        while i < backends.len() {
            if !matches!(backends[i].as_bytes(), b"sqlite" | b"postgres" | b"mysql") {
                return None;
            }
            i += 1;
        }
        Some(Self { name, backends })
    }

    pub fn call<M: Model>(self) -> Arguments<M> {
        Arguments {
            call: Call {
                function: self,
                args: Vec::new(),
            },
            model: PhantomData,
        }
    }

    pub(in crate::data::query) fn identifier(self, dialect: Dialect) -> Result<&'static str> {
        if !self.backends.is_empty() && !self.backends.contains(&dialect.name()) {
            return Err(Error::Invalid(
                "database function unavailable on this backend",
            ));
        }
        // PostgreSQL truncates identifiers and could dispatch to another
        // function. MySQL limits stored routine names to 64 characters.
        match dialect {
            Dialect::Postgres if self.name.len() > 63 => {
                Err(Error::Invalid("PostgreSQL function name"))
            }
            Dialect::MySql if self.name.len() > 64 => Err(Error::Invalid("MySQL function name")),
            _ => Ok(self.name),
        }
    }
}

#[doc(hidden)]
pub struct Arguments<M> {
    call: Call,
    model: Marker<M>,
}

impl<M> Arguments<M> {
    pub fn argument<T: Store>(mut self, input: impl Into<ValueExpr<M, T>>) -> Self {
        self.call.args.push((input.into().node, T::KIND));
        self
    }

    pub fn finish<T: Store>(self) -> ValueExpr<M, T> {
        ValueExpr::new(Node::Function(Arc::new(self.call)))
    }
}

pub(in crate::data::query) struct Call {
    function: SqlFunction,
    args: Vec<(Node, Kind)>,
}

impl Call {
    pub(super) fn visit_local(
        &self,
        visit: &mut dyn FnMut(&'static Field) -> Result<()>,
    ) -> Result<()> {
        for (node, _) in &self.args {
            node.visit_local(visit)?;
        }
        Ok(())
    }

    pub(super) fn render(&self, sql: &mut Sql, dialect: Dialect, level: usize) -> Result<()> {
        sql.push(self.function.identifier(dialect)?).push("(");
        for (index, (node, kind)) in self.args.iter().enumerate() {
            if index != 0 {
                sql.push(", ");
            }
            node.render(sql, dialect, level, *kind)?;
        }
        sql.push(")");
        Ok(())
    }
}

/// Declare a trusted scalar function that already exists in the database.
/// This emits a typed expression builder. It does not install a UDF or run
/// Rust code for each row. Use Nuages' storage representation for parameters
/// and results, including integer units for decimals and dates. Use `Option`
/// wherever the database may return or accept NULL. A declared signature
/// and the database function's behavior must agree.
///
/// ```
/// use nuages::prelude::*;
/// nuages::db_function! {
///     pub CanonicalSku(String) -> String {
///         sql_name = "canonical_sku", backends = [postgres, mysql]
///     }
/// }
/// nuages::db_function! {
///     Substitute(text: String, needle: String, replacement: String) -> String {
///         sql_name = "replace"
///     }
/// }
/// fn canonical<M: Model>(code: Column<M, String>) -> ValueExpr<M, String> {
///     CanonicalSku::call(Substitute::call(code, "_", "-"))
/// }
/// ```
///
/// ```compile_fail
/// nuages::db_function! { Bad(String) -> String { sql_name = "trim(x) --" } }
/// ```
///
/// ```compile_fail
/// nuages::db_function! { Bad(String) -> String { sql_name = "trim", backends = [unknown] } }
/// ```
///
/// ```compile_fail
/// use nuages::prelude::*;
/// nuages::db_function! { Clean(String) -> String { sql_name = "trim" } }
/// fn missing_argument<M: Model>() {
///     Clean::call::<M>();
/// }
/// ```
///
/// ```compile_fail
/// use nuages::prelude::*;
/// nuages::db_function! { Clean(String) -> String { sql_name = "trim" } }
/// fn nullable<M: Model>(name: Column<M, Option<String>>) {
///     Clean::call(name);
/// }
/// ```
///
/// ```compile_fail
/// use nuages::prelude::*;
/// nuages::db_function! { Clean(String) -> String { sql_name = "trim" } }
/// fn wrong_kind<M: Model>(price: Column<M, i64>) {
///     Clean::call(price);
/// }
/// ```
#[macro_export]
macro_rules! db_function {
    (@definition { sql_name = $sql:literal $(, backends = [$($db:ident),+ $(,)?])? $(,)? }) => {{
        const FUNCTION: $crate::data::SqlFunction = match $crate::data::SqlFunction::checked(
            $sql, &[$($(stringify!($db)),+)?]
        ) {
            ::core::option::Option::Some(function) => function,
            ::core::option::Option::None => ::core::panic!("expected a single SQL function identifier and sqlite, postgres or mysql backends"),
        };
        FUNCTION
    }};
    ($(#[$meta:meta])* $vis:vis $name:ident($($arg:ident : $input:ty),* $(,)?) -> $output:ty { $($options:tt)* }) => {
        $(#[$meta])*
        $vis struct $name;
        impl $name {
            pub fn call<__NuagesModel: $crate::data::Model>(
                $($arg: impl ::core::convert::Into<$crate::data::ValueExpr<__NuagesModel, $input>>),*
            ) -> $crate::data::ValueExpr<__NuagesModel, $output> {
                $crate::db_function!(@definition { $($options)* })
                    .call::<__NuagesModel>()
                    $(.argument::<$input>($arg))*
                    .finish::<$output>()
            }
        }
    };
    ($(#[$meta:meta])* $vis:vis $name:ident($first:ty $(, $second:ty $(, $third:ty)?)? $(,)?) -> $output:ty { $($options:tt)* }) => {
        $crate::db_function! {
            $(#[$meta])*
            $vis $name(first: $first $(, second: $second $(, third: $third)?)?) -> $output { $($options)* }
        }
    };
}

/// Declare an existing SQL aggregate over one expression. Use `Option<T>`
/// for aggregates that can return NULL, including on empty input. Filtering
/// passes NULL for nonmatching rows, so the aggregate must ignore NULLs.
/// The database determines support for DISTINCT and window use.
///
/// ```
/// use nuages::prelude::*;
/// db_aggregate! {
///     Smallest(i64) -> Option<i64> { sql_name = "min" }
/// }
/// fn minimum<M: Model>(value: Column<M, i64>) -> nuages::data::ComputedMeasure<M, Option<i64>> {
///     Smallest::call(value).filter(value.gt(0))
/// }
/// ```
#[macro_export]
macro_rules! db_aggregate {
    ($(#[$meta:meta])* $vis:vis $name:ident($input:ty $(,)?) -> $output:ty { $($options:tt)* }) => {
        $(#[$meta])*
        $vis struct $name;
        impl $name {
            pub fn call<__NuagesModel: $crate::data::Model>(
                input: impl ::core::convert::Into<$crate::data::ValueExpr<__NuagesModel, $input>>,
            ) -> $crate::data::ComputedMeasure<__NuagesModel, $output> {
                $crate::db_function!(@definition { $($options)* })
                    .aggregate::<__NuagesModel, $input, $output>(input)
            }
        }
    };
}
