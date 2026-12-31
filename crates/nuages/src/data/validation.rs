//! Run the same pure rule on an already decoded literal, including values
//! coming from HTTP. Do not attach function pointers to a stored schema.
use super::{Date, Decimal, Field, FieldError, Json, LocalTime, Scalar, Store, UtcDateTime};

impl Field {
    pub(crate) fn implicit_null(&self) -> bool {
        self.nullable
            && !self.factory
            && self.generated.is_none()
            && self.default.is_none()
            && self.literal_default.is_none()
    }
    pub(crate) fn check_null(
        &self,
        name: &str,
        validator: Option<FieldValidator>,
    ) -> Option<FieldError> {
        if !self.implicit_null() {
            return None;
        }
        validator?(&Scalar::Null)
            .err()
            .map(|code| self.input_error(FieldError::new(name, code)))
    }
    pub(crate) fn check_input(
        &self,
        value: &Json,
        validator: Option<FieldValidator>,
    ) -> std::result::Result<(), FieldError> {
        if let Some(check) = validator {
            let mut value = value.clone();
            self.restore_integer_wire(&mut value);
            let literal = super::scalar(self, value)
                .map_err(|_| FieldError::new(self.name, "invalid_value"))?;
            check(&literal).map_err(|code| FieldError::new(self.name, code))?;
        }
        Ok(())
    }
}

#[doc(hidden)]
pub type FieldValidator = fn(&Scalar) -> std::result::Result<(), &'static str>;

/// Conversion for a typed `#[column(validate = ...)]` function. Validation
/// runs on writes, never as a side effect of reading or replaying history.
pub trait ValidatedValue: Store {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str>;
}

macro_rules! integers {
    ($($ty:ty),+) => {$(
        impl ValidatedValue for $ty {
            fn from_scalar(value:&Scalar)->std::result::Result<Self,&'static str>{
                let Scalar::Integer(n)=value else {return Err("invalid_type");};
                Self::try_from(*n).map_err(|_|"invalid_value")
            }
        }
    )+}
}
integers!(i64, i32, i16, u32, u16);
macro_rules! dates {
    ($($ty:ty),+) => {$(
        impl ValidatedValue for $ty {
            fn from_scalar(value:&Scalar)->std::result::Result<Self,&'static str>{
                Self::from_raw(i64::from_scalar(value)?).map_err(|_|"invalid_value")
            }
        }
    )+}
}
dates!(Date, LocalTime, UtcDateTime);
impl<const P: u8, const S: u8> ValidatedValue for Decimal<P, S> {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str> {
        Self::from_scaled(i64::from_scalar(value)?).map_err(|_| "invalid_value")
    }
}
impl ValidatedValue for String {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str> {
        let Scalar::Text(v) = value else {
            return Err("invalid_type");
        };
        Ok(v.clone())
    }
}
impl ValidatedValue for bool {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str> {
        let Scalar::Bool(v) = value else {
            return Err("invalid_type");
        };
        Ok(*v)
    }
}
macro_rules! parsed {
    ($($ty:ty),+) => {$(
        impl ValidatedValue for $ty {
            fn from_scalar(value:&Scalar)->std::result::Result<Self,&'static str>{
                let Scalar::Text(text)=value else {return Err("invalid_type");};
                text.parse().map_err(|_|"invalid_value")
            }
        }
    )+}
}
parsed!(
    super::FilePath,
    super::Uuid,
    super::IpAddr,
    super::Slug,
    super::UnicodeSlug,
    super::Url,
    super::Email
);
impl ValidatedValue for super::TimeDelta {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str> {
        Ok(Self::from_micros(i64::from_scalar(value)?))
    }
}
impl<T: ValidatedValue> ValidatedValue for Option<T> {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str> {
        if matches!(value, Scalar::Null) {
            Ok(None)
        } else {
            T::from_scalar(value).map(Some)
        }
    }
}
