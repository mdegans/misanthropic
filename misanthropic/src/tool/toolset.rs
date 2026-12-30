//! What the client toolsets share: member configuration, and commands read
//! from a call.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use super::Use;

/// Settings of one member of a [client toolset], by name in the toolset's
/// `configs`. What is unset keeps the member's default.
///
/// [client toolset]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-reference#client-toolsets>
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MemberConfig {
    /// Whether the model is offered this member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Whether the member loads only when a [tool search](super::ToolSearch)
    /// finds the toolset. The API wants all enabled members alike.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
}

/// Which way a `scroll` command goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
#[allow(missing_docs)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Why a [`Use`] is not a toolset's command.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CommandError {
    /// The call is to another tool.
    #[error("`{name}` is not a call to the `{toolset}` tool")]
    OtherTool {
        /// The [`Use::name`].
        name: String,
        /// The [`Use::toolset_name`] of the calls that are.
        toolset: &'static str,
    },
    /// The input is not a command at all, for lack of an object or of its
    /// `action`; or it names a command (`action`, or `name` for the browser)
    /// where the call's own name does.
    #[error("not a command: {0}")]
    Input(#[from] serde_json::Error),
}

/// Read a member call as the enum `T`, internally tagged on `tag`: the wire
/// has the tag apart, as the call's name. An input with a `tag` of its own is
/// an error, or the model (or a page that talks it into it) could name one
/// member to whoever checks the call, and have another run.
pub(super) fn command<T>(
    tag: &'static str,
    name: &str,
    input: &Value,
) -> Result<T, serde_json::Error>
where
    T: DeserializeOwned,
{
    let input = Map::<String, Value>::deserialize(input)?;
    if input.contains_key(tag) {
        return Err(serde::de::Error::custom(format_args!(
            "`{name}` takes no `{tag}`"
        )));
    }
    let tagged = std::iter::once((tag.to_owned(), Value::from(name)))
        .chain(input)
        .collect();
    serde_json::from_value(Value::Object(tagged))
}

/// The reverse of [`command`].
pub(super) fn call<T>(
    tag: &'static str,
    toolset: &'static str,
    command: &T,
) -> Use
where
    T: Serialize,
{
    // Strings, numbers and arrays under string keys: this can't fail.
    let value = serde_json::to_value(command).expect("a command is valid JSON");
    // Can't panic: a `Value` with no such key is `Null` there.
    let name = value[tag].as_str().unwrap_or_default().to_owned();
    let input: Map<String, Value> = value
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| *key != tag)
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Use::new(name, Value::Object(input)).with_toolset_name(toolset)
}

/// The setters the toolset configs share.
macro_rules! toolset_setters {
    ($config:ident, $version:ident) => {
        impl $config {
            /// The newest [version] this crate supports; a later release may
            /// point it at a newer one.
            ///
            #[doc = concat!("[version]: ", stringify!($version))]
            pub fn latest() -> Self {
                Self::default()
            }

            /// Set the toolset's [version].
            ///
            #[doc = concat!("[version]: ", stringify!($version))]
            pub fn version(mut self, version: impl Into<$version>) -> Self {
                self.version = version.into();
                self
            }

            /// Offer the model these [`MEMBERS`]. The API refuses a name that
            /// isn't one.
            pub fn enable<M>(self, members: impl IntoIterator<Item = M>) -> Self
            where
                M: Into<Cow<'static, str>>,
            {
                self.configure(members, |config| config.enabled = Some(true))
            }

            /// Withhold these [`MEMBERS`] from the model. Should it name one
            /// anyway, answer with an [error](crate::tool::Result::error).
            pub fn disable<M>(
                self,
                members: impl IntoIterator<Item = M>,
            ) -> Self
            where
                M: Into<Cow<'static, str>>,
            {
                self.configure(members, |config| config.enabled = Some(false))
            }

            /// Set whether the toolset, all its [`MEMBERS`] at once, loads
            /// only when a [tool search](crate::tool::ToolSearch) finds it.
            /// Then a cache breakpoint can't be on it.
            pub fn defer_loading(self, defer_loading: bool) -> Self {
                // On the disabled ones too, which the API allows (probed
                // 2026-12-23), so that enabling one later keeps them alike.
                self.configure(MEMBERS.iter().copied(), |config| {
                    config.defer_loading = Some(defer_loading)
                })
            }

            /// Set a 5-minute cache breakpoint on this toolset. See
            /// [`Prompt::cache`](crate::Prompt::cache).
            pub fn cache(self) -> Self {
                self.cache_with(CacheControl::ephemeral())
            }

            /// Set a 1-hour cache breakpoint on this toolset.
            pub fn cache_1h(self) -> Self {
                self.cache_with(CacheControl::one_hour())
            }

            /// Set a cache breakpoint on this toolset with a caller-provided
            /// [`CacheControl`].
            pub fn cache_with(mut self, cache_control: CacheControl) -> Self {
                self.cache_control = Some(cache_control);
                self
            }

            fn configure<M>(
                mut self,
                members: impl IntoIterator<Item = M>,
                set: impl Fn(&mut MemberConfig),
            ) -> Self
            where
                M: Into<Cow<'static, str>>,
            {
                for member in members {
                    set(self.configs.entry(member.into()).or_default());
                }
                self
            }
        }
    };
}
pub(super) use toolset_setters;

#[cfg(all(test, feature = "computer", feature = "browser"))]
mod tests {
    use serde_json::json;

    use crate::tool::{Use, browser, computer};

    /// The command is the call's name, whatever the input says it is.
    #[test]
    fn the_input_cannot_name_another_member() {
        let call = |set: &'static str, name: &'static str, input| {
            Use::new(name, input).with_toolset_name(set)
        };
        for name in ["javascript_exec", "find", "no_such_member"] {
            let input =
                json!({ "query": "x", "name": name, "text": "fetch('/')" });
            let call = call(browser::TOOLSET, "find", input);
            let error = browser::Command::try_from(&call).unwrap_err();
            let error = error.to_string();
            assert!(error.contains("`find` takes no `name`"), "{error}");
        }
        for action in ["type", "screenshot", "no_such_member"] {
            let input = json!({ "action": action, "text": "rm -rf" });
            let call = call(computer::TOOLSET, "screenshot", input);
            let error = computer::Command::try_from(&call).unwrap_err();
            let error = error.to_string();
            assert!(error.contains("`screenshot` takes no `action`"));
        }
        // The single tool of before has its action there, and nowhere else.
        let input = json!({ "action": "screenshot" });
        let call = Use::new(computer::TOOLSET, input);
        assert!(matches!(
            computer::Command::try_from(&call).unwrap(),
            computer::Command::Known(computer::Known::Screenshot)
        ));
    }
}
