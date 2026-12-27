//! One level of independent input rows. Browser slot numbers survive blank
//! rows and redisplay, but never become data or imply a record identity.
use super::{Actor, Error, FieldError, Fields, Form, Result, Value, Values, json, valid_name};
use std::collections::{BTreeMap, BTreeSet};

type Rows = BTreeMap<usize, Fields>;

/// A validated row as seen by a collection check.
pub struct FormRow {
    group: &'static str,
    index: usize,
    values: Values,
}

impl FormRow {
    /// Zero-based JSON position or original HTML slot, including any gaps.
    pub fn index(&self) -> usize {
        self.index
    }
    pub fn values(&self) -> &Values {
        &self.values
    }
    /// Attach an issue to this row. Use an empty field for the whole row.
    pub fn error(&self, field: &str, code: &'static str) -> Error {
        Error::Validation(vec![locate(
            self.group,
            self.index,
            FieldError::new(field, code),
        )])
    }
}

fn locate(group: &str, index: usize, mut error: FieldError) -> FieldError {
    error
        .path
        .splice(..0, [group.to_owned(), index.to_string()]);
    error
}

/// Input-only array of forms. JSON uses `{"lines":[{"sku":"x"}]}` and HTML
/// uses `lines.0.sku=x`. Only a completely empty new HTML row is skipped.
/// An omitted optional group stays absent, while an explicit JSON empty
/// array or a submitted group of blank HTML rows yields an empty list.
/// Nested formsets and model-backed writes are outside this declaration.
#[derive(Clone)]
pub struct FormSet {
    pub(super) name: &'static str,
    pub(super) row: Form,
    label: &'static str,
    min: usize,
    max: Option<usize>,
    extra: usize,
    checks: Vec<fn(&[FormRow]) -> Result<()>>,
}

impl FormSet {
    pub fn new(name: &'static str, row: Form) -> Self {
        Self {
            name,
            row,
            label: name,
            min: 0,
            max: None,
            extra: 1,
            checks: vec![],
        }
    }
    pub fn label(mut self, label: &'static str) -> Self {
        self.label = label;
        self
    }
    /// Require this many submitted rows after skipping blank HTML slots.
    pub fn min_rows(mut self, minimum: usize) -> Self {
        self.min = minimum;
        self
    }
    pub fn max_rows(mut self, maximum: usize) -> Self {
        self.max = Some(maximum);
        self
    }
    /// Initial number of HTML slots, clamped to the declared row bounds.
    /// This does not limit submissions.
    pub fn extra(mut self, count: usize) -> Self {
        self.extra = count;
        self
    }
    /// Run a collection rule once every row has passed its own checks.
    /// The application decides how to treat duplicates. Return
    /// [FormRow::error] to preserve the original slot on a failing row.
    pub fn validate_with(mut self, check: fn(&[FormRow]) -> Result<()>) -> Self {
        self.checks.push(check);
        self
    }

    fn validate(&self) -> Result<()> {
        if !valid_name(self.name)
            || self.label.trim().is_empty()
            || self.row.fields.is_empty()
            || self.max.is_some_and(|n| n < self.min)
        {
            return Err(Error::Schema(format!("invalid formset {}", self.name)));
        }
        self.row.validate(&[])
    }

    pub(super) fn describe(
        &self,
        fields: &mut Fields,
        required: &mut Vec<&'static str>,
    ) -> Result<()> {
        let mut shape = json!({"type":"array", "title":self.label, "items":self.row.schema()?});
        if self.min > 0 {
            required.push(self.name);
            shape["minItems"] = self.min.into();
        }
        if let Some(max) = self.max {
            shape["maxItems"] = max.into();
        }
        fields.insert(self.name.into(), shape);
        Ok(())
    }

    fn html_rows(&self, fields: &Fields) -> Rows {
        // Never allocate slots up to an untrusted index.
        let mut rows = Rows::new();
        for (key, value) in fields {
            if let Some((name, index, field)) = parts(key)
                && name == self.name
            {
                rows.entry(index)
                    .or_default()
                    .insert(field.to_owned(), value.clone());
            }
        }
        rows
    }

    fn blank(&self, fields: &Fields) -> bool {
        fields.iter().all(|(name, value)| {
            let Some(input) = self.row.fields.iter().find(|i| i.field.name == name) else {
                // Even an empty unknown field must go through the binder.
                return false;
            };
            let blank = |v: &Value| {
                v.as_str()
                    .is_some_and(|s| s.is_empty() || (input.trim && s.trim().is_empty()))
            };
            match value {
                Value::Array(items) => items.iter().all(blank),
                _ => blank(value),
            }
        })
    }

    pub(super) fn collect(
        &self,
        fields: &Fields,
        html: bool,
        actor: Option<&Actor>,
        values: &mut Values,
        errors: &mut Vec<FieldError>,
    ) -> Result<()> {
        if html {
            let slots = self.html_rows(fields);
            if slots.is_empty() && self.min == 0 {
                return Ok(());
            }
            self.check_rows(
                slots
                    .iter()
                    .filter(|(_, row)| !self.blank(row))
                    .map(|(&index, row)| (index, Some(row))),
                true,
                actor,
                values,
                errors,
            )
        } else {
            let rows = match fields.get(self.name) {
                Some(Value::Array(rows)) => rows.as_slice(),
                None if self.min == 0 => return Ok(()),
                None => &[],
                _ => {
                    errors.push(FieldError::new(self.name, "invalid_type"));
                    return Ok(());
                }
            };
            self.check_rows(
                rows.iter().map(Value::as_object).enumerate(),
                false,
                actor,
                values,
                errors,
            )
        }
    }

    fn check_rows<'a>(
        &self,
        entries: impl Iterator<Item = (usize, Option<&'a Fields>)>,
        html: bool,
        actor: Option<&Actor>,
        values: &mut Values,
        errors: &mut Vec<FieldError>,
    ) -> Result<()> {
        let before = errors.len();
        let mut rows = vec![];
        let mut count = 0;
        for (index, fields) in entries {
            count += 1;
            if let Some(max) = self.max
                && count > max
            {
                errors.push(
                    FieldError::new(self.name, "too_many_rows").with_params(json!({"max":max})),
                );
                return Ok(());
            }
            let Some(fields) = fields else {
                errors.push(locate(
                    self.name,
                    index,
                    FieldError::new("", "invalid_type"),
                ));
                continue;
            };
            match self.row.bind(fields, html, actor) {
                Ok(values) => rows.push(FormRow {
                    group: self.name,
                    index,
                    values,
                }),
                Err(Error::Validation(issues)) if !issues.is_empty() => {
                    errors.extend(issues.into_iter().map(|e| locate(self.name, index, e)))
                }
                Err(e) => return Err(e),
            }
        }
        if count < self.min {
            let code = if self.min == 1 {
                "required"
            } else {
                "too_few_rows"
            };
            errors.push(FieldError::new(self.name, code).with_params(json!({"min":self.min})));
        }
        if errors.len() != before {
            return Ok(());
        }
        for check in &self.checks {
            match check(&rows) {
                Ok(()) => (),
                Err(Error::Validation(issues)) if !issues.is_empty() => {
                    errors.extend(issues);
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
        values.0.insert(
            self.name.into(),
            Value::Array(
                rows.into_iter()
                    .map(|r| Value::Object(r.values.0))
                    .collect(),
            ),
        );
        Ok(())
    }
}

/// Accept only canonical decimal positions. Reserve room for the visible
/// one-based row number and reject aliases such as 00 or +1.
pub(super) fn parts(key: &str) -> Option<(&str, usize, &str)> {
    let (name, path) = key.split_once('.')?;
    let (slot, field) = path.split_once('.')?;
    if slot.is_empty()
        || (slot.starts_with('0') && slot != "0")
        || !slot.as_bytes()[0].is_ascii_digit()
        || field.is_empty()
        || field.contains('.')
    {
        return None;
    }
    let index = slot.parse::<usize>().ok()?;
    index.checked_add(1)?;
    Some((name, index, field))
}

impl Form {
    pub(crate) fn validate_standalone(&self) -> Result<()> {
        self.validate_fields(&[])?;
        let mut names = BTreeSet::new();
        for set in &self.formsets {
            if self.accepts(set.name) || !names.insert(set.name) {
                return Err(Error::Schema(format!("duplicate input {}", set.name)));
            }
            set.validate()?;
        }
        Ok(())
    }

    pub(super) fn accepts_row(&self, key: &str, html: bool) -> bool {
        let name = if html {
            let Some((name, _, _)) = parts(key) else {
                return false;
            };
            name
        } else {
            key
        };
        self.formsets.iter().any(|s| s.name == name)
    }

    /// Parent checks and async handlers see a compact JSON-like array.
    /// Only their errors need mapping back to the original HTML slots.
    pub(crate) fn row_positions(&self, fields: &Fields, mut error: Error) -> Error {
        if let Error::Validation(issues) = &mut error {
            for set in &self.formsets {
                let slots = std::cell::LazyCell::new(|| {
                    set.html_rows(fields)
                        .into_iter()
                        .filter(|(_, row)| !set.blank(row))
                        .map(|(index, _)| index)
                        .collect::<Vec<_>>()
                });
                for issue in issues.iter_mut() {
                    if let [group, position, ..] = issue.path.as_mut_slice()
                        && group == set.name
                        && let Ok(compact) = position.parse::<usize>()
                        && let Some(index) = slots.get(compact)
                    {
                        *position = index.to_string();
                    }
                }
            }
        }
        error
    }

    /// Reuse the row widgets, conditional required controls, redaction and
    /// error summary used by the model-backed editor. Slots are local to a
    /// group and are not evidence of a saved child.
    pub(crate) fn layout_rows(&self, layout: &mut Value, fields: &Fields, actor: Option<&Actor>) {
        if self.formsets.is_empty() {
            return;
        }
        let mut groups = Vec::new();
        for set in &self.formsets {
            let mut slots = set.html_rows(fields);
            for index in 0..set.extra.max(set.min).min(set.max.unwrap_or(usize::MAX)) {
                slots.entry(index).or_default();
            }
            let mut issues = BTreeMap::<usize, Vec<Value>>::new();
            if let Some(errors) = layout["errors"].as_array_mut() {
                errors.retain_mut(|error| {
                    if error["path"][0] == set.name
                        && let Some(index) = error["path"][1].as_str().and_then(|s| s.parse().ok())
                        && slots.contains_key(&index)
                        && let Some(path) = error["path"].as_array_mut()
                    {
                        path.drain(..2);
                        issues.entry(index).or_default().push(error.take());
                        return false;
                    }
                    true
                });
            }
            let widgets: Vec<_> = set.row.widgets(actor).collect();
            let rows = slots.into_iter().map(|(index, mut values)| {
                values.retain(|name, _| set.row.fields.iter().any(|i| i.field.readable && i.field.name == name));
                json!({"index":index, "fields":widgets, "values":values, "errors":issues.remove(&index)})
            }).collect::<Vec<_>>();
            groups.push(json!({"name":set.name,"label":set.label,"formset":true,"rows":rows}));
        }
        layout["inlines"] = groups.into();
    }
}
