//! [`Resumption`]: [Resumable Messages], where a turn cut off by a limit
//! continues in a later request.
//!
//! [Resumable Messages]: <https://platform.claude.com/docs/en/build-with-claude/resumption>

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// Whether a response cut off by a limit can be resumed, and the token of
/// the one this request resumes. Set with [`Prompt::resumable`] and
/// [`Prompt::resume`]. Needs [`Beta::Resumption`].
///
/// [`Prompt::resumable`]: crate::Prompt::resumable
/// [`Prompt::resume`]: crate::Prompt::resume
/// [`Beta::Resumption`]: crate::Beta::Resumption
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Resumption {
    /// Pause the turn at a limit.
    #[non_exhaustive]
    Enabled {
        /// The token of the paused response this request continues.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<ResumptionToken>,
    },
    /// End the response at a limit. The API's default.
    Disabled,
}

impl Resumption {
    /// [`Enabled`](Self::Enabled), continuing nothing yet.
    pub const fn enabled() -> Self {
        Self::Enabled { token: None }
    }

    /// The [`token`](Self::Enabled::token), if any.
    pub fn token(&self) -> Option<&ResumptionToken> {
        match self {
            Self::Enabled { token } => token.as_ref(),
            Self::Disabled => None,
        }
    }
}

/// [`Enabled`](Resumption::Enabled), to continue the response with this token.
impl From<ResumptionToken> for Resumption {
    fn from(token: ResumptionToken) -> Self {
        Self::Enabled { token: Some(token) }
    }
}

/// Opaque token that stands for where a response paused, in its
/// [`StopDetails::resumption`]. Send it back unchanged within 24 hours, from
/// the same organization and workspace.
///
/// It holds the incomplete block, so it can be large, and whoever has it and
/// a key of the workspace can go on with the turn. [`Debug`] shows only its
/// length and the crate's logs leave it out, but a serialized
/// [`Prompt`](crate::Prompt) holds it in the clear.
///
/// [`StopDetails::resumption`]: crate::response::StopDetails::resumption
#[derive(
    Clone, Serialize, Deserialize, PartialEq, Eq, Hash, derive_more::AsRef,
)]
#[serde(transparent)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[as_ref(str)]
pub struct ResumptionToken(Cow<'static, str>);

impl std::fmt::Debug for ResumptionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "ResumptionToken(<{} bytes>)", self.0.len())
    }
}

impl<T> From<T> for ResumptionToken
where
    T: Into<Cow<'static, str>>,
{
    fn from(token: T) -> Self {
        Self(token.into())
    }
}
