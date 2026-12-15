//! Dates (ISO 32000-2 7.9.4): `D:YYYYMMDDHHmmSSOHH'mm`.

use crate::error::{Error, ErrorKind, Result};
use crate::object::PdfString;
use std::fmt;

/// The relationship of local time to UT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtOffset {
    /// Not specified: treated as GMT (7.9.4).
    Unspecified,
    /// `Z`: local time equals UT.
    Utc,
    /// `+` or `-` with hours and minutes.
    Offset {
        /// `true` for `+` (local time later than UT).
        positive: bool,
        /// 0-23.
        hours: u8,
        /// 0-59.
        minutes: u8,
    },
}

/// A PDF date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfDate {
    /// Year, 0-9999.
    pub year: u16,
    /// 1-12.
    pub month: u8,
    /// 1-31 (validated against the month).
    pub day: u8,
    /// 0-23.
    pub hour: u8,
    /// 0-59.
    pub minute: u8,
    /// 0-59.
    pub second: u8,
    /// Offset from UT.
    pub offset: UtOffset,
}

fn err(m: &str) -> Error {
    Error::new(ErrorKind::InvalidString, format!("date (7.9.4): {m}"))
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl PdfDate {
    /// A UTC date and time, validated.
    pub fn utc(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Result<Self> {
        let d = Self { year, month, day, hour, minute, second, offset: UtOffset::Utc };
        d.validate()?;
        Ok(d)
    }

    /// The date for a number of seconds since 1970-01-01T00:00:00Z.
    #[must_use]
    pub fn from_unix(secs: u64) -> Self {
        let days = secs / 86_400;
        let rem = secs % 86_400;
        // Civil-from-days (proleptic Gregorian).
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as u16;
        Self {
            year,
            month,
            day,
            hour: (rem / 3600) as u8,
            minute: (rem % 3600 / 60) as u8,
            second: (rem % 60) as u8,
            offset: UtOffset::Utc,
        }
    }

    /// The current time in UTC.
    #[must_use]
    pub fn now() -> Self {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Self::from_unix(secs)
    }

    fn validate(&self) -> Result<()> {
        if self.year > 9999 || !(1..=12).contains(&self.month) {
            return Err(err("year or month out of range"));
        }
        if self.day == 0 || self.day > days_in_month(self.year, self.month) {
            return Err(err("day out of range"));
        }
        if self.hour > 23 || self.minute > 59 || self.second > 59 {
            return Err(err("time out of range"));
        }
        if let UtOffset::Offset { hours, minutes, .. } = self.offset
            && (hours > 23 || minutes > 59)
        {
            return Err(err("UT offset out of range"));
        }
        Ok(())
    }

    /// Parses a date string (the text after text-string decoding). A
    /// terminating apostrophe, as written by PDF 1.7 and earlier, is accepted
    /// (7.9.4 NOTE 2).
    pub fn parse(s: &str) -> Result<Self> {
        let body = s.strip_prefix("D:").ok_or_else(|| err("the prefix D: shall be present"))?;
        let b = body.as_bytes();
        let num = |range: std::ops::Range<usize>| -> Result<Option<u16>> {
            match b.get(range) {
                None => Ok(None),
                Some(d) if d.iter().all(u8::is_ascii_digit) => {
                    Ok(Some(d.iter().fold(0u16, |a, &x| a * 10 + u16::from(x - b'0'))))
                }
                Some(_) => Err(err("digits expected")),
            }
        };
        let year = num(0..4)?.ok_or_else(|| err("the year shall be present"))?;
        let mut d = Self { year, month: 1, day: 1, hour: 0, minute: 0, second: 0, offset: UtOffset::Unspecified };
        let mut pos = 4;
        for (field, len) in [(1, 2), (2, 2), (3, 2), (4, 2), (5, 2)] {
            if pos >= b.len() || !b[pos].is_ascii_digit() {
                break;
            }
            let v = num(pos..pos + len)?.ok_or_else(|| err("truncated field"))? as u8;
            match field {
                1 => d.month = v,
                2 => d.day = v,
                3 => d.hour = v,
                4 => d.minute = v,
                _ => d.second = v,
            }
            pos += len;
        }
        if pos < b.len() {
            let o = b[pos];
            pos += 1;
            let positive = match o {
                b'Z' => None,
                b'+' => Some(true),
                b'-' => Some(false),
                _ => return Err(err("invalid UT relationship")),
            };
            let mut hours = 0u8;
            let mut minutes = 0u8;
            if pos < b.len() {
                hours = num(pos..pos + 2)?.ok_or_else(|| err("truncated UT hours"))? as u8;
                pos += 2;
                if b.get(pos) == Some(&b'\'') {
                    pos += 1;
                    if pos < b.len() {
                        minutes = num(pos..pos + 2)?.ok_or_else(|| err("truncated UT minutes"))? as u8;
                        pos += 2;
                        // Legacy terminating apostrophe.
                        if b.get(pos) == Some(&b'\'') {
                            pos += 1;
                        }
                    }
                }
            }
            if pos != b.len() {
                return Err(err("trailing characters"));
            }
            d.offset = match positive {
                None if hours == 0 && minutes == 0 => UtOffset::Utc,
                None => return Err(err("Z may only be followed by zero offsets")),
                Some(p) => UtOffset::Offset { positive: p, hours, minutes },
            };
        }
        d.validate()?;
        Ok(d)
    }

    /// The date as an XMP / ISO 8601 date-time (ISO 16684-1).
    #[must_use]
    pub fn to_iso8601(&self) -> String {
        let base = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        );
        match self.offset {
            UtOffset::Unspecified | UtOffset::Utc => base + "Z",
            UtOffset::Offset { positive, hours, minutes } => {
                format!("{base}{}{hours:02}:{minutes:02}", if positive { '+' } else { '-' })
            }
        }
    }

    /// The date as a PDF string object.
    #[must_use]
    pub fn to_pdf_string(&self) -> PdfString {
        PdfString::literal(self.to_string().into_bytes())
    }
}

impl fmt::Display for PdfDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "D:{:04}{:02}{:02}{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )?;
        match self.offset {
            UtOffset::Unspecified => Ok(()),
            UtOffset::Utc => write!(f, "Z"),
            UtOffset::Offset { positive, hours, minutes } => {
                write!(f, "{}{hours:02}'{minutes:02}", if positive { '+' } else { '-' })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_example() {
        let d = PdfDate::parse("D:199812231952-08'00").unwrap();
        assert_eq!((d.year, d.month, d.day, d.hour, d.minute, d.second), (1998, 12, 23, 19, 52, 0));
        assert_eq!(d.offset, UtOffset::Offset { positive: false, hours: 8, minutes: 0 });
        assert_eq!(d.to_string(), "D:19981223195200-08'00");
        assert_eq!(d.to_iso8601(), "1998-12-23T19:52:00-08:00");
    }

    #[test]
    fn partial_dates_use_defaults() {
        let d = PdfDate::parse("D:2026").unwrap();
        assert_eq!((d.month, d.day, d.hour), (1, 1, 0));
        assert_eq!(d.offset, UtOffset::Unspecified);
        let d = PdfDate::parse("D:20261215103000Z").unwrap();
        assert_eq!(d.offset, UtOffset::Utc);
        let d = PdfDate::parse("D:20261215103000+01").unwrap();
        assert_eq!(d.offset, UtOffset::Offset { positive: true, hours: 1, minutes: 0 });
        // Legacy terminating apostrophe (NOTE 2) and Z with zero offsets (NOTE 3).
        assert!(PdfDate::parse("D:20261215103000+01'00'").is_ok());
        assert_eq!(PdfDate::parse("D:20261215103000Z00'00").unwrap().offset, UtOffset::Utc);
    }

    #[test]
    fn invalid_dates() {
        for bad in [
            "2026",
            "D:",
            "D:20261315",
            "D:20260230",
            "D:2026121525",
            "D:20261215103000X",
            "D:20261215 1030",
            "D:20261215103000+01'00junk",
            "D:20261215103000Z05",
        ] {
            assert!(PdfDate::parse(bad).is_err(), "{bad}");
        }
        assert!(PdfDate::parse("D:20240229").is_ok(), "leap year");
        assert!(PdfDate::parse("D:21000229").is_err(), "not a leap year");
    }

    #[test]
    fn unix_conversion() {
        assert_eq!(PdfDate::from_unix(0).to_string(), "D:19700101000000Z");
        assert_eq!(PdfDate::from_unix(951_782_400).to_string(), "D:20000229000000Z");
        assert_eq!(PdfDate::from_unix(1_797_292_800).to_string(), "D:20261215000000Z");
        assert_eq!(PdfDate::from_unix(1_797_331_200).to_string(), "D:20261215104000Z");
        let now = PdfDate::now();
        assert!(now.year >= 2025);
    }
}
