// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::types::humanize::ApproxDuration;
use alloc::format;
use alloc::string::String;
use core::{fmt, ops};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

pub use jiff::tz::TimeZone;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateTime {
    pub(crate) dt: ZonedDateTime,
}

impl DateTime {
    pub fn year(&self) -> i32 {
        self.dt.year() as i32
    }

    pub fn month(&self) -> i32 {
        self.dt.month() as i32
    }

    pub fn day(&self) -> i32 {
        self.dt.day() as i32
    }

    pub fn hour(&self) -> i32 {
        self.dt.hour() as i32
    }

    pub fn minute(&self) -> i32 {
        self.dt.minute() as i32
    }

    pub fn second(&self) -> i32 {
        self.dt.second() as i32
    }

    pub fn nanosecond(&self) -> i32 {
        self.dt.nanosecond() as i32
    }

    pub fn humanize(&self, now: &DateTime) -> String {
        let duration = ApproxDuration::between(self, now);
        format!("{}", duration)
    }

    pub fn to_rfc3339(&self) -> String {
        jiff::fmt::strtime::format("%F %T", &self.dt).unwrap()
    }

    pub fn convert_to_timezone(&self, timezone: TimeZone) -> DateTime {
        DateTime {
            dt: self.dt.with_time_zone(timezone),
        }
    }

    pub fn now() -> DateTime {
        DateTime {
            dt: ZonedDateTime::now(),
        }
    }

    pub fn from_millis_local(millis: i64) -> DateTime {
        DateTime {
            dt: Timestamp::new(millis / 1000, ((millis % 1000) * 1000_000) as i32)
                .unwrap()
                .to_zoned_datetime(TimeZone::system()),
        }
    }

    pub fn from_millis_utc(millis: i64) -> DateTime {
        DateTime {
            dt: Timestamp::new(millis / 1000, ((millis % 1000) * 1000_000) as i32)
                .unwrap()
                .to_zoned_datetime(TimeZone::UTC),
        }
    }

    pub fn checked_sub(&self, right: SignedDuration) -> Option<DateTime> {
        self.dt.checked_sub(right).map(Into::into).ok()
    }

    pub fn checked_add(&self, right: SignedDuration) -> Option<DateTime> {
        self.dt.checked_add(right).map(Into::into).ok()
    }
}

impl Default for DateTime {
    fn default() -> Self {
        DateTime {
            dt: Timestamp::UNIX_EPOCH.to_zoned_datetime(TimeZone::system()),
        }
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.dt.strftime("%F %T [%:Q]"))
    }
}

impl<'a> ops::Sub for &'a DateTime {
    type Output = SignedDuration;

    fn sub(self, rhs: Self) -> Self::Output {
        self.dt.duration_since(&rhs.dt)
    }
}

impl From<ZonedDateTime> for DateTime {
    fn from(value: ZonedDateTime) -> Self {
        DateTime { dt: value }
    }
}

#[cfg(test)]
mod tests {
    use super::DateTime;

    #[test]
    fn test_from_millis_utc() {
        let dt = DateTime::from_millis_utc(1781746175823);
        assert_eq!(dt.to_rfc3339(), "2026-06-18 01:29:35");
    }
}
