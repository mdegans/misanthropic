//! [`TokenCount`], what counting a prompt's tokens returns.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use super::{Meta, meta::Attached};

/// How many [input tokens] a prompt has, from
/// [`Client::count_tokens`](crate::Client): an estimate, close to what the
/// message would be billed.
///
/// It is the number for most purposes: it derefs to it, displays as it,
/// compares as it, with a `u32` or another count, and converts to a `u32` or
/// `u64`. Two that count the same are equal, whatever
/// [context management](Self::context_management) cleared. Elsewhere use
/// `*count`: in arithmetic, a cast, or a call that takes a `u32`.
///
/// ```rust,no_run
/// # use misanthropic::Prompt;
/// # #[cfg(feature = "client")]
/// # async fn count(
/// #     client: misanthropic::Client,
/// # ) -> misanthropic::client::Result<()> {
/// let tokens = client.count_tokens(Prompt::user("Hi!")).await?;
/// if tokens > 100_000 {
///     println!("{tokens} tokens is a lot");
/// }
/// # Ok(())
/// # }
/// ```
///
/// [input tokens]: <https://platform.claude.com/docs/en/build-with-claude/token-counting>
#[derive(
    Clone,
    Debug,
    Default,
    Serialize,
    Deserialize,
    derive_more::Deref,
    derive_more::Display,
)]
#[display("{input_tokens}")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TokenCount {
    /// The input tokens, after any context management.
    #[deref]
    pub input_tokens: u32,
    /// What context management did to the count; `None` when the request
    /// asked for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_management: Option<CountedContext>,
    /// See [`Self::meta`].
    #[serde(skip)]
    pub(crate) meta: Attached,
}

/// The [context management] of a [`TokenCount`].
///
/// [context management]: <https://platform.claude.com/docs/en/build-with-claude/context-editing#token-counting>
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CountedContext {
    /// The input tokens before anything was cleared.
    pub original_input_tokens: u32,
}

impl TokenCount {
    /// The [`Meta`]data of the response. Counting has rate limits of its
    /// own, which the API does not report.
    pub fn meta(&self) -> &Meta {
        self.meta.get()
    }

    /// Set [`context_management`](Self::context_management): the tokens
    /// before anything was cleared.
    pub fn original_input_tokens(mut self, tokens: u32) -> Self {
        self.context_management = Some(CountedContext {
            original_input_tokens: tokens,
        });
        self
    }
}

impl From<u32> for TokenCount {
    fn from(input_tokens: u32) -> Self {
        Self {
            input_tokens,
            ..Self::default()
        }
    }
}

impl From<TokenCount> for u32 {
    fn from(count: TokenCount) -> Self {
        count.input_tokens
    }
}

impl From<TokenCount> for u64 {
    fn from(count: TokenCount) -> Self {
        count.input_tokens.into()
    }
}

impl PartialEq for TokenCount {
    fn eq(&self, other: &Self) -> bool {
        self.input_tokens == other.input_tokens
    }
}

impl Eq for TokenCount {}

impl Ord for TokenCount {
    fn cmp(&self, other: &Self) -> Ordering {
        self.input_tokens.cmp(&other.input_tokens)
    }
}

impl PartialOrd for TokenCount {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq<u32> for TokenCount {
    fn eq(&self, tokens: &u32) -> bool {
        self.input_tokens == *tokens
    }
}

impl PartialOrd<u32> for TokenCount {
    fn partial_cmp(&self, tokens: &u32) -> Option<Ordering> {
        self.input_tokens.partial_cmp(tokens)
    }
}

impl PartialEq<TokenCount> for u32 {
    fn eq(&self, count: &TokenCount) -> bool {
        *self == count.input_tokens
    }
}

impl PartialOrd<TokenCount> for u32 {
    fn partial_cmp(&self, count: &TokenCount) -> Option<Ordering> {
        self.partial_cmp(&count.input_tokens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both captured shapes: bare, and with a context edit in the request.
    #[test]
    fn captured_counts_round_trip() {
        let bare: TokenCount = crate::utils::roundtrip(include_str!(
            "../../test/data/count_tokens/plain.response.json"
        ));
        assert_eq!(bare, 8);
        assert_eq!(bare.context_management, None);

        let edited: TokenCount = crate::utils::roundtrip(include_str!(
            "../../test/data/count_tokens/context_management.response.json"
        ));
        assert_eq!(edited, 8);
        let context = edited.context_management.unwrap();
        assert_eq!(context.original_input_tokens, 8);
    }

    #[test]
    fn a_count_is_its_number() {
        let count = TokenCount::from(42);
        assert!(count > 41 && count < 43);
        assert_eq!(*count, 42);
        assert_eq!(count.to_string(), "42");
        assert_eq!(u32::from(count.clone()), 42);
        assert_eq!(u64::from(count), 42);
    }

    /// Before and after trimming, say. Equality and order agree.
    #[test]
    fn counts_compare_as_their_numbers() {
        let [less, more] = [8, 9].map(TokenCount::from);
        assert!(less < more && 8 < more && 9 == more && more > 8);
        assert_eq!(less.clone().max(more.clone()), more);
        let trimmed = less.clone().original_input_tokens(9);
        assert_eq!(trimmed, less);
        assert_eq!(trimmed.cmp(&less), Ordering::Equal);
    }
}
