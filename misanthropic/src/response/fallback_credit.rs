use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// What became of the [`Prompt::fallback_credit_token`] a request carried, in
/// [`Usage::fallback_credit`]. Streamed, it is in the start and in the final
/// delta.
///
/// [`Prompt::fallback_credit_token`]: crate::Prompt::fallback_credit_token
/// [`Usage::fallback_credit`]: super::Usage::fallback_credit
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FallbackCreditUsage {
    /// Whether the credit was applied.
    pub status: FallbackCreditStatus,
}

impl From<FallbackCreditStatus> for FallbackCreditUsage {
    fn from(status: FallbackCreditStatus) -> Self {
        Self { status }
    }
}

/// Whether a [fallback credit] was applied to the response's bill.
///
/// [fallback credit]: <https://platform.claude.com/docs/en/build-with-claude/fallback-credit>
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FallbackCreditStatus {
    /// Billed as if the conversation had been on this model all along, even
    /// if that moved nothing.
    Redeemed,
    /// Billed at the normal price.
    #[non_exhaustive]
    NotApplied {
        /// Why.
        reason: CreditRefusal,
        /// For [`CreditRefusal::VariantFieldsPresent`], the request fields to
        /// leave out for a retry to redeem.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remove_to_redeem: Option<Vec<Cow<'static, str>>>,
    },
    /// A status this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

impl FallbackCreditStatus {
    /// [`NotApplied`](Self::NotApplied), for this reason.
    pub fn not_applied(reason: CreditRefusal) -> Self {
        Self::NotApplied {
            reason,
            remove_to_redeem: None,
        }
    }

    /// Set the request fields to leave out for a retry to redeem. Only a
    /// [`NotApplied`](Self::NotApplied) has them to set.
    pub fn remove_to_redeem<F>(
        mut self,
        fields: impl IntoIterator<Item = F>,
    ) -> Self
    where
        F: Into<Cow<'static, str>>,
    {
        if let Self::NotApplied {
            remove_to_redeem, ..
        } = &mut self
        {
            *remove_to_redeem =
                Some(fields.into_iter().map(Into::into).collect());
        }
        self
    }
}

/// Why a fallback credit was [not applied], and [what to change] to redeem
/// the token within its 5 minutes.
///
/// [not applied]: FallbackCreditStatus::NotApplied
/// [what to change]: <https://platform.claude.com/docs/en/build-with-claude/fallback-credit/redemption#outcome>
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CreditRefusal {
    /// A field, a message or a beta differs from the refused request. Restore
    /// it, or leave out the assistant message you added.
    BodyMismatch,
    /// The continued form of this retry can't redeem. The API documents it as
    /// never returned: that is a 400 instead.
    ContinuationExcluded,
    /// Server tools ran, and the retry didn't continue the response. Add the
    /// refused content.
    ContinuationOnly,
    /// The 5 minutes have passed, or a single-use token was used.
    Expired,
    /// Not a [permitted fallback model] for this refusal.
    ///
    /// [permitted fallback model]: <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/reference/fallback-models#permitted-fallback-models>
    InvalidTargetModel,
    /// Served with no credit; nothing to change.
    NotEnabled,
    /// Served with no credit; nothing to change.
    RepriceUnavailable,
    /// The token couldn't be checked. Send the same request again.
    TemporarilyUnavailable,
    /// This model doesn't take some of the settings. Leave out what
    /// [`remove_to_redeem`](FallbackCreditStatus::NotApplied::remove_to_redeem)
    /// names.
    VariantFieldsPresent,
    /// Issued to another organization.
    WrongOrganization,
    /// Issued on another platform.
    WrongPlatform,
    /// Issued to another workspace.
    WrongWorkspace,
    /// A reason this crate doesn't know, by its wire name.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{response::Usage, utils::roundtrip};

    /// From the docs: a real token takes a real refusal.
    #[test]
    fn documented_outcomes() {
        let usage: Usage = roundtrip(include_str!(
            "../../test/data/fallback/credit_redeemed.docs.json"
        ));
        let status = usage.fallback_credit.unwrap().status;
        assert_eq!(status, FallbackCreditStatus::Redeemed);

        let usage: Usage = roundtrip(include_str!(
            "../../test/data/fallback/credit_not_applied.docs.json"
        ));
        let Some(FallbackCreditStatus::NotApplied {
            reason,
            remove_to_redeem,
        }) = usage.fallback_credit.clone().map(|credit| credit.status)
        else {
            panic!("{usage:?}");
        };
        assert_eq!(reason, CreditRefusal::VariantFieldsPresent);
        assert_eq!(remove_to_redeem.unwrap(), ["thinking"]);
        let built = FallbackCreditStatus::not_applied(
            CreditRefusal::VariantFieldsPresent,
        )
        .remove_to_redeem(["thinking"]);
        assert_eq!(usage.fallback_credit, Some(built.into()));

        // The final delta's stands for the turn's, and one without keeps it.
        let mut start = Usage::default();
        start.apply_delta(usage.clone());
        start.apply_delta(Usage::default());
        assert_eq!(start.fallback_credit, usage.fallback_credit);
    }

    #[test]
    fn every_documented_reason_is_known() {
        for reason in [
            "body_mismatch",
            "continuation_excluded",
            "continuation_only",
            "expired",
            "invalid_target_model",
            "not_enabled",
            "reprice_unavailable",
            "temporarily_unavailable",
            "variant_fields_present",
            "wrong_organization",
            "wrong_platform",
            "wrong_workspace",
        ] {
            let known: CreditRefusal = roundtrip(&format!("{reason:?}"));
            assert!(!matches!(known, CreditRefusal::Other(_)), "{reason}");
        }
        let new: CreditRefusal = roundtrip(r#""a_new_one""#);
        assert_eq!(new, CreditRefusal::Other("a_new_one".into()));
        let new: FallbackCreditStatus = roundtrip(r#"{"type":"half"}"#);
        assert!(matches!(new, FallbackCreditStatus::Other(_)));
    }
}
