//! Build a regular Form from typed model columns. There is just one binding
//! and validation path for form controls and model-derived inputs.
use super::{Form, Input, InputUse};
use crate::data::{Column, HasColumns, Model};
use std::marker::PhantomData;

/// Select the write operation before picking fields with [ModelForm::fields].
#[must_use]
pub struct ModelForm<M> {
    update: bool,
    model: PhantomData<fn() -> M>,
}

impl Form {
    /// Start a create form with an explicit selection. Add [ModelForm::update]
    /// to select patch inputs. Server fields, private fields, and fields for
    /// the wrong operation are rejected just as for [Input::for_create].
    ///
    /// ```
    /// use nuages::prelude::*;
    /// #[derive(Model)]
    /// #[model(name="shop.Item",table="item")]
    /// #[schema(fields(id, code(create_only), title))]
    /// struct Item { id: Key<Self>, code: String, title: String }
    ///
    /// let create = Form::for_model::<Item>()
    ///     .fields(|i| (i.code, i.title.input(Input::trim)))
    ///     .field(Input::text("invite").secret().required());
    /// let values = create.encoded(b"code=123&title=+Book+&invite=a").unwrap();
    /// assert_eq!(values.text("title").unwrap(), "Book");
    /// assert_eq!(values.create_assignments::<Item>().unwrap().len(), 2);
    ///
    /// let update = Form::for_model::<Item>().update().fields(|i| i.title);
    /// assert!(update.encoded(b"code=456").is_err());
    /// ```
    ///
    /// ```compile_fail
    /// use nuages::prelude::*;
    /// #[derive(Model)]
    /// #[model(name="shop.Item",table="item")]
    /// struct Item { id: Key<Self>, name: String }
    /// #[derive(Model)]
    /// #[model(name="shop.Office",table="office")]
    /// struct Office { id: Key<Self>, name: String }
    /// let form = Form::for_model::<Item>().fields(|_| Office::NAME);
    /// ```
    pub fn for_model<M: HasColumns>() -> ModelForm<M> {
        ModelForm {
            update: false,
            model: PhantomData,
        }
    }
}

impl<M: HasColumns> ModelForm<M> {
    /// Use the model's update direction. Omitted inputs keep their old value.
    pub fn update(mut self) -> Self {
        self.update = true;
        self
    }

    /// Keep the selected order and return a regular [Form] for either
    /// transport. Append virtual inputs and cross-field checks as usual.
    pub fn fields<S: ModelInputs<M>>(self, select: impl FnOnce(&M::Columns) -> S) -> Form {
        select(M::cols()).append(Form::new(), self.update)
    }
}

/// A single column, [Column::input] override or a tuple of these. Tuples
/// may be nested for a larger form without changing the order of fields.
pub trait ModelInputs<M: Model>: sealed::Parts<M> {}
impl<M: Model, T: sealed::Parts<M>> ModelInputs<M> for T {}

mod sealed {
    use super::*;
    pub trait Parts<M: Model> {
        fn append(self, form: Form, update: bool) -> Form;
    }
}

struct Refined<M, T, F>(Column<M, T>, F);

impl<M: Model, T> Column<M, T> {
    /// Refine the chosen column with the same methods used on [Input]. A
    /// transform must preserve the original model, column and write operation.
    pub fn input(self, refine: impl FnOnce(Input) -> Input) -> impl ModelInputs<M> {
        Refined(self, refine)
    }
}

impl<M: Model, T> sealed::Parts<M> for Column<M, T> {
    fn append(self, form: Form, update: bool) -> Form {
        sealed::Parts::append(Refined(self, std::convert::identity), form, update)
    }
}

impl<M: Model, T, F: FnOnce(Input) -> Input> sealed::Parts<M> for Refined<M, T, F> {
    fn append(self, form: Form, update: bool) -> Form {
        let source = self.0.field();
        let input = if update {
            Input::for_update(self.0)
        } else {
            Input::for_create(self.0)
        };
        let expected = input.source;
        let mut input = (self.1)(input);
        if input.source != expected
            || !M::field(source.name).is_ok_and(|f| f == source)
            || form.fields.iter().any(|prior| prior.source == expected)
        {
            input.source = Some((source, InputUse::Invalid));
        }
        form.field(input)
    }
}

macro_rules! fields {
    ($($item:ident:$index:tt),+) => {
        impl<M: Model, $($item: ModelInputs<M>),+> sealed::Parts<M> for ($($item,)+) {
            fn append(self, form: Form, update: bool) -> Form {
                $(let form = self.$index.append(form,update);)+
                form
            }
        }
    };
}

fields!(A:0);
fields!(A:0,B:1);
fields!(A:0,B:1,C:2);
fields!(A:0,B:1,C:2,D:3);
fields!(A:0,B:1,C:2,D:3,E:4);
fields!(A:0,B:1,C:2,D:3,E:4,F:5);
fields!(A:0,B:1,C:2,D:3,E:4,F:5,G:6);
fields!(A:0,B:1,C:2,D:3,E:4,F:5,G:6,H:7);
