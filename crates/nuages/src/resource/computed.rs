//! Pure text projections for resource responses and admin display cells.
//! Both see only their declared, authorized inputs. Admin-only declarations
//! never become resource fields or writable values.
use super::{Admin, Field, Rules};
use serde_json::{Map, Value, json};

pub(super) struct ComputedText {
    pub(super) name: &'static str,
    pub(super) label: &'static str,
    pub(super) inputs: &'static [&'static str],
    pub(super) compute: fn(&Value) -> Option<String>,
}

impl ComputedText {
    pub(super) fn evaluate(&self, projected: &Value) -> Option<String> {
        let mut selected = Map::new();
        for &name in self.inputs {
            let value = projected.get(name).filter(|v| !v.is_null())?;
            selected.insert(name.into(), value.clone());
        }
        (self.compute)(&Value::Object(selected))
    }
}

impl<M> Admin<M> {
    /// Append a read-only text cell to the admin list and detail view.
    /// Input names follow aliases, as in [super::Schema::computed_text].
    /// They must be selected admin columns. The function receives only the
    /// named values after field, row and relationship checks, including
    /// picker labels in place of keys. Missing or null inputs skip the cell.
    ///
    /// Return plain text (escaped by the template) or None. Use a pure
    /// function without I/O. The translation key is `field.<name>`.
    /// Neither the API nor a custom download gains a new record field.
    pub fn computed_text(
        mut self,
        name: &'static str,
        label: &'static str,
        inputs: &'static [&'static str],
        compute: fn(&Value) -> Option<String>,
    ) -> Self {
        self.computed.push(ComputedText {
            name,
            label,
            inputs,
            compute,
        });
        self
    }

    // Request-wide omissions suppress the heading as well. A row-specific
    // omission leaves the cell empty without shifting the remaining cells.
    pub(super) fn computed_headers<'a>(
        &'a self,
        rules: &'a Rules,
        columns: &'a [&Field],
    ) -> impl Iterator<Item = Value> + 'a {
        self.computed
            .iter()
            .filter(move |text| {
                text.inputs
                    .iter()
                    .all(|&input| columns.iter().any(|field| rules.name(field) == input))
            })
            .map(|text| json!({"name":text.name, "label":text.label}))
    }

    pub(super) fn computed_fields<'a>(
        &'a self,
        projected: &'a Value,
    ) -> impl Iterator<Item = Value> + 'a {
        self.computed.iter().filter_map(move |text| {
            text.evaluate(projected)
                .map(|value| json!({"name":text.name, "label":text.label, "value":value}))
        })
    }
}
