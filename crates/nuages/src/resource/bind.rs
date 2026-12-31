use serde_json::{Value, json};

use super::{Policy, Resource};
use crate::{
    Error, FieldError, Result,
    auth::Actor,
    data::{Assignment, Field, Kind, Model, Revision, TextRule},
    input::{self, Fields},
};

pub(super) struct Bound<M> {
    pub changes: Vec<Assignment<M>>,
    pub input: crate::Values,
    pub previous: crate::Values,
}

pub(super) fn expected(input: &Fields, form: bool, name: Option<&str>) -> Result<Option<Revision>> {
    let Some(name) = name else { return Ok(None) };
    let value = input
        .get(name)
        .ok_or_else(|| Error::field(name, "required"))?;
    let number = if form {
        value.as_str().and_then(|s| input::positive_int(s).ok())
    } else {
        value.as_i64()
    };
    let version = number
        .and_then(|n| Revision::new(n).ok())
        .ok_or_else(|| Error::field(name, "invalid_version"))?;
    Ok(Some(version))
}

fn blank_choice(field: &Field) -> bool {
    // A link cannot be an empty string. Clearing a nullable URL in an HTML
    // form therefore has exactly one meaning, including on an edit.
    (field.allows_blank() || field.kind == Kind::Binary)
        && field.nullable
        && field.readable
        && field.text_format != Some(crate::data::TextFormat::Url)
}

// Browsers normalize textarea line endings during form submission. Compare
// logical breaks without losing a trailing newline or allocating a second copy.
fn form_chars(text: &str) -> impl Iterator<Item = char> {
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || match chars.next()? {
        '\r' => {
            let _ = chars.next_if_eq(&'\n');
            Some('\n')
        }
        ch => Some(ch),
    })
}

// Only HTML controls encode null as an empty string. JSON null, empty text
// and booleans are already distinct and go straight to the scalar decoder.
fn decode_form<M: Model>(
    field: &Field,
    wire: &str,
    value: &Value,
    input: &Fields,
    row: Option<&M>,
    rule: Option<TextRule>,
) -> std::result::Result<Value, FieldError> {
    let invalid_type = || FieldError::new(field.name, "invalid_type");
    let text = value.as_str().ok_or_else(invalid_type)?;
    if blank_choice(field) {
        let name = format!("{wire}:blank");
        let clear = match input.get(&name) {
            Some(mode) if mode == "null" => true,
            Some(mode) if mode == "empty" => false,
            Some(_) => return Err(FieldError::new(&name, "invalid_value")),
            // Older forms have just the text control. Preserve an existing
            // NULL, while clearing an existing string to the empty string.
            None => text.is_empty() && row.is_none_or(|m| m.value(field).is_null()),
        };
        if text.is_empty() && clear {
            return Ok(Value::Null);
        }
    } else if field.nullable && text.is_empty() {
        return Ok(Value::Null);
    }
    if matches!(field.kind, Kind::Pg(_)) {
        let json: Value =
            serde_json::from_str(text).map_err(|_| FieldError::new(field.name, "invalid_value"))?;
        return decode(field, &json, rule);
    }
    if field.kind == Kind::Document {
        let value = text
            .parse::<crate::JsonDocument>()
            .map_err(|_| FieldError::new(field.name, "invalid_value"))?
            .into_value();
        return Ok(if field.nullable {
            crate::JsonDocument::wrap(value)
        } else {
            value
        });
    }
    if field.kind == Kind::Float {
        return crate::forms::float_input(field, text);
    }
    if field.numeric_integer {
        return field.integer_input(text).map(Value::from);
    }
    if field.kind == Kind::Bool {
        return form_bool(field, value);
    }
    // Compare logical line breaks before enforcing the stored length limit.
    if field.readable
        && field.kind == Kind::Text
        && text.contains(['\r', '\n'])
        && let Some(original) = row
            .map(|m| m.value(field))
            .or_else(|| field.default_value())
        && original
            .as_str()
            .is_some_and(|old| form_chars(old).eq(form_chars(text)))
    {
        return decode(field, &original, rule);
    }
    decode(field, value, rule)
}

pub(crate) fn form_bool(field: &Field, value: &Value) -> std::result::Result<Value, FieldError> {
    match value.as_str() {
        Some("on" | "true" | "1") => Ok(Value::Bool(true)),
        Some("false" | "0") => Ok(Value::Bool(false)),
        _ => Err(FieldError::new(field.name, "invalid_type")),
    }
}

// Called only for allowed inputs. The raw bound applies even when a view
// trims its control. HTML blank/null decisions precede the model codec.
pub(crate) fn prepare<'a>(
    field: &Field,
    value: &'a Value,
    trim: bool,
    rule: Option<TextRule>,
) -> std::result::Result<std::borrow::Cow<'a, Value>, FieldError> {
    if let Some(text) = value.as_str() {
        if let Some(rule) = rule {
            rule.check_raw(field.name, text)?;
        }
        if trim || rule.is_some_and(|r| r.trim) {
            return Ok(std::borrow::Cow::Owned(Value::String(
                text.trim().to_string(),
            )));
        }
    }
    Ok(std::borrow::Cow::Borrowed(value))
}

pub(crate) fn decode(
    field: &Field,
    value: &Value,
    rule: Option<TextRule>,
) -> std::result::Result<Value, FieldError> {
    let fail = |code| FieldError::new(field.name, code);
    if field.kind == Kind::Document {
        return Ok(value.clone());
    }
    if value.is_null() {
        return if field.nullable {
            Ok(Value::Null)
        } else {
            Err(fail("required"))
        };
    }
    match field.kind {
        Kind::Text => {
            let raw = value.as_str().ok_or_else(|| fail("invalid_type"))?;
            let normalized = rule.and_then(|r| r.normalized(raw));
            let s = normalized.as_deref().unwrap_or(raw);
            if s.is_empty() && !field.allows_blank() {
                return Err(fail("blank"));
            }
            if s.contains('\0') {
                return Err(fail("invalid_value"));
            }
            if let Some(limit) = field.max_len
                && s.chars().count() > limit
            {
                return Err(fail("too_long").with_params(json!({"max":limit})));
            }
            if let Some(rule) = rule {
                rule.canonical(s).map_err(fail)?;
            }
            if let Some(text) = normalized {
                return Ok(Value::String(text));
            }
        }
        Kind::Integer => {
            field.parse_integer(value)?;
        }
        Kind::WideDecimal { precision, scale }
            if value
                .as_str()
                .is_some_and(|s| crate::data::parse_wide(s, precision, scale).is_ok()) => {}
        Kind::Float if value.as_f64().is_some_and(f64::is_finite) => {}
        Kind::Binary
            if value
                .as_str()
                .is_some_and(|s| s.parse::<crate::Binary>().is_ok()) => {}
        Kind::Bool if value.is_boolean() => {}
        Kind::Pg(pg) => {
            return pg
                .normalize(value.clone(), false)
                .map_err(|_| fail("invalid_value"));
        }
        Kind::UuidRef | Kind::Date | Kind::LocalTime | Kind::UtcDateTime | Kind::Decimal { .. }
            if value.is_string() => {}
        Kind::Ref
            if value
                .as_str()
                .is_some_and(|s| input::positive_int(s).is_ok()) => {}
        _ => return Err(fail("invalid_type")),
    }
    Ok(value.clone())
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// An unauthorized name fails the *whole* change before we validate values.
    /// A submitted secret or a hidden column never appears in a field error.
    pub(super) fn bind(
        &self,
        actor: &Actor,
        row: Option<&M>,
        input: &Fields,
        form: bool,
    ) -> Result<Bound<M>> {
        self.bind_selected(actor, row, input, form, None)
    }

    /// List editors submit a partial set of HTML controls. Missing values,
    /// including booleans, must not rewrite unrelated columns.
    pub(super) fn bind_selected(
        &self,
        actor: &Actor,
        row: Option<&M>,
        input: &Fields,
        form: bool,
        columns: Option<&[&Field]>,
    ) -> Result<Bound<M>> {
        let create = row.is_none();
        let fields = Self::access(Some(actor), row);
        let extra = self.rules.inputs(create);
        let accepts = |f: &Field| {
            columns.is_none_or(|allowed| allowed.contains(&f))
                && fields.permits_input(f, create)
                && self.rules.options(f).writable(f, create)
        };
        if input.keys().any(|key| {
            if columns.is_none() && extra.is_some_and(|e| e.accepts(key)) {
                return false;
            }
            let blank = key.strip_suffix(":blank").filter(|_| form);
            let search = key.strip_suffix(":q").filter(|_| form);
            !M::FIELDS.iter().any(|f| {
                if !create && f.kind == Kind::Revision {
                    key == if form { "version" } else { f.name }
                } else {
                    let name = self.input_name(f);
                    name == blank.or(search).unwrap_or(key)
                        && accepts(f)
                        && (search.is_none() || self.has_picker(f))
                        && (blank.is_none()
                            || (blank_choice(f)
                                && !self.rules.options(f).control.select()
                                && self.rules.options(f).readable(f)
                                && input.contains_key(name)))
                }
            })
        }) {
            return Err(Error::Forbidden);
        }
        let mut errors = vec![];
        let mut values = vec![];
        let mut normalized = crate::Values::default();
        let mut previous = crate::Values::default();
        for f in M::FIELDS {
            if create && f.from_actor {
                values.push(M::assignment(
                    f,
                    Value::String(actor.public_id().to_string()),
                )?);
            }
            let options = self.rules.options(f);
            if !accepts(f) {
                // A row policy cannot turn an explicit business requirement
                // into an optional check just by hiding the control.
                if options.required(create)
                    || (create && f.create && !f.from_actor && f.required_on_create())
                {
                    return Err(Error::Forbidden);
                }
                continue;
            }
            let name = self.input_name(f);
            let nested = self.is_nested(f);
            let field = options.descriptor(f, false, nested);
            let submitted = input.get(name);
            // A revoked choice cannot be re-emitted as a key. Keep the
            // relation by omission, distinct from explicitly clearing it.
            let picker = self.has_picker(f);
            if form && !create && picker && submitted.is_none_or(|v| v == "keep") {
                if options.required(false) {
                    errors.push(f.input_error(FieldError::new(name, "required")));
                }
                continue;
            }
            // A write-only control starts blank. A missing control also means
            // keep, even for a non-null boolean rendered by an older form.
            // Access checks above still apply to every submitted key.
            if form && !create && !picker && !field.readable && submitted.is_none_or(|v| v == "") {
                if options.required(false) || extra.is_some_and(|form| form.confirms(name)) {
                    errors.push(f.input_error(FieldError::new(name, "required")));
                }
                continue;
            }
            // Dynamic defaults have no prefilled browser value. Do not try
            // to parse the untouched empty control as a UUID or timestamp.
            if form
                && create
                && field.generated_on_omission()
                && !field.nullable
                && !field.allows_blank()
                && !options.required(true)
                && submitted.is_some_and(|v| v == "")
            {
                continue;
            }
            let rule = M::text_rule(f.name);
            let decoded = if let Some(submitted) = submitted {
                let result = prepare(&field, submitted, options.trim, rule).and_then(|v| {
                    let value = v.as_ref();
                    if form && options.control.select() && field.nullable && value == "" {
                        Ok(Value::Null)
                    } else if form {
                        decode_form(&field, name, value, input, row, rule)
                    } else {
                        decode(&field, value, rule)
                    }
                });
                result.and_then(|v| {
                    field.check_input(&v, M::validator(f.name))?;
                    options.control.allowed(Some(actor))(name, v)
                })
            } else if form
                && columns.is_none()
                && f.kind == Kind::Bool
                && !f.nullable
                && !options.required(create)
            {
                field
                    .check_input(&Value::Bool(false), M::validator(f.name))
                    .map(|()| Value::Bool(false))
            } else {
                if options.required(create)
                    || (create || (form && columns.is_none())) && f.required_on_create()
                {
                    errors.push(f.input_error(FieldError::new(name, "required")));
                } else if create && let Some(error) = f.check_null(name, M::validator(f.name)) {
                    errors.push(error);
                }
                continue;
            };
            match decoded {
                Ok(v) => {
                    if extra.is_some() || self.writers.custom(create) || picker || nested {
                        normalized.0.insert(name.into(), v.clone());
                    }
                    // Only inputs accepted by the row policy reach this point.
                    // A stored reference could disclose an inaccessible target.
                    if let Some(current) = row
                        && self.writers.custom(false)
                        && self.readable(f)
                        && !f.kind.is_ref()
                    {
                        previous.0.insert(name.into(), current.value(f));
                    }
                    // Only original model fields are assignable. Options never
                    // change the identity used for SQL or business auditing.
                    let assignment = if rule.is_some() {
                        Assignment::from_decoded(f, v)
                    } else {
                        M::assignment(f, v)
                    };
                    match assignment {
                        Ok(change) => values.push(change),
                        Err(Error::Invalid(_)) => {
                            errors.push(f.input_error(FieldError::new(name, "invalid_value")))
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(mut e) => {
                    if e.path.first().is_some_and(|s| s == f.name) {
                        e.path[0] = name.into();
                    }
                    errors.push(f.input_error(e))
                }
            }
        }
        // A list edit submits only its declared columns. Omitted controls
        // must stay absent, even checkboxes that a full form maps to false.
        // Form-wide checks below still see the submitted model fields.
        if columns.is_none()
            && let Some(extra) = extra
        {
            extra.collect(input, form, Some(actor), &mut normalized, &mut errors);
        }
        if !errors.is_empty() {
            return Err(Error::Validation(errors));
        }
        if let Some(extra) = extra {
            normalized = extra.finish(normalized)?;
        }
        Ok(Bound {
            changes: values,
            input: normalized,
            previous,
        })
    }

    pub(super) fn form_fields(&self, actor: &Actor, row: Option<&M>) -> Vec<Value> {
        self.form_fields_with(actor, row, &Self::access(Some(actor), row))
    }

    pub(super) fn form_fields_with(
        &self,
        actor: &Actor,
        row: Option<&M>,
        mask: &super::FieldAccess<M>,
    ) -> Vec<Value> {
        let create = row.is_none();
        M::FIELDS
            .iter()
            .filter(|f| mask.permits_input(f, create) && self.rules.options(f).writable(f, create))
            .map(|model| {
                let options = self.rules.options(model);
                let name = self.input_name(model);
                let f = &options.descriptor(model, false, self.is_nested(model));
                let confirmed = self.rules.inputs(create).is_some_and(|form| form.confirms(name));
                let hidden_edit = !create && !f.readable;
                let required = confirmed || if hidden_edit {
                    options.required(false)
                } else {
                    !f.nullable && !f.allows_blank() && (!create || !f.generated_on_omission() || options.required(true)) && (f.kind != Kind::Bool || options.required(create))
                };
                let initial = if f.readable {
                    row.map(|m| m.value(f)).or_else(|| f.default_value())
                } else {
                    None
                };
                let initial = initial.map(|v| super::html_value(f, v));
                let multiline = f.multiline
                    || initial
                        .as_ref()
                        .and_then(Value::as_str)
                        .is_some_and(|text| text.contains(['\r', '\n']));
                let widget = match f.kind {
                    Kind::Bool if hidden_edit || f.nullable || options.required(create) => "tristate",
                    Kind::Bool => "checkbox",
                    _ if !f.readable && !options.plain_entry(model) => "password",
                    Kind::Date if options.plain_entry(model) => "date",
                    Kind::Document | Kind::Pg(_) => "textarea",
                    Kind::Text if multiline => "textarea",
                    _ => crate::forms::text_widget(f),
                };
                let mut field = json!({
                    "name":name, "widget":widget, "label":(f.label!=name).then_some(f.label),
                    "initial":initial, "nullable":f.nullable && !confirmed, "write_only":!f.readable,
                    "required":required, "keep_if_blank":hidden_edit && !required,
                });
                // Only editable controls survive the actor/row checks above.
                // Never attach a stored initial or a hidden model field.
                if !confirmed && options.may_redisplay(model, name) {
                    field["redisplay_input"] = true.into();
                }
                if f.literal_default.is_some() && f.readable {
                    field["defaulted"] = true.into();
                }
                match f.kind {
                    Kind::UuidRef => {
                        field["placeholder"] = "123e4567-e89b-42d3-a456-426614174000".into()
                    }
                    Kind::WideDecimal { scale, .. } | Kind::Decimal { scale, .. } => {
                        field["placeholder"] = if scale == 0 {
                            "0".into()
                        } else {
                            format!("0.{}", "0".repeat(scale.into())).into()
                        }
                    }
                    Kind::Date => field["placeholder"] = "2027-05-03".into(),
                    Kind::LocalTime => field["placeholder"] = "19:30:00".into(),
                    Kind::UtcDateTime => field["placeholder"] = "2027-05-03T19:30:00+09:00".into(),
                    _ => {}
                }
                options.control.render(Some(actor), &mut field);
                if blank_choice(f) && !confirmed && !options.control.select() {
                    field["blank_name"] = format!("{name}:blank").into();
                    field["blank_mode"] = if field["initial"].is_null() {
                        "null"
                    } else {
                        "empty"
                    }
                    .into();
                }
                field
            })
            .chain(
                self.rules
                    .inputs(create)
                    .into_iter()
                    .flat_map(|form|form.widgets(Some(actor))),
            )
            .collect()
    }
}

#[test]
fn optional_reference_clears_on_empty_form_input_and_still_requires_a_positive_key() {
    use crate::data::{Key, Ref};

    #[derive(Model)]
    #[model(name = "agenda.Event", table = "agenda_event")]
    #[schema(fields(id, host))]
    struct Event {
        id: Key<Self>,
        #[column(on_delete = SetNull)]
        host: Option<Ref<crate::User>>,
    }

    let host = Event::HOST.field();
    let form =
        |text: &str| decode_form::<Event>(host, "host", &json!(text), &Fields::new(), None, None);
    assert_eq!(form("").unwrap(), Value::Null);
    assert_eq!(form("7").unwrap(), "7");
    assert!(form("0").is_err());
    assert!(decode(host, &json!(""), None).is_err());
    assert_eq!(decode(host, &Value::Null, None).unwrap(), Value::Null);
}
