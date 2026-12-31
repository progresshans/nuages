//! Calendar validation is a scoped existence check, not a DDL guarantee.
use super::{
    Column, Date, Error, Field, FieldError, Filter, Kind, Model, QuerySet, Result, UtcDateTime,
};
use crate::db::Conn;

pub enum CalendarPart {
    Date,
    Month,
    Year,
}

pub struct PeriodRule {
    pub field: &'static str,
    pub calendar: &'static str,
    pub part: CalendarPart,
}

impl<M: Model> QuerySet<M> {
    pub(crate) async fn validate_periods(
        &self,
        db: &mut Conn,
        row: &M,
        prior: Option<&M>,
        allowed: impl Fn(&'static Field, &'static Field) -> Result<&'static str>,
    ) -> Result<()> {
        for rule in M::PERIODS {
            let field = M::field(rule.field)?;
            let calendar = M::field(rule.calendar)?;
            let input = row.value(field);
            let date = row.value(calendar);
            if input.is_null()
                || date.is_null()
                || prior.is_some_and(|old| old.value(field) == input && old.value(calendar) == date)
            {
                continue;
            }
            let name = allowed(field, calendar)?;
            let text = date.as_str().ok_or(Error::Storage)?;
            // Check the field's declared nullability before lifting the
            // comparison to one optional date expression.
            let (date, value): (Date, super::ValueExpr<M, Option<Date>>) =
                match (calendar.kind, calendar.nullable) {
                    (Kind::Date, false) => (
                        text.parse()?,
                        Column::<M, Date>::__new(calendar).expr().into(),
                    ),
                    (Kind::Date, true) => (
                        text.parse()?,
                        Column::<M, Option<Date>>::__new(calendar).expr(),
                    ),
                    (Kind::UtcDateTime, false) => (
                        text.parse::<UtcDateTime>()?.to_local("UTC")?.0,
                        Column::<M, UtcDateTime>::__new(calendar).date().into(),
                    ),
                    (Kind::UtcDateTime, true) => (
                        text.parse::<UtcDateTime>()?.to_local("UTC")?.0,
                        Column::<M, Option<UtcDateTime>>::__new(calendar).date(),
                    ),
                    _ => return Err(Error::Schema("expected a date or instant".into())),
                };
            let (year, month, _) = date.display_parts();
            let (condition, code) = match rule.part {
                CalendarPart::Date => (value.eq(date), "unique_for_date"),
                CalendarPart::Month => (value.month().eq(i64::from(month)), "unique_for_month"),
                CalendarPart::Year => (value.year().eq(i64::from(year)), "unique_for_year"),
            };
            let duplicate = self
                .clone()
                .filter_expr(Filter::eq(field, input)? & condition & !Filter::by_id(row.id())?);
            if duplicate.exists_on(db).await? {
                return Err(Error::Validation(vec![
                    field.input_error(FieldError::new(name, code)),
                ]));
            }
        }
        Ok(())
    }
}
