//! The Anthropic API version a [`Client`](crate::Client) asks for: the
//! `anthropic-version` header. See [`ApiVersion`].

/// A version of the Anthropic API, sent as the `anthropic-version` header.
///
/// A [`Client`](crate::Client) sends the [default](Self::default),
/// `2023-06-01`, unless told otherwise with
/// [`Client::api_version`](crate::Client::api_version). **A later release may
/// change the default** to a newer version, so set the one you depend on.
///
/// A version can remove request parameters. Sending one is a 400 from the
/// API, so the client refuses the request before it is sent, with
/// [`RemovedParameter`], and never drops the parameter for you: a request
/// that quietly loses its `temperature` is a different request. To keep
/// such a parameter whatever the default becomes (for an older Claude model,
/// or another server that speaks this API and still honors it), pick the
/// version that has it:
///
/// ```rust
/// # #[cfg(feature = "client")]
/// # {
/// use misanthropic::{ApiVersion, Client};
///
/// let client = Client::new("x".repeat(108))?
///     .api_version(ApiVersion::V2023_06_01);
/// assert_eq!(client.api_version.as_str(), "2023-06-01");
/// # }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// Versions are ordered oldest first, and are listed in Anthropic's
/// [version history].
///
/// [version history]: <https://platform.claude.com/docs/en/api/versioning>
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ApiVersion {
    /// `2023-06-01`, the default. Accepts the sampling parameters
    /// `temperature`, `top_p` and `top_k`, though Claude 4.7 and later models
    /// reject any value but the default (confirmed live 2026-12-23 on Opus
    /// 5.5: `` `temperature` is deprecated for this model ``).
    #[default]
    V2023_06_01,
    /// `2026-10-21`, the [latest](Self::LATEST). In the Messages API it
    /// removes `temperature`, `top_p` and `top_k`: a request sending any of
    /// them, even at its default value, is a 400 on every model (confirmed
    /// live 2026-12-22: `temperature: Extra inputs are not permitted`), in
    /// a batch as well. The client [refuses](Self::check) these.
    ///
    /// It also rejects a `document` block placed directly in an assistant
    /// message, and a `text` block with a non-empty `citations` array in a
    /// user message. The client does not check for those two; the API's
    /// 400 reports them. See the [migration guide].
    ///
    /// [migration guide]: <https://platform.claude.com/docs/en/api/migration-2026-10-21>
    V2026_10_21,
}

impl ApiVersion {
    /// The newest version this crate knows. Not the
    /// [default](Self::default).
    pub const LATEST: Self = Self::V2026_10_21;

    /// The value of the `anthropic-version` header.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V2023_06_01 => "2023-06-01",
            Self::V2026_10_21 => "2026-10-21",
        }
    }

    /// Top-level Messages request parameters this version no longer
    /// accepts.
    pub const fn removed_parameters(self) -> &'static [&'static str] {
        match self {
            Self::V2023_06_01 => &[],
            Self::V2026_10_21 => &["temperature", "top_p", "top_k"],
        }
    }

    /// Refuse a request `body` that sets a parameter this version
    /// [removed](Self::removed_parameters). Looks at a Messages request and
    /// at every request of a batch (`requests[].params`). A parameter set
    /// to `null` counts as unset.
    pub fn check(
        self,
        body: &serde_json::Value,
    ) -> Result<(), RemovedParameter> {
        let removed = self.removed_parameters();
        let set = |request: &serde_json::Value| {
            removed.iter().copied().find(|parameter| {
                request.get(parameter).is_some_and(|value| !value.is_null())
            })
        };
        let batched = body
            .get("requests")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|request| request.get("params"));

        match std::iter::once(body).chain(batched).find_map(set) {
            Some(parameter) => Err(RemovedParameter {
                parameter,
                version: self,
            }),
            None => Ok(()),
        }
    }
}

impl std::fmt::Display for ApiVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A request sets a parameter that its [`ApiVersion`] removed, so it was
/// not sent. Unset the parameter, or choose a version that accepts it with
/// [`Client::api_version`](crate::Client::api_version).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "`{parameter}` was removed in API version {version}; the request was \
     not sent (unset it, or use an API version that accepts it)"
)]
pub struct RemovedParameter {
    /// The parameter's name on the wire.
    pub parameter: &'static str,
    /// The version that removed it: the client's.
    pub version: ApiVersion,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_default_is_not_the_latest() {
        assert_eq!(ApiVersion::default(), ApiVersion::V2023_06_01);
        assert_eq!(ApiVersion::LATEST.to_string(), "2026-10-21");
        assert!(ApiVersion::V2023_06_01 < ApiVersion::LATEST);
    }

    #[test]
    fn the_old_version_accepts_sampling_parameters() {
        let body = json!({"temperature": 0.2, "top_p": 0.9, "top_k": 40});
        assert_eq!(ApiVersion::V2023_06_01.check(&body), Ok(()));
    }

    #[test]
    fn the_latest_refuses_each_sampling_parameter() {
        for parameter in ["temperature", "top_p", "top_k"] {
            // Even at its default value: the API refuses the field itself.
            let body = json!({"max_tokens": 8, parameter: 1.0});
            let error = ApiVersion::LATEST.check(&body).unwrap_err();
            assert_eq!(error.parameter, parameter);
            assert_eq!(error.version, ApiVersion::LATEST);
            let said = error.to_string();
            assert!(said.contains(parameter), "{said}");
            assert!(said.contains("2026-10-21"), "{said}");
            assert!(said.contains("not sent"), "{said}");
        }
        let unset = json!({"max_tokens": 8, "temperature": null});
        assert_eq!(ApiVersion::LATEST.check(&unset), Ok(()));
    }

    #[test]
    fn the_latest_refuses_a_batch_holding_one() {
        let batch = json!({"requests": [
            {"custom_id": "a", "params": {"max_tokens": 8}},
            {"custom_id": "b", "params": {"max_tokens": 8, "top_k": 40}},
        ]});
        let error = ApiVersion::LATEST.check(&batch).unwrap_err();
        assert_eq!(error.parameter, "top_k");
        assert_eq!(ApiVersion::V2023_06_01.check(&batch), Ok(()));
    }
}
