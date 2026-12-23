//! [`Beta`] feature flags for the `anthropic-beta` header, set on a
//! [`Client`](crate::Client) with [`Client::beta`](crate::Client::beta).
//!
//! Anthropic is the source of truth for which flags exist and which an
//! organization may use: a flag the API does not accept is answered with a
//! `400`. So nothing here is added to a request on the caller's behalf, and
//! any id can be sent as [`Beta::Custom`].

#[cfg(any(feature = "client", test))]
use std::collections::BTreeSet;
use std::{borrow::Cow, cmp::Ordering};

/// One `anthropic-beta` feature flag. A known flag is a variant; any other
/// id is [`Custom`](Self::Custom), and a string converts to whichever it
/// names (as [`Model`](crate::Model) does for model ids).
///
/// Two flags are equal, and ordered, by their [`name`](Self::name), so a
/// [`Custom`](Self::Custom) spelling of a known flag is the same flag.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Beta {
    /// `interleaved-thinking-2025-05-14`: thinking between tool calls with
    /// [`Thinking::enabled`] on the models that still gate it (Opus 4.5,
    /// Haiku 4.5 and older Claude 4). Adaptive thinking interleaves with no
    /// flag; the Claude API accepts this one on any model and ignores it
    /// where it has no effect.
    ///
    /// [`Thinking::enabled`]: crate::prompt::Thinking
    InterleavedThinking,
    /// `fast-mode-2026-02-01`: [`Speed::Fast`] on the models that still gate
    /// it (Opus 5, in research preview). The models with [fast mode]
    /// generally available need no flag, and accept this one.
    ///
    /// [`Speed::Fast`]: crate::prompt::Speed::Fast
    /// [fast mode]: <https://platform.claude.com/docs/en/build-with-claude/fast-mode#feature-availability>
    FastMode,
    /// Any other flag, by its exact id.
    Custom(Cow<'static, str>),
}

impl Beta {
    /// Every known flag (all variants but [`Custom`](Self::Custom)).
    pub const KNOWN: &'static [Self] =
        &[Self::InterleavedThinking, Self::FastMode];

    /// The flag's id as it is sent in the header.
    pub fn name(&self) -> &str {
        match self {
            Self::InterleavedThinking => "interleaved-thinking-2025-05-14",
            Self::FastMode => "fast-mode-2026-02-01",
            Self::Custom(name) => name,
        }
    }
}

impl std::fmt::Display for Beta {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl<T> From<T> for Beta
where
    T: Into<Cow<'static, str>>,
{
    fn from(name: T) -> Self {
        let name = name.into();
        Self::KNOWN
            .iter()
            .find(|known| known.name() == name)
            .cloned()
            .unwrap_or(Self::Custom(name))
    }
}

impl PartialEq for Beta {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

impl Eq for Beta {}

impl PartialOrd for Beta {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Beta {
    fn cmp(&self, other: &Self) -> Ordering {
        self.name().cmp(other.name())
    }
}

impl std::hash::Hash for Beta {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name().hash(state)
    }
}

/// The flags of one header value: `beta`'s [`name`](Beta::name) split at
/// commas and trimmed, so a comma-separated list adds each of its flags.
#[cfg(feature = "client")]
pub(crate) fn flags(beta: Beta) -> impl Iterator<Item = Beta> {
    let names: Vec<String> = beta
        .name()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    names.into_iter().map(Beta::from)
}

/// The `anthropic-beta` header value for `betas`: their ids in order,
/// comma-separated in one header (every platform reads that form). `None`
/// when there are none, so that no header is sent.
#[cfg(feature = "client")]
pub(crate) fn header(betas: &BTreeSet<Beta>) -> Option<String> {
    (!betas.is_empty())
        .then(|| betas.iter().map(Beta::name).collect::<Vec<_>>().join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_names_a_known_flag_or_a_custom_one() {
        assert!(matches!(
            Beta::from("interleaved-thinking-2025-05-14"),
            Beta::InterleavedThinking
        ));
        assert!(matches!(
            Beta::from(String::from("some-feature-2026-01-01")),
            Beta::Custom(name) if name == "some-feature-2026-01-01"
        ));
    }

    #[test]
    fn every_known_flag_round_trips_through_its_name() {
        for known in Beta::KNOWN {
            assert!(!matches!(known, Beta::Custom(_)));
            assert_eq!(&Beta::from(known.name().to_owned()), known);
            assert_eq!(known.to_string(), known.name());
        }
    }

    #[test]
    fn a_custom_spelling_of_a_known_flag_is_the_same_flag() {
        let custom = Beta::Custom("interleaved-thinking-2025-05-14".into());
        assert_eq!(custom, Beta::InterleavedThinking);
        let set: BTreeSet<Beta> =
            [custom, Beta::InterleavedThinking].into_iter().collect();
        assert_eq!(set.len(), 1);
    }

    #[cfg(feature = "client")]
    #[test]
    fn the_header_is_sorted_deduplicated_and_absent_when_empty() {
        assert_eq!(header(&BTreeSet::new()), None);
        let set: BTreeSet<Beta> = ["zeta-2026-01-01", "alpha-2026-01-01"]
            .into_iter()
            .map(Beta::from)
            .chain([Beta::InterleavedThinking, Beta::from("zeta-2026-01-01")])
            .collect();
        assert_eq!(
            header(&set).as_deref(),
            Some(
                "alpha-2026-01-01,interleaved-thinking-2025-05-14,\
                 zeta-2026-01-01"
            )
        );
    }

    #[cfg(feature = "client")]
    #[test]
    fn a_comma_separated_list_is_split_into_its_flags() {
        let split: Vec<Beta> =
            flags(Beta::from(" b-2026-01-01, a-2026-01-01 ,,")).collect();
        assert_eq!(
            split,
            [Beta::from("b-2026-01-01"), Beta::from("a-2026-01-01")]
        );
    }
}
