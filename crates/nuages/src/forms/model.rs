//! Keep the explicit input origins through transport decoding. Wire names
//! alone never grant a storage assignment, even for identically named fields.
use super::{Input, InputUse, Values};
use crate::{
    Error, Result,
    data::{Assignment, Field, Model},
};
use std::{any::TypeId, sync::Arc};

#[derive(Clone)]
struct Binding {
    model: TypeId,
    create: bool,
    name: &'static str,
    source: &'static Field,
    number: bool,
}

#[derive(Clone, Default)]
pub(super) struct Bindings(Option<Arc<Vec<Binding>>>);

impl Bindings {
    pub(super) fn register(&mut self, input: &Input) {
        let Some((source, usage)) = input.source else {
            return;
        };
        if input.repeated || input.confirm.is_some() || !input.field.readable {
            return;
        }
        let (model, create) = match usage {
            InputUse::Create(id) => (id, true),
            InputUse::Update(id) => (id, false),
            InputUse::Argument { .. } | InputUse::Invalid => return,
        };
        Arc::make_mut(self.0.get_or_insert_with(Arc::default)).push(Binding {
            model,
            create,
            name: input.field.name,
            source,
            number: input.json_u32,
        });
    }
}

impl Values {
    /// Consume the submitted scalars selected with [Input::for_create] for
    /// this model. Extra controls, confirmations, secrets, arrays, other
    /// models and omitted fields are ignored. Performs no I/O or authorization.
    pub fn create_assignments<M: Model>(self) -> Result<Vec<Assignment<M>>> {
        self.assignments(true)
    }
    /// Consume only [Input::for_update] scalars for this model. A missing
    /// value leaves its column alone. Explicit null is a real assignment.
    /// Callers remain responsible for permissions and concurrency checks.
    pub fn update_assignments<M: Model>(self) -> Result<Vec<Assignment<M>>> {
        self.assignments(false)
    }

    fn assignments<M: Model>(self, create: bool) -> Result<Vec<Assignment<M>>> {
        let Values(mut values, bindings) = self;
        let mut found = false;
        let mut out = Vec::<Assignment<M>>::new();
        for b in bindings.0.as_deref().into_iter().flatten() {
            if b.create != create || b.model != TypeId::of::<M>() {
                continue;
            }
            found = true;
            let Some(mut value) = values.remove(b.name) else {
                continue;
            };
            let field = M::field(b.source.name)?;
            if field != b.source || out.iter().any(|a| a.field().name == field.name) {
                return Err(Error::Schema(format!(
                    "invalid or duplicate assignment to {}",
                    field.name
                )));
            }
            if b.number && value.is_number() {
                value = value.to_string().into();
            }
            out.push(Assignment::from_decoded(field, value)?);
        }
        if !found {
            return Err(Error::Schema(
                "no matching model inputs for this operation".into(),
            ));
        }
        Ok(out)
    }
}
