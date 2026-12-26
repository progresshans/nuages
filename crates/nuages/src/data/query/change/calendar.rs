//! Calendar operations on epoch days and integer microseconds. Named time
//! zones are resolved by Jiff before binding indexable half-open predicates.
use super::*;
use crate::{Date, LocalTime, UtcDateTime, data::calendar::MICROS_PER_DAY};

#[derive(Clone, Copy)]
pub(in crate::data::query) enum Part {
    Date,
    Time,
    Year,
    Month,
    Day,
    StartYear,
    StartMonth,
    Hour,
    Minute,
    Second,
    Microsecond,
    StartHour,
    StartMinute,
    StartSecond,
}

macro_rules! parts {
    ($ty:ty, $($name:ident -> $out:ty = $part:ident),+ $(,)?) => {
        impl<M> ValueExpr<M, $ty> {
            $(
                pub fn $name(self) -> ValueExpr<M, $out> {
                    ValueExpr::new(Part::$part.apply(self.node, <$ty as Store>::KIND))
                }
            )+
        }
        impl<M: Model> Column<M, $ty> {
            $(
                pub fn $name(self) -> ValueExpr<M, $out> {
                    self.expr().$name()
                }
            )+
        }
    };
}

macro_rules! dates {
    ($ty:ty, $number:ty, $date:ty) => {
        parts!($ty,
            year -> $number = Year,
            month -> $number = Month,
            day -> $number = Day,
            trunc_month -> $date = StartMonth,
            trunc_year -> $date = StartYear,
        );
    };
}

macro_rules! clocks {
    ($ty:ty, $number:ty) => {
        parts!($ty,
            hour -> $number = Hour,
            minute -> $number = Minute,
            second -> $number = Second,
            microsecond -> $number = Microsecond,
            trunc_hour -> $ty = StartHour,
            trunc_minute -> $ty = StartMinute,
            trunc_second -> $ty = StartSecond,
        );
    };
}

macro_rules! instants {
    ($ty:ty, $date:ty, $time:ty) => {
        parts!($ty, date -> $date = Date, time -> $time = Time);

        impl<M: Model> Column<M, $ty> {
            /// Match instants on a local calendar day, including both folds.
            pub fn in_local_day(self, day: Date, zone: &str) -> Result<Filter<M>> {
                let range = day.day_range(zone)?;
                Ok(self.gte(range.start) & self.lt(range.end))
            }

            /// Match the month containing the given local calendar date.
            pub fn in_local_month(self, anchor: Date, zone: &str) -> Result<Filter<M>> {
                let range = anchor.month_range(zone)?;
                Ok(self.gte(range.start) & self.lt(range.end))
            }
        }
        impl<M: Model> ValueExpr<M, $ty> {
            pub fn in_local_day(self, day: Date, zone: &str) -> Result<Filter<M>> {
                let range = day.day_range(zone)?;
                Ok(self.clone().gte(range.start) & self.lt(range.end))
            }

            pub fn in_local_month(self, anchor: Date, zone: &str) -> Result<Filter<M>> {
                let range = anchor.month_range(zone)?;
                Ok(self.clone().gte(range.start) & self.lt(range.end))
            }
        }
    };
}

dates!(Date, i64, Date);
dates!(Option<Date>, Option<i64>, Option<Date>);
dates!(UtcDateTime, i64, Date);
dates!(Option<UtcDateTime>, Option<i64>, Option<Date>);
clocks!(LocalTime, i64);
clocks!(Option<LocalTime>, Option<i64>);
clocks!(UtcDateTime, i64);
clocks!(Option<UtcDateTime>, Option<i64>);
instants!(UtcDateTime, Date, LocalTime);
instants!(Option<UtcDateTime>, Option<Date>, Option<LocalTime>);

// Both operands are already stored in the result unit. The widest possible
// difference, between years 0001 and 9999 in microseconds, fits in i64.
macro_rules! difference {
    ($ty:ty, $name:ident, $out:ty) => {
        impl<M> ValueExpr<M, $ty> {
            /// Signed difference in the named unit. Local clocks do not wrap.
            pub fn $name(self, earlier: impl Into<Self>) -> ValueExpr<M, $out> {
                ValueExpr::new(Node::Math(
                    self.node.into(),
                    "-",
                    earlier.into().node.into(),
                ))
            }
        }
        impl<M: Model> Column<M, $ty> {
            pub fn $name(self, earlier: impl Into<ValueExpr<M, $ty>>) -> ValueExpr<M, $out> {
                self.expr().$name(earlier)
            }
        }
    };
}

macro_rules! duration {
    ($ty:ty, $name:ident) => {
        difference!($ty, $name, i64);
        difference!(Option<$ty>, $name, Option<i64>);

        impl<M> From<$ty> for ValueExpr<M, Option<$ty>> {
            fn from(value: $ty) -> Self {
                Self::literal(Some(value))
            }
        }
        impl<M> From<ValueExpr<M, $ty>> for ValueExpr<M, Option<$ty>> {
            fn from(value: ValueExpr<M, $ty>) -> Self {
                Self::new(value.node)
            }
        }
        impl<M: Model> From<Column<M, $ty>> for ValueExpr<M, Option<$ty>> {
            fn from(column: Column<M, $ty>) -> Self {
                column.expr().into()
            }
        }
    };
}
duration!(Date, days_since);
duration!(LocalTime, micros_since);
duration!(UtcDateTime, micros_since);

impl Part {
    // Truncation needs its operand twice in SQL. Repeating month/year
    // truncation is equivalent to the coarsest one over the original input.
    // Retain its source kind: a timestamp is not already an epoch day.
    fn apply(self, input: Node, kind: Kind) -> Node {
        match (self, input) {
            (Self::StartMonth | Self::StartYear, year @ Node::Calendar(_, _, Self::StartYear)) => {
                year
            }
            (
                Self::StartMonth | Self::StartYear,
                Node::Calendar(value, source, Self::StartMonth),
            ) => Node::Calendar(value, source, self),
            (_, input) => Node::Calendar(input.into(), kind, self),
        }
    }

    pub(super) fn render(
        self,
        input: &Node,
        kind: Kind,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
    ) -> Result<()> {
        let div = if dialect == Dialect::MySql {
            "DIV"
        } else {
            "/"
        };
        // An integral number of days shifts UTC into a nonnegative interval.
        // This makes integer division floor even at 1969-12-31T23:59:59.999999Z.
        let shift = if kind == Kind::UtcDateTime {
            -UtcDateTime::MIN_RAW
        } else {
            0
        };
        let shifted = |sql: &mut Sql| -> Result<()> {
            sql.push("(");
            input.render(sql, dialect, level, kind)?;
            if shift != 0 {
                sql.push(format!(" + {shift}"));
            }
            sql.push(")");
            Ok(())
        };
        let days = |sql: &mut Sql| -> Result<()> {
            if kind == Kind::Date {
                return input.render(sql, dialect, level, kind);
            }
            sql.push("(");
            shifted(sql)?;
            sql.push(format!(" {div} {MICROS_PER_DAY} - {})", -Date::MIN_RAW));
            Ok(())
        };
        if dialect == Dialect::MySql {
            sql.push("CAST(");
        }
        match self {
            Self::Date => days(sql)?,
            Self::Year | Self::Month | Self::Day | Self::StartYear | Self::StartMonth => {
                self.civil(sql, dialect, days)?;
            }
            _ => {
                let (unit, cycle): (i64, i64) = match self {
                    Self::Time => (1, MICROS_PER_DAY),
                    Self::Hour | Self::StartHour => (3_600_000_000, 24),
                    Self::Minute | Self::StartMinute => (60_000_000, 60),
                    Self::Second | Self::StartSecond => (1_000_000, 60),
                    Self::Microsecond => (1, 1_000_000),
                    _ => unreachable!(),
                };
                sql.push("(");
                shifted(sql)?;
                if unit != 1 {
                    sql.push(format!(" {div} {unit}"));
                }
                if matches!(
                    self,
                    Self::StartHour | Self::StartMinute | Self::StartSecond
                ) {
                    sql.push(format!(" * {unit} - {shift}"));
                } else {
                    sql.push(format!(" % {cycle}"));
                }
                sql.push(")");
            }
        }
        if dialect == Dialect::MySql {
            sql.push(" AS SIGNED)");
        }
        Ok(())
    }

    fn civil(
        self,
        sql: &mut Sql,
        dialect: Dialect,
        days: impl Fn(&mut Sql) -> Result<()>,
    ) -> Result<()> {
        let (sqlite, pg, mysql) = match self {
            Self::Year => ("%Y", "YEAR", "YEAR"),
            Self::Month => ("%m", "MONTH", "MONTH"),
            Self::Day | Self::StartMonth => ("%d", "DAY", "DAYOFMONTH"),
            Self::StartYear => ("%j", "DOY", "DAYOFYEAR"),
            _ => unreachable!(),
        };
        let truncate = matches!(self, Self::StartMonth | Self::StartYear);
        if truncate {
            sql.push("(");
            days(sql)?;
            sql.push(" + 1 - ");
        }
        match dialect {
            Dialect::Sqlite => {
                sql.push(format!("CAST(strftime('{sqlite}', '1970-01-01', ("));
                days(sql)?;
                sql.push(") || ' days') AS INTEGER)");
            }
            Dialect::Postgres => {
                sql.push(format!("CAST(EXTRACT({pg} FROM DATE '1970-01-01' + CAST("));
                days(sql)?;
                sql.push(" AS INTEGER)) AS BIGINT)");
            }
            Dialect::MySql => {
                // Map each Gregorian 400-year cycle onto 2001..2400, inside
                // MySQL's DATE range even for input years 0001 through 0999.
                sql.push(format!(
                    "(CAST({mysql}(DATE_ADD(DATE '2001-01-01', INTERVAL (("
                ));
                days(sql)?;
                sql.push(" + 719162) % 146097) DAY)) AS SIGNED)");
                if matches!(self, Self::Year) {
                    sql.push(" - 2000 + ((");
                    days(sql)?;
                    sql.push(" + 719162) DIV 146097) * 400");
                }
                sql.push(")");
            }
        }
        if truncate {
            sql.push(")");
        }
        Ok(())
    }
}
