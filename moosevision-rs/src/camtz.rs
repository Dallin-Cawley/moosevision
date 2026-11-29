//! Writing capture times (Python: `sorting/camtz.py`). By default (`none`) they're written exactly
//! as the camera shows them: local wall-clock time, with no zone. A fixed zone (`MDT`, `-06:00`)
//! adds that offset to every time; use it only for cameras kept on one offset all year.
//! Grouping and folder names always use the camera's own clock.

use anyhow::{Result, bail};
use chrono::{FixedOffset, NaiveDateTime, Utc};

const FORMAT: &str = "%Y-%m-%dT%H:%M:%S";
const ABBREVIATIONS: [(&str, i32); 13] = [
    ("UTC", 0), ("GMT", 0), ("Z", 0), ("EDT", -4), ("EST", -5), ("CDT", -5), ("CST", -6),
    ("MDT", -6), ("MST", -7), ("PDT", -7), ("PST", -8), ("AKDT", -8), ("AKST", -9),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraTz(Option<FixedOffset>);

impl CameraTz {
    /// `MDT`, `MST`, `UTC`, …, an offset like `-06:00` / `+0530` / `UTC-7`, or `none` (times without a zone).
    pub fn parse(s: &str) -> Result<CameraTz> {
        let t = s.trim().to_ascii_uppercase();
        if t.is_empty() || t == "NONE" {
            return Ok(CameraTz(None));
        }
        if let Some((_, h)) = ABBREVIATIONS.iter().find(|(name, _)| *name == t) {
            return Ok(CameraTz(FixedOffset::east_opt(h * 3600)));
        }
        let rest = t.strip_prefix("UTC").or_else(|| t.strip_prefix("GMT")).unwrap_or(&t);
        let (sign, digits) = match rest.chars().next() {
            Some('+') => (1, &rest[1..]),
            Some('-') => (-1, &rest[1..]),
            _ => bail!("unknown time zone {s:?}: use e.g. MDT, MST, -06:00 or none"),
        };
        // hours: 1-2 digits; minutes: 2 digits, after ':' or as the last two of four digits (+0530)
        let (h, m) = match digits.split_once(':') {
            Some((h, m)) => (h, m),
            None if digits.len() == 4 => digits.split_at(2),
            None => (digits, "00"),
        };
        let numeric = |x: &str, lens: &[usize]| lens.contains(&x.len()) && x.bytes().all(|b| b.is_ascii_digit());
        if numeric(h, &[1, 2]) && numeric(m, &[2]) {
            let (h, m): (i32, i32) = (h.parse()?, m.parse()?);
            if h <= 14 && m < 60 {
                return Ok(CameraTz(FixedOffset::east_opt(sign * (h * 3600 + m * 60))));
            }
        }
        bail!("unknown time zone {s:?}: use e.g. MDT, MST, -06:00 or none")
    }

    /// A capture time (camera clock), with the camera's zone.
    pub fn stamp(&self, t: &NaiveDateTime) -> String {
        match self.0 {
            Some(o) => t.and_local_timezone(o).single().map_or_else(|| t.format(FORMAT).to_string(), |t| t.format("%Y-%m-%dT%H:%M:%S%:z").to_string()),
            None => t.format(FORMAT).to_string(),
        }
    }

    /// Now, in the camera's zone (without one: this machine's local time).
    pub fn now(&self) -> String {
        match self.0 {
            Some(o) => Utc::now().with_timezone(&o).format("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            None => chrono::Local::now().format(FORMAT).to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn t() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2024, 10, 8).unwrap().and_hms_opt(18, 14, 54).unwrap()
    }

    #[test]
    fn parses_names_and_offsets() {
        for (s, want) in [("MDT", "-06:00"), ("mdt", "-06:00"), ("MST", "-07:00"), ("UTC", "+00:00"), ("-06:00", "-06:00"),
                          ("-6", "-06:00"), ("+0530", "+05:30"), ("UTC-7", "-07:00"), (" +09:30 ", "+09:30")] {
            assert_eq!(CameraTz::parse(s).unwrap().stamp(&t()), format!("2024-10-08T18:14:54{want}"), "{s}");
        }
        assert_eq!(CameraTz::parse("none").unwrap().stamp(&t()), "2024-10-08T18:14:54");
        for bad in ["America/Denver", "Mountain", "+15", "-06:60", "+", "6", "+123456"] {
            assert!(CameraTz::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn now_carries_the_offset() {
        assert!(CameraTz::parse("MDT").unwrap().now().ends_with("-06:00"));
        assert!(!CameraTz::parse("none").unwrap().now().contains('+'));
    }
}
