use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// Defines [`ErrorCode`], its wire names once each.
macro_rules! error_codes {
    ($($(#[$doc:meta])* $code:ident => $name:literal,)+) => {
        /// A machine-readable cause within an [`AnthropicError`]'s kind. The ones
        /// a request for a message can get are known here; any other is
        /// [`Other`](Self::Other). The [set] is large and grows: on one you don't
        /// know, go by the error's kind.
        ///
        /// What comes with a code, such as the `paths` of the blocks at fault, is
        /// in [`ErrorDetails::other`].
        ///
        /// [`AnthropicError`]: super::AnthropicError
        /// [`ErrorDetails::other`]: super::ErrorDetails::other
        /// [set]: <https://platform.claude.com/docs/en/api/$shared#error_details>
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
        #[non_exhaustive]
        pub enum ErrorCode {
            $($(#[$doc])* #[serde(rename = $name)] $code,)+
            /// Any other code, by its exact id.
            #[serde(untagged)]
            Other(Cow<'static, str>),
        }

        impl ErrorCode {
            /// Every known code (all variants but [`Other`](Self::Other)).
            pub const KNOWN: &'static [Self] = &[$(Self::$code,)+];

            /// The code as the API sends it.
            pub fn name(&self) -> &str {
                match self {
                    $(Self::$code => $name,)+
                    Self::Other(name) => name,
                }
            }
        }

        /// The code with this id, known or not.
        impl<T> From<T> for ErrorCode
        where
            T: Into<Cow<'static, str>>,
        {
            fn from(name: T) -> Self {
                let name = name.into();
                match name.as_ref() {
                    $($name => Self::$code,)+
                    _ => Self::Other(name),
                }
            }
        }
    };
}

error_codes! {
    // Limits (429)
    /// The organization reached its tier's monthly spend cap. Every request
    /// fails until the month ends or the cap is raised.
    EnforcedSpendLimitReached => "enforced_spend_limit_reached",
    /// The organization reached the spend limit of its contract.
    ContractSpendLimitReached => "contract_spend_limit_reached",
    /// Usage grew faster than a [ramp limit] allows.
    ///
    /// [ramp limit]: <https://platform.claude.com/docs/en/api/rate-limits#ramp-limits>
    RampLimitExceeded => "ramp_limit_exceeded",
    /// The organization used up its share of the time to compile [output
    /// schemas](crate::Prompt::output_config). Send fewer different ones.
    SchemaCompilationRateLimitExceeded => "schema_compilation_rate_limit_exceeded",

    // Message threads
    /// The API cannot continue the thread: it expired, the previous turn was
    /// never stored, or the new messages do not fit it. Replay.
    ThreadNotFound => "thread_not_found",
    /// The named response was already continued, and each can be once.
    /// Continue from the latest one, or replay if it never arrived.
    ThreadAlreadyContinued => "thread_already_continued",
    /// Another request is still continuing from the named response, usually
    /// an earlier attempt of your own.
    ThreadContinueInFlight => "thread_continue_in_flight",
    /// A field that a thread fixes has changed; the message names it. See
    /// [`Thread`](crate::prompt::Thread).
    ThreadFingerprintMismatch => "thread_fingerprint_mismatch",
    /// The request uses something threads don't support, named in
    /// [`ErrorDetails::other`](super::ErrorDetails::other)'s `unsupported`.
    /// Send it without [`Prompt::thread`](crate::Prompt::thread).
    ThreadUnsupportedRequest => "thread_unsupported_request",

    // Resumable Messages
    /// The request that [resumes](crate::Prompt::resume) a turn differs from
    /// the paused one in a field that may not change, or in the blocks of the
    /// turn. The message names the first.
    ResumptionRequestChanged => "resumption_request_changed",
    /// The [`ResumptionToken`](crate::prompt::ResumptionToken) is not as the
    /// API issued it.
    ResumptionTokenInvalid => "resumption_token_invalid",
    /// A turn of a [resumable](crate::Prompt::resumable) prompt can only be
    /// continued with its token. If it had none, start a new turn.
    ResumptionTokenRequired => "resumption_token_required",
    /// The token can't be continued from. Remove it and the paused turn's
    /// blocks to start again.
    ResumptionTokenUnusable => "resumption_token_unusable",
    /// The token can't be checked for now, and stays usable. Send the same
    /// request again.
    ResumptionTokenCheckUnavailable => "resumption_token_check_unavailable",

    // Compaction on demand
    /// More than one [`Compaction`](crate::prompt::message::Block::Compaction)
    /// block with content. Send only the latest.
    CompactionBlockAmbiguous => "compaction_block_ambiguous",
    /// The compaction block isn't the first of the conversation, or is in a
    /// system message.
    CompactionBlockMisplaced => "compaction_block_misplaced",
    /// The block's summary isn't the one its signature covers.
    CompactionContentMismatch => "compaction_content_mismatch",
    /// The conversation to [summarize](crate::prompt::Compaction) ends in an
    /// unfinished assistant turn.
    CompactionIncompleteTurn => "compaction_incomplete_turn",
    /// There is nothing to summarize.
    CompactionNothingToSummarize => "compaction_nothing_to_summarize",
    /// The block's signature doesn't verify.
    CompactionSignatureInvalid => "compaction_signature_invalid",
    /// The conversation names more tools than a compaction block can record.
    CompactionTooManyToolReferences => "compaction_too_many_tool_references",
    /// The block's `tool_changes` aren't the ones its signature covers.
    CompactionToolChangesMismatch => "compaction_tool_changes_mismatch",
    /// The summary could not be made for now. Send the request again.
    CompactionUnavailable => "compaction_unavailable",

    // Tools
    /// Too many tools are available after a message, or too large ones. See
    /// [`SystemMessage::add_tool`](crate::prompt::SystemMessage::add_tool).
    AvailableToolsLimitExceeded => "available_tools_limit_exceeded",
    /// A tool offered in a message has the name of an available tool of
    /// another kind, or of another MCP server.
    ToolNameConflict => "tool_name_conflict",
    /// A tool change names a tool that isn't there at that point.
    ToolReferenceUnresolved => "tool_reference_unresolved",

    // Images and documents
    /// Images are larger than allowed: the `paths` say which and
    /// `max_side_length_pixels` how large they may be. See
    /// [`OversizedImage`](crate::prompt::message::OversizedImage) to have the
    /// API scale them.
    ImageDimensionsTooLarge => "image_dimensions_too_large",
    /// Images or documents could not be downloaded from their URLs, and won't
    /// be. The `paths` say which.
    MediaDownloadFailed => "media_download_failed",
    /// Images or documents are corrupt or of the wrong type. The `paths` say
    /// which.
    MediaProcessingFailed => "media_processing_failed",
    /// The PDFs hold too much text, or the cited documents and search results
    /// too many sentences.
    DocumentTextLimitExceeded => "document_text_limit_exceeded",
    /// An admin turned off images and documents by URL.
    OrganizationMediaUrlsDisabled => "organization_media_urls_disabled",
    /// Anthropic turned off everything that fetches a URL for the
    /// organization: images, documents, web fetch and MCP servers.
    OrganizationUrlFetchDisabled => "organization_url_fetch_disabled",

    // The request body
    /// The body is not valid for its `Content-Encoding`.
    RequestBodyEncodingInvalid => "request_body_encoding_invalid",
    /// The `Content-Encoding` isn't supported.
    RequestBodyEncodingUnsupported => "request_body_encoding_unsupported",
    /// The body holds too many JSON values.
    RequestJsonValuesLimitExceeded => "request_json_values_limit_exceeded",
    /// The compressed body is too large once decoded.
    RequestBodyTooLargeAfterDecoding => "request_body_too_large_after_decoding",

    // Linked billing and user profiles
    /// The organization may only send requests billed to a customer.
    LinkedBillingRequired => "linked_billing_required",
    /// Anthropic can't bill the customer's organization for now.
    LinkedOrganizationBillingUnavailable => "linked_organization_billing_unavailable",
    /// The customer's organization reached a spend limit, or lacks credit.
    LinkedOrganizationSpendLimitReached => "linked_organization_spend_limit_reached",
    /// The request bills a user profile and names none.
    UserProfileRequired => "user_profile_required",
    /// The customer hasn't authorized being billed, or no longer does.
    UserProfileBillingNotAuthorized => "user_profile_billing_not_authorized",
    /// The user profile can't be billed.
    UserProfileNotBillable => "user_profile_not_billable",
    /// There is no such active user profile.
    UserProfileNotFound => "user_profile_not_found",

    // Files and skills
    /// The [file](crate::files) is past its expiry.
    FileExpired => "file_expired",
    /// Only a file that a tool made can be downloaded.
    FileNotDownloadable => "file_not_downloadable",
    /// The organization's file storage is full. Delete some to upload more.
    StorageQuotaExceeded => "storage_quota_exceeded",
    /// A [skill](crate::prompt::Skill) is encrypted with a key the workspace
    /// can't use.
    SkillReadBlockedUndecryptable => "skill_read_blocked_undecryptable",

    // The organization and its settings
    /// The workspace needs an
    /// [`inference_geo`](crate::Prompt::inference_geo), and has no default.
    InferenceGeoRequired => "inference_geo_required",
    /// The model doesn't take the name of an MCP server.
    McpServerNameInvalid => "mcp_server_name_invalid",
    /// An admin turned off MCP servers.
    OrganizationMcpServersDisabled => "organization_mcp_servers_disabled",
    /// Anthropic disabled the organization for trust and safety reasons. There
    /// may be an `appeal_url`.
    OrganizationOnHold => "organization_on_hold",
    /// An authorization check failed, and will again. Contact Anthropic.
    AuthorizationCheckInconclusive => "authorization_check_inconclusive",
    /// An authorization check can't be made for now. Send the request again.
    AuthorizationCheckUnavailable => "authorization_check_unavailable",
    /// Anthropic hasn't approved Access Transparency for the organization or
    /// user profile.
    AccessTransparencyNotApproved => "access_transparency_not_approved",
    /// Anthropic hasn't approved going without human review for the
    /// organization or user profile.
    HumanReviewExemptionNotApproved => "human_review_exemption_not_approved",
    /// The workspace's encryption settings can't be read for now. Send the
    /// request again in a few minutes.
    CmekContextUnavailable => "cmek_context_unavailable",
    /// The workspace's encryption key is disabled or revoked.
    CmekKeyDisabled => "cmek_key_disabled",
    /// The key management service blocked the request for the workspace's
    /// encryption key.
    CmekKeyNetworkBlocked => "cmek_key_network_blocked",
    /// The workspace's encryption key can't be reached. Send the request
    /// again.
    CmekKeyUnreachable => "cmek_key_unreachable",
    /// Anthropic hasn't approved customer-managed encryption keys for the
    /// organization or user profile.
    CmekNotApproved => "cmek_not_approved",
    /// Anthropic hasn't approved customer-owned storage for the organization
    /// or user profile.
    StorageNotApproved => "storage_not_approved",
    /// The workspace's storage isn't ready. Send the request again in a
    /// minute.
    StorageNotReady => "storage_not_ready",
}

impl ErrorCode {
    /// What the docs say of sending the same request again: that it may work
    /// (`true`) or keeps failing (`false`). `None` where they don't, as for a
    /// request that has to change, or a code this crate doesn't know: go by
    /// [`AnthropicError::is_retryable`].
    ///
    /// [`AnthropicError::is_retryable`]: super::AnthropicError::is_retryable
    pub fn is_retryable(&self) -> Option<bool> {
        match self {
            Self::RampLimitExceeded
            | Self::SchemaCompilationRateLimitExceeded
            | Self::ResumptionTokenCheckUnavailable
            | Self::CompactionUnavailable
            | Self::AuthorizationCheckUnavailable
            | Self::CmekContextUnavailable
            | Self::CmekKeyUnreachable
            | Self::StorageNotReady => Some(true),
            Self::EnforcedSpendLimitReached
            | Self::ContractSpendLimitReached
            | Self::LinkedOrganizationSpendLimitReached
            | Self::AuthorizationCheckInconclusive => Some(false),
            _ => None,
        }
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{AnthropicError, ErrorDetails};

    #[test]
    fn every_known_code_round_trips_through_its_name() {
        for code in ErrorCode::KNOWN {
            assert_eq!(&ErrorCode::from(code.name().to_owned()), code);
            assert_eq!(serde_json::to_value(code).unwrap(), code.name());
            let json = format!("{:?}", code.name());
            assert_eq!(
                &serde_json::from_str::<ErrorCode>(&json).unwrap(),
                code
            );
        }
        let names: std::collections::BTreeSet<_> =
            ErrorCode::KNOWN.iter().map(ErrorCode::name).collect();
        assert_eq!(names.len(), ErrorCode::KNOWN.len());
        let other = ErrorCode::from("a_future_code");
        assert_eq!(other, ErrorCode::Other("a_future_code".into()));
    }

    #[test]
    fn a_code_says_more_than_the_kind_about_retrying() {
        let error = |kind: &'static str, code: Option<&'static str>| {
            let mut error = AnthropicError::new(kind, "no");
            error.info_mut().details = code.map(ErrorDetails::new);
            error
        };
        for (kind, code, expected) in [
            ("rate_limit_error", None, true),
            ("rate_limit_error", Some("ramp_limit_exceeded"), true),
            ("rate_limit_error", Some("a_future_code"), true),
            (
                "rate_limit_error",
                Some("enforced_spend_limit_reached"),
                false,
            ),
            (
                "rate_limit_error",
                Some("contract_spend_limit_reached"),
                false,
            ),
            ("overloaded_error", None, true),
            ("api_error", None, true),
            ("api_error", Some("authorization_check_inconclusive"), false),
            ("timeout_error", None, true),
            ("conflict_error", None, true),
            ("billing_error", None, false),
            ("invalid_request_error", None, false),
            ("invalid_request_error", Some("tool_name_conflict"), false),
            ("not_found_error", None, false),
            ("a_future_error", None, false),
        ] {
            let error = error(kind, code);
            assert_eq!(error.is_retryable(), expected, "{kind}, {code:?}");
        }
    }

    /// Captured on 2026-12-23, each with its code typed.
    #[test]
    fn captured_codes() {
        for (body, code) in [
            (
                include_str!(
                    "../../test/data/errors/tool_reference_unresolved.error.json"
                ),
                ErrorCode::ToolReferenceUnresolved,
            ),
            (
                include_str!(
                    "../../test/data/errors/tool_name_conflict.error.json"
                ),
                ErrorCode::ToolNameConflict,
            ),
            (
                include_str!(
                    "../../test/data/errors/media_processing_failed.error.json"
                ),
                ErrorCode::MediaProcessingFailed,
            ),
            (
                include_str!(
                    "../../test/data/errors/resumption_token_invalid.error.json"
                ),
                ErrorCode::ResumptionTokenInvalid,
            ),
        ] {
            let event: crate::stream::ErrorEvent =
                crate::utils::roundtrip(body);
            assert_eq!(AnthropicError::from(event).error_code(), Some(&code));
        }
    }
}
