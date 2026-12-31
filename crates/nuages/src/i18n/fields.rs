//! One lookup order for HTML, API validation and the offline catalog report.
//! Only application declarations supply keys. Never run a choice provider or
//! read an actor's data to find labels.

use super::{Catalog, Localizer};
use crate::{Error, Result, forms::Control};
use std::collections::{BTreeMap, BTreeSet};

/// One registration owns the scope of each of its inline groups.
/// Wire paths use group names, which can differ from resource names.
pub(crate) struct Scope {
    pub name: &'static str,
    pub children: BTreeMap<&'static str, &'static str>,
}

/// An application's declared message or plural and the catalog entry that
/// supplies it. A missing entry can still have a plain label or a built-in
/// translation at render time.
#[derive(Debug, serde::Serialize)]
pub struct TranslationStatus {
    pub key: String,
    pub plural: bool,
    pub locale: Option<&'static str>,
    pub resolved_key: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Key {
    primary: String,
    shared: Option<String>,
    general: Option<String>,
}

impl Key {
    fn literal(primary: String) -> Self {
        Self {
            primary,
            shared: None,
            general: None,
        }
    }

    pub(crate) fn scoped(prefix: &str, scope: Option<&str>, name: &str) -> Self {
        let shared = format!("{prefix}.{name}");
        match scope {
            Some(scope) => Self {
                primary: format!("{prefix}.{scope}.{name}"),
                shared: Some(shared),
                general: None,
            },
            None => Self::literal(shared),
        }
    }

    pub(crate) fn choice(scope: Option<&str>, field: &str, value: &str) -> Self {
        Self::scoped("choice", scope, &format!("{field}.{value}"))
    }

    /// Only declared row groups own the segment after a row index. The rest
    /// of a path (e.g. a choice index or document key) identifies the error,
    /// but must not select a different field's message.
    pub(crate) fn for_issue(scope: Option<&Scope>, issue: &crate::FieldError) -> Self {
        let path = issue.path.as_slice();
        let (owner, local) = if let (Some(source), [group, index, rest @ ..]) = (scope, path)
            && let Some(child) = source.children.get(group.as_str())
            && crate::forms::row_index(index).is_some()
        {
            (Some(*child), rest)
        } else {
            (scope.map(|s| s.name), path)
        };
        Self::error(owner, local.first().map(String::as_str), issue.code)
    }

    pub(crate) fn error(scope: Option<&str>, field: Option<&str>, code: &str) -> Self {
        // An unknown input name is supplied by the caller, not the app.
        let Some(field) = field.filter(|_| code != "unknown_field") else {
            return Self::literal(format!("error.{code}"));
        };
        let mut key = Self::scoped("error", scope, &format!("{field}.{code}"));
        key.general = Some(format!("error.{code}"));
        key
    }

    fn candidates(&self) -> [Option<&str>; 3] {
        [
            Some(&self.primary),
            self.shared.as_deref(),
            self.general.as_deref(),
        ]
    }
}

impl<'a> Localizer<'a> {
    pub(crate) fn translated(self, key: &Key) -> Option<&'a str> {
        self.resolve(key.candidates()).map(|(_, _, value)| value)
    }
}

#[derive(Default)]
pub(crate) struct Inventory(BTreeMap<String, Key>);

impl Inventory {
    fn insert(&mut self, key: Key) {
        self.0.insert(key.primary.clone(), key);
    }

    pub(crate) fn heading(&mut self, kind: &str, scope: &str) {
        self.insert(Key::literal(format!("{kind}.{scope}")));
    }

    pub(crate) fn label(&mut self, scope: &str, name: &str) {
        self.insert(Key::scoped("field", Some(scope), name));
    }

    pub(crate) fn input(
        &mut self,
        scope: &str,
        name: &str,
        control: &Control,
        required: bool,
        bounded: bool,
    ) {
        self.label(scope, name);
        for (applies, code) in [
            (required, "required"),
            (bounded, "too_long"),
            (control.select(), "invalid_value"),
        ] {
            if applies {
                self.insert(Key::error(Some(scope), Some(name), code));
            }
        }
        if control.help.is_some() {
            self.insert(Key::scoped("help", Some(scope), name));
        }
        if let Some(pairs) = control.choices {
            for &(value, _) in pairs {
                self.insert(Key::choice(Some(scope), name, value));
            }
        }
    }

    pub(crate) fn report(&self, catalog: &Catalog, tag: &str) -> Result<Vec<TranslationStatus>> {
        if !catalog.0.contains_key(tag) {
            return Err(Error::Invalid("unknown translation locale"));
        }
        let locale = catalog.selected(tag);
        let mut keys = self.0.clone();
        let mut plurals = BTreeSet::new();
        for language in catalog.0.values() {
            for key in language.texts.messages.keys() {
                keys.entry(key.clone())
                    .or_insert_with(|| Key::literal(key.clone()));
            }
            plurals.extend(language.texts.plurals.keys());
        }
        let mut rows = Vec::with_capacity(keys.len() + plurals.len());
        for (key, request) in keys {
            let hit = locale.resolve(request.candidates());
            rows.push(TranslationStatus {
                key,
                plural: false,
                locale: hit.map(|(lang, _, _)| lang),
                resolved_key: hit.map(|(_, key, _)| key.to_owned()),
            });
        }
        for key in plurals {
            let found = locale
                .languages()
                .find(|lang| lang.texts.plurals.contains_key(key));
            rows.push(TranslationStatus {
                key: key.clone(),
                plural: true,
                locale: found.map(|lang| lang.texts.tag),
                resolved_key: found.map(|_| key.clone()),
            });
        }
        Ok(rows)
    }
}
