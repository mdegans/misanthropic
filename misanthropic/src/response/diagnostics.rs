use serde::{Deserialize, Serialize};

/// What [cache diagnostics] found, in
/// [`Message::diagnostics`](super::Message::diagnostics): the request
/// diverged from the one named by its [`prompt::Diagnostics`].
///
/// [`prompt::Diagnostics`]: crate::prompt::Diagnostics
/// [cache diagnostics]: <https://platform.claude.com/docs/en/build-with-claude/cache-diagnostics#response-format>
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Diagnostics {
    /// The first divergence. `None` when the comparison was still running as
    /// the response was sent: inconclusive, so check the next turn.
    #[serde(default)]
    pub cache_miss_reason: Option<CacheMissReason>,
}

impl<T> From<T> for Diagnostics
where
    T: Into<CacheMissReason>,
{
    fn from(reason: T) -> Self {
        Self {
            cache_miss_reason: Some(reason.into()),
        }
    }
}

/// Why the prompt cache could not reuse the whole prefix, in
/// [`Diagnostics::cache_miss_reason`]: a [known](KnownCacheMissReason)
/// reason, or one added since, kept verbatim so it round-trips.
#[derive(Clone, Debug, Serialize, Deserialize, derive_more::From)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum CacheMissReason {
    /// A reason this crate recognizes.
    Known(KnownCacheMissReason),
    /// A reason not yet modeled.
    #[from(skip)]
    Other(serde_json::Value),
}

impl CacheMissReason {
    /// Roughly how many input tokens came after the divergence. An estimate
    /// from byte lengths, not a billing number; `None` if the API gave none.
    pub fn missed_input_tokens(&self) -> Option<u64> {
        use KnownCacheMissReason::*;
        match self {
            Self::Known(
                ModelChanged {
                    cache_missed_input_tokens,
                }
                | SystemChanged {
                    cache_missed_input_tokens,
                }
                | ToolsChanged {
                    cache_missed_input_tokens,
                }
                | MessagesChanged {
                    cache_missed_input_tokens,
                },
            ) => Some(*cache_missed_input_tokens),
            Self::Known(PreviousMessageNotFound | Unavailable) => None,
            Self::Other(raw) => raw.get("cache_missed_input_tokens")?.as_u64(),
        }
    }
}

/// The recognized [`CacheMissReason`]s. The API reports only the earliest
/// divergence; see [what to change] for each.
///
/// [what to change]: <https://platform.claude.com/docs/en/build-with-claude/cache-diagnostics#cache-miss-reason-types>
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum KnownCacheMissReason {
    /// The [`model`](crate::Prompt::model) or
    /// [`speed`](crate::Prompt#structfield.speed) differs.
    #[non_exhaustive]
    ModelChanged {
        /// See [`CacheMissReason::missed_input_tokens`].
        cache_missed_input_tokens: u64,
    },
    /// The [`system`](crate::Prompt#structfield.system) prompt differs.
    #[non_exhaustive]
    SystemChanged {
        /// See [`CacheMissReason::missed_input_tokens`].
        cache_missed_input_tokens: u64,
    },
    /// The [`tools`](crate::Prompt#structfield.tools) differ, in content or
    /// order.
    #[non_exhaustive]
    ToolsChanged {
        /// See [`CacheMissReason::missed_input_tokens`].
        cache_missed_input_tokens: u64,
    },
    /// An earlier entry of [`messages`](crate::Prompt#structfield.messages)
    /// was changed, reordered or removed rather than appended to.
    #[non_exhaustive]
    MessagesChanged {
        /// See [`CacheMissReason::missed_input_tokens`].
        cache_missed_input_tokens: u64,
    },
    /// No record of the previous request: it didn't opt in, ran in another
    /// workspace, or was too long ago. Not evidence of a change.
    PreviousMessageNotFound,
    /// No diagnosis, including when some other parameter (`thinking`,
    /// `tool_choice`, …) is what differs.
    Unavailable,
}

/// Each struct variant has a constructor, for mocks and providers.
impl KnownCacheMissReason {
    /// [`ModelChanged`](Self::ModelChanged), with the tokens missed.
    pub fn model_changed(cache_missed_input_tokens: u64) -> Self {
        Self::ModelChanged {
            cache_missed_input_tokens,
        }
    }

    /// [`SystemChanged`](Self::SystemChanged), with the tokens missed.
    pub fn system_changed(cache_missed_input_tokens: u64) -> Self {
        Self::SystemChanged {
            cache_missed_input_tokens,
        }
    }

    /// [`ToolsChanged`](Self::ToolsChanged), with the tokens missed.
    pub fn tools_changed(cache_missed_input_tokens: u64) -> Self {
        Self::ToolsChanged {
            cache_missed_input_tokens,
        }
    }

    /// [`MessagesChanged`](Self::MessagesChanged), with the tokens missed.
    pub fn messages_changed(cache_missed_input_tokens: u64) -> Self {
        Self::MessagesChanged {
            cache_missed_input_tokens,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::Message, *};
    use crate::utils::roundtrip;

    /// Every reason in the docs, captured live (2026-12-23).
    #[test]
    fn captured_reasons_round_trip() {
        use KnownCacheMissReason::*;

        macro_rules! fixture {
            ($name:literal) => {
                include_str!(concat!(
                    "../../test/data/fields/diagnostics_",
                    $name,
                    ".response.json"
                ))
            };
        }
        let cache_missed_input_tokens = 19;
        let cases = [
            (
                fixture!("model_changed"),
                ModelChanged {
                    cache_missed_input_tokens: 0,
                },
                Some(0),
            ),
            (
                fixture!("system_changed"),
                SystemChanged {
                    cache_missed_input_tokens,
                },
                Some(19),
            ),
            (
                fixture!("tools_changed"),
                ToolsChanged {
                    cache_missed_input_tokens,
                },
                Some(19),
            ),
            (
                fixture!("messages_changed"),
                MessagesChanged {
                    cache_missed_input_tokens,
                },
                Some(19),
            ),
            (
                fixture!("previous_message_not_found"),
                PreviousMessageNotFound,
                None,
            ),
            (fixture!("unavailable"), Unavailable, None),
        ];

        for (json, known, tokens) in cases {
            let message: Message = roundtrip(json);
            let reason = message.cache_miss_reason().expect("a reason");
            assert_eq!(*reason, CacheMissReason::from(known));
            assert_eq!(reason.missed_input_tokens(), tokens);
        }
    }

    /// The documented "still comparing" value keeps its explicit `null`.
    #[test]
    fn pending_is_not_absent() {
        let json = r#"{"cache_miss_reason":null}"#;
        let pending: Diagnostics = serde_json::from_str(json).unwrap();
        assert_eq!(pending, Diagnostics::default());
        assert_eq!(serde_json::to_string(&pending).unwrap(), json);
    }

    #[test]
    fn an_unknown_reason_round_trips() {
        let diagnostics: Diagnostics = roundtrip(
            r#"{"cache_miss_reason": {
                "type": "speed_changed", "cache_missed_input_tokens": 7
            }}"#,
        );
        let reason = diagnostics.cache_miss_reason.unwrap();
        assert!(matches!(reason, CacheMissReason::Other(_)));
        assert_eq!(reason.missed_input_tokens(), Some(7));
    }
}
