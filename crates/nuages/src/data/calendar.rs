//! The storage and wire formats are independent of the host time zone.
use std::{fmt, ops::Range, str::FromStr, time::SystemTime};

use jiff::{
    SignedDuration, Timestamp, civil,
    fmt::temporal::Pieces,
    tz::{AmbiguousOffset, Offset, TimeZone, TimeZoneDatabase},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Error, Result};

const EPOCH: civil::DateTime = civil::datetime(1970, 1, 1, 0, 0, 0, 0);
const SECONDS_PER_DAY: i64 = 86_400;
pub(super) const MICROS_PER_DAY: i64 = SECONDS_PER_DAY * 1_000_000;

/// A Gregorian date in years 0001 through 9999, written as `YYYY-MM-DD`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date(civil::Date);

impl Date {
    /// The half-open UTC window for a civil day in the bundled IANA database.
    /// Daylight saving can change its length. A skipped date has an empty
    /// window. An unrepresentable boundary or disjoint window is an error.
    pub fn day_range(self, zone_name: &str) -> Result<Range<UtcDateTime>> {
        date_range(self.0, self.0, zone_name)
    }

    /// The half-open UTC window for the local month containing this date.
    /// Resolve both calendar boundaries independently, as in [Self::day_range].
    pub fn month_range(self, zone_name: &str) -> Result<Range<UtcDateTime>> {
        date_range(self.0.first_of_month(), self.0.last_of_month(), zone_name)
    }

    #[cfg(feature = "i18n")]
    pub(crate) fn display_parts(self) -> (i32, u8, u8) {
        (
            self.0.year().into(),
            self.0.month() as u8,
            self.0.day() as u8,
        )
    }

    pub(crate) const MIN_RAW: i64 = -719_162;
    pub(crate) const MAX_RAW: i64 = 2_932_896;

    pub(crate) fn raw(self) -> i64 {
        self.0.duration_since(EPOCH.date()).as_secs() / SECONDS_PER_DAY
    }

    pub(crate) fn from_raw(value: i64) -> Result<Self> {
        if !(Self::MIN_RAW..=Self::MAX_RAW).contains(&value) {
            return Err(Error::Invalid("date"));
        }
        EPOCH
            .date()
            .checked_add(SignedDuration::from_secs(value * SECONDS_PER_DAY))
            .map(Self)
            .map_err(|_| Error::Invalid("date"))
    }
}

fn date_shape(bytes: &[u8]) -> bool {
    matches!(bytes, [_, _, _, _, b'-', _, _, b'-', _, _])
}

impl FromStr for Date {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        if !date_shape(s.as_bytes()) {
            return Err(Error::Invalid("date"));
        }
        let date: civil::Date = s.parse().map_err(|_| Error::Invalid("date"))?;
        if date.year() < 1 {
            return Err(Error::Invalid("date"));
        }
        Ok(Self(date))
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Wall-clock time without a date or time zone, at microsecond precision.
/// Accepts `HH:MM` or `HH:MM:SS` with an optional 1–6 digit fractional second.
/// Output always includes seconds and omits trailing fractional zeros.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalTime(civil::Time);

impl LocalTime {
    #[cfg(feature = "i18n")]
    pub(crate) fn display_parts(self) -> (u8, u8, u8, u32) {
        (
            self.0.hour() as u8,
            self.0.minute() as u8,
            self.0.second() as u8,
            self.0.subsec_nanosecond() as u32,
        )
    }

    pub(crate) const MIN_RAW: i64 = 0;
    pub(crate) const MAX_RAW: i64 = MICROS_PER_DAY - 1;

    pub(crate) fn raw(self) -> i64 {
        self.0.duration_since(civil::Time::midnight()).as_micros() as i64
    }

    pub(crate) fn from_raw(value: i64) -> Result<Self> {
        if !(Self::MIN_RAW..=Self::MAX_RAW).contains(&value) {
            return Err(Error::Invalid("local_time"));
        }
        civil::Time::midnight()
            .checked_add(SignedDuration::from_micros(value))
            .map(Self)
            .map_err(|_| Error::Invalid("local_time"))
    }
}

// Jiff's Temporal parser also accepts compact times and clamps leap seconds.
// Check the narrower wire grammar first, leaving calendar validation to Jiff.
fn clock_with_seconds(bytes: &[u8]) -> bool {
    let [_, _, b':', _, _, b':', b'0'..=b'5', _, tail @ ..] = bytes else {
        return false;
    };
    match tail {
        [] => true,
        [b'.', digits @ ..] => {
            (1..=6).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit)
        }
        _ => false,
    }
}

impl FromStr for LocalTime {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        let bytes = s.as_bytes();
        if !matches!(bytes, [_, _, b':', _, _]) && !clock_with_seconds(bytes) {
            return Err(Error::Invalid("local_time"));
        }
        s.parse()
            .map(Self)
            .map_err(|_| Error::Invalid("local_time"))
    }
}

impl fmt::Display for LocalTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// An instant with microsecond precision, serialized in UTC with a `Z` suffix.
/// RFC 3339 input requires seconds and an explicit `Z` or `±HH:MM` offset.
/// The supplied and normalized dates must both be in years 0001 through 9999.
/// Leap seconds and fractions longer than six digits are rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcDateTime(civil::DateTime);

fn zone(name: &str) -> Result<TimeZone> {
    // Use the same rules even if another crate enables system zoneinfo.
    let zone = TimeZoneDatabase::bundled()
        .get(name)
        .map_err(|_| Error::Invalid("time_zone"))?;
    // Jiff's sentinel Etc/Unknown otherwise behaves like UTC.
    if zone.is_unknown() {
        return Err(Error::Invalid("time_zone"));
    }
    Ok(zone)
}

fn date_range(first: civil::Date, last: civil::Date, name: &str) -> Result<Range<UtcDateTime>> {
    let zone = zone(name)?;
    let boundary = |day: civil::Date| {
        let midnight = day.to_datetime(civil::Time::midnight());
        let offset = zone.to_ambiguous_timestamp(midnight).offset();
        if let AmbiguousOffset::Unambiguous { offset } = offset {
            // Keep the four-digit range even near Jiff's timestamp ceiling.
            return UtcDateTime::at_offset(midnight, offset);
        }
        // Jiff picks the first midnight of a fold, or the transition itself
        // when a gap skips midnight (possibly skipping this entire date).
        let start = day
            .to_zoned_datetime(zone.clone())
            .map_err(|_| Error::Invalid("utc_datetime"))?
            .timestamp();
        if matches!(offset, AmbiguousOffset::Fold { .. }) {
            // Some historical transitions briefly entered the new date and
            // then went back to yesterday. One UTC interval cannot express it.
            if let Some(change) = zone.following(start).next()
                && zone.to_datetime(change.timestamp()).date() < day
            {
                return Err(Error::Invalid("disjoint_local_range"));
            }
        }
        UtcDateTime::from_raw(start.as_microsecond())
    };
    let start = boundary(first)?;
    let end = if last == civil::Date::MAX {
        // The next civil year is outside Jiff, but the end can still fit in
        // UTC. Resolve the last local microsecond itself before advancing it.
        let tick = last.at(23, 59, 59, 999_999_000);
        let AmbiguousOffset::Unambiguous { offset } = zone.to_ambiguous_timestamp(tick).offset()
        else {
            return Err(Error::Invalid("utc_datetime"));
        };
        UtcDateTime::from_raw(UtcDateTime::at_offset(tick, offset)?.raw() + 1)?
    } else {
        boundary(last.tomorrow().map_err(|_| Error::Invalid("date"))?)?
    };
    Ok(start..end)
}

impl UtcDateTime {
    /// Read the application clock once at the precision stored by every backend.
    pub fn now() -> Result<Self> {
        let now =
            Timestamp::try_from(SystemTime::now()).map_err(|_| Error::Invalid("utc_datetime"))?;
        Self::from_raw(now.as_microsecond())
    }

    pub(crate) const MIN_RAW: i64 = Date::MIN_RAW * MICROS_PER_DAY;
    pub(crate) const MAX_RAW: i64 = (Date::MAX_RAW + 1) * MICROS_PER_DAY - 1;

    pub(crate) fn raw(self) -> i64 {
        // The full four-digit year range fits in signed 64-bit microseconds.
        self.0.duration_since(EPOCH).as_micros() as i64
    }

    pub(crate) fn from_raw(value: i64) -> Result<Self> {
        if !(Self::MIN_RAW..=Self::MAX_RAW).contains(&value) {
            return Err(Error::Invalid("utc_datetime"));
        }
        EPOCH
            .checked_add(SignedDuration::from_micros(value))
            .map(Self)
            .map_err(|_| Error::Invalid("utc_datetime"))
    }

    fn at_offset(local: civil::DateTime, offset: Offset) -> Result<Self> {
        let utc = local
            .checked_sub(SignedDuration::from(offset))
            .map_err(|_| Error::Invalid("utc_datetime"))?;
        if local.year() < 1 || utc.year() < 1 {
            return Err(Error::Invalid("utc_datetime"));
        }
        Ok(Self(utc))
    }

    /// Resolve a local date and clock time in a named IANA time zone.
    /// A skipped time returns `Invalid("nonexistent_local_time")`. A repeated
    /// time returns `Invalid("ambiguous_local_time")`. An explicit RFC 3339
    /// offset can identify either instant when a clock repeats.
    pub fn from_local(date: Date, time: LocalTime, zone_name: &str) -> Result<Self> {
        let local = date.0.to_datetime(time.0);
        match zone(zone_name)?.to_ambiguous_timestamp(local).offset() {
            AmbiguousOffset::Unambiguous { offset } => Self::at_offset(local, offset),
            AmbiguousOffset::Gap { .. } => Err(Error::Invalid("nonexistent_local_time")),
            AmbiguousOffset::Fold { .. } => Err(Error::Invalid("ambiguous_local_time")),
        }
    }

    // A daily schedule skips a nonexistent wall time and uses the first
    // occurrence in a fold. Interactive input still requires disambiguation.
    pub(crate) fn scheduled(date: Date, time: LocalTime, zone_name: &str) -> Result<Option<Self>> {
        let local = date.0.to_datetime(time.0);
        let offset = match zone(zone_name)?.to_ambiguous_timestamp(local).offset() {
            AmbiguousOffset::Unambiguous { offset } => offset,
            AmbiguousOffset::Gap { .. } => return Ok(None),
            AmbiguousOffset::Fold { before, .. } => before,
        };
        Self::at_offset(local, offset).map(Some)
    }

    /// Project this instant into a named IANA time zone, e.g. `Asia/Seoul`.
    /// During a fold, two distinct instants can have the same local clock time.
    pub fn to_local(self, zone_name: &str) -> Result<(Date, LocalTime)> {
        let zone = zone(zone_name)?;
        let local = if let Ok(timestamp) = Timestamp::from_microsecond(self.raw()) {
            zone.to_datetime(timestamp)
        } else {
            // Timestamp reserves the end of 9999 for offset headroom. At that
            // edge, accept an offset only after checking the exact local time
            // resolves unambiguously back to this instant.
            let offset = zone.to_offset(Timestamp::MAX);
            let local = self
                .0
                .checked_add(SignedDuration::from(offset))
                .map_err(|_| Error::Invalid("date"))?;
            if zone.to_ambiguous_timestamp(local).offset()
                != (AmbiguousOffset::Unambiguous { offset })
            {
                return Err(Error::Invalid("utc_datetime"));
            }
            local
        };
        if local.year() < 1 {
            return Err(Error::Invalid("date"));
        }
        Ok((Date(local.date()), LocalTime(local.time())))
    }
}

impl FromStr for UtcDateTime {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        const INVALID: Error = Error::Invalid("utc_datetime");
        let (date, rest) = s.as_bytes().split_at_checked(10).ok_or(INVALID)?;
        let clock = match rest {
            [b'T' | b't', clock @ .., b'Z' | b'z']
            | [b'T' | b't', clock @ .., b'+' | b'-', _, _, b':', _, _] => clock,
            _ => return Err(INVALID),
        };
        if !date_shape(date) || !clock_with_seconds(clock) {
            return Err(INVALID);
        }
        let parts = Pieces::parse(s).map_err(|_| INVALID)?;
        let offset = parts.to_numeric_offset().ok_or(INVALID)?;
        if i64::from(offset.seconds()).abs() >= SECONDS_PER_DAY {
            return Err(INVALID);
        }
        Self::at_offset(
            parts.date().to_datetime(parts.time().ok_or(INVALID)?),
            offset,
        )
    }
}

impl fmt::Display for UtcDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}Z", self.0)
    }
}

macro_rules! string_serde {
    ($ty:ty) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error> {
                String::deserialize(deserializer)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}

string_serde!(Date);
string_serde!(LocalTime);
string_serde!(UtcDateTime);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn storage_preserves_both_endpoints_and_pre_epoch_micros() -> Result<()> {
        macro_rules! bounds {
            ($ty:ident, $min:literal, $max:literal) => {{
                for (raw, text) in [($ty::MIN_RAW, $min), ($ty::MAX_RAW, $max)] {
                    let value = $ty::from_raw(raw)?;
                    assert_eq!(value.to_string(), text);
                    assert_eq!(text.parse::<$ty>()?.raw(), raw);
                }
                assert!($ty::from_raw($ty::MIN_RAW - 1).is_err());
                assert!($ty::from_raw($ty::MAX_RAW + 1).is_err());
            }};
        }
        bounds!(Date, "0001-01-01", "9999-12-31");
        bounds!(LocalTime, "00:00:00", "23:59:59.999999");
        bounds!(
            UtcDateTime,
            "0001-01-01T00:00:00Z",
            "9999-12-31T23:59:59.999999Z"
        );
        assert_eq!("1969-12-31".parse::<Date>()?.raw(), -1);
        assert_eq!("00:00:00.000001".parse::<LocalTime>()?.raw(), 1);
        let before = "1970-01-01T08:59:59.999999+09:00".parse::<UtcDateTime>()?;
        assert_eq!(before, UtcDateTime::from_raw(-1)?);
        assert!(before < UtcDateTime::from_raw(0)?);
        Ok(())
    }

    #[test]
    fn wire_values_normalize_without_rounding() -> Result<()> {
        let input = json!(["2024-02-29", "09:05", "2024-02-29t23:15:01.023400-04:30"]);
        let values: (Date, LocalTime, UtcDateTime) = serde_json::from_value(input)?;
        assert_eq!(
            json!(values),
            json!(["2024-02-29", "09:05:00", "2024-03-01T03:45:01.0234Z"])
        );
        assert_eq!(
            values.2,
            "2024-03-01t03:45:01.0234z".parse::<UtcDateTime>()?
        );
        assert_eq!("1970-01-01T00:00:00-00:00".parse::<UtcDateTime>()?.raw(), 0);
        assert!(serde_json::from_value::<Date>(json!(0)).is_err());
        Ok(())
    }

    #[test]
    fn malformed_and_lossy_inputs_are_rejected() {
        for s in [
            "0000-01-01",
            "1900-02-29",
            "2024-2-01",
            "20240201",
            "2024-02-01T01:00",
        ] {
            assert!(s.parse::<Date>().is_err(), "{s}");
        }
        for s in [
            "1:23",
            "13:60",
            "24:00",
            "12:34Z",
            "12:34:56.",
            "23:59:60",
            "09:30:00.1234560",
        ] {
            assert!(s.parse::<LocalTime>().is_err(), "{s}");
        }
        for s in [
            "2024-02-29T12:00Z",
            "2024-02-29 12:00:00Z",
            "2024-02-29T12:00:00",
            "2024-02-29T12:00:00+0900",
            "2024-02-29T12:00:00+24:00",
            "2024-02-29T12:00:00.1234567Z",
            "2016-12-31T23:59:60Z",
            "0000-12-31T23:59:59-01:00",
            "0001-01-01T00:00:00+00:01",
            "9999-12-31T23:59:59-00:01",
        ] {
            assert!(s.parse::<UtcDateTime>().is_err(), "{s}");
        }
    }

    #[test]
    fn named_zones_preserve_dates_and_report_gaps_and_folds() -> Result<()> {
        let date = "2024-03-01".parse()?;
        let time = "00:30:00.000001".parse()?;
        let instant = UtcDateTime::from_local(date, time, "Asia/Seoul")?;
        assert_eq!(instant.to_string(), "2024-02-29T15:30:00.000001Z");
        assert_eq!(instant.to_local("Asia/Seoul")?, (date, time));
        for name in ["Etc/Unknown", "Fake/Zone", "+09:00"] {
            assert!(matches!(
                instant.to_local(name),
                Err(Error::Invalid("time_zone"))
            ));
        }
        let ny = "America/New_York";
        assert!(matches!(
            UtcDateTime::from_local("2024-03-10".parse()?, "02:30".parse()?, ny),
            Err(Error::Invalid("nonexistent_local_time"))
        ));
        let first = "2024-11-03T01:30:00-04:00".parse::<UtcDateTime>()?;
        let second = "2024-11-03T01:30:00-05:00".parse::<UtcDateTime>()?;
        assert!(first < second);
        let (date, time) = first.to_local(ny)?;
        assert_eq!(second.to_local(ny)?, (date, time));
        assert!(matches!(
            UtcDateTime::from_local(date, time, ny),
            Err(Error::Invalid("ambiguous_local_time"))
        ));
        let last = UtcDateTime::from_raw(UtcDateTime::MAX_RAW)?;
        let (date, time) = last.to_local("UTC")?;
        assert_eq!(UtcDateTime::from_local(date, time, "UTC")?, last);
        assert!(last.to_local("Asia/Seoul").is_err());
        Ok(())
    }
}
