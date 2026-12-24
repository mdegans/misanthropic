//! RFC 3339 timestamps on the wire, [`SystemTime`] in the public types.
//!
//! The crate's public API names no date-and-time crate: a timestamp field
//! is a [`SystemTime`], which `chrono`, `time` and `jiff` all convert from
//! and to. [`parse`] and [`format`](format()) are for a program with none of
//! them:
//!
//! ```rust
//! use misanthropic::timestamp;
//!
//! let released = timestamp::parse("2026-12-21T00:00:00Z")?;
//! let day_after = released + std::time::Duration::from_secs(24 * 60 * 60);
//! assert_eq!(timestamp::format(day_after)?, "2026-12-22T00:00:00Z");
//! # Ok::<(), timestamp::Error>(())
//! ```
// The crate that parses and formats is private to this module, `Error`
// included, so it can change without changing the API.

use std::time::{Duration, SystemTime};

use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Why a timestamp could not be read or written.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(Kind);

/// What an [`Error`] is.
#[derive(Debug, thiserror::Error)]
enum Kind {
    /// Not an RFC 3339 timestamp.
    #[error("not an RFC 3339 timestamp: {0}")]
    Parse(#[from] time::error::Parse),
    /// RFC 3339 cannot express it (a year past 9999, say).
    #[error("timestamp cannot be written as RFC 3339: {0}")]
    Format(#[from] time::error::Format),
    /// Outside of what a date, or the platform's [`SystemTime`], can hold.
    #[error("timestamp is out of range")]
    OutOfRange,
}

impl From<Kind> for Error {
    fn from(kind: Kind) -> Self {
        Self(kind)
    }
}

/// Parse an RFC 3339 timestamp, with any UTC offset. An instant whose year in
/// UTC is not from 0 to 9999 is an error, so [`format`](format()) takes
/// whatever this returns.
///
/// - Of the fraction of a second, digits past the ninth are dropped.
/// - A leap second (`23:59:60Z`) is the last nanosecond before it.
/// - A space may stand for the `T`.
/// - An instant the platform's [`SystemTime`] can't hold is an error too:
///   on Windows, one before the year 1601.
/// - On Windows, where [`SystemTime`] counts in steps of 100 nanoseconds,
///   digits past the seventh are dropped.
pub fn parse(text: &str) -> Result<SystemTime, Error> {
    let time = OffsetDateTime::parse(text, &Rfc3339)
        .map_err(Kind::from)?
        .checked_to_offset(time::UtcOffset::UTC)
        .filter(|utc| (0..=9999).contains(&utc.year()))
        .ok_or(Kind::OutOfRange)?;
    let since_epoch = time - OffsetDateTime::UNIX_EPOCH;
    let magnitude = Duration::new(
        since_epoch.whole_seconds().unsigned_abs(),
        since_epoch.subsec_nanoseconds().unsigned_abs(),
    );
    if since_epoch.is_negative() {
        SystemTime::UNIX_EPOCH.checked_sub(magnitude)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(magnitude)
    }
    .ok_or(Error(Kind::OutOfRange))
}

/// Format as RFC 3339 in UTC (`…Z`), with the fraction of a second the
/// time has and no more. The year has to be from 0 to 9999.
pub fn format(time: SystemTime) -> Result<String, Error> {
    Ok(utc(time)?.format(&Rfc3339).map_err(Kind::from)?)
}

/// `time` as a date. Not `OffsetDateTime::from`, which panics on one it
/// cannot hold.
fn utc(time: SystemTime) -> Result<OffsetDateTime, Error> {
    let epoch = SystemTime::UNIX_EPOCH;
    let out_of_range = |_| Error(Kind::OutOfRange);
    match time.duration_since(epoch) {
        Ok(after) => OffsetDateTime::UNIX_EPOCH
            .checked_add(after.try_into().map_err(out_of_range)?),
        Err(before) => OffsetDateTime::UNIX_EPOCH
            .checked_sub(before.duration().try_into().map_err(out_of_range)?),
    }
    .ok_or(Error(Kind::OutOfRange))
}

/// [`format`], to the whole second.
#[cfg(feature = "memory-fs")]
pub(crate) fn format_seconds(time: SystemTime) -> Result<String, Error> {
    let whole = utc(time)?
        .replace_nanosecond(0)
        .expect("zero is a valid nanosecond");
    Ok(whole.format(&Rfc3339).map_err(Kind::from)?)
}

/// `#[serde(with = "crate::timestamp")]`: a [`SystemTime`] as an RFC 3339
/// string.
pub(crate) fn serialize<S>(
    time: &SystemTime,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let text = format(*time).map_err(serde::ser::Error::custom)?;
    serializer.serialize_str(&text)
}

/// See [`serialize`].
pub(crate) fn deserialize<'de, D>(
    deserializer: D,
) -> Result<SystemTime, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let text: std::borrow::Cow<'de, str> =
        serde::Deserialize::deserialize(deserializer)?;
    parse(&text).map_err(serde::de::Error::custom)
}

/// `#[serde(with = "crate::timestamp::option")]`: an optional
/// [`SystemTime`] as an RFC 3339 string or `null`.
pub(crate) mod option {
    use std::time::SystemTime;

    pub(crate) fn serialize<S>(
        time: &Option<SystemTime>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match time {
            Some(time) => super::serialize(time, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<Option<SystemTime>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let text: Option<std::borrow::Cow<'de, str>> =
            serde::Deserialize::deserialize(deserializer)?;
        text.map(|text| super::parse(&text).map_err(serde::de::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shapes the API sends (captured: a model's `created_at`, a
    /// batch's) come back out byte for byte.
    #[test]
    fn wire_timestamps_round_trip() {
        for wire in [
            "2024-10-22T00:00:00Z",
            "2024-08-20T18:37:24.100435Z",
            "1970-01-01T00:00:00Z",
            "1969-12-31T23:59:59.5Z",
        ] {
            assert_eq!(format(parse(wire).unwrap()).unwrap(), wire);
        }
    }

    #[test]
    fn an_offset_is_read_as_the_same_instant() {
        assert_eq!(
            parse("2024-10-22T02:00:00+02:00").unwrap(),
            parse("2024-10-22T00:00:00Z").unwrap()
        );
        let epoch = parse("1970-01-01T00:00:01Z").unwrap();
        assert_eq!(epoch, SystemTime::UNIX_EPOCH + Duration::from_secs(1));
    }

    /// An error where the `time` crate's own conversion would panic.
    #[test]
    fn a_time_no_date_can_hold_is_an_error() {
        // Checked: not every platform's `SystemTime` reaches these (Windows'
        // runs from 1601 to about 30828), and where it can't, there is no
        // such time to format.
        let year = Duration::from_secs(365 * 24 * 60 * 60);
        let epoch = SystemTime::UNIX_EPOCH;
        [
            epoch.checked_add(year * 9_000),
            epoch.checked_add(year * 1_000_000),
            epoch.checked_sub(year * 3_000),
        ]
        .into_iter()
        .flatten()
        .for_each(|time| assert!(format(time).is_err(), "{time:?}"));
    }

    /// What parses can be formatted: a year outside of the range only in UTC
    /// is out of range too.
    #[test]
    fn what_parses_formats() {
        for (text, wire) in [
            ("9999-12-31T23:59:59Z", "9999-12-31T23:59:59Z"),
            ("9999-12-31T23:59:59+01:00", "9999-12-31T22:59:59Z"),
            // Year 0 is before Windows' `SystemTime` begins (1601): there
            // it is out of range, as the test below this loop checks.
            #[cfg(not(windows))]
            ("0000-01-01T00:00:00Z", "0000-01-01T00:00:00Z"),
            ("1601-01-01T00:00:00Z", "1601-01-01T00:00:00Z"),
            // As documented on `parse`.
            ("2024-10-22 00:00:00Z", "2024-10-22T00:00:00Z"),
            // Windows' `SystemTime` counts in steps of 100 nanoseconds, so
            // there the last two digits are lost.
            #[cfg(not(windows))]
            ("2016-12-31T23:59:60Z", "2016-12-31T23:59:59.999999999Z"),
            #[cfg(windows)]
            ("2016-12-31T23:59:60Z", "2016-12-31T23:59:59.9999999Z"),
            #[cfg(not(windows))]
            (
                "2024-10-22T00:00:00.1234567899Z",
                "2024-10-22T00:00:00.123456789Z",
            ),
            #[cfg(windows)]
            (
                "2024-10-22T00:00:00.1234567899Z",
                "2024-10-22T00:00:00.1234567Z",
            ),
        ] {
            assert_eq!(format(parse(text).unwrap()).unwrap(), wire, "{text}");
        }
        for text in [
            "9999-12-31T23:59:59-01:00",
            "0000-01-01T00:00:00+01:00",
            #[cfg(windows)]
            "0000-01-01T00:00:00Z",
        ] {
            let error = parse(text).unwrap_err().to_string();
            assert_eq!(error, "timestamp is out of range", "{text}");
        }
    }

    /// Mutations of a timestamp: none panics, and every one that parses comes
    /// back the same instant.
    #[test]
    fn parse_and_format_agree_on_mutations() {
        const ALPHABET: &[u8] = b"0123456789-+:.TtZz \xE9";
        // An xorshift: the same strings on every run.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let mut parsed = 0;
        for _ in 0..50_000 {
            let mut text = b"9999-12-31T23:59:59.125-01:00".to_vec();
            for _ in 0..=random(4) {
                let at = random(text.len());
                match random(6) {
                    0 => drop(text.remove(at)),
                    1 => text.insert(at, ALPHABET[random(ALPHABET.len())]),
                    _ => text[at] = b'0' + random(10) as u8,
                }
            }
            if let Ok(time) = parse(&String::from_utf8_lossy(&text)) {
                let again = format(time).unwrap();
                assert_eq!(parse(&again).unwrap(), time, "{again}");
                parsed += 1;
            }
        }
        assert!(parsed > 100, "{parsed}");
    }

    #[test]
    fn what_is_not_a_timestamp_is_refused() {
        for bad in ["", "yesterday", "2024-10-22", "2024-13-01T00:00:00Z"] {
            let error = parse(bad).unwrap_err().to_string();
            assert!(error.contains("not an RFC 3339 timestamp"), "{error}");
        }
    }
}
