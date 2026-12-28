//! Plain text cells see only their declared inputs. Admin declarations
//! never become resource fields or writable values.
use super::{Admin, Field, Rules};
use crate::data::{Column, HasColumns, Kind, Selection, Store};
use serde_json::{Map, Value, json};
use std::any::TypeId;

type Render<M> = Box<dyn Fn(&M) -> Option<String> + Send + Sync>;

pub(super) struct ComputedText<M = ()> {
    pub(super) name: &'static str,
    pub(super) label: &'static str,
    source: Source<M>,
}

enum Source<M> {
    Wire(&'static [&'static str], fn(&Value) -> Option<String>),
    Columns(Vec<&'static Field>, Render<M>),
}

impl<M> ComputedText<M> {
    pub(super) fn wire(
        name: &'static str,
        label: &'static str,
        inputs: &'static [&'static str],
        compute: fn(&Value) -> Option<String>,
    ) -> Self {
        Self {
            name,
            label,
            source: Source::Wire(inputs, compute),
        }
    }

    pub(super) fn inputs<'a>(
        &'a self,
        rules: &'a Rules,
    ) -> impl Iterator<Item = &'static str> + 'a {
        let (names, fields): (&[&'static str], &[&'static Field]) = match &self.source {
            Source::Wire(names, _) => (names, &[]),
            Source::Columns(fields, _) => (&[], fields),
        };
        names
            .iter()
            .copied()
            .chain(fields.iter().map(|field| rules.name(field)))
    }

    pub(super) fn evaluate(&self, rules: &Rules, projected: &Value, row: &M) -> Option<String> {
        let visible = |name: &str| projected.get(name).filter(|v| !v.is_null());
        match &self.source {
            Source::Wire(inputs, compute) => {
                let mut selected = Map::new();
                for &name in *inputs {
                    selected.insert(name.into(), visible(name)?.clone());
                }
                compute(&Value::Object(selected))
            }
            Source::Columns(_, compute) => {
                for name in self.inputs(rules) {
                    visible(name)?;
                }
                compute(row)
            }
        }
    }
}

/// A selected scalar or tuple of scalars from a derived model. The sealed
/// selection supplies both the list of dependencies and their Rust types.
pub trait DisplayInputs<M: HasColumns>: Selection<M> {
    #[doc(hidden)]
    fn extractor(self) -> Option<impl Fn(&M) -> Option<Self::Output> + Send + Sync + 'static>;
}

impl<M: HasColumns, T: Store + Clone + Send + 'static> DisplayInputs<M> for Column<M, T> {
    fn extractor(self) -> Option<impl Fn(&M) -> Option<T> + Send + Sync + 'static> {
        let field = self.field();
        // A picker label must never authorize reading the underlying key.
        if field.kind.is_ref() || field.kind == Kind::Document {
            return None;
        }
        let (kind, get) = M::__cell(field.name)?;
        if kind != TypeId::of::<T>() {
            return None;
        }
        Some(move |row: &M| get(row).downcast_ref::<T>().cloned())
    }
}

macro_rules! tuple {
    ($($ty:ident:$index:tt),+) => {
        impl<M: HasColumns, $($ty: DisplayInputs<M>),+> DisplayInputs<M> for ($($ty,)+) {
            fn extractor(self) -> Option<impl Fn(&M) -> Option<Self::Output> + Send + Sync + 'static> {
                let read = ($(self.$index.extractor()?,)+);
                Some(move |row: &M| Some(($(read.$index(row)?,)+)))
            }
        }
    };
}
tuple!(A:0);
tuple!(A:0,B:1);
tuple!(A:0,B:1,C:2);
tuple!(A:0,B:1,C:2,D:3);
tuple!(A:0,B:1,C:2,D:3,E:4);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5,G:6);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5,G:6,H:7);

impl<M: HasColumns> Admin<M> {
    /// Display plain text computed from selected, cloneable scalar columns.
    /// Aliases are resolved by the resource. Missing, hidden or null inputs
    /// suppress the callback and its cell. No model, key behind a picker,
    /// request or connection is passed to application code.
    pub fn display<S: DisplayInputs<M>>(
        mut self,
        name: &'static str,
        label: &'static str,
        columns: S,
        compute: fn(S::Output) -> Option<String>,
    ) -> Self {
        let mut fields = Vec::new();
        let read = columns.extractor();
        if columns.fields(&mut fields).is_err() || read.is_none() {
            // The common registration check rejects empty dependencies.
            fields.clear();
        }
        self.computed.push(ComputedText {
            name,
            label,
            source: Source::Columns(fields, Box::new(move |row| compute(read.as_ref()?(row)?))),
        });
        self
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
        self.computed
            .push(ComputedText::wire(name, label, inputs, compute));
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
                text.inputs(rules)
                    .all(|input| columns.iter().any(|field| rules.name(field) == input))
            })
            .map(|text| json!({"name":text.name, "label":text.label}))
    }

    pub(super) fn computed_fields<'a>(
        &'a self,
        rules: &'a Rules,
        projected: &'a Value,
        row: &'a M,
    ) -> impl Iterator<Item = Value> + 'a {
        self.computed.iter().filter_map(move |text| {
            text.evaluate(rules, projected, row)
                .map(|value| json!({"name":text.name, "label":text.label, "value":value}))
        })
    }
}
