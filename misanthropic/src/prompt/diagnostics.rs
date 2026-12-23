//! Request-side [`Diagnostics`]; see [`response::Diagnostics`] for the
//! answer.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::response;

/// Opts a request into [cache diagnostics], set with
/// [`Prompt::diagnostics`]: the API compares it to the previous request and
/// says in [`response::Message::diagnostics`] where the cached prefix
/// diverged.
///
/// Set it on every turn, since only a request that carries it can be
/// compared against: [`default`](Self::default) on the first, then the last
/// response (or its id). The comparison only looks as far as the last cache
/// breakpoint ([`Prompt::cache`]).
///
/// ```no_run
/// # #[cfg(feature = "client")]
/// # async fn run(
/// #     client: misanthropic::Client,
/// # ) -> Result<(), Box<dyn std::error::Error>> {
/// use misanthropic::{Prompt, prompt::Diagnostics};
///
/// let prompt = Prompt::user("Hello!")
///     .auto_cache()?
///     .diagnostics(Diagnostics::default());
/// let first = client.message(&prompt).await?;
///
/// let prompt = prompt
///     .diagnostics(&first)
///     .add_message(first)?
///     .add_message((misanthropic::prompt::message::Role::User, "Bye!"))?;
/// if let Some(reason) = client.message(&prompt).await?.cache_miss_reason() {
///     eprintln!("the prompt prefix changed: {reason:?}");
/// }
/// # Ok(())
/// # }
/// ```
///
/// [`Prompt::diagnostics`]: crate::Prompt::diagnostics
/// [`Prompt::cache`]: crate::Prompt::cache
/// [cache diagnostics]: <https://platform.claude.com/docs/en/build-with-claude/cache-diagnostics>
#[derive(
    Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "PromptDiagnostics"))]
#[non_exhaustive]
pub struct Diagnostics {
    /// The [`id`](response::Message::id) of the response to the request to
    /// compare against. `None` (sent as `null`) opts in with nothing to
    /// compare yet.
    #[serde(default)]
    pub previous_message_id: Option<Cow<'static, str>>,
}

/// Compare against the request answered by the response with this id.
impl<T> From<T> for Diagnostics
where
    T: Into<Cow<'static, str>>,
{
    fn from(id: T) -> Self {
        Self {
            previous_message_id: Some(id.into()),
        }
    }
}

/// Compare against the request this response answered.
impl From<&response::Message> for Diagnostics {
    fn from(message: &response::Message) -> Self {
        message.id.clone().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_first_turn_sends_an_explicit_null() {
        let first = serde_json::to_value(Diagnostics::default()).unwrap();
        assert_eq!(first, json!({"previous_message_id": null}));
        let next = serde_json::to_value(Diagnostics::from("msg_1")).unwrap();
        assert_eq!(next, json!({"previous_message_id": "msg_1"}));
        for wire in [first, json!({})] {
            assert_eq!(
                serde_json::from_value::<Diagnostics>(wire).unwrap(),
                Diagnostics::default()
            );
        }
    }
}
