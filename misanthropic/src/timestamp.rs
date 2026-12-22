//! RFC 3339 timestamps on the wire, [`SystemTime`] in the public types.
//!
//! The crate's public API names no date-and-time crate: a timestamp field
//! is a [`SystemTime`], which `chrono`, `time` and `jiff` all convert from
//! and to. The crate that parses and formats is private to this module, so
//! it can change without changing the API.

use std::time::{Duration, SystemTime};

use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Why a timestamp could not be read or written.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// Not an RFC 3339 timestamp.
    #[error("not an RFC 3339 timestamp: {0}")]
    Parse(#[from] time::error::Parse),
    /// RFC 3339 cannot express it (a year past 9999, say).
    #[error("timestamp cannot be written as RFC 3339: {0}")]
    Format(#[from] time::error::Format),
    /// The platform's [`SystemTime`] cannot hold it.
    #[error("timestamp is out of range for this platform")]
    OutOfRange,
}

/// Parse an RFC 3339 timestamp, with any UTC offset.
pub(crate) fn parse(text: &str) -> Result<SystemTime, Error> {
    let since_epoch =
        OffsetDateTime::parse(text, &Rfc3339)? - OffsetDateTime::UNIX_EPOCH;
    let magnitude = Duration::new(
        since_epoch.whole_seconds().unsigned_abs(),
        since_epoch.subsec_nanoseconds().unsigned_abs(),
    );
    if since_epoch.is_negative() {
        SystemTime::UNIX_EPOCH.checked_sub(magnitude)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(magnitude)
    }
    .ok_or(Error::OutOfRange)
}

/// Format as RFC 3339 in UTC (`…Z`), with the fraction of a second the
/// time has and no more.
pub(crate) fn format(time: SystemTime) -> Result<String, Error> {
    Ok(OffsetDateTime::from(time).format(&Rfc3339)?)
}

/// [`format`], to the whole second.
#[cfg(feature = "memory-fs")]
pub(crate) fn format_seconds(time: SystemTime) -> Result<String, Error> {
    let whole = OffsetDateTime::from(time)
        .replace_nanosecond(0)
        .expect("zero is a valid nanosecond");
    Ok(whole.format(&Rfc3339)?)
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
#[cfg(feature = "batch")]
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

    #[test]
    fn what_is_not_a_timestamp_is_refused() {
        for bad in ["", "yesterday", "2024-10-22", "2024-13-01T00:00:00Z"] {
            let error = parse(bad).unwrap_err().to_string();
            assert!(error.contains("not an RFC 3339 timestamp"), "{error}");
        }
    }
}
