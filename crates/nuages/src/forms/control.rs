//! Rendering hints and the finite set of wire values belong to the same
//! input declaration. A template changes presentation only.
use super::{Actor, Error, Field, FieldError, Kind, Result, TextRule, Value, bind, json};
use std::collections::BTreeSet;

type Choices = &'static [(&'static str, &'static str)];
type Provider = fn(Option<&Actor>) -> Vec<(String, String)>;

#[derive(Clone, Default)]
pub(crate) struct Control {
    pub help: Option<&'static str>,
    pub widget: Option<&'static str>,
    pub choices: Option<Choices>,
    pub provider: Option<Provider>,
    pub files: Option<crate::FileChoices>,
}

impl Control {
    /// An explicitly restricted list or an actor-aware provider takes precedence.
    /// The underlying enum codec still checks every submitted value.
    pub fn inherit_choices(&mut self, field: &Field) {
        if !self.select()
            && field.readable
            && !matches!(field.name, "password" | "password_confirm" | "token")
            && let Some(crate::data::TextFormat::Choices(entries)) = field.text_format
        {
            self.choices = Some(entries);
        }
    }

    pub fn select(&self) -> bool {
        self.choices.is_some() || self.provider.is_some() || self.files.is_some()
    }

    pub fn validate(&self, field: &Field, trim: bool, rule: Option<TextRule>) -> Result<()> {
        let invalid = |reason: &str| Error::Schema(format!("{}: {reason}", field.name));
        if self.help.is_some_and(|s| s.trim().is_empty()) {
            return Err(invalid("expected nonempty help text"));
        }
        if self
            .widget
            .is_some_and(|s| s.trim().is_empty() || s == "fields.html" || s == "nuages/fields.html")
        {
            return Err(invalid("select a widget template"));
        }
        if (self.widget.is_some() || self.select())
            && (!field.readable || matches!(field.name, "password" | "password_confirm" | "token"))
        {
            return Err(invalid("secret inputs cannot customize widgets or choices"));
        }
        if self.select() && (!matches!(field.kind, Kind::Text | Kind::Integer) || field.multiline) {
            return Err(invalid("choices need a single-line text or integer input"));
        }
        if let Some(files) = &self.files {
            if self.choices.is_some()
                || self.provider.is_some()
                || field.text_format != Some(crate::data::TextFormat::FilePath)
                || files.paths().is_empty()
                || files
                    .paths()
                    .iter()
                    .any(|p| field.validate_text(p.as_str()).is_err())
            {
                return Err(invalid(
                    "file_choices requires a nonempty, exclusive set of FilePath values within max_len",
                ));
            }
        }
        if let Some(choices) = self.choices {
            if choices.is_empty() || self.provider.is_some() {
                return Err(invalid("declare one nonempty choice list or one provider"));
            }
            let mut keys = BTreeSet::new();
            for &(key, label) in choices {
                if key.is_empty()
                    || ((trim || rule.is_some_and(|r| r.trim)) && key.trim() != key)
                    || !keys.insert(key)
                    || label.trim().is_empty()
                    || rule.is_some_and(|r| r.check_raw(field.name, key).is_err())
                    || if field.numeric_integer {
                        field.integer_input(key).is_err()
                    } else {
                        !bind::decode(field, &json!(key), rule).is_ok_and(|v| v == key)
                    }
                {
                    return Err(invalid(
                        "choices need distinct valid values and visible labels",
                    ));
                }
            }
        }
        Ok(())
    }

    // Rendering owns its labels. Binding needs only membership and should
    // never clone the entire file catalog to check a single submission.
    fn options(&self, actor: Option<&Actor>) -> Option<Vec<(String, String)>> {
        if let Some(files) = &self.files {
            return Some(
                files
                    .paths()
                    .iter()
                    .map(|p| (p.to_string(), p.to_string()))
                    .collect(),
            );
        }
        if let Some(provider) = self.provider {
            return Some(provider(actor));
        }
        self.choices.map(|pairs| {
            pairs
                .iter()
                .map(|&(key, label)| (key.to_owned(), label.to_owned()))
                .collect()
        })
    }

    // Evaluate a dynamic provider once even for repeated controls.
    pub fn allowed(
        &self,
        actor: Option<&Actor>,
    ) -> impl Fn(&str, Value) -> std::result::Result<Value, FieldError> {
        let provided = self.provider.map(|get| get(actor));
        move |name, value| {
            if !self.select() || value.is_null() {
                return Ok(value);
            }
            let number = value.as_i64().map(|n| n.to_string());
            let wire = value
                .as_str()
                .or(number.as_deref())
                .ok_or_else(|| FieldError::new(name, "invalid_value"))?;
            let ok = if let Some(files) = &self.files {
                files
                    .paths()
                    .binary_search_by(|p| p.as_str().cmp(wire))
                    .is_ok()
            } else if let Some(options) = provided.as_ref() {
                options.iter().any(|(key, _)| key == wire)
            } else {
                self.choices
                    .is_some_and(|choices| choices.iter().any(|(key, _)| *key == wire))
            };
            if ok {
                Ok(value)
            } else {
                Err(FieldError::new(name, "invalid_value"))
            }
        }
    }

    pub fn render(&self, actor: Option<&Actor>, field: &mut Value) {
        if let Some(help) = self.help {
            field["help"] = help.into();
        }
        if let Some(widget) = self.widget {
            field["template"] = widget.into();
        }
        if let Some(pairs) = self.options(actor) {
            field["widget"] = "select".into();
            #[cfg(feature = "i18n")]
            if self.choices.is_some() {
                field["static_choices"] = true.into();
            }
            field["options"] = pairs
                .into_iter()
                .map(|(value, label)| json!({"value":value,"label":label}))
                .collect();
        }
    }

    pub fn describe(&self, schema: &mut Value, nullable: bool) {
        if let Some(help) = self.help {
            schema["description"] = help.into();
        }
        if let Some(choices) = self.choices {
            let numeric = schema["type"] == "integer" || schema["type"][0] == "integer";
            let mut keys = choices
                .iter()
                .map(|&(key, _)| {
                    if numeric {
                        key.parse::<i64>()
                            .map(Value::from)
                            .unwrap_or_else(|_| json!(key))
                    } else {
                        json!(key)
                    }
                })
                .collect::<Vec<_>>();
            if nullable {
                keys.push(Value::Null);
            }
            schema["enum"] = keys.into();
        }
        // Never call a request-specific provider when generating public docs.
        if self.provider.is_some() || self.files.is_some() {
            schema["x-dynamic-choices"] = true.into();
        }
    }
}

#[cfg(feature = "i18n")]
impl super::Form {
    // A standalone formset shares the enclosing form's message scope.
    pub(crate) fn translation_rows(
        &self,
        scope: &'static str,
    ) -> std::collections::BTreeMap<&'static str, &'static str> {
        self.formsets.iter().map(|set| (set.name, scope)).collect()
    }

    pub(crate) fn translation_keys(&self, scope: &str, keys: &mut crate::i18n::Inventory) {
        for input in &self.fields {
            keys.input(
                scope,
                input.field.name,
                &input.control,
                input.required,
                input.field.max_len.is_some(),
            );
        }
        for set in &self.formsets {
            set.row.translation_keys(scope, keys);
        }
    }
}
