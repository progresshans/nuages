//! Per-application filters. Only a selected value enters application code.
//! No renderer state or markup-safety flag crosses the boundary.
use super::{HtmlValue, Renderer};
use crate::{Check, Error, Result, app::Registration};
use minijinja::Value;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

type Apply = dyn Fn(&Value) -> Result<Value> + Send + Sync;

pub(crate) struct Filter {
    name: String,
    site: Registration,
    apply: Box<Apply>,
}

impl Filter {
    pub(crate) fn new<I: DeserializeOwned, O: Serialize>(
        name: &str,
        site: Registration,
        callback: impl Fn(I) -> Result<O> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            site,
            apply: Box::new(move |value| {
                if value.is_undefined() {
                    return Err(Error::Internal);
                }
                let input = I::deserialize(value).map_err(|_| Error::Internal)?;
                // Normalize even a renderer-native safe string to plain data.
                // Use the same numeric precision rules as the page context.
                let output = serde_json::to_value(callback(input)?)?;
                Ok(Value::from_serialize(HtmlValue(&output)))
            }),
        }
    }
}

fn identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn reserved(name: &str) -> bool {
    // Locale filters are reserved even when a particular app omits i18n.
    name == "nuages"
        || name.starts_with("nuages_")
        || matches!(
            name,
            "local_url"
                | "local_number"
                | "local_date"
                | "local_time"
                | "local_instant"
                | "asset_url"
                | "t"
                | "tr"
                | "plural"
                | "field_label"
                | "label_or"
                | "error_message"
        )
}

impl Renderer {
    pub(crate) fn with_filters(
        mut self,
        filters: Vec<Filter>,
        issues: &mut Vec<Check>,
    ) -> Result<Self> {
        if filters.is_empty() {
            return Ok(self);
        }
        // Ask the configured engine so a new built-in cannot be shadowed.
        // The filter name is always data, never template source.
        let exists = self
            .env
            .compile_expression("candidate is filter")
            .map_err(|_| Error::Internal)?;
        let mut seen = BTreeMap::new();
        let before = issues.len();
        for filter in &filters {
            let name = filter.name.as_str();
            let issue = if !identifier(name) {
                Check::error(
                    "nuages.template_filter.name",
                    "Invalid template filter name.",
                    "Use an ASCII identifier starting with a letter or underscore.",
                )
            } else if reserved(name)
                || exists
                    .eval(serde_json::json!({"candidate":name}))
                    .map_err(|_| Error::Internal)?
                    .is_true()
            {
                Check::error(
                    "nuages.template_filter.reserved",
                    "Reserved template filter name.",
                    "Choose a name distinct from built-in and framework filters.",
                )
                .subject(name)
            } else if let Some(&original) = seen.get(name) {
                Check::error(
                    "nuages.template_filter.duplicate",
                    "Duplicate template filter.",
                    "Give filters from different modules distinct names.",
                )
                .subject(name)
                .related(original)
            } else {
                seen.insert(name, filter.site);
                continue;
            };
            issues.push(issue.at(filter.site));
        }
        if let Some(first) = issues.get(before) {
            return Err(Error::Schema(first.to_string()));
        }
        drop(exists);
        for Filter { name, apply, .. } in filters {
            self.env.add_filter(name, move |value: &Value| {
                apply(value).map_err(|_| {
                    minijinja::Error::new(
                        minijinja::ErrorKind::InvalidOperation,
                        "template filter failed",
                    )
                })
            });
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_plain_data_even_when_a_callback_marks_text_as_safe() -> Result<()> {
        let filter = Filter::new("demo", Registration::default(), |value: String| {
            Ok(Value::from_safe_string(value))
        });
        let output = (filter.apply)(&Value::from("<strong>"))?;
        assert_eq!(output.as_str(), Some("<strong>"));
        assert!(!output.is_safe());
        assert!((filter.apply)(&Value::UNDEFINED).is_err());
        Ok(())
    }
}
