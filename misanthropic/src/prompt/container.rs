//! The [`Container`] of a [`Prompt`]: which [code execution] sandbox to
//! reuse, and which Agent [`Skill`]s to load into it.
//!
//! [`Prompt`]: crate::Prompt
//! [code execution]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool>

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::{
    response,
    skills::{SkillId, SkillInfo, SkillVersionId},
};

/// The [code execution] container for a request, set with
/// [`Prompt::container`]: an [`id`](Self::id) to reuse one, [`Skill`]s to
/// load into it, or both.
///
/// Converts from an id, a [`Skill`], or the [`response::Container`] of an
/// earlier turn:
///
/// ```
/// use misanthropic::{Prompt, prompt::Skill, tool::ServerMethodDef};
///
/// let prompt = Prompt::user("Make a spreadsheet of the first ten primes.")
///     .add_tool(ServerMethodDef::code_execution())
///     .container(Skill::anthropic("xlsx"));
/// ```
///
/// On the wire a container with only an id is the bare string, which the API
/// treats the same as `{"id": …}`; either form deserializes.
///
/// [`Prompt::container`]: crate::Prompt::container
/// [code execution]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool#container-reuse>
#[derive(
    Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash,
)]
#[serde(from = "Wire", into = "Wire")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(rename = "PromptContainer"))]
#[non_exhaustive]
pub struct Container {
    /// The container to reuse, from [`response::Container::id`]. `None`
    /// starts a new one.
    pub id: Option<Cow<'static, str>>,
    /// The [`Skill`]s to load (up to 20). Send them on every request that
    /// uses them: reusing a container by id alone keeps its files but no
    /// longer tells the model about its skills.
    pub skills: Vec<Skill>,
}

impl Container {
    /// Reuse the container with this `id`.
    pub fn new(id: impl Into<Cow<'static, str>>) -> Self {
        Self {
            id: Some(id.into()),
            skills: Vec::new(),
        }
    }

    /// Add a [`Skill`] to load.
    pub fn add_skill(mut self, skill: impl Into<Skill>) -> Self {
        self.skills.push(skill.into());
        self
    }

    /// Replace the [`skills`](Self#structfield.skills) to load.
    pub fn skills<S, Ss>(mut self, skills: Ss) -> Self
    where
        S: Into<Skill>,
        Ss: IntoIterator<Item = S>,
    {
        self.skills = skills.into_iter().map(Into::into).collect();
        self
    }
}

/// Reuse the container with this id: [`Container::new`].
impl<T> From<T> for Container
where
    T: Into<Cow<'static, str>>,
{
    fn from(id: T) -> Self {
        Self::new(id)
    }
}

/// A new container with one [`Skill`] loaded.
impl From<Skill> for Container {
    fn from(skill: Skill) -> Self {
        Self::default().add_skill(skill)
    }
}

/// A new container with one uploaded skill loaded, at its most recent version.
impl From<&SkillInfo> for Container {
    fn from(skill: &SkillInfo) -> Self {
        Skill::from(skill).into()
    }
}

impl From<SkillInfo> for Container {
    fn from(skill: SkillInfo) -> Self {
        Self::from(&skill)
    }
}

/// Reuse an earlier turn's container, with the same skills at the versions
/// it resolved.
impl From<&response::Container> for Container {
    fn from(container: &response::Container) -> Self {
        Self::new(container.id.clone())
            .skills(container.skills.iter().flatten().cloned())
    }
}

/// The two wire forms of a [`Container`].
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "json-schema", schemars(inline))]
enum Wire {
    Id(Cow<'static, str>),
    Params {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Cow<'static, str>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skills: Option<Vec<Skill>>,
    },
}

impl From<Wire> for Container {
    fn from(wire: Wire) -> Self {
        match wire {
            Wire::Id(id) => Self::new(id),
            Wire::Params { id, skills } => Self {
                id,
                skills: skills.unwrap_or_default(),
            },
        }
    }
}

impl From<Container> for Wire {
    fn from(Container { id, skills }: Container) -> Self {
        match (id, skills) {
            (Some(id), skills) if skills.is_empty() => Self::Id(id),
            (id, skills) => Self::Params {
                id,
                skills: (!skills.is_empty()).then_some(skills),
            },
        }
    }
}

/// An [Agent Skill] to load into a [`Container`]. Needs the
/// [`code_execution`] tool, and no beta flag.
///
/// Also read back from [`response::Container::skills`], with the
/// [`version`](Self::version) the API resolved.
///
/// [Agent Skill]: <https://platform.claude.com/docs/en/build-with-claude/skills-guide>
/// [`code_execution`]: crate::tool::ServerMethodDef::code_execution
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Skill {
    /// Who provides the skill.
    #[serde(rename = "type")]
    pub source: SkillSource,
    /// The skill's id: a short name like `xlsx` for
    /// [`Anthropic`](SkillSource::Anthropic)'s, `skill_…` for a
    /// [`Custom`](SkillSource::Custom) one.
    #[serde(rename = "skill_id")]
    pub id: SkillId,
    /// The version to load. `None` is the most recent, like `latest`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<SkillVersionId>,
}

impl Skill {
    /// One of Anthropic's [pre-built skills]: `docx`, `pdf`, `pptx` or
    /// `xlsx`.
    ///
    /// [pre-built skills]: <https://platform.claude.com/docs/en/agents-and-tools/agent-skills/overview>
    pub fn anthropic(id: impl Into<SkillId>) -> Self {
        Self {
            source: SkillSource::Anthropic,
            id: id.into(),
            version: None,
        }
    }

    /// A skill uploaded to your workspace (see [`crate::skills`]), by its
    /// `skill_…` id or the [`SkillInfo`] that has it.
    pub fn custom(id: impl Into<SkillId>) -> Self {
        Self {
            source: SkillSource::Custom,
            ..Self::anthropic(id)
        }
    }

    /// Pin the [`version`](Self#structfield.version), so that a new upload
    /// doesn't change what a request loads: a [`SkillVersionId`], or the
    /// [`SkillVersion`](crate::skills::SkillVersion) that has it. One of
    /// Anthropic's takes only a date, like `20251013`.
    pub fn version(mut self, version: impl Into<SkillVersionId>) -> Self {
        self.version = Some(version.into());
        self
    }
}

/// The skill as [`Client::create_skill`](crate::Client) and its siblings
/// describe it, at its most recent version.
impl From<&SkillInfo> for Skill {
    fn from(skill: &SkillInfo) -> Self {
        Self {
            source: skill.source.clone(),
            id: skill.id.clone(),
            version: None,
        }
    }
}

impl From<SkillInfo> for Skill {
    fn from(skill: SkillInfo) -> Self {
        Self::from(&skill)
    }
}

/// Who provides a [`Skill`]. A request loads an [`Anthropic`](Self::Anthropic)
/// or a [`Custom`](Self::Custom) one, and the API refuses the others.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum SkillSource {
    /// Pre-built and maintained by Anthropic.
    Anthropic,
    /// Uploaded to your workspace.
    Custom,
    /// A sample published by Anthropic.
    AnthropicExample,
    /// From an installed plugin.
    Plugin,
    /// A source this crate doesn't know, kept so it round-trips.
    #[serde(untagged)]
    Other(Cow<'static, str>),
}

impl SkillSource {
    /// The source as it is on the wire.
    pub fn name(&self) -> &str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Custom => "custom",
            Self::AnthropicExample => "anthropic_example",
            Self::Plugin => "plugin",
            Self::Other(name) => name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wire(container: impl Into<Container>) -> serde_json::Value {
        serde_json::to_value(container.into()).unwrap()
    }

    #[test]
    fn an_id_alone_is_a_string_and_both_forms_deserialize() {
        assert_eq!(wire("container_1"), json!("container_1"));
        for form in [json!("container_1"), json!({"id": "container_1"})] {
            let container: Container = serde_json::from_value(form).unwrap();
            assert_eq!(container, Container::new("container_1"));
        }
    }

    /// The object forms the API accepted live (Haiku 4.5, 2026-12-23).
    #[test]
    fn skills_make_it_an_object() {
        let xlsx = json!({"type": "anthropic", "skill_id": "xlsx"});
        assert_eq!(wire(Skill::anthropic("xlsx")), json!({"skills": [xlsx]}));

        let both = json!({
            "id": "container_1",
            "skills": [
                xlsx,
                {"type": "custom", "skill_id": "skill_1", "version": "latest"},
            ],
        });
        let container = Container::new("container_1")
            .add_skill(Skill::anthropic("xlsx"))
            .add_skill(Skill::custom("skill_1").version("latest"));
        assert_eq!(wire(container.clone()), both);
        assert_eq!(
            serde_json::from_value::<Container>(both).unwrap(),
            container
        );
        assert_eq!(wire(Container::default()), json!({}));
    }

    #[test]
    fn an_unknown_source_round_trips() {
        let json = json!({"type": "partner", "skill_id": "x"});
        let skill: Skill = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(skill.source, SkillSource::Other("partner".into()));
        assert_eq!(serde_json::to_value(skill).unwrap(), json);
    }
}
