#![allow(dead_code)] // for doc tests

#[doc = include_str!("../../.claude/skills/misan-messages-api/SKILL.md")]
struct MessagesSkill;

#[doc = include_str!("../../.claude/skills/misan-streaming-api/SKILL.md")]
struct StreamingSkill;

// Per-tool resource files the messages-api SKILL.md points at (progressive
// disclosure). Doc-tested here so their code blocks can't drift either.
#[doc = include_str!("../../.claude/skills/misan-messages-api/MEMORY.md")]
struct MemorySkill;

#[doc = include_str!("../../.claude/skills/misan-messages-api/TEXT_EDITOR.md")]
struct TextEditorSkill;

#[doc = include_str!("../../.claude/skills/misan-messages-api/BASH.md")]
struct BashSkill;

#[doc = include_str!("../../.claude/skills/misan-messages-api/COMPUTER_USE.md")]
struct ComputerUseSkill;

// The messages-api skill's guides by subject.
#[doc = include_str!("../../.claude/skills/misan-messages-api/AGENT_LOOPS.md")]
struct AgentLoopsSkill;

#[doc = include_str!("../../.claude/skills/misan-messages-api/CONVERSATIONS.md")]
struct ConversationsSkill;

#[doc = include_str!("../../.claude/skills/misan-messages-api/SERVER_TOOLS.md")]
struct ServerToolsSkill;

#[doc = include_str!("../../.claude/skills/misan-messages-api/BATCHES_AND_FILES.md")]
struct BatchesAndFilesSkill;

#[cfg(test)]
mod tests {
    use strum::VariantNames;

    const MESSAGES: &str =
        include_str!("../../.claude/skills/misan-messages-api/SKILL.md");
    const STREAMING: &str =
        include_str!("../../.claude/skills/misan-streaming-api/SKILL.md");
    const LOOPS: &str =
        include_str!("../../.claude/skills/misan-messages-api/AGENT_LOOPS.md");

    /// Every one of `variants` is named as `{prefix}::{Variant}` in `doc`.
    fn named(doc: &str, prefix: &str, variants: &[&str]) {
        let missing: Vec<String> = variants
            .iter()
            .map(|variant| format!("{prefix}::{variant}"))
            .filter(|name| !doc.contains(name.as_str()))
            .collect();
        assert!(missing.is_empty(), "not in the skill docs: {missing:?}");
    }

    /// The drift guard the skills' `match` blocks were before these enums
    /// became `#[non_exhaustive]`: outside the crate they need a `_` arm, so
    /// a new variant no longer fails the doc-test; it fails here instead.
    #[test]
    fn every_variant_is_named_in_the_skills() {
        use crate::{
            client::AnthropicError,
            response::{Disposition, StopReason},
            stream,
        };

        named(MESSAGES, "AnthropicError", AnthropicError::VARIANTS);
        named(MESSAGES, "StopReason", StopReason::VARIANTS);
        named(LOOPS, "Disposition", Disposition::VARIANTS);
        named(STREAMING, "Event", stream::Event::VARIANTS);
        named(STREAMING, "Delta", stream::Delta::VARIANTS);
        named(STREAMING, "Error", stream::Error::VARIANTS);
    }
}
