//! [Computer use] ([`ComputerToolset`]): the model sees a screen and works a
//! mouse and a keyboard, all of which are yours.
//!
//! The tool is *predefined* (added by versioned name, no schema of your own)
//! but *client-executed*, like the other tools of this kind. It is a
//! *toolset*: one definition gives the model all of [`MEMBERS`], and each
//! call is a [`Use`] with a member's [`name`](Use::name) and a
//! [`toolset_name`](Use::toolset_name) of [`TOOLSET`]. A [`Command`] is read
//! from one with [`TryFrom`], and [`Use::result`] answers it.
//!
//! ```no_run
//! use misanthropic::{
//!     prompt::message::{Image, MediaType},
//!     tool::{self, Use, computer::{Command, Known}},
//! };
//!
//! # struct Screen;
//! # impl Screen {
//! #     fn png(&self) -> Vec<u8> { vec![] }
//! #     fn click(&mut self, _: Option<[u32; 2]>) {}
//! # }
//! /// Run a turn's calls in order, and stop at the first that fails.
//! fn run(screen: &mut Screen, calls: &[Use]) -> Vec<tool::Result> {
//!     let mut failed = false;
//!     calls
//!         .iter()
//!         .map(|call| {
//!             if failed {
//!                 return call.not_executed();
//!             }
//!             let result = match Command::try_from(call) {
//!                 Ok(Command::Known(Known::Screenshot)) => call.result(
//!                     Image::from_compressed(MediaType::Png, screen.png()),
//!                 ),
//!                 Ok(Command::Known(Known::LeftClick(click))) => {
//!                     screen.click(click.coordinate);
//!                     call.result("OK")
//!                 }
//!                 // ...
//!                 Ok(_) => call.result("Error: not supported.").error(),
//!                 Err(e) => call.result(e.to_string()).error(),
//!             };
//!             failed = result.is_error();
//!             result
//!         })
//!         .collect()
//! }
//! ```
//!
//! Implement [`Tool`](crate::Tool) instead, with a [`ComputerToolset`] as its
//! only definition, and a [`ToolBox`](crate::tool::ToolBox) routes every
//! member to it. The `Chat` driver applies the rule above by itself.
//!
//! Coordinates are pixels of the screenshots *you* return, so scale them back
//! if you scaled those down. The API doesn't: an image over the model's
//! [limits] is refused.
//!
//! **What is on the screen is untrusted input**, and can tell the model what
//! to do: read the docs' [security considerations] first.
//!
//! [Computer use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool>
//! [limits]: <https://platform.claude.com/docs/en/build-with-claude/vision#evaluate-image-size>
//! [security considerations]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool#security-considerations>

use std::{borrow::Cow, collections::BTreeMap};

use serde::{Deserialize, Serialize};

use super::{
    AllowedCaller, CommandError, ComputerName, MemberConfig, ScrollDirection,
    Use, toolset,
};
use crate::prompt::message::CacheControl;

/// The [`Use::toolset_name`] of a [`ComputerToolset`]'s calls, and the
/// [`Use::name`] of a [`Computer`]'s.
pub const TOOLSET: &str = "computer";

/// The members of a [`ComputerToolset`], all enabled by default.
pub const MEMBERS: &[&str] = &[
    "cursor_position",
    "double_click",
    "hold_key",
    "key",
    "left_click",
    "left_click_drag",
    "left_mouse_down",
    "left_mouse_up",
    "middle_click",
    "mouse_move",
    "right_click",
    "screenshot",
    "scroll",
    "triple_click",
    "type",
    "wait",
    "zoom",
];

/// A version of the [computer use] toolset, sent as [`ComputerToolset`]'s
/// `type`. Later versions compare greater, and a string converts to one.
///
/// [computer use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool>
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ComputerToolsetVersion {
    /// `computer_toolset_20260801`.
    #[default]
    #[serde(rename = "computer_toolset_20260801")]
    V20260801,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Custom(Cow<'static, str>),
}

/// Configuration for [computer use] ([`ServerMethodDef::ComputerToolset`]):
/// a screen, mouse and keyboard as 17 tools in one definition. No beta flag.
/// See the [module docs](self) for how to run its calls.
///
/// ```
/// use misanthropic::{Prompt, tool::ComputerToolset};
///
/// let prompt = Prompt::default()
///     .add_tool(ComputerToolset::latest().disable(["zoom"]).cache());
/// ```
///
/// Needs [Claude Opus 4.8, or a Claude 5 model]; the models before take a
/// [`Computer`]. The definition is about 4,500 input tokens. A
/// [`Choice::method`](super::Choice::method) can't name it or a member.
///
/// [computer use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool>
/// [Claude Opus 4.8, or a Claude 5 model]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool#availability-feature-support>
/// [`ServerMethodDef::ComputerToolset`]: super::ServerMethodDef::ComputerToolset
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ComputerToolset {
    /// The toolset's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: ComputerToolsetVersion,
    /// Settings by member, for those that differ from the default. See
    /// [`Self::enable`], [`Self::disable`] and [`Self::defer_loading`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "json-schema",
        schemars(with = "BTreeMap<String, MemberConfig>")
    )]
    pub configs: BTreeMap<Cow<'static, str>, MemberConfig>,
    /// Which contexts may call this toolset. The API takes only
    /// [`AllowedCaller::direct`], the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// Set a cache breakpoint on this toolset. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

toolset::toolset_setters!(ComputerToolset, ComputerToolsetVersion);

/// A version of the beta [computer use tool], sent as [`Computer`]'s `type`.
/// Later versions compare greater, and a string converts to one.
///
/// [computer use tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool#earlier-tool-versions>
#[derive(Clone, Debug, Default, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ComputerVersion {
    /// `computer_20250124`, for Claude Haiku 4.5. Needs
    /// [`Beta::ComputerUse20250124`](crate::Beta::ComputerUse20250124).
    #[serde(rename = "computer_20250124")]
    V20250124,
    /// `computer_20251124`: adds [`enable_zoom`](Computer::enable_zoom). For
    /// Claude Opus 4.5 and Sonnet 4.6 to Opus 5, Sonnet 5 and Fable 5.1;
    /// later models take it on Amazon Bedrock only. Needs
    /// [`Beta::ComputerUse20251124`](crate::Beta::ComputerUse20251124).
    #[default]
    #[serde(rename = "computer_20251124")]
    V20251124,
    /// Any other version, by its wire `type`. A config loaded with one keeps
    /// only the parameters this crate knows.
    #[serde(untagged)]
    Custom(Cow<'static, str>),
}

/// Configuration for the beta [computer use tool]
/// ([`ServerMethodDef::Computer`]) that a [`ComputerToolset`] succeeds, for
/// models that don't take one. Each [version](ComputerVersion) needs its own
/// [`Beta`](crate::Beta) flag.
///
/// A call is to the one tool, `"computer"`, and has its action in the input;
/// the same [`Command`] is read from it.
///
/// ```
/// use misanthropic::{Id, Prompt, tool::{Computer, computer::ComputerVersion}};
///
/// let prompt = Prompt::default().model(Id::Haiku45).add_tool(
///     Computer::new(1024, 768).version(ComputerVersion::V20250124),
/// );
/// ```
///
/// [computer use tool]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool#earlier-tool-versions>
/// [`ServerMethodDef::Computer`]: super::ServerMethodDef::Computer
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Computer {
    /// The tool's version, its wire `type`.
    #[serde(rename = "type")]
    pub version: ComputerVersion,
    /// The fixed tool `name` (`"computer"`), supplied automatically. Not meant
    /// to be set by hand.
    #[doc(hidden)]
    #[serde(default)]
    pub name: ComputerName,
    /// Width of the screen, in pixels.
    pub display_width_px: u32,
    /// Height of the screen, in pixels.
    pub display_height_px: u32,
    /// The X11 display number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_number: Option<u32>,
    /// Offer the [`Zoom`](Known::Zoom) action. See
    /// [`Self::enable_zoom`](fn@Self::enable_zoom).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_zoom: Option<bool>,
    /// Which contexts may call this tool. See
    /// [`Self::allowed_callers`](fn@Self::allowed_callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_callers: Option<Vec<AllowedCaller>>,
    /// When `Some(true)`, load this tool only when a [tool
    /// search](super::ToolSearch) finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer_loading: Option<bool>,
    /// When `Some(true)`, enables [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    /// Set a cache breakpoint on this tool. See [`Prompt::cache`].
    ///
    /// [`Prompt::cache`]: crate::Prompt::cache
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

impl Computer {
    /// A screen of this size in pixels, at the newest
    /// [version](ComputerVersion) (`computer_20251124`).
    pub fn new(display_width_px: u32, display_height_px: u32) -> Self {
        Self {
            version: ComputerVersion::default(),
            name: ComputerName,
            display_width_px,
            display_height_px,
            display_number: None,
            enable_zoom: None,
            allowed_callers: None,
            defer_loading: None,
            strict: None,
            cache_control: None,
        }
    }

    /// Set the tool's [version](ComputerVersion).
    pub fn version(mut self, version: impl Into<ComputerVersion>) -> Self {
        self.version = version.into();
        self
    }

    /// Set the X11 display number.
    pub fn display_number(mut self, display_number: u32) -> Self {
        self.display_number = Some(display_number);
        self
    }

    /// Set whether to offer the [`Zoom`](Known::Zoom) action, off by default.
    /// Needs [`ComputerVersion::V20251124`]; the API refuses it on an earlier
    /// one.
    pub fn enable_zoom(mut self, enable_zoom: bool) -> Self {
        self.enable_zoom = Some(enable_zoom);
        self
    }

    /// Set [strict tool use] for this tool's input.
    ///
    /// [strict tool use]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use>
    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = Some(strict);
        self
    }
}

/// A typed computer command, read from a [`Use`] with [`TryFrom`]: from a
/// [`ComputerToolset`]'s member call or a [`Computer`]'s.
///
/// A known/unknown union, like the other client-executed tools' commands. A
/// known action with input it doesn't take is [`Unknown`](Self::Unknown) too,
/// so answer that with an error rather than a panic.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(untagged)]
pub enum Command {
    /// A command with typed support.
    Known(Known),
    /// An unrecognized command, kept verbatim so it round-trips. Handle it
    /// yourself or return an error to the model.
    Unknown {
        /// The raw `action`: a member's name.
        action: Cow<'static, str>,
        /// The command's remaining fields.
        #[serde(flatten)]
        rest: serde_json::Map<String, serde_json::Value>,
    },
}

/// The computer commands this crate models, internally tagged on `action` as
/// in a [`Computer`]'s input. See [Available actions] for the full semantics
/// of each.
///
/// Only a [`Screenshot`](Self::Screenshot) and a [`Zoom`](Self::Zoom) are
/// answered with an image; for the others a short text is enough. Those with
/// fields of their own have a constructor, for an example or a test.
///
/// [Available actions]: <https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool#available-actions>
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[serde(tag = "action", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Known {
    /// Capture the whole screen.
    Screenshot,
    /// Capture a region at full resolution, scaled to fit the usual
    /// screenshot size.
    #[non_exhaustive]
    Zoom {
        /// `[x0, y0, x1, y1]`: the top left and bottom right corners.
        region: [u32; 4],
    },
    /// Click the left mouse button.
    LeftClick(Click),
    /// Click the right mouse button.
    RightClick(Click),
    /// Click the middle mouse button.
    MiddleClick(Click),
    /// Click the left mouse button twice.
    DoubleClick(Click),
    /// Click the left mouse button three times.
    TripleClick(Click),
    /// Press the left button in one place, and release it in another.
    #[non_exhaustive]
    LeftClickDrag {
        /// `[x, y]` to press at.
        start_coordinate: [u32; 2],
        /// `[x, y]` to release at.
        coordinate: [u32; 2],
        /// Modifier keys to hold, as in [`Click::text`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<Cow<'static, str>>,
    },
    /// Move the cursor without clicking.
    #[non_exhaustive]
    MouseMove {
        /// `[x, y]` to move to.
        coordinate: [u32; 2],
    },
    /// Press the left button where the cursor is.
    LeftMouseDown,
    /// Release the left button where the cursor is.
    LeftMouseUp,
    /// Tell where the cursor is, as text like `X=512, Y=384`.
    CursorPosition,
    /// Turn the scroll wheel.
    #[non_exhaustive]
    Scroll {
        /// Which way.
        scroll_direction: ScrollDirection,
        /// How many clicks of the wheel.
        scroll_amount: u32,
        /// `[x, y]` to scroll at, or where the cursor is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        coordinate: Option<[u32; 2]>,
        /// Modifier keys to hold, as in [`Click::text`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<Cow<'static, str>>,
    },
    /// Type text.
    #[non_exhaustive]
    Type {
        /// The literal text.
        text: Cow<'static, str>,
    },
    /// Press a key, or several together.
    #[non_exhaustive]
    Key {
        /// The key, like `Return`, or a combination, like `ctrl+s`.
        text: Cow<'static, str>,
        /// How many times, `1` to `100`; once if unset. (Toolset only.)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeat: Option<u32>,
    },
    /// Hold a key down.
    #[non_exhaustive]
    HoldKey {
        /// The key or combination.
        text: Cow<'static, str>,
        /// For how many seconds, up to `300`.
        duration: f64,
    },
    /// Do nothing for a while.
    #[non_exhaustive]
    Wait {
        /// For how many seconds, up to `300`.
        duration: f64,
    },
}

/// Where and how to click, in [`Known`]'s click commands.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(any(feature = "partial-eq", test), derive(PartialEq))]
#[non_exhaustive]
pub struct Click {
    /// `[x, y]` to click at, or where the cursor is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinate: Option<[u32; 2]>,
    /// Modifier keys to hold meanwhile: `shift`, `ctrl`, `alt`, `super`, or
    /// several joined with `+`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<Cow<'static, str>>,
}

impl Click {
    /// A click at `[x, y]`. ([`Default`] clicks where the cursor is.)
    pub fn at(coordinate: [u32; 2]) -> Self {
        Self {
            coordinate: Some(coordinate),
            text: None,
        }
    }

    /// Hold these [modifier keys](Self::text) meanwhile.
    pub fn holding(mut self, keys: impl Into<Cow<'static, str>>) -> Self {
        self.text = Some(keys.into());
        self
    }
}

impl Known {
    /// A [`Zoom`](Self::Zoom) into `[x0, y0, x1, y1]`.
    pub fn zoom(region: [u32; 4]) -> Self {
        Self::Zoom { region }
    }

    /// A [`LeftClickDrag`](Self::LeftClickDrag) from one `[x, y]` to another,
    /// holding no key.
    pub fn left_click_drag(from: [u32; 2], to: [u32; 2]) -> Self {
        Self::LeftClickDrag {
            start_coordinate: from,
            coordinate: to,
            text: None,
        }
    }

    /// A [`MouseMove`](Self::MouseMove) to `[x, y]`.
    pub fn mouse_move(coordinate: [u32; 2]) -> Self {
        Self::MouseMove { coordinate }
    }

    /// A [`Scroll`](Self::Scroll) by this many clicks, at `[x, y]` or where
    /// the cursor is, holding no key.
    pub fn scroll(
        scroll_direction: ScrollDirection,
        scroll_amount: u32,
        coordinate: Option<[u32; 2]>,
    ) -> Self {
        Self::Scroll {
            scroll_direction,
            scroll_amount,
            coordinate,
            text: None,
        }
    }

    /// [`Type`](Self::Type) this text.
    pub fn type_text(text: impl Into<Cow<'static, str>>) -> Self {
        Self::Type { text: text.into() }
    }

    /// Press this [`Key`](Self::Key), `repeat` times if given.
    pub fn key(
        text: impl Into<Cow<'static, str>>,
        repeat: Option<u32>,
    ) -> Self {
        Self::Key {
            text: text.into(),
            repeat,
        }
    }

    /// A [`HoldKey`](Self::HoldKey) for `duration` seconds.
    pub fn hold_key(text: impl Into<Cow<'static, str>>, duration: f64) -> Self {
        Self::HoldKey {
            text: text.into(),
            duration,
        }
    }

    /// A [`Wait`](Self::Wait) of `duration` seconds.
    pub fn wait(duration: f64) -> Self {
        Self::Wait { duration }
    }
}

/// From the [`input`](Use::input) of a [`Computer`]'s call.
impl TryFrom<serde_json::Value> for Command {
    type Error = serde_json::Error;

    fn try_from(value: serde_json::Value) -> Result<Self, Self::Error> {
        serde_json::from_value(value)
    }
}

impl TryFrom<&Use> for Command {
    type Error = CommandError;

    fn try_from(call: &Use) -> Result<Self, Self::Error> {
        match (call.toolset_name.as_deref(), call.name.as_ref()) {
            (Some(TOOLSET), member) => {
                Ok(toolset::command("action", member, &call.input)?)
            }
            (None, TOOLSET) => Ok(Self::deserialize(&call.input)?),
            (_, name) => Err(CommandError::OtherTool {
                name: name.to_owned(),
                toolset: TOOLSET,
            }),
        }
    }
}

/// The [`ComputerToolset`] call that makes this command, for an example or a
/// test. Set its [`id`](Use::with_id).
impl From<Command> for Use {
    fn from(command: Command) -> Self {
        toolset::call("action", TOOLSET, &command)
    }
}

impl From<Known> for Use {
    fn from(command: Known) -> Self {
        Command::Known(command).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Prompt,
        prompt::message::{Block, Image, MediaType},
        response,
        tool::{MethodDef, ServerMethodDef},
        utils::roundtrip,
    };

    fn calls(response: &str) -> Vec<Use> {
        let message: response::Message = roundtrip(response);
        message.tool_uses().cloned().collect()
    }

    fn fields(call: &Use) -> std::collections::BTreeSet<&str> {
        let input = call.input.as_object().unwrap();
        input.keys().map(String::as_str).collect()
    }

    /// Every member, as the model calls it: all are typed, and make the same
    /// call again.
    #[test]
    fn every_member_is_a_known_command() {
        let calls = calls(include_str!(
            "../../test/data/toolsets/computer_members.response.json"
        ));
        let mut names: Vec<_> = calls.iter().map(|c| c.name.as_ref()).collect();
        names.sort_unstable();
        assert_eq!(names, MEMBERS);
        for call in &calls {
            assert_eq!(call.toolset_name.as_deref(), Some(TOOLSET));
            let command = Command::try_from(call).unwrap();
            assert!(matches!(command, Command::Known(_)), "{command:?}");
            // No field is dropped, and a duration of 1 is one of 1.0.
            let again = Use::from(command.clone());
            assert_eq!(fields(&again), fields(call));
            assert_eq!(Command::try_from(&again).unwrap(), command);
        }
    }

    #[test]
    fn a_batch_is_read_in_order() {
        let calls = calls(include_str!(
            "../../test/data/toolsets/computer_batch.response.json"
        ));
        let commands: Vec<Known> = calls
            .iter()
            .map(|call| match Command::try_from(call).unwrap() {
                Command::Known(known) => known,
                unknown => panic!("{unknown:?}"),
            })
            .collect();
        assert_eq!(
            commands,
            [
                Known::LeftClick(Click::at([100, 50]).holding("shift")),
                Known::type_text("hello"),
                Known::key("Return", Some(2)),
                Known::scroll(ScrollDirection::Down, 3, Some([100, 50])),
                Known::Screenshot,
            ],
        );
    }

    /// The older tool's calls read as the same commands, from its `action`.
    #[test]
    fn the_older_tool_has_the_same_commands() {
        for (response, expected) in [
            (
                include_str!(
                    "../../test/data/toolsets/computer_20250124.response.json"
                ),
                Known::LeftClick(Click::at([100, 50]).holding("shift")),
            ),
            (
                include_str!(
                    "../../test/data/toolsets/computer_20251124.response.json"
                ),
                Known::Zoom {
                    region: [10, 20, 110, 70],
                },
            ),
        ] {
            let [call] = &calls(response)[..] else {
                panic!("one call");
            };
            assert_eq!(
                (call.name.as_ref(), &call.toolset_name),
                (TOOLSET, &None)
            );
            let expected = Command::Known(expected);
            assert_eq!(Command::try_from(call).unwrap(), expected);
            assert_eq!(
                Command::try_from(call.input.clone()).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn what_is_no_known_command() {
        let unknown = |call: &Use| match Command::try_from(call).unwrap() {
            Command::Unknown { action, .. } => action.into_owned(),
            known => panic!("{known:?}"),
        };
        let member = |name: &'static str, input: &str| {
            Use::new(name, serde_json::from_str(input).unwrap())
                .with_toolset_name(TOOLSET)
        };
        // A future member, and input a member doesn't take.
        assert_eq!(unknown(&member("fly", r#"{"height":3}"#)), "fly");
        assert_eq!(
            unknown(&member("mouse_move", r#"{"coordinate":[-1,0]}"#)),
            "mouse_move"
        );
        let unknown = member("fly", r#"{"height":3}"#);
        let command = Command::try_from(&unknown).unwrap();
        assert_eq!(Use::from(command), unknown);

        // Another tool's call, one with a member's name included.
        for other in [
            Use::new("left_click", serde_json::Value::Null),
            Use::new("screenshot", serde_json::Value::Null)
                .with_toolset_name("browser"),
        ] {
            assert!(matches!(
                Command::try_from(&other),
                Err(CommandError::OtherTool { .. })
            ));
        }
        let error = Command::try_from(&member("wait", "null")).unwrap_err();
        assert!(matches!(error, CommandError::Input(_)), "{error}");
    }

    #[test]
    fn definitions_round_trip() {
        for (config, wire) in [
            (
                ComputerToolset::latest(),
                r#"{"type":"computer_toolset_20260801"}"#,
            ),
            (
                ComputerToolset::latest()
                    .enable(["zoom"])
                    .disable(["wait"])
                    .cache(),
                r#"{"type":"computer_toolset_20260801","configs":{"wait":{"enabled":false},"zoom":{"enabled":true}},"cache_control":{"type":"ephemeral"}}"#,
            ),
        ] {
            let def: ServerMethodDef = roundtrip(wire);
            assert_eq!(def, ServerMethodDef::ComputerToolset(config.clone()));
            assert_eq!(MethodDef::from(config).name(), TOOLSET);
        }
        for (config, wire) in [
            (
                Computer::new(1024, 768)
                    .version(ComputerVersion::V20250124)
                    .display_number(1),
                r#"{"type":"computer_20250124","name":"computer","display_width_px":1024,"display_height_px":768,"display_number":1}"#,
            ),
            (
                Computer::new(320, 240).enable_zoom(true),
                r#"{"type":"computer_20251124","name":"computer","display_width_px":320,"display_height_px":240,"enable_zoom":true}"#,
            ),
        ] {
            let def: ServerMethodDef = roundtrip(wire);
            assert_eq!(def, ServerMethodDef::Computer(config.clone()));
            assert_eq!(MethodDef::from(config).name(), TOOLSET);
        }

        // A future version is each type's own, and an unnamed computer isn't
        // a toolset.
        let def: ServerMethodDef =
            roundtrip(r#"{"type":"computer_toolset_20990101"}"#);
        assert!(matches!(
            def,
            ServerMethodDef::ComputerToolset(ComputerToolset {
                version: ComputerToolsetVersion::Custom(_),
                ..
            })
        ));
        assert!(
            serde_json::from_str::<MethodDef>(
                r#"{"type":"computer_20251124","name":"computer"}"#
            )
            .is_err()
        );
        for version in ComputerVersion::KNOWN {
            assert_eq!(serde_json::to_value(version).unwrap(), version.name());
        }
        assert!(ComputerVersion::V20251124 > ComputerVersion::V20250124);
    }

    #[test]
    fn deferring_is_for_all_members_alike() {
        let toolset = ComputerToolset::latest()
            .disable(["zoom"])
            .defer_loading(true)
            .enable(["zoom"]);
        assert_eq!(toolset.configs.len(), MEMBERS.len());
        assert!(
            toolset
                .configs
                .values()
                .all(|config| config.defer_loading == Some(true))
        );
        assert_eq!(toolset.configs["zoom"].enabled, Some(true));
    }

    /// The conversation the API accepted, built here: the batch, and a
    /// result for each call.
    #[test]
    fn a_conversation_matches_the_captured_request() {
        let captured: Prompt = serde_json::from_str(include_str!(
            "../../test/data/requests/computer_result.json"
        ))
        .unwrap();
        let screenshot = "iVBORw0KGgoAAAANSUhEUgAAAUAAAADwAQAAAABZVoDGAAAANklEQVR42u3KMQEAAAwCIPuX1gr7BzfpUURRFEVRFEVRFEVRFEVRFEVRFEVRFEVRFEVRFMXPcYUzXKyOfwj7AAAAAElFTkSuQmCC";
        let response: response::Message = roundtrip(include_str!(
            "../../test/data/toolsets/computer_batch.response.json"
        ));
        let mut results: Vec<Block> = response
            .tool_uses()
            .map(|call| match Command::try_from(call).unwrap() {
                Command::Known(Known::Screenshot) => call.result(
                    Image::from_parts(MediaType::Png, screenshot.into()),
                ),
                _ => call.result("OK"),
            })
            .map(Block::from)
            .collect();
        results.last_mut().unwrap().cache();
        // `is_error: false` is sent, which the API took too.
        assert_eq!(captured.messages[2].content.0, results);
        assert_eq!(captured.messages[1].content, response.inner.content);
        let sent = Prompt::default().add_tool(
            ComputerToolset::latest().enable(["zoom"]).disable(["wait"]),
        );
        assert_eq!(captured.tools, sent.tools);
    }

    /// A batch is asked for, answered, and gone on from.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_batch() {
        use crate::{Client, prompt::message::Role};

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();
        let mut prompt = Prompt::default()
            .model("claude-haiku-5-5")
            .add_tool(ComputerToolset::latest().disable(["zoom"]))
            .add_message((
                Role::User,
                "In one turn, as one batch: left click at (100, 50), then \
                 take a screenshot. Do nothing else.",
            ))
            .unwrap();
        let response = crate::utils::retry_transient("computer", || {
            client.message(&prompt)
        })
        .await
        .unwrap();
        let results: Vec<Block> = response
            .tool_uses()
            .map(|call| match Command::try_from(call).unwrap() {
                Command::Known(Known::Screenshot) => {
                    call.result("Error: the display is locked.").error()
                }
                Command::Known(_) => call.result("OK"),
                unknown => panic!("{unknown:?}"),
            })
            .map(Block::from)
            .collect();
        assert!(!results.is_empty());
        prompt.push_message(response).unwrap();
        prompt.push_message((Role::User, results)).unwrap();
        crate::utils::retry_transient("computer", || client.message(&prompt))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn streamed_calls_keep_their_toolset() {
        use crate::stream::{Event, FilterExt, tests::mock_stream_jsonl};
        use futures::StreamExt;

        let streamed: Vec<Command> = mock_stream_jsonl(include_str!(
            "../../test/data/toolsets/computer_batch.sse.stream.jsonl"
        ))
        .with_tool_use()
        .filter_map(async |event| match event {
            Ok(Event::ToolUse { tool_use }) => {
                Some(Command::try_from(&tool_use).unwrap())
            }
            _ => None,
        })
        .collect()
        .await;
        let whole: Vec<Command> = calls(include_str!(
            "../../test/data/toolsets/computer_batch.response.json"
        ))
        .iter()
        .map(|call| Command::try_from(call).unwrap())
        .collect();
        assert_eq!(streamed, whole);
    }
}
