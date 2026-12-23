//! The [`Wait`] tool and its [input](WaitInput).

use std::{borrow::Cow, time::Duration};

use serde::{Deserialize, Serialize};

use super::WaitName;

/// Configuration for Anthropic's [wait tool] ([`ServerMethodDef::Wait`]), which
/// the model calls when it has nothing to do until a [running] call has a
/// result. Any prompt with a [running] result must declare it, from the first
/// request on: adding it later changes `tools`, and so the cache prefix.
///
/// **You answer the calls.** The model emits an ordinary [`Use`] (`name:
/// "wait"`) whose input is a [`WaitInput`]; [`Wait::is_call`] tells it from
/// a [client toolset]'s member of that name. Hold it until a running call has a
/// result to send, the user speaks or the time is up, then answer it with a
/// [`tool::Result::new`] in the same message as the late results. The API
/// tells the model [`max_wait_seconds`](fn@Self::max_wait_seconds) but
/// enforces nothing, and this crate keeps no timer. See [answering a wait
/// call] for when not to hold one, and [the async tool loop].
///
/// ```
/// use misanthropic::{Prompt, tool::Wait};
///
/// let prompt = Prompt::default()
///     .add_tool(Wait::default().max_wait_seconds(600));
/// ```
///
/// [`ServerMethodDef::Wait`]: super::ServerMethodDef::Wait
/// [`Use`]: super::Use
/// [`tool::Result::new`]: super::Result::new
/// [client toolset]: super::Use::toolset_name
/// [running]: super::Result::running
/// [wait tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/make-tool-calls-async#declare-the-wait-tool>
/// [answering a wait call]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/make-tool-calls-async#answer-a-wait-call>
/// [the async tool loop]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tool-loop>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Wait {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: WaitVersion,
    /// The fixed tool `name` (`"wait"`), supplied automatically by
    /// [`Default`]. Not meant to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: WaitName,
    /// The longest one wait can last. See
    /// [`Self::max_wait_seconds`](fn@Self::max_wait_seconds).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_wait_seconds: Option<u32>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<crate::prompt::message::CacheControl>,
}

/// A version of the [`Wait`] tool, sent as its `type`. Later versions compare
/// greater, and a string converts to one.
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum WaitVersion {
    /// `wait_20261101`.
    #[default]
    #[serde(rename = "wait_20261101")]
    V20261101,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Custom(Cow<'static, str>),
}

impl Wait {
    /// The tool's fixed name. Not enough to tell its calls by: see
    /// [`Self::is_call`].
    pub const NAME: &'static str = "wait";

    /// Whether `call` is to this tool. Computer and browser use have a member
    /// named `wait` too, whose calls say their
    /// [`toolset_name`](super::Use::toolset_name).
    pub fn is_call(call: &super::Use) -> bool {
        call.name == Self::NAME && call.toolset_name.is_none()
    }

    /// Set the tool's [version](WaitVersion).
    pub fn version(mut self, version: impl Into<WaitVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Set the longest one wait can last, from 1 to 86,400 seconds. The model
    /// is told, and you apply it.
    pub fn max_wait_seconds(mut self, max_wait_seconds: u32) -> Self {
        self.max_wait_seconds = Some(max_wait_seconds);
        self
    }
}

/// The input of a [`Wait`] call, read from its [`Use::input`]. Any other call
/// is an error, a toolset's `wait` too: read as one of these, its three-second
/// pause would have no limit.
///
/// ```
/// use std::time::Duration;
/// use misanthropic::tool::{Use, Wait, WaitInput};
/// # let input = serde_json::from_str(r#"{"timeout_seconds": 90}"#).unwrap();
/// # let call = Use::new("wait", input);
///
/// if Wait::is_call(&call) {
///     let wait = WaitInput::try_from(&call).unwrap();
///     assert_eq!(wait.timeout, Some(Duration::from_secs(90)));
/// }
/// ```
///
/// [`Use::input`]: super::Use::input
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[non_exhaustive]
pub struct WaitInput {
    /// The wire's `timeout_seconds`: how long the model wants this one wait to
    /// last at most. Your limit is the smaller of it and
    /// [`Wait::max_wait_seconds`](fn@Wait::max_wait_seconds); with neither,
    /// there is none.
    #[serde(default, rename = "timeout_seconds", deserialize_with = "seconds")]
    pub timeout: Option<Duration>,
}

impl TryFrom<&super::Use> for WaitInput {
    type Error = serde_json::Error;

    fn try_from(call: &super::Use) -> Result<Self, Self::Error> {
        if !Wait::is_call(call) {
            return Err(serde::de::Error::custom(format_args!(
                "a call to `{}`{} is not one to the wait tool",
                call.name,
                call.toolset_name
                    .as_ref()
                    .map(|set| format!(" of the `{set}` toolset"))
                    .unwrap_or_default(),
            )));
        }
        Self::deserialize(&call.input)
    }
}

/// Seconds as the model writes them. Whole ones are a JSON number; asked for
/// 1.5, Haiku 5.5 sent the string `"1.5"` (seen live, 2026-12-23).
fn seconds<'de, D>(deserializer: D) -> Result<Option<Duration>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire<'a> {
        Number(f64),
        Text(Cow<'a, str>),
    }

    let seconds = match Option::<Wire>::deserialize(deserializer)? {
        None => return Ok(None),
        Some(Wire::Number(seconds)) => seconds,
        Some(Wire::Text(text)) => {
            text.trim().parse().map_err(serde::de::Error::custom)?
        }
    };
    Duration::try_from_secs_f64(seconds)
        .map(Some)
        .map_err(serde::de::Error::custom)
}
