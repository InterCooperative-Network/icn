//! UTC timestamps with stable membership storage and HTTP representations.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
pub use time::Duration;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

/// Seconds and subsecond precision are kept separate so serialized leap
/// seconds round-trip without being rounded to 59.999999999.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct UtcTimestamp {
    second: i64,
    nanos: u32,
}

impl UtcTimestamp {
    const FIRST_SECOND: i64 = -8_334_601_228_800;
    const LAST_SECOND: i64 = 8_210_266_876_799;
    const BILLION: u32 = 1_000_000_000;

    pub const EPOCH: Self = Self {
        second: 0,
        nanos: 0,
    };

    /// Preserve the previous saturation bound for decision-carried join times.
    pub const MAX: Self = Self {
        second: Self::LAST_SECOND,
        nanos: 999_999_999,
    };

    pub fn now() -> Self {
        Self::from_utc(OffsetDateTime::now_utc())
    }

    fn from_utc(t: OffsetDateTime) -> Self {
        Self {
            second: t.unix_timestamp(),
            nanos: t.nanosecond(),
        }
    }

    pub fn timestamp(self) -> i64 {
        self.second
    }

    pub fn from_timestamp(second: i64) -> Option<Self> {
        (Self::FIRST_SECOND..=Self::LAST_SECOND)
            .contains(&second)
            .then_some(Self { second, nanos: 0 })
    }

    /// UTC calendar fields for policies, quotas and meeting identifiers.
    pub fn utc(self) -> OffsetDateTime {
        let ns = i128::from(self.second) * i128::from(Self::BILLION)
            + i128::from(self.nanos % Self::BILLION);
        match OffsetDateTime::from_unix_timestamp_nanos(ns) {
            Ok(t) => t,
            Err(_) => unreachable!("timestamp validated on construction"),
        }
    }

    fn text(self, suffix: &str) -> String {
        let t = self.utc();
        let y = t.year();
        let year = if (0..=9999).contains(&y) {
            format!("{y:04}")
        } else {
            format!("{y:+05}")
        };
        let n = t.nanosecond();
        let fraction = if n == 0 {
            String::new()
        } else if n.is_multiple_of(1_000_000) {
            format!(".{:03}", n / 1_000_000)
        } else if n.is_multiple_of(1_000) {
            format!(".{:06}", n / 1_000)
        } else {
            format!(".{n:09}")
        };
        let second = if self.nanos >= Self::BILLION {
            60
        } else {
            t.second()
        };
        format!(
            "{year}-{:02}-{:02}T{:02}:{:02}:{second:02}{fraction}{suffix}",
            u8::from(t.month()),
            t.day(),
            t.hour(),
            t.minute(),
        )
    }

    /// API responses historically use a numeric UTC offset.
    pub fn to_rfc3339(self) -> String {
        self.text("+00:00")
    }

    fn parse(s: &str) -> Option<Self> {
        // RFC 3339 uses four year digits. Parse stored signed years through
        // an equivalent Gregorian leap cycle, then put the actual year back.
        let mut signed_year = None;
        let mut input = if s.starts_with(['+', '-']) {
            let (digits, tail) = s.get(1..)?.split_once('-')?;
            let year = s.get(..digits.len() + 1)?.parse::<i32>().ok()?;
            if !(-262143..=262142).contains(&year) {
                return None;
            }
            signed_year = Some(year);
            format!("{}-{tail}", 2000 + year.rem_euclid(400))
        } else {
            s.to_owned()
        };
        let leap = input.get(17..19) == Some("60");
        if leap {
            input.replace_range(17..19, "59");
        }
        let mut t = OffsetDateTime::parse(&input, &Rfc3339).ok()?;
        if let Some(year) = signed_year {
            t = t.replace_year(year).ok()?;
        }
        let mut stamp = Self::from_timestamp(t.unix_timestamp())?;
        stamp.nanos = t.nanosecond() + if leap { Self::BILLION } else { 0 };
        Some(stamp)
    }
}

impl UtcTimestamp {
    fn shift(self, delta: Duration) -> Self {
        // Keep arithmetic inside the range accepted by the persisted format.
        let mut t = self.utc().saturating_add(delta);
        if self.nanos >= Self::BILLION {
            if t.unix_timestamp() == self.second {
                return Self {
                    second: self.second,
                    nanos: Self::BILLION + t.nanosecond(),
                };
            }
            if delta.is_negative() {
                t += Duration::seconds(1);
            }
        }
        match t.unix_timestamp() {
            second if second < Self::FIRST_SECOND => Self {
                second: Self::FIRST_SECOND,
                nanos: 0,
            },
            second if second > Self::LAST_SECOND => Self::MAX,
            _ => Self::from_utc(t),
        }
    }
}

impl std::ops::Add<Duration> for UtcTimestamp {
    type Output = Self;

    fn add(self, delta: Duration) -> Self {
        self.shift(delta)
    }
}

impl std::ops::Sub<Duration> for UtcTimestamp {
    type Output = Self;

    fn sub(self, delta: Duration) -> Self {
        match delta.checked_neg() {
            Some(inverse) => self.shift(inverse),
            None => Self::MAX,
        }
    }
}

impl Serialize for UtcTimestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text("Z"))
    }
}

impl<'de> Deserialize<'de> for UtcTimestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("invalid UTC timestamp"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_strings_and_binary_records_round_trip() {
        for s in [
            "1970-01-01T00:00:00Z",
            "1969-12-31T23:59:59.100Z",
            "2024-02-29T09:00:00.123400Z",
            "2020-01-01T01:02:03.100000001Z",
            "2016-12-31T23:59:60.125Z",
            "+262142-12-31T23:59:59.999999999Z",
        ] {
            let json = serde_json::json!(s);
            let t: UtcTimestamp = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(serde_json::to_value(t).unwrap(), json);
            let bytes = bincode::serialize(s).unwrap();
            assert_eq!(bincode::deserialize::<UtcTimestamp>(&bytes).unwrap(), t);
            assert_eq!(bincode::serialize(&t).unwrap(), bytes);
        }
    }

    #[test]
    fn offset_normalization_calendar_and_limits() {
        let leap = UtcTimestamp::parse("2016-12-31T23:59:60.125Z").unwrap();
        assert_eq!(
            (leap + Duration::milliseconds(125)).text("Z"),
            "2016-12-31T23:59:60.250Z"
        );
        let t = UtcTimestamp::parse("2024-03-01T01:00:00+01:00").unwrap();
        assert_eq!(t.to_rfc3339(), "2024-03-01T00:00:00+00:00");
        assert_eq!((t - Duration::seconds(1)).utc().day(), 29);
        let sun = UtcTimestamp::parse("2024-03-03T00:00:00Z").unwrap();
        assert_eq!(sun.utc().weekday().number_days_from_sunday(), 0);
        assert!(UtcTimestamp::parse("2024-02-30T00:00:00Z").is_none());
        assert_eq!(UtcTimestamp::from_timestamp(-1).unwrap().timestamp(), -1);
        assert_eq!(
            UtcTimestamp::from_timestamp(i64::MAX)
                .unwrap_or(UtcTimestamp::MAX)
                .text("Z"),
            "+262142-12-31T23:59:59.999999999Z"
        );
    }
}
