//! PostgreSQL collection types. The SQL boundary converts typed, bound
//! JSON to native arrays and discrete ranges. Comparisons operate on the
//! original column, so an operator index can be used without casting it.
use super::{Date, Json, Kind, Row, Scalar, Store};
use crate::{Error, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ops::Range;

/// PostgreSQL type identity recorded in a migration snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum PgType {
    TextArray,
    Int4Array,
    Int8Array,
    DateArray,
    Int4Range,
    Int8Range,
    DateRange,
}

pub(crate) const REQUIRES_POSTGRES: &str = "PostgreSQL array and range fields require PostgreSQL";

mod sealed {
    pub trait Element {}
    impl Element for String {}
    impl Element for i32 {}
    impl Element for i64 {}
    impl Element for super::Date {}
}

/// Supported array elements. A NULL array is `Option<PgArray<T>>`.
/// Individual array elements cannot be NULL.
pub trait PgElement: sealed::Element + Store + Ord + Send + Sync + 'static {
    #[doc(hidden)]
    const ARRAY: PgType;
    #[doc(hidden)]
    fn decode(value: Json, database: bool) -> Result<Self>;
    #[doc(hidden)]
    fn valid(&self) -> bool {
        true
    }
}

/// A discrete PostgreSQL range endpoint.
pub trait PgEndpoint: PgElement + std::fmt::Display {
    #[doc(hidden)]
    const RANGE: PgType;
}

const INVALID: Error = Error::Invalid("invalid PostgreSQL collection");

impl PgElement for String {
    const ARRAY: PgType = PgType::TextArray;
    fn decode(value: Json, _: bool) -> Result<Self> {
        match value {
            Json::String(s) if !s.contains('\0') => Ok(s),
            _ => Err(INVALID),
        }
    }
    fn valid(&self) -> bool {
        !self.contains('\0')
    }
}

impl PgElement for i32 {
    const ARRAY: PgType = PgType::Int4Array;
    fn decode(value: Json, _: bool) -> Result<Self> {
        value
            .as_i64()
            .and_then(|v| v.try_into().ok())
            .ok_or(INVALID)
    }
}
impl PgElement for i64 {
    const ARRAY: PgType = PgType::Int8Array;
    fn decode(value: Json, database: bool) -> Result<Self> {
        if database {
            return value.as_i64().ok_or(INVALID);
        }
        let raw = value.as_str().ok_or(INVALID)?;
        let number = raw.parse::<i64>().map_err(|_| INVALID)?;
        if number.to_string() != raw {
            return Err(INVALID);
        }
        Ok(number)
    }
}

impl PgElement for Date {
    const ARRAY: PgType = PgType::DateArray;
    fn decode(value: Json, _: bool) -> Result<Self> {
        value.as_str().ok_or(INVALID)?.parse()
    }
}

impl PgEndpoint for i32 {
    const RANGE: PgType = PgType::Int4Range;
}
impl PgEndpoint for i64 {
    const RANGE: PgType = PgType::Int8Range;
}
impl PgEndpoint for Date {
    const RANGE: PgType = PgType::DateRange;
}

/// A one-dimensional array with the usual PostgreSQL lower bound of one.
/// Ordering and duplicate elements survive storage. Membership and overlap
/// use PostgreSQL's array operators, which do not count duplicates.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PgArray<T>(Vec<T>);

impl<T> From<Vec<T>> for PgArray<T> {
    fn from(values: Vec<T>) -> Self {
        Self(values)
    }
}

impl<T, const N: usize> From<[T; N]> for PgArray<T> {
    fn from(values: [T; N]) -> Self {
        Self(values.into())
    }
}

impl<T> PgArray<T> {
    pub fn new(values: impl Into<Vec<T>>) -> Self {
        Self(values.into())
    }
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}

impl<T: PgElement> PgArray<T> {
    fn decode(value: Json, database: bool) -> Result<Self> {
        let Json::Array(values) = value else {
            return Err(INVALID);
        };
        values
            .into_iter()
            .map(|v| T::decode(v, database))
            .collect::<Result<_>>()
            .map(Self)
    }
}

/// A discrete, lower-inclusive and upper-exclusive span. An empty span is
/// distinct from an unbounded span, and both are distinct from SQL NULL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PgRange<T>(Option<(Option<T>, Option<T>)>);

impl<T: PgEndpoint> PgRange<T> {
    pub fn new(lower: T, upper: T) -> Result<Self> {
        Self::bounds(Some(lower), Some(upper))
    }
    pub fn bounds(lower: Option<T>, upper: Option<T>) -> Result<Self> {
        if let (Some(a), Some(b)) = (&lower, &upper) {
            match a.cmp(b) {
                std::cmp::Ordering::Greater => {
                    return Err(Error::Invalid("range lower bound exceeds upper bound"));
                }
                std::cmp::Ordering::Equal => return Ok(Self::empty()),
                std::cmp::Ordering::Less => {}
            }
        }
        Ok(Self(Some((lower, upper))))
    }

    pub const fn empty() -> Self {
        Self(None)
    }
    pub const fn unbounded() -> Self {
        Self(Some((None, None)))
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }
    pub fn lower(&self) -> Option<&T> {
        self.0.as_ref()?.0.as_ref()
    }
    pub fn upper(&self) -> Option<&T> {
        self.0.as_ref()?.1.as_ref()
    }

    fn decode(value: Json, database: bool) -> Result<Self> {
        let Json::Array(mut edges) = value else {
            return Err(INVALID);
        };
        if edges.is_empty() {
            return Ok(Self::empty());
        }
        if edges.len() != 2 {
            return Err(INVALID);
        }
        let mut next = || match edges.pop().ok_or(INVALID)? {
            Json::Null => Ok(None),
            value => T::decode(value, database).map(Some),
        };
        let upper = next()?;
        Self::bounds(next()?, upper)
    }
}

impl<T: PgEndpoint> TryFrom<Range<T>> for PgRange<T> {
    type Error = Error;
    fn try_from(value: Range<T>) -> Result<Self> {
        Self::new(value.start, value.end)
    }
}

impl<T: PgElement> Store for PgArray<T> {
    const KIND: Kind = Kind::Pg(T::ARRAY);
    fn read(row: &Row, column: &str) -> Result<Self> {
        Self::decode(
            serde_json::from_str(&row.0.try_get::<String>(column)?).map_err(|_| Error::Storage)?,
            true,
        )
        .map_err(|_| Error::Storage)
    }
    fn scalar(self) -> Scalar {
        if self.0.iter().all(T::valid) {
            Scalar::Text(self.json().to_string())
        } else {
            Scalar::Rejected("invalid_value")
        }
    }
    fn json(&self) -> Json {
        Json::Array(self.0.iter().map(Store::json).collect())
    }
}

impl<T: PgEndpoint> Store for PgRange<T> {
    const KIND: Kind = Kind::Pg(T::RANGE);
    fn read(row: &Row, column: &str) -> Result<Self> {
        Self::decode(
            serde_json::from_str(&row.0.try_get::<String>(column)?).map_err(|_| Error::Storage)?,
            true,
        )
        .map_err(|_| Error::Storage)
    }
    fn scalar(self) -> Scalar {
        Scalar::Text(self.json().to_string())
    }
    fn json(&self) -> Json {
        match &self.0 {
            None => Json::Array(vec![]),
            Some((lower, upper)) => Json::Array(vec![lower.json(), upper.json()]),
        }
    }
}

macro_rules! json_type {
    ($ty:ident,$bound:ident) => {
        impl<T: $bound> Serialize for $ty<T> {
            fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
                self.json().serialize(s)
            }
        }
        impl<'de, T: $bound> Deserialize<'de> for $ty<T> {
            fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
                Self::decode(Json::deserialize(d)?, false).map_err(serde::de::Error::custom)
            }
        }
    };
}
json_type!(PgArray, PgElement);
json_type!(PgRange, PgEndpoint);

impl PgType {
    /// Validate a wire value or decode the JSON spelling returned by the
    /// driver. BIGINT is a decimal string on the wire, and a number in
    /// PostgreSQL-generated JSON. Dates use ISO calendar notation.
    pub(crate) fn normalize(self, value: Json, database: bool) -> Result<Json> {
        Ok(match self {
            Self::TextArray => PgArray::<String>::decode(value, database)?.json(),
            Self::Int4Array => PgArray::<i32>::decode(value, database)?.json(),
            Self::Int8Array => PgArray::<i64>::decode(value, database)?.json(),
            Self::DateArray => PgArray::<Date>::decode(value, database)?.json(),
            Self::Int4Range => PgRange::<i32>::decode(value, database)?.json(),
            Self::Int8Range => PgRange::<i64>::decode(value, database)?.json(),
            Self::DateRange => PgRange::<Date>::decode(value, database)?.json(),
        })
    }

    // Native projections return JSON numbers for BIGINT. COALESCE and
    // CASE literal branches bypass native storage, so bind those branches
    // in the same representation. Keep the public decimal-string codec.
    pub(crate) fn projected_literal(self, wire: &str) -> Result<String> {
        Ok(match self {
            Self::Int8Array => {
                serde_json::to_string(&serde_json::from_str::<PgArray<i64>>(wire)?.0)?
            }
            Self::Int8Range => match serde_json::from_str::<PgRange<i64>>(wire)?.0 {
                Some(pair) => serde_json::to_string(&pair)?,
                None => "[]".into(),
            },
            _ => wire.to_owned(),
        })
    }

    pub(crate) fn wire_schema(self) -> Json {
        use serde_json::json;
        let element = match self {
            Self::TextArray => json!({"type":"string"}),
            Self::Int4Array | Self::Int4Range => {
                json!({"type":"integer","minimum":i32::MIN,"maximum":i32::MAX})
            }
            Self::Int8Array | Self::Int8Range => {
                json!({"type":"string","format":"int64-decimal","pattern":"^(0|-?[1-9][0-9]*)$"})
            }
            Self::DateArray | Self::DateRange => json!({"type":"string","format":"date"}),
        };
        if self.range() {
            json!({"type":"array","description":"A half-open [lower, upper) pair. A null bound is unbounded. [] is empty.",
                "items":{"anyOf":[element,{"type":"null"}]},
                "anyOf":[{"maxItems":0},{"minItems":2,"maxItems":2}]})
        } else {
            json!({"type":"array","items":element})
        }
    }

    pub(crate) fn sql_type(self) -> &'static str {
        match self {
            Self::TextArray => "text[]",
            Self::Int4Array => "integer[]",
            Self::Int8Array => "bigint[]",
            Self::DateArray => "date[]",
            Self::Int4Range => "int4range",
            Self::Int8Range => "int8range",
            Self::DateRange => "daterange",
        }
    }

    pub(crate) fn rust_type(self) -> &'static str {
        match self {
            Self::TextArray => "PgArray<String>",
            Self::Int4Array => "PgArray<i32>",
            Self::Int8Array => "PgArray<i64>",
            Self::DateArray => "PgArray<Date>",
            Self::Int4Range => "PgRange<i32>",
            Self::Int8Range => "PgRange<i64>",
            Self::DateRange => "PgRange<Date>",
        }
    }

    pub(crate) fn from_type(name: &str) -> Option<Self> {
        [
            Self::TextArray,
            Self::Int4Array,
            Self::Int8Array,
            Self::DateArray,
            Self::Int4Range,
            Self::Int8Range,
            Self::DateRange,
        ]
        .into_iter()
        .find(|t| t.sql_type() == name)
    }

    pub(crate) fn endpoint(self) -> &'static str {
        match self {
            Self::TextArray => "text",
            Self::Int4Array | Self::Int4Range => "integer",
            Self::Int8Array | Self::Int8Range => "bigint",
            Self::DateArray | Self::DateRange => "date",
        }
    }

    pub(crate) fn range(self) -> bool {
        matches!(self, Self::Int4Range | Self::Int8Range | Self::DateRange)
    }

    pub(super) fn read_sql(self, col: &str) -> String {
        if self.range() {
            format!(
                "CASE WHEN {col} IS NULL THEN NULL WHEN isempty({col}) THEN '[]' ELSE CAST(json_build_array(lower({col}), upper({col})) AS TEXT) END"
            )
        } else {
            // A foreign table may have unusual dimensions. Do not silently
            // drop its lower bound when converting an existing array.
            format!(
                "CASE WHEN array_lower({col}, 1) <> 1 THEN 'invalid' ELSE CAST(array_to_json({col}) AS TEXT) END"
            )
        }
    }

    // A constant parameter becomes one scalar subquery. The parameter
    // appears once, including nullable values, and never enters the SQL
    // text. The original native column stays on the left of operators.
    pub(super) fn encoding(self) -> (&'static str, std::borrow::Cow<'static, str>) {
        macro_rules! array {
            ($ty:literal) => {
                concat!(
                    "(SELECT CASE WHEN doc IS NOT NULL THEN ARRAY(SELECT item.val::",
                    $ty,
                    " FROM jsonb_array_elements_text(doc) WITH ORDINALITY AS item(val,idx)",
                    " ORDER BY item.idx) END FROM (VALUES (CAST("
                )
            };
        }
        macro_rules! range {
            ($kind:literal,$element:literal) => {
                concat!("(SELECT CASE WHEN doc IS NULL THEN NULL WHEN jsonb_array_length(doc)=0 THEN 'empty'::",
                    $kind, " ELSE ",$kind,"((doc->>0)::",$element,",(doc->>1)::",$element,
                    ") END FROM (VALUES (CAST(")
            };
        }
        let prefix = match self {
            Self::TextArray => array!("text"),
            Self::Int4Array => array!("integer"),
            Self::Int8Array => array!("bigint"),
            Self::DateArray => array!("date"),
            Self::Int4Range => range!("int4range", "integer"),
            Self::Int8Range => range!("int8range", "bigint"),
            Self::DateRange => range!("daterange", "date"),
        };
        (prefix, " AS JSONB))) AS nuages_input(doc))".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;
    use serde_json::json;

    #[derive(Model)]
    #[model(name = "archive.Filter", table = "archive_filter")]
    #[schema(fields(id, keywords, span, rank))]
    struct ArchiveFilter {
        id: Key<Self>,
        keywords: PgArray<String>,
        span: Option<PgRange<Date>>,
        rank: PgArray<i64>,
    }

    #[test]
    fn arrays_retain_order_null_literals_and_exact_bigints() -> Result<()> {
        let raw = json!(["", "NULL", "line\nbreak", "a\",\\{b}", "한글", "", "NULL"]);
        let labels = serde_json::from_value::<PgArray<String>>(raw.clone())?;
        assert_eq!(labels.json(), raw);
        assert_eq!(labels.as_slice()[6], "NULL");
        assert!(matches!(
            PgArray::new(["invalid\0".to_owned()]).scalar(),
            Scalar::Rejected(_)
        ));
        for invalid in [
            json!([null]),
            json!([["nested"]]),
            json!([12]),
            json!(["\u{0}"]),
        ] {
            assert!(serde_json::from_value::<PgArray<String>>(invalid).is_err());
        }
        let ids = PgArray::from([i64::MIN, i64::MAX]);
        assert_eq!(
            PgType::Int8Array.normalize(json!([i64::MIN, i64::MAX]), true)?,
            ids.json()
        );
        assert_eq!(
            ids.json(),
            json!([i64::MIN.to_string(), i64::MAX.to_string()])
        );
        assert_eq!(serde_json::from_value::<PgArray<i64>>(ids.json())?, ids);
        assert!(serde_json::from_value::<PgArray<i64>>(json!([i64::MAX])).is_err());
        assert!(serde_json::from_value::<PgArray<i32>>(json!([2147483648i64])).is_err());
        Ok(())
    }

    #[test]
    fn an_empty_span_is_not_the_unbounded_span_or_a_null_column() -> Result<()> {
        let empty = PgRange::<i32>::new(1, 1)?;
        assert!(empty.is_empty());
        assert_eq!(empty.json(), json!([]));
        assert_eq!(PgRange::<i32>::unbounded().json(), json!([null, null]));
        assert_eq!(Option::<PgRange<i32>>::None.json(), Json::Null);
        assert!(PgRange::<i32>::new(5, 4).is_err());
        assert!(serde_json::from_value::<PgRange<i32>>(json!([1])).is_err());
        let days = PgRange::<Date>::bounds(None, Some("2024-02-29".parse()?))?;
        assert_eq!(days.json(), json!([null, "2024-02-29"]));
        assert_eq!(serde_json::from_value::<PgRange<Date>>(days.json())?, days);
        assert!(
            PgType::DateRange
                .normalize(json!(["2023-02-29", null]), true)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn projected_bigint_literals_round_trip_without_changing_the_wire_codec() -> Result<()> {
        let ids = PgArray::from([i64::MIN, 1, i64::MAX]);
        for (kind, value) in [
            (PgType::Int8Array, ids.json()),
            (PgType::Int8Array, json!([])),
            (PgType::Int8Range, PgRange::new(i64::MIN, i64::MAX)?.json()),
            (
                PgType::Int8Range,
                PgRange::bounds(None, Some(i64::MAX))?.json(),
            ),
            (PgType::Int8Range, json!([null, null])),
            (PgType::Int8Range, json!([])),
            (PgType::TextArray, json!(["1", "2"])),
        ] {
            let bound = kind.projected_literal(&value.to_string())?;
            assert_eq!(kind.normalize(serde_json::from_str(&bound)?, true)?, value);
        }
        assert!(PgType::Int8Array.projected_literal("[1]").is_err());
        assert!(
            PgType::Int8Range
                .normalize(json!([null, "1"]), true)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn optional_range_schemas_admit_sql_null_empty_and_unbounded_ends() {
        let span = ArchiveFilter::SPAN.field();
        for read in [true, false] {
            let schema = crate::spec::field_type(span, read);
            let validate = jsonschema::draft202012::new(&schema).unwrap();
            for value in [
                json!(null),
                json!([]),
                json!([null, null]),
                json!([null, "2028-03-01"]),
                json!(["2028-02-01", null]),
            ] {
                assert!(validate.is_valid(&value), "{schema} rejected {value}");
                assert!(serde_json::from_value::<Option<PgRange<Date>>>(value).is_ok());
            }
            for value in [
                json!(["2028-03-01"]),
                json!([null, null, null]),
                json!([1, null]),
                json!("empty"),
            ] {
                assert!(!validate.is_valid(&value), "{schema} permitted {value}");
                assert!(serde_json::from_value::<Option<PgRange<Date>>>(value).is_err());
            }
            let mut required = span.clone();
            required.nullable = false;
            let validator =
                jsonschema::draft202012::new(&crate::spec::field_type(&required, read)).unwrap();
            assert!(!validator.is_valid(&json!(null)));
            assert!(validator.is_valid(&json!([null, null])));
        }
    }

    #[test]
    fn a_shared_history_preserves_pg_types_and_rejects_other_engines() -> Result<()> {
        let root = tempfile::tempdir()?;
        let plan = Migrations::new(root.path()).model::<ArchiveFilter>();
        plan.validate_for(crate::db::Dialect::Postgres)?;
        for engine in [crate::db::Dialect::Sqlite, crate::db::Dialect::MySql] {
            assert!(
                matches!(plan.validate_for(engine),Err(Error::Schema(message)) if message==REQUIRES_POSTGRES)
            );
        }
        let first = plan.make()?.unwrap();
        let content = std::fs::read(first)?;
        assert!(plan.make()?.is_none());
        assert!(ArchiveFilter::RANK.field().native);
        let raw = serde_json::from_slice::<Json>(&content)?;
        assert!(raw["after"]["models"]["archive.Filter"]["columns"].is_array());
        Ok(())
    }
}
