//! Points in time in UTC.

use crate::der::{GENERALIZED_TIME, UTC_TIME, Value, encode};
use crate::{Error, Result};

/// Seconds since 1970-01-01 00:00:00 UTC, without leap seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(pub i64);

impl Time {
    /// The time of the system clock.
    #[must_use]
    pub fn now() -> Self {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        Self(since.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX)))
    }

    /// A time from its parts: year, month, day, hour, minute, second.
    /// `None` if they are out of range.
    #[must_use]
    pub fn from_utc(parts: [u32; 6]) -> Option<Self> {
        let [year, month, day, hour, minute, second] = parts.map(i64::from);
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            2 => 28 + i64::from(leap),
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => return None,
        };
        if year > 9999 || !(1..=days).contains(&day) || hour > 23 || minute > 59 || second > 60 {
            return None;
        }
        // Days since 0000-03-01, with years that start in March.
        let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
        let era = y.div_euclid(400);
        let year_of_era = y.rem_euclid(400);
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + (153 * m + 2) / 5 + day - 1;
        let days = era * 146_097 + day_of_era - 719_468;
        Some(Self(days * 86_400 + hour * 3600 + minute * 60 + second.min(59)))
    }

    /// Year, month, day, hour, minute and second in UTC.
    #[must_use]
    pub fn to_utc(self) -> [i64; 6] {
        let (days, seconds) = (self.0.div_euclid(86_400) + 719_468, self.0.rem_euclid(86_400));
        let (era, day_of_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let m = (5 * day_of_year + 2) / 153;
        let month = if m < 10 { m + 3 } else { m - 9 };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        [year, month, day_of_year - (153 * m + 2) / 5 + 1, seconds / 3600, seconds / 60 % 60, seconds % 60]
    }

    /// Parses UTCTime or GeneralizedTime (RFC 5280 4.1.2.5); fractions of
    /// seconds (RFC 3161) are ignored.
    pub(crate) fn parse(value: &Value<'_>) -> Result<Self> {
        let bad = || Error::Malformed("invalid time".into());
        let text = value.content.strip_suffix(b"Z").ok_or_else(bad)?;
        let digits = text.split(|&b| b == b'.').next().unwrap_or_default();
        let century = match value.tag {
            UTC_TIME => 0,
            GENERALIZED_TIME => 2,
            _ => return Err(bad()),
        };
        // The seconds may be missing in UTCTime of old certificates.
        if digits.len() != 12 + century && !(century == 0 && digits.len() == 10) {
            return Err(bad());
        }
        let number = |part: &[u8]| -> Result<u32> {
            part.iter()
                .try_fold(0, |acc, &b| if b.is_ascii_digit() { Ok(acc * 10 + u32::from(b - b'0')) } else { Err(bad()) })
        };
        let (year, rest) = digits.split_at(2 + century);
        let year = match (number(year)?, century) {
            (year, 2) => year,
            (year @ 50.., _) => 1900 + year,
            (year, _) => 2000 + year,
        };
        let mut parts = [year, 0, 0, 0, 0, 0];
        for (part, text) in parts[1..].iter_mut().zip(rest.chunks(2)) {
            *part = number(text)?;
        }
        Self::from_utc(parts).ok_or_else(bad)
    }

    /// GeneralizedTime as in time-stamps (RFC 3161 2.4.2).
    pub(crate) fn encode_generalized(self) -> Vec<u8> {
        let [year, month, day, hour, minute, second] = self.to_utc();
        encode(GENERALIZED_TIME, &[format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}Z").as_bytes()])
    }
}

impl std::fmt::Display for Time {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [year, month, day, hour, minute, second] = self.to_utc();
        write!(f, "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::der::single;

    #[test]
    fn conversions() {
        assert_eq!(Time::from_utc([1970, 1, 1, 0, 0, 0]), Some(Time(0)));
        assert_eq!(Time::from_utc([2000, 2, 29, 12, 0, 0]), Some(Time(951_825_600)));
        assert_eq!(Time::from_utc([2026, 12, 15, 10, 44, 44]).unwrap().to_string(), "2026-12-15 10:44:44 UTC");
        for days in (-200_000..200_000).step_by(37) {
            let time = Time(days * 86_400 + 4711);
            assert_eq!(Time::from_utc(time.to_utc().map(|p| p as u32)), Some(time));
        }
        for bad in [[2023, 2, 29, 0, 0, 0], [2023, 13, 1, 0, 0, 0], [2023, 4, 31, 0, 0, 0], [2023, 1, 1, 24, 0, 0]] {
            assert!(Time::from_utc(bad).is_none());
        }
    }

    #[test]
    fn encodings() {
        let parse = |tag, text: &str| Time::parse(&single(&encode(tag, &[text.as_bytes()])).unwrap());
        let time = Time::from_utc([2026, 1, 2, 3, 4, 5]).unwrap();
        assert_eq!(parse(UTC_TIME, "260102030405Z").unwrap(), time);
        assert_eq!(parse(GENERALIZED_TIME, "20260102030405Z").unwrap(), time);
        assert_eq!(parse(GENERALIZED_TIME, "20260102030405.25Z").unwrap(), time);
        assert_eq!(parse(UTC_TIME, "500101000000Z").unwrap().to_utc()[0], 1950);
        for (tag, text) in
            [(UTC_TIME, "260102030405"), (UTC_TIME, "2601020304xxZ"), (GENERALIZED_TIME, "260102030405Z")]
        {
            assert!(parse(tag, text).is_err());
        }
        assert_eq!(Time::parse(&single(&time.encode_generalized()).unwrap()).unwrap(), time);
    }
}
