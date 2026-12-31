//! Derive the storage description, typed handles and selected inputs together.
mod annotations;
mod check;
mod choices;
mod composite;
mod generated;
mod links;
mod load;
mod media;
mod named;
mod ordering;
mod paths;
mod projection;
mod queryset;
mod route;
mod shorthand;

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{format_ident, quote, quote_spanned};
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    Data, DeriveInput, Error, Fields, Ident, Lit, LitInt, LitStr, Path, Result, Type,
    parse_macro_input, spanned::Spanned,
};

/// Bind named integer or UUID path parameters to a typed link and handler.
#[proc_macro_derive(RouteParams)]
pub fn derive_route_params(input: TokenStream) -> TokenStream {
    route::expand(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

#[proc_macro_derive(Model, attributes(model, column, schema, file, image))]
pub fn derive_model(input: TokenStream) -> TokenStream {
    expand(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Select a named result from a model, optionally including related rows.
#[proc_macro_derive(FromQuery, attributes(from_query))]
pub fn derive_from_query(input: TokenStream) -> TokenStream {
    named::expand(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Attach named, typed relationship measures to a single storage model.
/// Place `#[source]` on the parent model field and `#[count(children)]`,
/// `#[sum(children.amount)]` or `#[avg(children.amount)]` on each measure.
#[proc_macro_derive(Annotations, attributes(source, count, sum, avg, measure))]
pub fn derive_annotations(input: TokenStream) -> TokenStream {
    annotations::expand(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

// Run after cfg has selected the fields, just like an explicit FromQuery.
// Only the shorthand supplies the type parameter pinned to a model slot.
#[doc(hidden)]
#[proc_macro_derive(__NuagesProjection, attributes(from_query))]
pub fn derive_projection(input: TokenStream) -> TokenStream {
    named::expand_projection(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Declare a named result whose scalar types come from the source model.
///
/// Use `projection!(Card for Product { id, name as label, price });`.
/// Refer to the result as `Card`. An inferred final field can introduce a
/// defaulted type parameter fixed to the model column's exact Rust type.
/// Attributes such as `#[derive(serde::Serialize)]` may precede the name.
/// For an explicitly typed relation, use the same `#[from_query(...)]`
/// field attribute and `Option<View>` or `Vec<View>` as with `FromQuery`.
///
/// For an explicit list of readable local scalar fields, add
/// `#[projection(read)]` to use it with `Resource::read_as` and
/// `Admin::columns`. Add `#[projection(dto)]` with feature `dto` to
/// serialize a response using the model codecs and generate its schema.
/// Combine them as `#[projection(read, dto)]` on local scalar columns.
/// DTO-only results can also contain explicit nested views and collections.
#[proc_macro]
pub fn projection(input: TokenStream) -> TokenStream {
    parse_macro_input!(input as shorthand::Projection)
        .expand()
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Declare reusable query extensions and reads for a model.
///
/// Place `#[queryset(Product)]` on `impl ProductQueries { ... }`. The
/// identifier names a generated extension trait. Import that trait to
/// chain methods on existing queries, requests and resource reports.
/// The model also receives a static entry point for each method.
/// All methods share one visibility and take `self` by value. Return `Self`
/// for conditions or `Selected<Model, View>` for a named result.
/// Async methods returning `Result<T>` execute on storage queries. Mark a
/// shared reduction with `#[aggregate]` to use it on authorized reads too.
/// Choose a name distinct from built-in model and query
/// methods, such as `with_count` instead of `count`. A free function like
/// `fn count<Q: QueryScope<Product>>(source: Q) -> Q` can keep the original name.
/// See `nuages::data::QuerySet` for examples.
#[proc_macro_attribute]
pub fn queryset(model: TokenStream, input: TokenStream) -> TokenStream {
    queryset::expand(
        parse_macro_input!(model as Path),
        parse_macro_input!(input as syn::ItemImpl),
    )
    .unwrap_or_else(Error::into_compile_error)
    .into()
}

/// Use a scalar newtype or a unit enum as a model field. Text wrappers
/// accept `#[model_field(email)]`, `#[model_field(slug)]`, or `#[model_field(url)]`. Enum variants
/// can declare a stable wire `value` and a display `label`.
#[proc_macro_derive(ModelField, attributes(model_field))]
pub fn derive_field(input: TokenStream) -> TokenStream {
    field_value(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn field_value(input: DeriveInput) -> Result<Tokens> {
    if let Data::Enum(data) = &input.data {
        return choices::expand(&input, data);
    }
    const SHAPE: &str =
        "ModelField requires a concrete single-field tuple struct, such as struct Sku(String);";
    let name = &input.ident;
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(name, SHAPE));
    };
    let Fields::Unnamed(fields) = &data.fields else {
        return Err(Error::new_spanned(name, SHAPE));
    };
    if fields.unnamed.len() != 1 || !input.generics.params.is_empty() {
        return Err(Error::new_spanned(name, SHAPE));
    }
    let inner = &fields.unnamed[0].ty;
    let rt = runtime(None)?;
    let stored = quote!(<#inner as #rt::Store>);
    let mut seen = BTreeSet::new();
    let mut normalize = quote!(None);
    let mut validate = quote!(None);
    let mut format = None;
    let mut raw_max_len = None;
    let mut canonical_input = None;
    let mut trim = false;
    for attr in input
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("model_field"))
    {
        attr.parse_nested_meta(|meta| {
            match option_name(&meta, &mut seen)?.as_str() {
                "trim" => trim = true,
                "email" | "slug" | "url" => {
                    if format.is_some() {
                        return Err(meta.error("choose one format: email, slug or url"));
                    }
                    format = Some(if meta.path.is_ident("email") {
                        quote!(.with_format(#rt::TextFormat::Email))
                    } else if meta.path.is_ident("slug") {
                        quote!(.with_format(#rt::TextFormat::Slug))
                    } else {
                        quote!(.with_format(#rt::TextFormat::Url))
                    });
                }
                "normalize" => {
                    let path: Path = meta.value()?.parse()?;
                    normalize = quote!(Some(#path));
                }
                "validate" => {
                    let path: Path = meta.value()?.parse()?;
                    validate = quote!(Some(#path));
                }
                "raw_max_len" => {
                    let n: usize = meta.value()?.parse::<LitInt>()?.base10_parse()?;
                    if n == 0 {
                        return Err(meta.error("raw_max_len must be positive"));
                    }
                    raw_max_len = Some(n);
                }
                "canonical_input_max_len" => {
                    canonical_input =
                        Some(meta.value()?.parse::<LitInt>()?.base10_parse::<usize>()?);
                }
                _ => return Err(meta.error(
                    "expected email, slug, url, trim, normalize, validate, raw_max_len or canonical_input_max_len",
                )),
            }
            Ok(())
        })?;
    }
    let conversion = if seen.is_empty() {
        quote! {
            const TEXT_RULE: Option<#rt::TextRule> = #stored::TEXT_RULE;
            fn read(row: &#rt::Row, column: &str) -> #rt::Result<Self> {
                #stored::read(row, column).map(Self)
            }
            fn scalar(self) -> #rt::Scalar { #stored::scalar(self.0) }
        }
    } else {
        let allow_canonical = match canonical_input {
            Some(limit) if seen.contains("normalize") && raw_max_len.is_some_and(|n| n < limit) => {
                quote!(.with_canonical_input(#limit))
            }
            Some(_) => {
                return Err(Error::new_spanned(
                    name,
                    "canonical_input_max_len requires normalize and a smaller raw_max_len",
                ));
            }
            None => quote!(),
        };
        let raw = raw_max_len.map_or_else(|| quote!(None), |n| quote!(Some(#n)));
        let rule =
            quote!(#rt::TextRule::new(#raw, #trim, #normalize, #validate)#allow_canonical #format);
        // Using String directly also accepts aliases, and prevents adding
        // an unrelated text codec to a non-text or already wrapped value.
        quote_spanned! {inner.span()=>
            const TEXT_RULE: Option<#rt::TextRule> = Some(#rule);
            fn read(row: &#rt::Row, column: &str) -> #rt::Result<Self> {
                #rule.read(row, column).map(Self)
            }
            fn scalar(self) -> #rt::Scalar { #rule.scalar(self.0) }
        }
    };
    Ok(quote! {
        const _: () = {
            assert!(!#stored::NULLABLE, "put Option around the ModelField, not inside it");
            assert!(!#stored::KIND.is_key() && !#stored::KIND.is_ref()
                && !matches!(#stored::KIND, #rt::Kind::Revision),
                "keys, references and revisions must keep their model identity");
        };
        impl #rt::ModelField for #name {
            type Storage = #inner;
        }
        impl #rt::paths::OptionalValue for #name {
            type Optional = ::core::option::Option<Self>;
        }
        impl #rt::Store for #name {
            const KIND: #rt::Kind = #stored::KIND;
            const INTEGER_RANGE: Option<(i64,i64)> = #stored::INTEGER_RANGE;
            #conversion
            fn json(&self) -> #rt::Json { #stored::json(&self.0) }
        }
    })
}

/// Define a named, read-only projection from the model's selected fields.
/// Example: `schema!(ArticleView for Article, fields(id, title), read_only);`
#[proc_macro]
pub fn schema(input: TokenStream) -> TokenStream {
    let projection = parse_macro_input!(input as projection::Projection);
    projection
        .expand()
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn runtime(path: Option<Path>) -> Result<Tokens> {
    let root = framework(path)?;
    Ok(quote!(#root::data))
}

fn framework(path: Option<Path>) -> Result<Tokens> {
    if let Some(path) = path {
        return Ok(quote!(#path));
    }
    match crate_name("nuages").map_err(|e| Error::new(Span::call_site(), e))? {
        FoundCrate::Name(name) => {
            let dep = format_ident!("{}", name);
            Ok(quote!(::#dep))
        }
        // Cargo identifies the package, not the target. A doctest or
        // example has its own crate root. The runtime also aliases itself
        // as nuages, so one absolute path works in all of these targets.
        FoundCrate::Itself => Ok(quote!(::nuages)),
    }
}

#[derive(Default)]
struct Selection {
    read_only: bool,
    write_only: bool,
    create_only: bool,
    update_only: bool,
    related: Vec<Ident>,
}

fn option_name(
    meta: &syn::meta::ParseNestedMeta<'_>,
    seen: &mut BTreeSet<String>,
) -> Result<String> {
    let name = meta
        .path
        .get_ident()
        .ok_or_else(|| meta.error("expected a field or option name"))?
        .to_string();
    if !seen.insert(name.clone()) {
        return Err(meta.error(format!("duplicate `{name}`")));
    }
    Ok(name)
}

fn unknown_field(kind: &str, key: &str, model: &syn::FieldsNamed) -> String {
    let declared = model
        .named
        .iter()
        .filter_map(|field| field.ident.as_ref())
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let message = field_hint(kind, key, model);
    format!("{message} This model declares {declared}")
}

// This runs only while reporting an error. Preserve the spelling the user
// wrote and never pick between multiple plausible model fields.
fn field_hint(kind: &str, key: &str, model: &syn::FieldsNamed) -> String {
    let mut message = format!("unknown {kind} field `{key}`.");
    let mut candidates = model.named.iter().filter_map(|field| {
        let name = field.ident.as_ref()?.to_string();
        if !similar(key, &name) {
            return None;
        }
        if kind == "schema" && Column::parse(field).ok()?.private {
            return None;
        }
        Some(name)
    });
    if let (Some(name), None) = (candidates.next(), candidates.next()) {
        message.push_str(&format!(" Did you mean `{name}`?"));
    }
    message
}

// Handles are ASCII. Allow a case mismatch, one insertion, deletion,
// substitution or adjacent transposition without allocating an edit matrix.
fn similar(key: &str, name: &str) -> bool {
    if !key.is_ascii() || !name.is_ascii() {
        return false;
    }
    if key.eq_ignore_ascii_case(name) {
        return true;
    }
    let common = key
        .bytes()
        .zip(name.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    match (&key.as_bytes()[common..], &name.as_bytes()[common..]) {
        ([_, rest @ ..], other) | (other, [_, rest @ ..]) if rest == other => true,
        ([_, a @ ..], [_, b @ ..]) if a == b => true,
        ([a, b, left @ ..], [c, d, right @ ..]) => a == d && b == c && left == right,
        _ => false,
    }
}

type Selections = BTreeMap<String, (Span, Selection)>;

fn selections(attr: &syn::Attribute, model: &syn::FieldsNamed) -> Result<(Selections, bool)> {
    let mut fields = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut read_all = false;
    let mut exclude = BTreeSet::new();
    let mut options = BTreeSet::new();
    attr.parse_nested_meta(|meta| {
        match option_name(&meta, &mut options)?.as_str() {
            "read_all" => {
                read_all = true;
                return Ok(());
            }
            "exclude" => {
                return meta.parse_nested_meta(|excluded| {
                    let name = option_name(&excluded, &mut exclude)?;
                    if name == "id" {
                        return Err(excluded.error(
                            "read_all requires a public `id`. Remove it from exclude(...)",
                        ));
                    }
                    if !model
                        .named
                        .iter()
                        .any(|f| f.ident.as_ref() == excluded.path.get_ident())
                    {
                        return Err(excluded.error(unknown_field("excluded", &name, model)));
                    }
                    Ok(())
                });
            }
            "fields" => {}
            _ => {
                return Err(
                    meta.error("expected fields(...) or read_all with optional exclude(...)")
                );
            }
        }
        meta.parse_nested_meta(|field| {
            let name = option_name(&field, &mut seen)?;
            let mut s = Selection::default();
            if field.input.peek(syn::token::Paren) {
                let mut options = BTreeSet::new();
                field.parse_nested_meta(|opt| {
                    match option_name(&opt, &mut options)?.as_str() {
                        "read_only" => s.read_only = true,
                        "write_only" => s.write_only = true,
                        "create_only" => s.create_only = true,
                        "update_only" => s.update_only = true,
                        "fields" => {
                            let mut related = BTreeSet::new();
                            opt.parse_nested_meta(|child| {
                                option_name(&child, &mut related)?;
                                s.related.push(child.path.require_ident()?.clone());
                                Ok(())
                            })?;
                        }
                        other => return Err(opt.error(format!(
                            "unsupported schema option `{other}`. Use `read_only`, `write_only`, `create_only`, `update_only` or `fields(...)`"
                        ))),
                    }
                    Ok(())
                })?;
            }
            if (s.read_only && (s.write_only || s.create_only || s.update_only))
                || (s.create_only && s.update_only)
            {
                return Err(field.error("conflicting schema access flags"));
            }
            fields.insert(name, (field.path.span(), s));
            Ok(())
        })
    })?;
    if read_all == options.contains("fields") || (!read_all && options.contains("exclude")) {
        return Err(Error::new_spanned(
            attr,
            "use either fields(...) or read_all with optional exclude(...)",
        ));
    }
    if read_all {
        for f in &model.named {
            let ident = f.ident.as_ref().expect("named field");
            let column = Column::parse(f)?;
            if ident == "id" && column.private {
                return Err(Error::new_spanned(
                    ident,
                    "a read_all model needs a public id",
                ));
            }
            if column.private
                || column.on_delete.is_some()
                || column.from_actor
                || exclude.contains(&ident.to_string())
            {
                continue;
            }
            fields.insert(
                ident.to_string(),
                (
                    ident.span(),
                    Selection {
                        read_only: true,
                        ..Selection::default()
                    },
                ),
            );
        }
    }
    if fields.is_empty() {
        return Err(Error::new_spanned(
            attr,
            "schema must select at least one field",
        ));
    }
    Ok((fields, read_all))
}

#[derive(Default)]
struct Column {
    label: Option<LitStr>,
    max_len: Option<usize>,
    min: Option<i64>,
    max: Option<i64>,
    index: bool,
    db_column: Option<LitStr>,
    db_comment: Option<LitStr>,
    db_tablespace: Option<LitStr>,
    blank: Option<bool>,
    editable: Option<bool>,
    help: Option<LitStr>,
    messages: Vec<(String, LitStr)>,
    validate: Option<Path>,
    periods: Vec<(Ident, Ident)>,
    unique: bool,
    multiline: bool,
    native: bool,
    from_actor: bool,
    timestamp: Option<Ident>,
    generated: Option<syn::Expr>,
    default: Option<Lit>,
    factory: Option<Path>,
    db_now: bool,
    on_delete: Option<Ident>,
    private: bool,
}
impl Column {
    fn parse(field: &syn::Field) -> Result<Self> {
        let mut seen = BTreeSet::new();
        let mut col = Self::default();
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("column")) {
            attr.parse_nested_meta(|meta| {
                match option_name(&meta, &mut seen)?.as_str() {
                    "blank" => col.blank = Some(if meta.input.peek(syn::Token![=]) {
                        meta.value()?.parse::<syn::LitBool>()?.value
                    } else { true }),
                    "editable" => col.editable = Some(meta.value()?.parse::<syn::LitBool>()?.value),
                    "help" => col.help = Some(meta.value()?.parse()?),
                    "validate" => col.validate = Some(meta.value()?.parse()?),
                    "error_messages" => {
                        let mut codes = BTreeSet::new();
                        meta.parse_nested_meta(|err| {
                            let key = option_name(&err, &mut codes)?;
                            let message = err.value()?.parse::<LitStr>()?;
                            if message.value().trim().is_empty() { return Err(err.error("empty error message")); }
                            col.messages.push((key,message));
                            Ok(())
                        })?;
                    }
                    "label" => col.label = Some(meta.value()?.parse()?),
                    "max_len" => {
                        let len = meta.value()?.parse::<LitInt>()?;
                        let n = len.base10_parse()?;
                        if n == 0 {
                            return Err(Error::new_spanned(len, "max_len must be positive"));
                        }
                        col.max_len = Some(n);
                    }
                    "min" => col.min = Some(meta.value()?.parse::<LitInt>()?.base10_parse()?),
                    "max" => col.max = Some(meta.value()?.parse::<LitInt>()?.base10_parse()?),
                    "index" => col.index = true,
                    "db_column" => col.db_column = Some(meta.value()?.parse()?),
                    "unique_for_date"|"unique_for_month"|"unique_for_year" => {
                        col.periods.push((meta.path.require_ident()?.clone(),meta.value()?.parse()?));
                    }
                    "db_comment" => {
                        let text = meta.value()?.parse::<LitStr>()?;
                        if text.value().trim().is_empty() || text.value().contains('\0') {
                            return Err(Error::new_spanned(text, "db_comment requires nonempty text without NUL"));
                        }
                        col.db_comment=Some(text);
                    }
                    "db_tablespace" => {
                        let name=meta.value()?.parse::<LitStr>()?;
                        let raw=name.value();
                        if raw.is_empty() || raw.len()>63 || raw.as_bytes()[0].is_ascii_digit() ||
                            !raw.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'_') {
                            return Err(Error::new_spanned(name,"db_tablespace requires one PostgreSQL identifier of up to 63 ASCII bytes"));
                        }
                        col.db_tablespace=Some(name);
                    }
                    "unique" => col.unique = true,
                    "multiline" => col.multiline = true,
                    "native" => col.native = true,
                    "from_actor" => col.from_actor = true,
                    "auto_now" | "auto_now_add" => {
                        if col.timestamp.is_some() {
                            return Err(meta.error("choose auto_now or auto_now_add"));
                        }
                        col.timestamp = Some(meta.path.require_ident()?.clone());
                    }
                    "private" => col.private = true,
                    "default_fn" => col.factory=Some(meta.value()?.parse()?),
                    "db_default" => {
                        let call:syn::ExprCall=meta.value()?.parse()?;
                        if !matches!(&*call.func, syn::Expr::Path(path) if path.path.is_ident("now")) || !call.args.is_empty() {
                            return Err(meta.error("expected now() for a database timestamp"));
                        }
                        col.db_now=true;
                    }
                    "generated" => col.generated = Some(meta.value()?.parse()?),
                    "default" => col.default = Some(meta.value()?.parse()?),
                    "on_delete" => {
                        let action = meta.value()?.parse::<Ident>()?;
                        if !matches!(
                            action.to_string().as_str(),
                            "Restrict" | "Cascade" | "SetNull"
                        ) {
                            return Err(Error::new_spanned(
                                action,
                                "expected Restrict, Cascade or SetNull",
                            ));
                        }
                        col.on_delete = Some(action);
                    }
                    other => return Err(meta.error(format!(
                        "unsupported column option `{other}`. Use a field attribute such as `max_len`, `default` or `on_delete`. Multi-field constraints belong to #[model(...)]"
                    ))),
                }
                Ok(())
            })?;
        }
        Ok(col)
    }
}

fn expand(input: DeriveInput) -> Result<Tokens> {
    expand_model(input, None)
}

fn expand_model(input: DeriveInput, link: Option<&links::Columns<'_>>) -> Result<Tokens> {
    let model = &input.ident;
    let vis = &input.vis;
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            input.generics,
            "Model requires a concrete type",
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(model, "Model requires a struct"));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(model, "Model requires named fields"));
    };
    let (storage, media) = media::split(fields)?;
    let fields = storage.as_ref();
    let (mut name, mut table, mut path, mut schema) = (None, None, None, None);
    let mut audit = false;
    let mut read_all = false;
    let mut scope: Option<Ident> = None;
    let mut primary = Vec::new();
    let mut unique = Vec::new();
    let mut indexes = Vec::new();
    let mut ordering = Vec::new();
    let mut conditional = Vec::new();
    let mut rules = Vec::new();
    let mut paths = paths::Paths::default();
    let has_field = |key: &Ident| fields.named.iter().any(|f| f.ident.as_ref() == Some(key));
    let mut seen = BTreeSet::new();
    for attr in &input.attrs {
        if attr.path().is_ident("model") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("has_many") || meta.path.is_ident("has_one") || meta.path.is_ident("many_to_many") {
                    return paths.parse(meta);
                }
                if meta.path.is_ident("check") {
                    let content;
                    syn::parenthesized!(content in meta.input);
                    if content.is_empty() {
                        return Err(meta.error("check(...) requires an expression"));
                    }
                    rules.push(content.parse::<syn::Expr>()?);
                    if !content.is_empty() {
                        return Err(content.error("expected one CHECK expression"));
                    }
                    return Ok(());
                }
                if meta.path.is_ident("unique_if") {
                    let content;
                    syn::parenthesized!(content in meta.input);
                    let mut terms = content.parse_terminated(|input| input.parse::<syn::Expr>(), syn::Token![,])?;
                    let predicate = terms.pop().ok_or_else(|| meta.error("unique_if requires key fields and one predicate"))?.into_value();
                    if terms.is_empty() {
                        return Err(meta.error("unique_if requires at least one key field before the predicate"));
                    }
                    let mut keys = Vec::new();
                    for term in terms {
                        let syn::Expr::Path(path) = term else {
                            return Err(Error::new_spanned(term, "unique_if requires plain key fields before the predicate"));
                        };
                        let field = path.path.require_ident()?;
                        if path.qself.is_some() || !has_field(field) {
                            return Err(Error::new_spanned(field, unknown_field("unique_if", &field.to_string(), fields)));
                        }
                        let key = field.to_string();
                        if keys.contains(&key) {
                            return Err(Error::new_spanned(field, "repeated unique_if key field"));
                        }
                        keys.push(key);
                    }
                    conditional.push((keys, predicate));
                    return Ok(());
                }
                if meta.path.is_ident("unique") || meta.path.is_ident("index") || meta.path.is_ident("primary_key") {
                    let mut keys = Vec::new();
                    let mut included = BTreeSet::new();
                    meta.parse_nested_meta(|part| {
                        let key = part.path.require_ident()?;
                        if !has_field(key) {
                            return Err(part.error(unknown_field("model", &key.to_string(), fields)));
                        }
                        keys.push(option_name(&part, &mut included)?);
                        Ok(())
                    })?;
                    if keys.is_empty() {
                        return Err(meta.error("select at least one model field"));
                    }
                    if meta.path.is_ident("primary_key") {
                        if keys.len() < 2 || !primary.is_empty() {
                            return Err(meta.error("declare a single composite primary_key with at least two fields"));
                        }
                        primary = keys;
                        return Ok(());
                    }
                    let out = if meta.path.is_ident("unique") {
                        &mut unique
                    } else {
                        &mut indexes
                    };
                    if out.contains(&keys) {
                        return Err(meta.error("duplicate key definition"));
                    }
                    out.push(keys);
                    return Ok(());
                }
                match option_name(&meta, &mut seen)?.as_str() {
                    "name" => name = Some(meta.value()?.parse::<LitStr>()?),
                    "table" => table = Some(meta.value()?.parse::<LitStr>()?),
                    "ordering" => ordering = ordering::parse(meta.value()?, fields)?,
                    "crate" => path = Some(meta.value()?.parse::<LitStr>()?.parse()?),
                    "scope" => {
                        let field: Ident = meta.value()?.parse()?;
                        if !has_field(&field) {
                            return Err(Error::new(field.span(), unknown_field("scope", &field.to_string(), fields)));
                        }
                        scope = Some(field);
                    }
                    "audit" => {
                        let value = meta.value()?.parse::<Ident>()?;
                        if value != "Required" {
                            return Err(Error::new_spanned(value, "expected audit = Required"));
                        }
                        audit = true;
                    }
                    other => return Err(meta.error(format!(
                        "unsupported model option `{other}`. Choose from `name`, `table`, `crate`, `scope`, `audit`, `ordering`, `index(...)`, `unique(...)`, `unique_if(...)`, `check(...)`, `has_one(...)`, `has_many(...)` and `many_to_many(...)`"
                    ))),
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("schema") {
            if schema.is_some() {
                return Err(Error::new_spanned(attr, "duplicate schema"));
            }
            let (selected, all) = selections(attr, fields)?;
            schema = Some(selected);
            read_all = all;
        }
    }

    let name = name.ok_or_else(|| {
        Error::new_spanned(
            model,
            "missing #[model(name = \"app.Model\", table = \"...\")]",
        )
    })?;
    let table = table.ok_or_else(|| Error::new_spanned(model, "missing model table"))?;
    if !table
        .value()
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || table.value().is_empty()
    {
        return Err(Error::new_spanned(
            table,
            "expected a nonempty ASCII table identifier",
        ));
    }
    let rt = match link {
        Some(link) => link.rt.clone(),
        None => runtime(path)?,
    };
    let composite = !primary.is_empty();
    if composite
        && (media.present()
            || scope.is_some()
            || audit
            || schema.is_some()
            || !paths.collections.is_empty()
            || !ordering.is_empty()
            || !conditional.is_empty())
    {
        return Err(Error::new_spanned(
            model,
            "a composite storage model cannot use media, scope, audit, schema, inverse relationships, ordering or conditional keys",
        ));
    }
    let record = if composite {
        quote!(#rt::CompositeModel)
    } else {
        quote!(#rt::Model)
    };
    let mut descriptors = Vec::new();
    let mut editor_fields = Vec::new();
    let mut account_refs = Vec::new();
    let mut handles = Vec::new();
    let mut handle_fields = Vec::new();
    let mut handle_values = Vec::new();
    let mut readable_types = Vec::new();
    let mut columns = Vec::new();
    let mut read = Vec::new();
    let mut readers = Vec::new();
    let mut text_rules = Vec::new();
    let mut periods = Vec::new();
    let mut validators = Vec::new();
    let mut factories = Vec::new();
    let mut values = Vec::new();
    let mut revisions = Vec::new();
    let mut checks = Vec::new();
    let model_checks = check::expand(&rules, model, fields, &rt, &record, &mut checks)?;
    let partial_keys = check::unique_if(&conditional, model, fields, &rt, &record, &mut checks)?;
    let mut create_fields = Vec::new();
    let mut patch_fields = Vec::new();
    let mut create_assign = Vec::new();
    let mut patch_assign = Vec::new();
    let mut constants = BTreeSet::new();
    // Checks and generated input types live outside the model impl. Resolve
    // Self there to its declaring type, including Key<Self> and Ref<Self>.
    struct ModelType<'a>(&'a Ident);
    impl syn::visit_mut::VisitMut for ModelType<'_> {
        fn visit_path_mut(&mut self, path: &mut syn::Path) {
            if let Some(first) = path.segments.first_mut()
                && first.ident == "Self"
            {
                first.ident = self.0.clone();
            }
            syn::visit_mut::visit_path_mut(self, path)
        }
    }
    let mut owner = Tokens::new();
    let mut id_type = None;
    for (index, field) in fields.named.iter().enumerate() {
        let ident = field.ident.as_ref().expect("named field");
        let mut concrete = field.ty.clone();
        syn::visit_mut::VisitMut::visit_type_mut(&mut ModelType(model), &mut concrete);
        let ty = &concrete;
        let key = ident.to_string();
        if !key.is_ascii() || key.starts_with("r#") {
            return Err(Error::new_spanned(
                ident,
                "use a plain ASCII field identifier",
            ));
        }
        let handle = format_ident!("{}", key.to_ascii_uppercase(), span = ident.span());
        if !constants.insert(handle.to_string()) {
            return Err(Error::new_spanned(ident, "duplicate column handle"));
        }
        // An existing complete unique key (optionally scoped) already
        // enforces the inverse cardinality. Preserve its storage identity.
        let keyed = unique.iter().any(|group| {
            group.contains(&key)
                && group
                    .iter()
                    .all(|member| member == &key || scope.as_ref().is_some_and(|s| s == member))
        });
        let Column {
            label,
            max_len,
            min,
            max,
            index: indexed,
            db_column,
            db_comment,
            db_tablespace,
            blank,
            editable,
            help,
            messages,
            validate,
            periods: period_rules,
            unique,
            multiline,
            native,
            from_actor,
            timestamp,
            generated,
            default,
            factory,
            db_now,
            on_delete,
            private,
        } = Column::parse(field)?;
        if generated.is_some() && !period_rules.is_empty() {
            return Err(Error::new_spanned(
                ident,
                "calendar uniqueness requires a writable value, not a generated field",
            ));
        }
        for (rule, other) in period_rules {
            if composite {
                return Err(Error::new_spanned(
                    rule,
                    "calendar uniqueness needs a scalar model identity; use a database unique key for composite storage",
                ));
            }
            let Some(date_index) = fields
                .named
                .iter()
                .position(|f| f.ident.as_ref() == Some(&other))
            else {
                return Err(Error::new_spanned(
                    &other,
                    unknown_field("calendar constraint", &other.to_string(), fields),
                ));
            };
            if date_index == index {
                return Err(Error::new_spanned(
                    &other,
                    "the calendar source must be a separate field",
                ));
            }
            let part = match rule.to_string().as_str() {
                "unique_for_date" => quote!(#rt::CalendarPart::Date),
                "unique_for_month" => quote!(#rt::CalendarPart::Month),
                _ => quote!(#rt::CalendarPart::Year),
            };
            let date_name = other.to_string();
            checks.push(quote_spanned!{rule.span()=>const _:()={
                assert!(matches!(<#model as #rt::Model>::FIELDS[#date_index].kind,#rt::Kind::Date|#rt::Kind::UtcDateTime),"unique_for requires a date or UTC instant");
                assert!(matches!(<#model as #rt::Model>::FIELDS[#index].kind,#rt::Kind::Integer|#rt::Kind::Text),"unique_for requires a text or integer value");
            };});
            periods.push(quote!(#rt::PeriodRule{field:#key,calendar:#date_name,part:#part}));
        }
        let selected = schema.as_mut().and_then(|s| s.remove(&key)).map(|(_, s)| s);
        if private && selected.is_some() {
            return Err(Error::new_spanned(
                ident,
                "private field cannot appear in a schema",
            ));
        }
        let exposed = selected.is_some();
        let Selection {
            read_only,
            write_only,
            create_only,
            update_only,
            related,
        } = selected.unwrap_or_default();
        let related: Vec<_> = related.iter().map(Ident::to_string).collect();
        let label = label.unwrap_or_else(|| LitStr::new(&key, ident.span()));
        let is_id = !composite && ident == "id";
        if composite && (from_actor || timestamp.is_some()) {
            return Err(Error::new_spanned(
                ident,
                "a composite storage model uses explicit values for actor and timestamps",
            ));
        }
        if primary.contains(&key)
            && (default.is_some() || factory.is_some() || db_now || generated.is_some())
        {
            return Err(Error::new_spanned(
                ident,
                "supply every primary key field on create",
            ));
        }
        if is_id {
            id_type = Some(ty.clone());
        }
        let is_revision = matches!(ty,Type::Path(p) if p.path.segments.last().is_some_and(|s|s.ident=="Revision"));
        let is_scope = scope.as_ref() == Some(ident);
        let account_ref = from_actor || !related.is_empty();
        if account_ref {
            // Let Rust resolve aliases, including an optional Ref<T>.
            account_refs.push(quote!(#key => Some(::core::any::TypeId::of::<<#ty as #rt::AccountColumn>::Canonical>())));
        }
        let server = is_id || is_revision || is_scope || account_ref;
        if generated.is_some()
            && (server
                || factory.is_some()
                || db_now
                || timestamp.is_some()
                || default.is_some()
                || editable == Some(true)
                || validate.is_some())
        {
            return Err(Error::new_spanned(
                ident,
                "generated columns are read-only and cannot have defaults, automatic timestamps or input validators",
            ));
        }
        if (server || timestamp.is_some() || generated.is_some())
            && (write_only || create_only || update_only)
        {
            return Err(Error::new_spanned(
                ident,
                "server-managed fields cannot be writable",
            ));
        }
        if editable == Some(false) && (write_only || create_only || update_only) {
            return Err(Error::new_spanned(
                ident,
                "non-editable fields cannot declare a write direction",
            ));
        }
        let writable = editable != Some(false)
            && !read_all
            && !server
            && timestamp.is_none()
            && generated.is_none()
            && !private
            && (schema.is_none() || exposed)
            && !read_only;
        let create = writable && !update_only;
        let update = writable && !create_only;
        if create {
            create_fields.push(quote!(pub #ident: #ty));
            create_assign.push(quote!(#model::#handle.set(self.#ident)));
        }
        if update {
            patch_fields.push(quote!(pub #ident: #rt::Change<#ty>));
            patch_assign.push(quote! {
                if let #rt::Change::Set(value) = self.#ident {
                    changes.push(#model::#handle.set(value));
                }
            });
        }

        let store = quote!(<#ty as #rt::Store>);
        if !indexed && let Some(space) = &db_tablespace {
            return Err(Error::new_spanned(
                space,
                "db_tablespace requires index on this field",
            ));
        }
        let db_comment = db_comment.map_or(quote!(None), |text| quote!(Some(#text)));
        let db_tablespace = db_tablespace.map_or(quote!(None), |name| quote!(Some(#name)));
        if indexed {
            let single = vec![key.clone()];
            if indexes.contains(&single) {
                return Err(Error::new_spanned(ident, "duplicate key definition"));
            }
            indexes.push(single);
        }
        let column = if let Some(name) = db_column {
            if is_id && name.value() != "id" {
                return Err(Error::new_spanned(name, "the primary column is named id"));
            }
            quote!(#name)
        } else {
            quote! {
                if #store::KIND.is_ref() { concat!(#key,"_id") } else { #key }
            }
        };
        let text_options = multiline || max_len.is_some() || blank.is_some();
        let blank = blank.map_or(quote!(None), |b| quote!(Some(#b)));
        let help = help.map_or(quote!(None), |v| quote!(Some(#v)));
        let messages = messages
            .iter()
            .map(|(code, message)| quote!((#code,#message)));
        if let Some(validate) = &validate {
            if server || timestamp.is_some() {
                return Err(Error::new_spanned(
                    ident,
                    "validation requires a scalar user field",
                ));
            }
            validators.push(quote! {
                #key => Some(|value| {
                    let typed = <#ty as #rt::ValidatedValue>::from_scalar(value)?;
                    #validate(&typed)
                })
            });
        }
        let has_factory = factory.is_some();
        if (db_now || has_factory)
            && (server || timestamp.is_some() || default.is_some() || (db_now && has_factory))
        {
            return Err(Error::new_spanned(
                ident,
                "choose a single source of the inserted value",
            ));
        }
        if let Some(factory) = factory {
            factories.push(quote! { #key => Some(#rt::__insert_value::<#ty,_>(#factory())) });
            checks.push(quote_spanned!{ident.span()=> const _:()=assert!(!#store::KIND.is_ref() && !matches!(#store::KIND,#rt::Kind::Revision),"default_fn requires a scalar");});
        }
        if db_now {
            if validate.is_some() {
                return Err(Error::new_spanned(
                    ident,
                    "database time cannot use a Rust validator",
                ));
            }
            checks.push(quote_spanned!{ident.span()=> const _:()=assert!(matches!(#store::KIND,#rt::Kind::UtcDateTime),"db_default = now() requires UtcDateTime");});
        }
        let generated = generated::expand(&rt, fields, ident, generated.as_ref())?;
        let timestamp = if let Some(attr) = timestamp {
            if default.is_some() {
                return Err(Error::new_spanned(
                    attr,
                    "an automatic timestamp supplies its own value",
                ));
            }
            checks.push(quote_spanned! {attr.span()=>
                const _: () = assert!(matches!(#store::KIND, #rt::Kind::UtcDateTime)
                    && !#store::NULLABLE, "an automatic timestamp needs a non-null UtcDateTime");
            });
            if attr == "auto_now_add" {
                quote!(Some(#rt::AutoTimestamp::Created))
            } else {
                quote!(Some(#rt::AutoTimestamp::Modified))
            }
        } else {
            quote!(None)
        };
        let mut boolean = quote!(None);
        let mut literal = if db_now {
            quote!(Some(#rt::LiteralDefault::Now))
        } else {
            quote!(None)
        };
        if let Some(default) = default {
            let expected = match &default {
                Lit::Bool(b) => {
                    boolean = quote!(Some(#b));
                    quote!(#rt::Kind::Bool)
                }
                Lit::Int(n) if matches!(n.suffix(), "" | "i64") => {
                    let value = n.base10_parse::<i64>()?;
                    literal = quote!(Some(#rt::LiteralDefault::Integer(#value)));
                    quote!(#rt::Kind::Integer)
                }
                Lit::Str(s) if s.suffix().is_empty() => {
                    literal = quote!(Some(#rt::LiteralDefault::Text(#s)));
                    quote!(#rt::Kind::Text)
                }
                _ => {
                    return Err(Error::new_spanned(
                        default,
                        "expected a bool, i64 or string literal",
                    ));
                }
            };
            checks.push(quote_spanned! {default.span()=>
                const _: () = assert!(matches!(#store::KIND, #expected), "default must match the column type");
            });
        }
        let native = link.map_or_else(|| quote!(#native), |link| link.native(ident));
        let has_min = min.is_some() || max.is_some();
        let has_relation = !related.is_empty() || from_actor || on_delete.is_some();
        let set_null = on_delete.as_ref().is_some_and(|id| id == "SetNull");
        let has_delete = on_delete.is_some();
        paths.field(ident, ty, &handle, has_delete)?;
        checks.push(quote_spanned! {ty.span()=>
            const _: () = {
                assert!(#is_id == #store::KIND.is_key(), "id must be the only Key<Self> or UuidKey<Self>");
                assert!(!#native || #store::KIND.supports_native(), "native requires a supported storage type");
                assert!(!#text_options || matches!(#store::KIND,#rt::Kind::Text), "max_len and multiline require text");
                assert!(!#has_min || matches!(#store::KIND,#rt::Kind::Integer), "min requires an integer field");
                assert!(!#is_scope || (#store::KIND.is_ref() && !#store::NULLABLE && !#from_actor), "scope requires a non-null reference supplied by the transaction");
                assert!(!#has_relation || #store::KIND.is_ref(), "relation options require Ref<T> or UuidRef<T>");
                assert!(#has_delete || !#store::KIND.is_ref(), "a reference requires on_delete");
                assert!(!#set_null || #store::NULLABLE, "SetNull requires an optional reference");
                assert!(!matches!(#store::KIND,#rt::Kind::Revision) || !#store::NULLABLE, "Revision cannot be nullable");
            };
        });
        let min = min.map_or(quote!(None), |n| quote!(Some(#n)));
        let max = max.map_or(quote!(None), |n| quote!(Some(#n)));
        let max_len = max_len.map_or(quote!(None), |n| quote!(Some(#n)));
        let on_delete =
            on_delete.map_or(quote!(None), |action| quote!(Some(#rt::OnDelete::#action)));
        descriptors.push(quote! {
            {
                let mut __nuages_field = #rt::Field::new(#key, #column, #store::KIND);
                __nuages_field.native = #native || matches!(#store::KIND, #rt::Kind::Pg(_));
                __nuages_field.nullable = #store::NULLABLE;
                __nuages_field.unique = #unique || (#store::ONE_TO_ONE && !#keyed);
                __nuages_field.default = #boolean;
                __nuages_field.literal_default = #literal;
                __nuages_field.factory = #has_factory;
                if let Some(rule) = #store::TEXT_RULE {
                    __nuages_field.text_format = rule.format;
                }
                __nuages_field.max_len = #max_len;
                __nuages_field.db_comment = #db_comment;
                __nuages_field.db_tablespace = #db_tablespace;
                __nuages_field.__integer_bounds(#store::INTEGER_RANGE,#min,#max);
                __nuages_field.target = #store::TARGET;
                __nuages_field.target_columns = #store::TARGET_COLUMNS;
                __nuages_field.on_delete = #on_delete;
                __nuages_field.from_actor = #from_actor;
                __nuages_field.timestamp = #timestamp;
                __nuages_field.generated = #generated;
                __nuages_field.label = #label;
                __nuages_field.help = #help;
                __nuages_field.blank = #blank;
                __nuages_field.error_messages = &[#(#messages),*];
                __nuages_field.multiline = #multiline;
                __nuages_field.readable = #exposed && !#write_only && !(#read_all && matches!(#store::KIND,#rt::Kind::Document|#rt::Kind::Binary));
                __nuages_field.create = #exposed && #create && !matches!(#store::KIND,#rt::Kind::Revision);
                __nuages_field.update = #exposed && #update && !matches!(#store::KIND,#rt::Kind::Revision);
                __nuages_field.related = &[#(#related),*];
                __nuages_field
            }
        });
        if schema.is_none() {
            // Neither an implicit editor nor a later HTTP mount changes the
            // model's wire schema. References require deliberate exposure.
            let visible = !private && (!server || is_id || is_revision);
            editor_fields.push(quote! {
                {
                    let f = &<Self as #rt::Model>::FIELDS[#index];
                    let show = #visible && !f.kind.is_ref() && !matches!(f.kind, #rt::Kind::Document | #rt::Kind::Binary);
                    f.__admin_field(show, show && #writable && !matches!(f.kind, #rt::Kind::Revision))
                }
            });
        }
        if !private && !write_only && (schema.is_none() || exposed) {
            columns.push(column);
            readable_types.push((ident, ty.clone(), index));
        }
        let column_doc = format!(
            "Typed column for `{model}.{ident}`. Use `{model}::{handle}` or `{model}::cols().{ident}`."
        );
        handles.push(quote! {
            #[doc = #column_doc]
            pub const #handle: #rt::Column<Self,#ty> =
                #rt::Column::__new(&<Self as #record>::FIELDS[#index]);
        });
        handle_fields.push(quote! {
            #[doc = #column_doc]
            pub #ident: #rt::Column<#model, #ty>
        });
        handle_values.push(quote!(#ident: #model::#handle));
        // Keep the decoder's local binding in the same hygiene context as
        // its declaration, even when an outer macro supplied the field type.
        let decoded = quote!(#store::read(row, <Self as #record>::FIELDS[#index].column)?);
        if is_id && media.present() {
            owner = quote!(let __nuages_owner = #decoded;);
            read.push(quote!(#ident: __nuages_owner));
        } else {
            read.push(quote!(#ident: #decoded));
        }
        readers.push(quote!(#rt::read_column::<#ty>));
        text_rules.push(quote!(#key => #store::TEXT_RULE));
        values.push(quote!(#key => #store::json(&self.#ident)));
        revisions.push(quote!(.or_else(||#store::revision(&self.#ident))));
    }

    if composite {
        let (key, input) = composite::key(&rt, model, &primary, &paths)?;
        let handle_set = format_ident!("__Nuages{}CompositeColumns", model);
        let unique = unique.iter().map(|names| quote!(&[#(#names),*]));
        let indexes = indexes.iter().map(|names| quote!(&[#(#names),*]));
        return Ok(quote! {
            #(#checks)*
            #input
            impl #model { #(#handles)* }
            const _: () = {
                #vis struct #handle_set { #(#handle_fields),* }
                impl #rt::CompositeModel for #model {
                    const NAME: &'static str = #name;
                    const TABLE: &'static str = #table;
                    const FIELDS: &'static [#rt::Field] = &[#(#descriptors),*];
                    const PRIMARY: &'static [&'static str] = &[#(#primary),*];
                    const UNIQUE: &'static [&'static [&'static str]] = &[#(#unique),*];
                    const INDEXES: &'static [&'static [&'static str]] = &[#(#indexes),*];
                    #model_checks
                    #key
                    type Columns = #handle_set;
                    fn cols() -> &'static Self::Columns {
                        static SET: #handle_set = #handle_set { #(#handle_values),* };
                        &SET
                    }
                    fn validator(field: &str) -> Option<#rt::FieldValidator> {
                        match field { #(#validators,)* _ => None }
                    }
                    fn insert_default(field: &str) -> Option<#rt::Result<#rt::Scalar>> {
                        match field { #(#factories,)* _ => None }
                    }
                    fn text_rule(field: &str) -> Option<#rt::TextRule> {
                        match field { #(#text_rules,)* _ => None }
                    }
                    fn decode(row: &#rt::Row) -> #rt::Result<Self> {
                        Ok(Self { #(#read),* })
                    }
                }
            };
        });
    }
    let mut media_bindings = Vec::new();
    let model_media = media.expand(
        &rt,
        model,
        &mut constants,
        &mut handles,
        &mut media_bindings,
    )?;
    let id_type = id_type
        .ok_or_else(|| Error::new_spanned(model, "missing id: Key<Self> or UuidKey<Self>"))?;
    if let Some(remaining) = schema {
        let mut errors = remaining.into_iter();
        if let Some((key, (span, _))) = errors.next() {
            // Give each unknown selection its own span. List the model fields once.
            let mut first = Error::new(span, unknown_field("schema", &key, fields));
            for (key, (span, _)) in errors {
                first.combine(Error::new(span, field_hint("schema", &key, fields)));
            }
            return Err(first);
        }
    }
    let (link_models, link_entries) =
        paths.links(&rt, model, vis, &name, &table, scope.as_ref())?;
    let scope = scope.map_or(quote!(None), |name| quote!(Some(stringify!(#name))));
    let unique = unique.iter().map(|names| quote!(&[#(#names),*]));
    let indexes = indexes.iter().map(|names| quote!(&[#(#names),*]));
    let account_reference = (!account_refs.is_empty()).then(|| {
        quote! {
            fn account_reference(field: &str) -> Option<::core::any::TypeId> {
                match field { #(#account_refs,)* _ => None }
            }
        }
    });
    let create = format_ident!("{}Create", model);
    let patch = format_ident!("{}Patch", model);
    let handle_set = format_ident!("__Nuages{}Columns", model);
    let load_layout = load::expand(&rt, model, vis, &paths, &media_bindings);
    let (path_sets, path_columns) = paths.expand(&rt, model, vis, &handle_set);
    let slots = shorthand::slots(&rt, model, &handle_set, &readable_types);
    let editor_fields = (!editor_fields.is_empty())
        .then(|| quote!(const ADMIN_FIELDS: &'static [#rt::Field] = &[#(#editor_fields),*];));
    let default_order = ordering::expand(&rt, &ordering, &readable_types)?;
    let cells = readable_types.iter().map(|(ident, ty, _)| {
        quote!(stringify!(#ident) => Some((::core::any::TypeId::of::<#ty>(), |row| &row.#ident)))
    });
    Ok(quote! {
        #link_models
        #model_media
        #(#checks)*
        impl #rt::Entity for #model {
            const KEY_KIND:#rt::Kind= <#id_type as #rt::Store>::KIND;
            const TABLE: &'static str = #table;
            const COLUMNS: &'static [&'static str] = &[#(#columns),*];
        }
        impl #rt::Model for #model {
            type Id = #id_type;
            const NAME: &'static str = #name;
            const RUST_NAME: &'static str = stringify!(#model);
            const FIELDS: &'static [#rt::Field] = &[#(#descriptors),*];
            const ADMIN_RESOURCE: &'static str = concat!("admin.", #name);
            #editor_fields
            const COLUMN_READERS: &'static [#rt::ColumnReader] = &[#(#readers),*];
            fn text_rule(field: &str) -> Option<#rt::TextRule> {
                match field { #(#text_rules,)* _ => None }
            }
            fn insert_default(field:&str)->Option<#rt::Result<#rt::Scalar>> {
                match field { #(#factories,)* _=>None }
            }
            fn validator(field: &str)->Option<#rt::FieldValidator> {
                match field { #(#validators,)* _ => None }
            }
            const AUDIT_REQUIRED: bool = #audit;
            const READ_ALL: bool = #read_all;
            const SCOPE: Option<&'static str> = #scope;
            const UNIQUE: &'static [&'static [&'static str]] = &[#(#unique),*];
            const INDEXES: &'static [&'static [&'static str]] = &[#(#indexes),*];
            #link_entries
            const PERIODS:&'static [#rt::PeriodRule]=&[#(#periods),*];
            #default_order
            #model_checks
            #partial_keys
            #account_reference
            fn id(&self) -> Self::Id { self.id }
            fn revision(&self) -> Option<#rt::Revision> { None #(#revisions)* }
            fn value(&self, field: &#rt::Field) -> #rt::Json {
                match field.name { #(#values,)* _ => #rt::Json::Null }
            }
            fn decode(row: &#rt::Row) -> #rt::Result<Self> {
                #owner
                Ok(Self { #(#read,)* #(#media_bindings),* })
            }
        }
        impl #model { #(#handles)* }
        // Keep the helper type out of the application's namespace. A single
        // shared set uses the existing handles, including for private fields.
        const _: () = {
            #vis struct #handle_set { #(#handle_fields),* }
            #slots
            #path_sets
            #load_layout
            impl #rt::HasColumns for #model {
                #path_columns
                type Columns = #handle_set;
                fn __cell(name: &str) -> Option<(::core::any::TypeId, fn(&Self) -> &dyn ::core::any::Any)> {
                    match name { #(#cells,)* _ => None }
                }
                fn column_set() -> &'static Self::Columns {
                    static SET: #handle_set = #handle_set { #(#handle_values),* };
                    &SET
                }
            }
        };

        #vis struct #create { #(#create_fields),* }
        impl #create {
            pub fn into_assignments(self) -> Vec<#rt::Assignment<#model>> {
                vec![#(#create_assign),*]
            }
        }
        #[derive(Default)]
        #vis struct #patch { #(#patch_fields),* }
        impl #patch {
            pub fn into_assignments(self) -> Vec<#rt::Assignment<#model>> {
                let mut changes = Vec::new();
                #(#patch_assign)*
                changes
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_columns_are_server_owned() {
        for (column, selected) in [
            ("auto_now,auto_now_add", "stamp"),
            ("auto_now,default = 1", "stamp"),
            ("auto_now_add", "stamp(create_only)"),
            ("auto_now", "stamp(update_only)"),
            ("auto_now", "stamp(write_only)"),
        ] {
            let source = format!(
                r#"#[model(name="app.Row", table="test_row", crate="nuages")]
                #[schema(fields(id, {selected}))]
                struct Row {{ id:Key<Self>, #[column({column})] stamp: UtcDateTime }}"#
            );
            assert!(expand(syn::parse_str(&source).unwrap()).is_err());
        }
    }

    #[test]
    fn defaults_require_in_range_literals() {
        for value in [
            "9223372036854775808",
            "-9223372036854775809",
            "1u64",
            "0.5",
            "make_value()",
        ] {
            let source = format!(
                r#"#[model(name="notes.Row",table="note",crate="cloud")]
                struct Row {{ id: Key<Row>, #[column(default = {value})] count: i64 }}"#
            );
            assert!(expand(syn::parse_str(&source).unwrap()).is_err(), "{value}");
        }
    }

    #[test]
    fn read_all_accepts_only_reviewed_exclusions() {
        for args in [
            "exclude(name)",
            "fields(id),read_all",
            "fields(id),exclude(name)",
            "read_all,fields(id)",
            "read_all,exclude(id)",
            "read_all,exclude(missing)",
            "read_all,exclude(name,name)",
            "read_all,read_all",
        ] {
            let src = format!(
                r#"#[model(name="items.Item", table="item", crate="nuages")]
                #[schema({args})] struct Item {{ id:Key<Self>, name:String }}"#
            );
            assert!(expand(syn::parse_str(&src).unwrap()).is_err(), "{args}");
        }
    }

    #[test]
    fn each_misspelling_points_to_its_own_identifier_and_best_candidate() {
        for (attribute, typo) in [
            ("#[model(check(stock >= 0 && stcok < 99))]", "stcok"),
            ("#[model(index(STOCK))]", "STOCK"),
            ("#[model(ordering = [stcok.desc()])]", "stcok"),
            ("#[model(unique(stok))]", "stok"),
            ("#[schema(read_all, exclude(stockk))]", "stockk"),
            ("#[schema(fields(id, stack))]", "stack"),
        ] {
            let src = format!(
                r#"#[model(name="shop.Item", table="shop_item", crate="nuages")]
{attribute}
struct Item {{ id: Key<Self>, stock: i64, title: String }}"#
            );
            let error = expand(syn::parse_str(&src).unwrap()).unwrap_err();
            assert_eq!(error.span().start().line, 2);
            assert_eq!(error.span().start().column, attribute.find(typo).unwrap());
            assert!(error.to_string().contains(typo), "{error}");
            assert!(
                error.to_string().contains("Did you mean `stock`?"),
                "{error}"
            );
        }

        let model = syn::parse_quote! {
            #[model(name="shop.Item", table="shop_item", crate="nuages")]
            #[schema(fields(id, stcok, titel))]
            struct Item { id: Key<Self>, stock: i64, title: String }
        };
        let errors = expand(model).unwrap_err().into_iter().collect::<Vec<_>>();
        assert_eq!(errors.len(), 2);
        for (typo, expected) in [("stcok", "stock"), ("titel", "title")] {
            assert!(errors.iter().any(|error| {
                let message = error.to_string();
                message.contains(typo) && message.contains(&format!("Did you mean `{expected}`?"))
            }));
        }
    }

    #[test]
    fn schema_hints_do_not_guess_between_fields_or_suggest_private_fields() {
        let model = syn::parse_quote! {
            #[model(name="shop.Item", table="shop_item", crate="nuages")]
            #[schema(fields(id, seet, tokne, missing))]
            struct Item {
                id: Key<Self>,
                seed: i64,
                seat: i64,
                #[column(private)]
                token: String,
            }
        };
        let errors = expand(model).unwrap_err().into_iter().collect::<Vec<_>>();
        assert_eq!(errors.len(), 3);
        for error in errors {
            assert!(!error.to_string().contains("Did you mean"), "{error}");
        }
    }

    #[test]
    fn diagnostics_point_at_the_declaration_that_needs_repair() {
        let source = r#"#[model(name = "catalog.Tag", table = "catalog_tag", crate = "cloud")]
#[schema(fields(id, name))]
struct Tag {
    id: Key<Tag>,
    #[column(max_len = 0)]
    name: String,
}"#;
        for (input, offending) in [
            (source.to_owned(), "0"),
            (source.replace("crate =", "index(ttile), crate ="), "ttile"),
            (
                source.replace("crate =", "scope = author_id, crate ="),
                "author_id",
            ),
            (source.replace("id, name", "id, name(readonly)"), "readonly"),
            (
                source.replace("fields(id, name)", "read_all,exclude(nmae)"),
                "nmae",
            ),
            (
                source.replace("max_len = 0", "max_lenght = 4"),
                "max_lenght",
            ),
            (
                source
                    .replace("max_len = 0", "unique")
                    .replace("id, name", "id, missing"),
                "missing",
            ),
            (
                source
                    .replace("max_len = 0", "unique")
                    .replace("id, name", "id, name(read_only, write_only)"),
                "name(read_only",
            ),
        ] {
            let error = expand(syn::parse_str(&input).unwrap()).unwrap_err();
            let start = error.span().start();
            let offset = input.find(offending).unwrap();
            let expected_line = input[..offset].lines().count();
            let expected_column = input[..offset].rsplit('\n').next().unwrap().len();
            assert_eq!(
                (start.line, start.column),
                (expected_line, expected_column),
                "{error}"
            );
        }
    }
}

/// Run this async function inside a transaction, or a nested savepoint.
/// The function must return a Nuages result.
#[proc_macro_attribute]
pub fn atomic(args: TokenStream, item: TokenStream) -> TokenStream {
    let mut function = parse_macro_input!(item as syn::ItemFn);
    if !args.is_empty() || function.sig.asyncness.is_none() {
        return Error::new(
            function.sig.ident.span(),
            "use #[atomic] on an async function returning nuages::Result",
        )
        .into_compile_error()
        .into();
    }
    let path = match runtime(None) {
        Ok(path) => path,
        Err(error) => return error.into_compile_error().into(),
    };
    let block = &function.block;
    function.block = Box::new(syn::parse_quote!({ #path::atomic(async move #block).await }));
    quote!(#function).into()
}
