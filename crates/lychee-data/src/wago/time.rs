//! Conversion between Wago civil timestamps and UTC.
use crate::{Error, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// An instant in UTC, with microsecond precision.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
pub struct UtcTimestamp(i64);

const BAD: Error = Error::Invalid("UTC timestamp (expected RFC 3339 or YYYY-MM-DD HH:MM:SS)");
const DAY: i64 = 86_400;
const MICRO: i64 = 1_000_000;

fn digits(s: &str) -> Result<i64> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD);
    }
    s.parse().map_err(|_| BAD)
}

// Gregorian calendar decomposed into 400-year eras beginning in March.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let y = year.rem_euclid(400);
    let m = if month > 2 { month - 3 } else { month + 9 };
    era * 146097 + y * 365 + y / 4 - y / 100 + (153 * m + 2) / 5 + day - 1 - 719468
}

impl FromStr for UtcTimestamp {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        if !s.is_ascii()
            || s.len() < 19
            || &s[4..5] != "-"
            || &s[7..8] != "-"
            || !matches!(&s[10..11], "T" | "t" | " ")
            || &s[13..14] != ":"
            || &s[16..17] != ":"
        {
            return Err(BAD);
        }
        let (y, m, d) = (digits(&s[..4])?, digits(&s[5..7])?, digits(&s[8..10])?);
        let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        let last = match m {
            2 => 28 + i64::from(leap),
            4 | 6 | 9 | 11 => 30,
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            _ => return Err(BAD),
        };
        let (h, min, sec) = (
            digits(&s[11..13])?,
            digits(&s[14..16])?,
            digits(&s[17..19])?,
        );
        if d == 0 || d > last || h > 23 || min > 59 || sec > 59 {
            return Err(BAD);
        }
        let mut tail = &s[19..];
        let mut micros = 0;
        if let Some(frac) = tail.strip_prefix('.') {
            let len = frac.bytes().take_while(u8::is_ascii_digit).count();
            if len == 0 {
                return Err(BAD);
            }
            let used = len.min(6);
            micros = digits(&frac[..used])? * 10_i64.pow((6 - used) as u32);
            tail = &frac[len..];
        }
        let offset = match tail {
            "" if s.as_bytes()[10] == b' ' => 0,
            "z" | "Z" => 0,
            _ if tail.len() == 6
                && matches!(tail.as_bytes()[0], b'+' | b'-')
                && &tail[3..4] == ":" =>
            {
                let (h, m) = (digits(&tail[1..3])?, digits(&tail[4..])?);
                if h > 23 || m > 59 {
                    return Err(BAD);
                }
                (h * 60 + m) * 60 * if tail.starts_with('-') { -1 } else { 1 }
            }
            _ => return Err(BAD),
        };
        Ok(Self(
            (days(y, m, d) * DAY + h * 3600 + min * 60 + sec - offset) * MICRO + micros,
        ))
    }
}

impl UtcTimestamp {
    pub(super) fn from_seconds(seconds: i64) -> Result<Self> {
        seconds.checked_mul(MICRO).map(Self).ok_or(BAD)
    }
}

impl fmt::Display for UtcTimestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sec = self.0.div_euclid(MICRO);
        let date = sec.div_euclid(DAY) + 719468;
        let era = date.div_euclid(146097);
        let doe = date.rem_euclid(146097);
        let y = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * y + y / 4 - y / 100);
        let mp = (5 * doy + 2) / 153;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = y + era * 400 + i64::from(month <= 2);
        let day = doy - (153 * mp + 2) / 5 + 1;
        let t = sec.rem_euclid(DAY);
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            t / 3600,
            (t / 60) % 60,
            t % 60
        )?;
        let micros = self.0.rem_euclid(MICRO);
        if micros != 0 {
            write!(f, ".{micros:06}")?;
        }
        f.write_str("Z")
    }
}

impl TryFrom<String> for UtcTimestamp {
    type Error = Error;
    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}
impl From<UtcTimestamp> for String {
    fn from(t: UtcTimestamp) -> Self {
        t.to_string()
    }
}
