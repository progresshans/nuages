//! OpenAPI is produced from the routes installed by the app. The path prefix
//! does not decide the transport, request fields or authentication policy.
mod references;
#[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
mod social;
#[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
pub(crate) use social::{MethodStep, SocialStep};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use axum::http::Method;
use serde_json::{Map, Value, json};

use crate::{
    Error, Result,
    auth::{self, Accounts},
    data::{Field, Kind, Revision, TextRule},
    route::{Contract, PathKind, QueryKind, QueryParam},
    web::{BodyKind, Endpoint, Format},
};

#[derive(Clone)]
pub(crate) struct Fields {
    pub model: &'static [Field],
    pub text_rule: fn(&str) -> Option<TextRule>,
    pub projection: Option<&'static [&'static str]>,
    pub output: Option<&'static [&'static str]>,
    pub rules: Arc<crate::resource::Rules>,
    pub nested: Arc<BTreeMap<&'static str, Fields>>,
    pub children: Arc<Vec<Children>>,
}

pub(crate) struct Children {
    pub name: &'static str,
    pub parent: &'static str,
    pub fields: Fields,
    pub hidden: BTreeSet<&'static str>,
    pub writes: crate::ChildWrites,
}

impl Fields {
    pub fn new(model: &'static [Field]) -> Self {
        Self {
            model,
            text_rule: |_| None,
            projection: None,
            output: None,
            rules: Arc::default(),
            nested: Arc::default(),
            children: Arc::default(),
        }
    }

    fn iter(&self) -> impl Iterator<Item = &'static Field> + '_ {
        self.model.iter().filter(|f| {
            self.projection
                .is_none_or(|selected| selected.contains(&f.name))
        })
    }
}

#[derive(Clone)]
pub(crate) enum Operation {
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    Social(auth::social::Kind, SocialStep),
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    Methods(MethodStep),
    Session,
    Login,
    Signup,
    EmailSignup,
    EmailChange,
    EmailConfirm,
    Logout,
    Reset,
    Confirm,
    List {
        fields: Fields,
        parameters: Vec<Value>,
    },
    Detail(Fields),
    Create(Fields, BTreeSet<&'static str>),
    Update(Fields),
    Delete(Fields),
    Action(Fields),
    #[cfg(feature = "images")]
    CoverGet,
    #[cfg(feature = "images")]
    CoverUpload,
    #[cfg(feature = "images")]
    CoverDelete,
    #[cfg(feature = "images")]
    Image,
    #[cfg(feature = "files")]
    Files,
    #[cfg(feature = "files")]
    FilesReplace(Vec<crate::attachments::Limits>),
    #[cfg(feature = "files")]
    Download,
    #[cfg(feature = "files")]
    FileDelete,
    Service(Arc<Contract>),
}

pub(crate) fn document(
    title: &str,
    secure: bool,
    accounts: Option<&Accounts>,
    routes: &[Endpoint],
    languages: &[&str],
) -> Result<Value> {
    let components = components(secure, accounts, routes);
    let mut paths = json!({});
    for route in routes {
        if route.format != Format::Api {
            continue;
        }
        let operation = route
            .spec
            .as_ref()
            .ok_or_else(|| Error::Schema(format!("missing API description for {}", route.name)))?;
        let method = route.method.as_str().to_ascii_lowercase();
        if paths[&route.path][&method] != Value::Null {
            return Err(Error::Schema(format!(
                "duplicate OpenAPI operation {}",
                route.name
            )));
        }
        if operation.method() != route.method {
            return Err(Error::Schema(format!("method mismatch for {}", route.name)));
        }
        let mut description = operation.describe(route, accounts, languages)?;
        if let Some(service) = route.service() {
            references::embed(&mut description, &route.path, &method);
            service
                .lifecycle
                .describe(&mut description, &components["responses"])?;
        }
        let media = &description["requestBody"]["content"];
        let compatible = match route.body {
            BodyKind::Empty => media.is_null(),
            BodyKind::Json => media["application/json"].is_object(),
            #[cfg(feature = "files")]
            BodyKind::Files(_) => media["multipart/form-data"].is_object(),
            #[cfg(feature = "images")]
            BodyKind::Upload { .. } | BodyKind::CommandImage => {
                media["multipart/form-data"].is_object()
            }
            _ => false,
        };
        if !compatible {
            return Err(Error::Schema(format!(
                "request format mismatch for {}",
                route.name
            )));
        }
        paths[&route.path][&method] = description;
    }
    Ok(json!({
        "openapi":"3.1.1",
        "info":{"title":title,"version":env!("CARGO_PKG_VERSION")},
        "paths":paths,
        "components":components
    }))
}

fn components(secure: bool, accounts: Option<&Accounts>, routes: &[Endpoint]) -> Value {
    let mut components = json!({
        "schemas":{"Problem":{
            "type":"object",
            "required":["type","title","status","code","errors","request_id"],
            "properties":{
                "type":{"type":"string","format":"uri-reference"},
                "title":{"type":"string"},
                "status":{"type":"integer"},
                "code":{"type":"string"},
                "request_id":{"type":"string"},
                "errors":{"type":"array","items":{
                    "type":"object",
                    "required":["path","code","params"],
                    "properties":{
                        "path":{"type":"array","items":{"type":"string"}},
                        "code":{"type":"string"},
                        "message":{"type":"string"},
                        "params":{}
                    }
                }}
            }
        }},
        "responses":{"Problem":{
            "description":"Request rejected or operation failed",
            "content":{"application/problem+json":{"schema":{"$ref":"#/components/schemas/Problem"}}}
        }}
    });
    for (response, header, ty) in [
        ("Unauthorized", "WWW-Authenticate", "string"),
        ("RateLimited", "Retry-After", "integer"),
    ] {
        let mut problem = components["responses"]["Problem"].clone();
        problem["headers"] = json!({(header):{"required":true,"schema":{"type":ty}}});
        components["responses"][response] = problem;
    }
    if accounts.is_some() {
        components["securitySchemes"] = json!({
            "session":{"type":"apiKey","in":"cookie","name":auth::cookie_name(secure)}
        });
        for route in routes {
            if let Some(hook) = route.webhook() {
                let scheme = format!("webhook.{}", route.name);
                components["securitySchemes"][scheme] = json!({
                    "type":"apiKey","in":"header","name":hook.headers[0],
                    "description":"Provider signature verified against the original JSON bytes. No session, browser origin or bearer credentials."
                });
            }
        }
        if routes.iter().any(Endpoint::api_token) {
            components["securitySchemes"]["apiToken"] = json!({
                "type":"http","scheme":"bearer","bearerFormat":"opaque",
                "description":"Issuer-bound token for this named operation. Send no Cookie, Origin or X-CSRF-Token."
            });
        }
    }
    components
}

pub(crate) fn positive_integer() -> Value {
    json!({"type":"string","pattern":"^[1-9][0-9]*$"})
}

// JSON Schema's maximum only applies to numbers, but the wire value is a
// decimal string. The length check excludes longer strings. At equal
// length the first differing digit determines whether the value is too large.
fn key() -> Value {
    static OVERFLOW: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        let limit = i64::MAX.to_string();
        // For each position accept a larger digit or the same digit
        // followed by an overflowing suffix. Shorter numbers always fit.
        let mut prefix = String::new();
        for digit in limit.bytes().rev() {
            if !prefix.is_empty() {
                prefix.insert(0, char::from(digit));
            }
            if digit < b'9' {
                let greater = format!("[{}-9]", char::from(digit + 1));
                prefix = if prefix.is_empty() {
                    greater
                } else {
                    format!("(?:{greater}|{prefix})")
                };
            }
        }
        json!({"type":"string","minLength":limit.len(),"pattern":format!("^{prefix}")})
    });
    let mut schema = positive_integer();
    schema["maxLength"] = (i64::MAX.ilog10() + 1).into();
    schema["not"] = OVERFLOW.clone();
    schema
}

fn uuid() -> Value {
    json!({
        "type":"string","format":"uuid","minLength":36,"maxLength":36,
        "pattern":"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"
    })
}

fn file_id() -> Value {
    json!({"type":"string","pattern":"^[0-9a-f]{32}$"})
}

fn revision() -> Value {
    json!({"type":"integer","minimum":1,"maximum":Revision::MAX})
}

fn account(names: &[&str], uuid_account: bool) -> Value {
    let mut properties = Map::new();
    for name in names {
        properties.insert(
            (*name).into(),
            if *name == "id" {
                if uuid_account { uuid() } else { key() }
            } else {
                json!({"type":"string"})
            },
        );
    }
    json!({"type":"object","properties":properties,"required":names,"additionalProperties":false})
}

// The scalar's wire representation is independent of model labels, resource
// permissions and whether a particular field may be omitted or null.
pub(crate) fn scalar_type(kind: Kind, read: bool) -> Value {
    match kind {
        Kind::Ref | Kind::Key => key(),
        Kind::UuidRef | Kind::UuidKey => uuid(),
        Kind::Document => json!({"description":"A JSON document, including JSON null."}),
        Kind::Pg(pg) => pg.wire_schema(),
        Kind::Float => json!({"type":"number", "format":"double"}),
        Kind::Binary => {
            json!({"type":"string","pattern":"^(?:[0-9a-f]{2})*$", "x-binary-encoding":"hex"})
        }
        Kind::Bool => json!({"type":"boolean"}),
        Kind::Integer => {
            json!({"type":"string","pattern":"^(0|-?[1-9][0-9]*)$","format":"int64-decimal"})
        }
        Kind::Date => json!({"type":"string","format":"date","example":"2027-05-03"}),
        Kind::LocalTime => {
            json!({"type":"string","pattern": r"^(?:[01][0-9]|2[0-3]):[0-5][0-9](?::[0-5][0-9](?:\.[0-9]{1,6})?)?$","example":"19:30:00"})
        }
        Kind::UtcDateTime => {
            json!({"type":"string","format":"date-time","x-fractional-digits":6,"example":"2027-05-03T10:30:00Z"})
        }
        Kind::WideDecimal { precision, scale } | Kind::Decimal { precision, scale } => {
            let whole = match precision.saturating_sub(scale) {
                0 => "0".to_string(),
                n => format!("(?:0|[1-9][0-9]{{0,{}}})", n - 1),
            };
            let fraction = match (scale, read) {
                (0, _) => String::new(),
                (s, true) => format!(r"\.[0-9]{{{s}}}"),
                (s, false) => format!(r"(?:\.[0-9]{{1,{s}}})?"),
            };
            json!({"type":"string","format":"decimal","x-precision":precision,"x-scale":scale,
                 "pattern":format!("^-?{whole}{fraction}$"),"not":{"type":"string","pattern":r"^-0(?:\.0+)?$"}})
        }
        Kind::Revision => revision(),
        Kind::Text => json!({"type":"string"}),
    }
}

const SLUG_PATTERN: &str = "^[A-Za-z0-9_-]+$";
// IRI permits internationalized domains and paths. The parser additionally
// validates the host and port. Keep user information out of the authority.
const WEB_URL_PATTERN: &str =
    r"^[Hh][Tt][Tt][Pp][Ss]?://(?:[^\\\s@/?#:]+|\[[0-9A-Fa-f:.]+\])(?::[0-9]+)?(?:[/?#]|$)";

// Built-in wire types carry only their format in a typed JSON route.
// Model fields add their own choices, length, blank and direction rules.
pub(crate) fn text_constraints(
    result: &mut Value,
    format: Option<crate::data::TextFormat>,
    read: bool,
    nullable: bool,
) {
    use crate::data::TextFormat;
    match format {
        Some(TextFormat::Uuid) => {
            result["format"] = "uuid".into();
            result["pattern"] =
                "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$".into();
        }
        Some(TextFormat::IpAddr) => {
            result["anyOf"] = json!([{"format":"ipv4"},{"format":"ipv6"},{"type":"null"}]);
            result["x-canonical-ip"] = true.into();
        }
        Some(TextFormat::UnicodeSlug) => result["x-unicode-slug"] = true.into(),
        Some(TextFormat::FilePath) => result["x-relative-file-path"] = true.into(),
        Some(TextFormat::Email) => result["format"] = "email".into(),
        Some(TextFormat::Slug) => result["pattern"] = SLUG_PATTERN.into(),
        Some(TextFormat::Url) => {
            result["format"] = "iri".into();
            result["pattern"] = WEB_URL_PATTERN.into();
        }
        Some(TextFormat::Choices(choices)) if read => {
            let mut values = choices
                .iter()
                .map(|(wire, _)| json!(wire))
                .collect::<Vec<_>>();
            if nullable {
                values.push(Value::Null);
            }
            result["enum"] = values.into();
        }
        _ => {}
    }
}

pub(crate) fn field_type(field: &Field, read: bool) -> Value {
    let mut result = match field.kind {
        Kind::Ref | Kind::UuidRef if read && !field.related.is_empty() => {
            account(field.related, field.kind == Kind::UuidRef)
        }
        Kind::Document if field.nullable => {
            json!({"type":"object","properties":{"value":{}},"additionalProperties":false,"required":["value"],"description":"null clears the column. An object with a single value member stores that JSON document."})
        }
        kind => scalar_type(kind, read),
    };
    if field.numeric_integer {
        result = json!({"type":"integer","x-integer-token":true,"minimum":field.min,"maximum":field.max});
    } else if field.kind == Kind::Integer {
        if let Some(min) = field.min {
            result["x-minimum"] = min.to_string().into();
        }
        if let Some(max) = field.max {
            result["x-maximum"] = max.to_string().into();
        }
    }
    if field.kind == Kind::Text {
        text_constraints(&mut result, field.text_format, read, field.nullable);
        if let Some(limit) = field.max_len {
            result["maxLength"] = limit.into();
        }
        if !read {
            // Resource and form binding both reject embedded NULs, even
            // for otherwise optional or nullable text.
            result["not"] = json!({"type":"string","pattern":r"\u0000"});
            if !field.allows_blank() {
                result["minLength"] = 1.into();
            }
        }
    }
    if field.nullable {
        result["type"] = json!([result["type"], "null"]);
    }
    if read && !field.create && !field.update {
        result["readOnly"] = true.into();
    }
    if !read && !field.readable {
        result["writeOnly"] = true.into();
    }
    result["title"] = field.label.into();
    result
}

// ECMAScript \s omits NEL and includes BOM. Use Rust's White_Space set
// explicitly for edges so a standard validator cannot reject padded input
// that the binder accepts. A trimmed value always enters the else branch.
const WHITE_SPACE: &str =
    r"\u0009-\u000D\u0020\u0085\u00A0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000";
pub(crate) const NON_BLANK: &str = r"[^\s\u0085]|\uFEFF";

// Keep raw constraints on the wire value. An arbitrary application
// transformation is server-side only, while trimming has a known contract.
pub(crate) fn normalized_text(schema: &mut Value, trim: bool, rule: Option<TextRule>) {
    let trim = trim || rule.is_some_and(|r| r.trim);
    let custom = rule.is_some_and(|r| r.normalize.is_some());
    let raw_limit = rule.and_then(|r| r.raw_max_len);
    if rule.is_some_and(|r| r.validate.is_some()) {
        schema["x-custom-validation"] = true.into();
    }
    if trim {
        schema["x-trim"] = true.into();
    }
    if trim || custom {
        let mut canonical = Map::new();
        for key in [
            "minLength",
            "maxLength",
            "pattern",
            "enum",
            "format",
            "allOf",
        ] {
            if key == "minLength" && !custom {
                continue;
            }
            if let Some(value) = schema.as_object_mut().and_then(|raw| raw.remove(key)) {
                canonical.insert(key.into(), value);
            }
        }
        if custom {
            schema["x-custom-normalization"] = true.into();
            if !canonical.is_empty() {
                schema["x-normalized-schema"] = canonical.into();
            }
        } else {
            // Trimming cannot increase length. Keeping the implied bound in
            // the branch also distinguishes a raw-only limit from legacy
            // clients' post-trim maxLength.
            if canonical.is_empty()
                && let Some(limit) = raw_limit
            {
                canonical.insert("maxLength".into(), limit.into());
            }
            if !canonical.is_empty() {
                schema["if"] = json!({"pattern":format!("^[{WHITE_SPACE}]|[{WHITE_SPACE}]$")});
                schema["else"] = canonical.into();
            }
            if schema["minLength"] == 1 {
                schema["pattern"] = NON_BLANK.into();
            }
        }
    }
    if let Some(limit) = raw_limit {
        let raw = if let Some(max) = rule.and_then(|r| r.canonical_input_max_len) {
            // JSON Schema can bound the union but not execute an application's
            // normalizer to decide if the longer spelling is canonical.
            schema["x-raw-max-length"] = limit.into();
            schema["x-canonical-input-max-length"] = max.into();
            max as u64
        } else {
            limit as u64
        };
        schema["maxLength"] = schema["maxLength"]
            .as_u64()
            .map_or(raw, |n| n.min(raw))
            .into();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Shape<'a> {
    Read,
    Create(&'a BTreeSet<&'static str>),
    Patch,
    Action,
}

impl Children {
    fn schema(&self, creating: bool) -> Option<Value> {
        let mut choices = vec![];
        if self.writes.create {
            choices.push(record_inner(
                &self.fields,
                Shape::Create(&self.hidden),
                Some(self.parent),
            ));
        }
        if !creating && self.writes.update {
            choices.push(record_inner(&self.fields, Shape::Patch, Some(self.parent)));
        }
        if !creating && self.writes.delete {
            choices.push(record_inner(&self.fields, Shape::Action, Some(self.parent)));
        }
        if choices.is_empty() {
            return None;
        }
        let mut schema = json!({
            "type":"array","items":{"oneOf":choices},"writeOnly":true,
            "description":"Only submitted rows are considered. A missing row is preserved."
        });
        if let Some(max) = self.writes.max_rows {
            schema["maxItems"] = max.into();
        }
        Some(schema)
    }
}

fn record(fields: &Fields, shape: Shape<'_>) -> Value {
    record_inner(fields, shape, None)
}

fn record_inner(fields: &Fields, shape: Shape<'_>, parent: Option<&str>) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    let mut changes = Vec::new();
    for source in fields.iter() {
        if shape == Shape::Read
            && fields
                .output
                .is_some_and(|names| !names.contains(&source.name))
        {
            continue;
        }
        let options = fields.rules.options(source);
        let nested = fields.nested.get(source.name);
        let name = if shape == Shape::Read {
            fields.rules.name(source)
        } else {
            fields.rules.input_name(source, nested.is_some())
        };
        if Some(name) == parent {
            continue;
        }
        if parent.is_some() && source.kind.is_key() && matches!(shape, Shape::Patch | Shape::Action)
        {
            properties.insert("id".into(), field_type(source, false));
            required.push("id");
            continue;
        }
        let f = &options.descriptor(source, shape == Shape::Read, nested.is_some());
        let token = f.kind == Kind::Revision;
        let include = match shape {
            Shape::Read => f.readable,
            Shape::Create(_) => f.create,
            Shape::Patch => f.update || token,
            Shape::Action => token,
        };
        if !include {
            continue;
        }
        let mut schema = if let Some(child) = nested.filter(|_| shape == Shape::Read) {
            let mut projected = record(child, Shape::Read);
            // A required FK can still point at a row hidden by policy.
            projected["type"] = json!(["object", "null"]);
            projected["readOnly"] = true.into();
            projected["title"] = f.label.into();
            projected
        } else {
            field_type(f, shape == Shape::Read)
        };
        if let Shape::Create(hidden) = shape
            && !hidden.contains(f.name)
            && f.readable
            && f.literal_default.is_some()
            && let Some(value) = f.default_value()
        {
            // A stored empty string can be the implicit insert value even
            // where the public schema rejects an explicit blank submission.
            let key = if !f.nullable && value == "" {
                "x-insert-default"
            } else {
                "default"
            };
            schema[key] = value;
        }
        if shape == Shape::Patch && !token {
            changes.push(name);
        }
        if shape != Shape::Read {
            options.control.describe(&mut schema, f.nullable);
            normalized_text(&mut schema, options.trims(), (fields.text_rule)(f.name));
        }
        properties.insert(name.into(), schema);
        // A policy can omit readable keys, even nullable ones. Only fields
        // supplied by the caller have unconditional input requirements.
        if (matches!(shape, Shape::Create(_)) && (f.required_on_create() || options.required(true)))
            || (shape == Shape::Patch && options.required(false))
            || (matches!(shape, Shape::Patch | Shape::Action) && token)
        {
            required.push(name);
        }
    }
    if shape == Shape::Read && fields.output.is_none() {
        for (name, label) in fields.rules.computed_texts() {
            properties.insert(
                name.into(),
                json!({"type":"string","title":label,"readOnly":true}),
            );
        }
    }
    if parent.is_some() && shape == Shape::Action {
        properties.insert("delete".into(), json!({"type":"boolean","const":true}));
        required.push("delete");
    }
    if matches!(shape, Shape::Create(_) | Shape::Patch) {
        for group in fields.children.iter() {
            if let Some(schema) = group.schema(shape != Shape::Patch) {
                properties.insert(group.name.into(), schema);
                if shape == Shape::Patch {
                    changes.push(group.name);
                }
            }
        }
    }
    let extras = match shape {
        Shape::Create(_) => fields.rules.inputs(true),
        Shape::Patch => fields.rules.inputs(false),
        _ => None,
    };
    if let Some(extras) = extras {
        extras.properties(&mut properties, &mut required);
    }
    let mut object = json!({"type":"object","properties":properties,"additionalProperties":false});
    if shape == Shape::Patch {
        let needs_change = !changes.iter().any(|name| required.contains(name));
        object["minProperties"] = (required.len() + usize::from(needs_change)).into();
        if needs_change && (extras.is_some() || !fields.children.is_empty()) && !changes.is_empty()
        {
            // A request containing only the version and virtual inputs does
            // not change the model even when it meets the property count.
            object["anyOf"] = changes
                .iter()
                .map(|name| {
                    if fields.children.iter().any(|g| g.name == *name) {
                        json!({"required":[name],"properties":{(*name):{"minItems":1}}})
                    } else {
                        json!({"required":[name]})
                    }
                })
                .collect::<Vec<_>>()
                .into();
        }
        if changes.is_empty() {
            object["not"] = json!({});
        }
    }
    if !required.is_empty() {
        object["required"] = required.into();
    }
    if shape == Shape::Read {
        object["description"] = "A policy can omit fields for the current account or row.".into();
    }
    object
}

pub(crate) fn page(fields: &Fields) -> Value {
    page_of(record(fields, Shape::Read))
}

pub(crate) fn cursor_page(fields: &Fields) -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["items","next"],
        "properties":{
            "items":{"type":"array","items":record(fields, Shape::Read)},
            "next":{"type":["string","null"]}
        }
    })
}

pub(crate) fn page_of(item: Value) -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["items","page","has_next"],
        "properties":{
            "items":{"type":"array","items":item},
            "page":{"type":"integer","minimum":1},"has_next":{"type":"boolean"}
        }
    })
}

fn body(media: &str, schema: Value) -> Value {
    json!({"required":true,"content":{(media):{"schema":schema}}})
}

fn success(status: &str, schema: Value) -> Value {
    json!({(status):{"description":"Success","content":{"application/json":{"schema":schema}}}})
}

fn session(uuid_account: bool) -> Value {
    json!({
        "type":"object","required":["user","csrf"],"additionalProperties":false,
        "properties":{"user":{"anyOf":[account(&["id","username"],uuid_account),{"type":"null"}]},"csrf":{"type":"string"}}
    })
}

fn password_field(minimum: usize) -> Value {
    json!({"type":"string","format":"password","writeOnly":true,"minLength":minimum})
}

fn parameter(name: &str, location: &str, required: bool, schema: Value) -> Value {
    json!({"name":name,"in":location,"required":required,"schema":schema})
}

/// Only generated collections inherit resource controls. Their optional
/// equality values have the same wire format as Filter::eq, with blank
/// selections carried separately so literal text "null" stays searchable.
pub(crate) fn list_parameters(
    search: bool,
    filters: impl Iterator<Item = (&'static str, &'static Field, &'static [&'static str])>,
    sortable: impl Iterator<Item = &'static str>,
) -> Vec<Value> {
    let mut params = Vec::new();
    if search {
        params.push(parameter(
            "q",
            "query",
            false,
            json!({"type":"string","description":"Literal substring search"}),
        ));
    }
    for (name, field, blanks) in filters {
        let schema = match field.kind {
            Kind::Bool if field.nullable => {
                json!({"type":"string", "enum":["true","false","null"]})
            }
            Kind::Bool => json!({"type":"boolean"}),
            Kind::Text => json!({"type":"string"}),
            Kind::Revision => revision(),
            _ => {
                // A filter can ask for a value outside a write constraint.
                let mut scalar = field.clone();
                scalar.nullable = false;
                scalar.min = None;
                field_type(&scalar, false)
            }
        };
        params.push(parameter(name, "query", false, schema));
        if !blanks.is_empty() {
            let mut mode = parameter(
                &format!("{name}:blank"),
                "query",
                false,
                json!({"type":"string","enum":blanks}),
            );
            mode["description"] =
                format!("Omit {name} or leave it blank when using this filter.").into();
            params.push(mode);
        }
    }
    let sorts: Vec<_> = sortable
        .flat_map(|name| [name.to_owned(), format!("-{name}")])
        .collect();
    if !sorts.is_empty() {
        params.push(parameter(
            "sort",
            "query",
            false,
            json!({"type":"string","enum":sorts}),
        ));
    }
    params
}

fn path_schema(kind: PathKind) -> Value {
    match kind {
        PathKind::Key => key(),
        PathKind::Uuid => uuid(),
        PathKind::FileId => file_id(),
        PathKind::Slug => json!({"type":"string","pattern":SLUG_PATTERN}),
        PathKind::Segment => json!({
            "type":"string",
            "pattern":r"^[^/\\\u0000-\u001F\u007F-\u009F]+$",
            "not":{"enum":[".",".."]}
        }),
    }
}

fn service_query(query: &QueryParam) -> Value {
    let item = match query.kind {
        QueryKind::Text => json!({"type":"string"}),
        QueryKind::Key(shape) => path_schema(shape),
        QueryKind::Integer => json!({
            "type":"integer","format":"int64","minimum":i64::MIN,"maximum":i64::MAX
        }),
        QueryKind::Bool => json!({"type":"boolean"}),
    };
    if !query.repeated {
        return parameter(query.name, "query", query.required, item);
    }
    let mut param = parameter(
        query.name,
        "query",
        query.required,
        json!({"type":"array","items":item,"minItems":1}),
    );
    param["style"] = "form".into();
    param["explode"] = true.into();
    param
}

impl Operation {
    fn method(&self) -> Method {
        match self {
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            Self::Social(_, SocialStep::Pending | SocialStep::Callback)
            | Self::Methods(MethodStep::List) => Method::GET,
            Self::Session | Self::List { .. } | Self::Detail(_) => Method::GET,
            Self::Service(api) => api.method.clone(),
            Self::Delete(_) => Method::DELETE,
            #[cfg(feature = "files")]
            Self::Files | Self::Download => Method::GET,
            #[cfg(feature = "files")]
            Self::FileDelete => Method::DELETE,
            #[cfg(feature = "images")]
            Self::CoverGet | Self::Image => Method::GET,
            #[cfg(feature = "images")]
            Self::CoverDelete => Method::DELETE,
            Self::Update(_) => Method::PATCH,
            _ => Method::POST,
        }
    }

    fn credentials(&self, accounts: &Accounts) -> Value {
        let mut fields = Map::new();
        if matches!(self, Self::Confirm | Self::EmailConfirm) {
            fields.insert(
                "token".into(),
                json!({"type":"string","minLength":1,"writeOnly":true}),
            );
        } else {
            if !accounts.email_login() || matches!(self, Self::EmailSignup) {
                fields.insert("username".into(), json!({"type":"string","minLength":1}));
            }
            if accounts.email_login() {
                fields.insert(
                    "email".into(),
                    json!({
                        "type":"string","format":"email","writeOnly":true,"maxLength":254,
                        "description":"Verified login address. ASCII only, case insensitive."
                    }),
                );
            }
        }
        if !matches!(self, Self::Reset) {
            let min = if matches!(self, Self::Login | Self::EmailChange | Self::EmailConfirm) {
                1
            } else {
                accounts.minimum_password_chars()
            };
            let password = password_field(min);
            fields.insert("password".into(), password.clone());
            if matches!(self, Self::Confirm)
                || (matches!(self, Self::Signup | Self::EmailSignup)
                    && accounts.confirmation_required())
            {
                fields.insert("password_confirm".into(), password);
            }
        }
        let mut required = fields.keys().cloned().collect::<Vec<_>>();
        if matches!(self, Self::EmailChange | Self::EmailConfirm)
            && accounts.social_access_enabled()
            && let Some(field) = fields.get_mut("password")
        {
            required.retain(|field| field != "password");
            field["description"] = "Omit only for a passwordless email change in the same browser after provider reauthentication.".into();
        }
        if matches!(self, Self::Login) && accounts.staff_mfa_enabled() {
            fields.insert("factor".into(),json!({"type":"string","format":"password","writeOnly":true,
               "description":"Staff must supply a fresh authenticator code or one unused recovery code."}));
        }
        let credentials = || {
            json!({"type":"object","additionalProperties":false,
            "properties":fields,"required":required})
        };
        let Some(profile) = accounts.profile_form().filter(|_| {
            matches!(self, Self::Signup)
                || matches!(self, Self::EmailConfirm)
                    && accounts.email_login()
                    && accounts.signup_enabled()
        }) else {
            return credentials();
        };
        // An email proof determines the allowed inputs. A change to an
        // existing address can never write profile fields. The schemas
        // overlap when every profile field is optional, so use anyOf.
        let change = matches!(self, Self::EmailConfirm).then(credentials);
        if change.is_some() {
            fields.insert("password".into(), password_field(1));
            if !required.iter().any(|field| field == "password") {
                required.push("password".into());
            }
        }
        let mut extra = Vec::new();
        profile.properties(&mut fields, &mut extra);
        required.extend(extra.into_iter().map(str::to_owned));
        let mut signup = json!({"type":"object","additionalProperties":false,
            "properties":fields,"required":required});
        if let Some(mut change) = change {
            signup["title"] = "Confirm a new account".into();
            change["title"] = "Confirm an address change".into();
            json!({
                "anyOf":[signup, change],
                "description":"Use the signup fields only with a new-account verification token. A change to an existing account accepts credentials only."
            })
        } else {
            signup
        }
    }

    fn responses(&self, accounts: Option<&Accounts>) -> Value {
        let uuid_account = accounts.is_some_and(Accounts::uses_uuid);
        match self {
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            Self::Social(_, step) => step.responses(
                uuid_account,
                accounts.is_some_and(Accounts::allows_social_signup),
                accounts.is_some_and(Accounts::email_login),
            ),
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            Self::Methods(step) => step.responses(),
            Self::Session | Self::Login => success("200", session(uuid_account)),
            Self::Service(api) => {
                use crate::route::Output;
                let schema = match &api.output {
                    Output::Json(body) => body.document().clone(),
                    Output::Empty => return json!({"204":{"description":"No content"}}),
                    Output::List(fields) => page(fields),
                    Output::Cursor(fields) => cursor_page(fields),
                    Output::Download(mime) => {
                        return json!({"200":{"description":"Download","content":{
                            (*mime):{"schema":{"type":"string","format":"binary"}}
                        }}});
                    }
                    Output::Html => return Value::Null,
                    #[cfg(feature = "images")]
                    Output::Image => return Self::Image.responses(accounts),
                };
                let mut responses = success("200", schema);
                if api.conditional {
                    let etag = json!({"required":true,"schema":{"type":"string"}});
                    responses["200"]["headers"]["ETag"] = etag.clone();
                    responses["304"] = json!({
                        "description":"Not modified", "headers":{"ETag":etag}
                    });
                }
                if let Some(status) = api.additional_success() {
                    let code = status.as_str();
                    responses[code] = responses["200"].clone();
                    if code == "202" {
                        responses[code]["description"] = "Accepted for processing".into();
                    }
                }
                responses
            }
            Self::Signup => success("201", account(&["id", "username"], uuid_account)),
            Self::EmailSignup | Self::EmailChange => success(
                "202",
                json!({
                    "type":"object","additionalProperties":false,"required":["status"],
                    "properties":{"status":{"type":"string","const":"pending"}}
                }),
            ),
            #[cfg(feature = "images")]
            Self::CoverDelete => json!({"204":{"description":"No content"}}),
            #[cfg(feature = "files")]
            Self::FileDelete => json!({"204":{"description":"No content"}}),
            #[cfg(feature = "files")]
            Self::Files | Self::FilesReplace(_) => success(
                "200",
                json!({
                    "type":"object","required":["version","files"],"properties":{
                        "version":revision(),"files":{"type":"array","items":{
                            "type":"object","required":["id","slot","name","size","url"],
                            "properties":{"id":file_id(),"slot":{"type":"string"},"name":{"type":"string"},
                                "size":{"type":"integer","minimum":1},"url":{"type":"string","format":"uri-reference"}}
                        }}
                    }
                }),
            ),
            #[cfg(feature = "files")]
            Self::Download => json!({"200":{"description":"Current attachment","content":{
                "application/octet-stream":{"schema":{"type":"string","format":"binary"}}
            }}}),
            Self::Logout | Self::Reset | Self::Confirm | Self::EmailConfirm | Self::Delete(_) => {
                json!({"204":{"description":"No content"}})
            }
            Self::List { fields, .. } => success("200", page(fields)),
            Self::Create(fields, _) => success("201", record(fields, Shape::Read)),
            Self::Detail(fields) | Self::Update(fields) | Self::Action(fields) => {
                success("200", record(fields, Shape::Read))
            }
            #[cfg(feature = "images")]
            Self::CoverGet | Self::CoverUpload => success(
                "200",
                json!({
                    "type":"object","required":["id","version","display_url","thumbnail_url"],
                    "properties":{"id":file_id(),"version":revision(),
                        "display_url":{"type":"string","format":"uri-reference"},
                        "thumbnail_url":{"type":"string","format":"uri-reference"}}
                }),
            ),
            #[cfg(feature = "images")]
            Self::Image => json!({"200":{"description":"Current image","content":{
                "image/jpeg":{"schema":{"type":"string","format":"binary"}},
                "image/png":{"schema":{"type":"string","format":"binary"}}
            }}}),
        }
    }

    fn describe(
        &self,
        route: &Endpoint,
        accounts: Option<&Accounts>,
        languages: &[&str],
    ) -> Result<Value> {
        let mut operation = json!({"operationId":route.operation_id()});
        let mut params = vec![parameter(
            "lang",
            "query",
            false,
            json!({"type":"string","enum":languages}),
        )];
        for part in route.path.split('/') {
            if let Some(name) = part.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                let kind = route.path_kind(name).ok_or_else(|| {
                    Error::Schema(format!("missing OpenAPI path type for {name}"))
                })?;
                params.push(parameter(name, "path", true, path_schema(kind)));
            }
        }
        let write = route.method != Method::GET;
        if let Some(hook) = route.webhook() {
            let scheme = format!("webhook.{}", route.name);
            operation["security"] = json!([{(scheme):[]}]);
            operation["x-webhook"] = json!({"rawBody":true});
            // The path is fixed. The first header is the security scheme.
            params.clear();
            for name in hook.headers.iter().skip(1) {
                params.push(parameter(
                    name,
                    "header",
                    true,
                    json!({"type":"string","minLength":1}),
                ));
            }
        } else if route.api_token() {
            operation["security"] = json!([{"apiToken":[]}]);
        } else if accounts.is_some() {
            let session_required = write
                || route.organization_kind().is_some()
                || matches!(self, Self::Service(api) if !api.public);
            operation["security"] = if session_required {
                json!([{"session":[]}])
            } else {
                json!([{},{"session":[]}])
            };
        }
        if write && !route.api_token() && route.webhook().is_none() {
            params.push(parameter("X-CSRF-Token","header",true,json!({"type":"string","description":"Use csrf from the current session response."})));
            params.push(parameter(
                "Origin",
                "header",
                true,
                json!({"type":"string","format":"uri"}),
            ));
        }
        if matches!(self, Self::List { .. }) || matches!(self,Self::Service(api) if api.paged) {
            params.push(parameter(
                "page",
                "query",
                false,
                json!({"type":"integer","minimum":1,"maximum":u32::MAX,"default":1}),
            ));
        }
        match self {
            Self::Service(api) => {
                params.extend(api.query.iter().map(service_query));
                if api.conditional {
                    params.push(parameter(
                        "If-None-Match",
                        "header",
                        false,
                        json!({"type":"string"}),
                    ));
                }
                for header in &api.headers {
                    let mut schema = json!({"type":"string","pattern":"^[ -~]*$"});
                    if let Some(limit) = header.max_len {
                        schema["maxLength"] = limit.into();
                    }
                    params.push(parameter(header.name, "header", header.required, schema));
                }
                if let Some(schema) = api.input.as_ref().map(|input| input.document()) {
                    operation["requestBody"] = body("application/json", schema.clone());
                    #[cfg(feature = "images")]
                    if route.body == BodyKind::CommandImage {
                        let mut multipart = body(
                            "multipart/form-data",
                            json!({"type":"object","required":["file","data"],"additionalProperties":false,
                            "properties":{"file":{"type":"string","format":"binary"},"data":schema}}),
                        );
                        multipart["content"]["multipart/form-data"]["encoding"] = json!({"file":{"contentType":"image/jpeg, image/png"},"data":{"contentType":"application/json"}});
                        operation["requestBody"] = multipart;
                    }
                }
            }
            Self::List { parameters, .. } => params.extend_from_slice(parameters),
            Self::Delete(fields) => {
                if let Some(f) = fields.iter().find(|f| f.kind == Kind::Revision) {
                    params.push(parameter(f.name, "query", true, revision()));
                }
            }
            #[cfg(feature = "images")]
            Self::CoverDelete => params.push(parameter("version", "query", true, revision())),
            #[cfg(feature = "files")]
            Self::FileDelete => params.push(parameter("version", "query", true, revision())),
            #[cfg(feature = "files")]
            Self::FilesReplace(slots) => {
                let mut properties = json!({"version":revision()});
                for slot in slots {
                    let file =
                        json!({"type":"string","format":"binary","x-max-bytes":slot.max_bytes});
                    properties[slot.slot] = if slot.max_count == 1 {
                        file
                    } else {
                        json!({"type":"array","minItems":1,"maxItems":slot.max_count,"items":file})
                    };
                }
                operation["description"] = "Replace only submitted slots together. Return new files and the updated owner revision.".into();
                operation["requestBody"] = body(
                    "multipart/form-data",
                    json!({
                        "type":"object","required":["version"],"minProperties":2,
                        "properties":properties,"additionalProperties":false
                    }),
                );
            }
            Self::Login
            | Self::Signup
            | Self::Reset
            | Self::Confirm
            | Self::EmailSignup
            | Self::EmailChange
            | Self::EmailConfirm => {
                let accounts = accounts
                    .ok_or_else(|| Error::Schema("authentication route without accounts".into()))?;
                operation["requestBody"] = body("application/json", self.credentials(accounts));
            }
            Self::Create(fields, hidden) => {
                operation["requestBody"] =
                    body("application/json", record(fields, Shape::Create(hidden)))
            }
            Self::Update(fields) => {
                operation["requestBody"] = body("application/json", record(fields, Shape::Patch))
            }
            Self::Action(fields) => {
                operation["requestBody"] = body("application/json", record(fields, Shape::Action))
            }
            #[cfg(feature = "images")]
            Self::CoverUpload => {
                let mut multipart = body(
                    "multipart/form-data",
                    json!({
                        "type":"object","required":["file","version"],"additionalProperties":false,
                        "properties":{"file":{"type":"string","format":"binary"},"version":revision()}
                    }),
                );
                multipart["content"]["multipart/form-data"]["encoding"] =
                    json!({"file":{"contentType":"image/jpeg, image/png"}});
                operation["requestBody"] = multipart;
            }
            _ => {}
        }
        operation["parameters"] = params.into();
        let mut responses = self.responses(accounts);
        #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
        match self {
            Self::Social(kind, step) => step.describe(
                *kind,
                accounts.ok_or(Error::Internal)?,
                &mut operation,
                &mut responses,
            ),
            Self::Methods(step) => step.describe(
                accounts.ok_or(Error::Internal)?,
                &mut operation,
                &mut responses,
            ),
            _ => {}
        }
        let may_hide_result = match self {
            Self::Create(..) | Self::Update(_) | Self::Action(_) => true,
            #[cfg(feature = "images")]
            Self::CoverUpload => true,
            #[cfg(feature = "files")]
            Self::FilesReplace(_) => true,
            _ => false,
        };
        if may_hide_result {
            responses["204"] = json!({"description":"Operation committed; result is outside the caller's read scope"});
        }
        for status in ["400", "403", "404", "408", "500", "503"] {
            responses[status] = json!({"$ref":"#/components/responses/Problem"});
        }
        if accounts.is_some() && route.webhook().is_none() {
            responses["401"] = json!({"$ref":"#/components/responses/Unauthorized"});
        }
        if write {
            for status in ["413", "415"] {
                responses[status] = json!({"$ref":"#/components/responses/Problem"});
            }
        }
        // Custom read handlers can validate query values or reject a
        // report that conflicts with the current business state.
        if write || matches!(self, Self::Service(_)) {
            for status in ["409", "422"] {
                responses[status] = json!({"$ref":"#/components/responses/Problem"});
            }
        }
        if matches!(
            self,
            Self::Login
                | Self::Signup
                | Self::Reset
                | Self::Confirm
                | Self::EmailSignup
                | Self::EmailChange
                | Self::EmailConfirm
        ) {
            responses["429"] = json!({"$ref":"#/components/responses/RateLimited"});
        }
        operation["responses"] = responses;
        if matches!(self, Self::Service(api) if api.guest.is_some()) {
            operation["x-guest"] = true.into();
        }
        if let Self::Service(api) = self
            && let Some((requests, window)) = api.rate_limit
        {
            operation["responses"]["429"] = json!({"$ref":"#/components/responses/RateLimited"});
            operation["x-rate-limit"] = json!({
                "requests": requests,
                "windowSeconds": window.as_secs_f64(),
                "scope": if api.guest.is_some() { "session" } else { "account" },
                "storage": "application-instance"
            });
        }
        Ok(operation)
    }
}
