//! What a response can hold that this crate doesn't know.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    prompt::message::{Block, CacheControl},
    stream::Delta,
};

/// A JSON object of a `type` this crate doesn't know, kept as it came: an
/// [`Event::Other`] or a [`Delta::Other`]. Anthropic [may add types] at any
/// time.
///
/// As it came means the same JSON value, with every field and `null`, not
/// always the same bytes:
///
/// - the order of the keys is kept with the `schema-order` feature, a default;
///   without it they come out sorted;
/// - numbers are written anew (`1e2` as `100.0`), and an integer that doesn't
///   fit 64 bits becomes a float;
/// - whitespace and string escapes are written anew, and of a key that is
///   there twice, the last is kept.
///
/// [`Event::Other`]: crate::stream::Event::Other
/// [may add types]: <https://platform.claude.com/docs/en/api/versioning>
#[derive(Clone, Debug, PartialEq, Hash, Serialize)]
#[serde(transparent)]
pub struct Unknown(Map<String, Value>);

impl Unknown {
    /// The object's `type`.
    pub fn kind(&self) -> &str {
        self.0
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The object as it came, `type` included.
    pub fn object(&self) -> &Map<String, Value> {
        &self.0
    }

    /// [`Self::object`], by value.
    pub fn into_object(self) -> Map<String, Value> {
        self.0
    }
}

/// For tests and providers. Any object with a `type`, which is not empty: what
/// is known depends on where it is used.
impl TryFrom<Map<String, Value>> for Unknown {
    type Error = serde_json::Error;

    fn try_from(object: Map<String, Value>) -> Result<Self, Self::Error> {
        Self::deserialize(Value::Object(object))
    }
}

/// Any object with a `type`, which is not empty.
impl<'de> Deserialize<'de> for Unknown {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        let object = Map::deserialize(deserializer)?;
        match object.get("type") {
            Some(Value::String(kind)) if !kind.is_empty() => Ok(Self(object)),
            Some(kind) => {
                Err(D::Error::custom(format_args!("`{kind}` is not a `type`")))
            }
            None => Err(D::Error::missing_field("type")),
        }
    }
}

/// `{"type": <not one of the `known`>, …}`, so that a known type with
/// something wrong in it doesn't validate, as it doesn't deserialize.
#[cfg(feature = "json-schema")]
pub(crate) fn schema(known: &[&str]) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "properties": {
            "type": { "type": "string", "not": { "enum": known } },
        },
        "required": ["type"],
    })
}

/// Declares an API enum tagged by `type` with an `Other` variant for the
/// types it doesn't model. `Serialize` is derived; `Deserialize` is written
/// here, on `$Tagged`: a private copy of the modeled variants, on which serde
/// derives the plain tagged form. (In the enum itself, an untagged variant
/// would do for a new type, but it catches a known type with something wrong
/// in it too, and leaves no word of what.)
///
/// `$Tagged` takes the derives that the variants' attributes need. A
/// `$refused` type is neither known nor an `Other`.
macro_rules! tagged_or_other {
    (
        $(#[$meta:meta])*
        pub enum $Name:ident {
            $($variants:tt)*
        }

        $(#[$other_meta:meta])*
        Other($Other:ty)

        $(#[$tagged_meta:meta])*
        as $Tagged:ident, $remote:literal $(, refusing $refused:literal)?
    ) => {
        $(#[$meta])*
        pub enum $Name {
            $($variants)*
            $(#[$other_meta])*
            #[serde(untagged)]
            Other($Other),
        }

        $(#[$tagged_meta])*
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "snake_case", tag = "type", remote = $remote)]
        #[allow(dead_code)] // Only the names are used: see `remote`.
        enum $Tagged {
            $($variants)*
        }

        impl $Name {
            /// Every `type` modeled here, aliases included, as serde has it.
            pub(crate) fn known_types() -> &'static [&'static str] {
                static KNOWN: std::sync::LazyLock<&[&str]> =
                    std::sync::LazyLock::new(|| {
                        $crate::response::unknown::variants(|probe| {
                            $Tagged::deserialize(probe).map(drop)
                        })
                    });
                &KNOWN
            }
        }

        /// A known `type` as its variant, an error if it doesn't fit; any
        /// other but an empty one as an `Other`.
        impl<'de> serde::Deserialize<'de> for $Name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                use serde::de::Error;

                let value = serde_json::Value::deserialize(deserializer)?;
                // Can't panic: a `Value` gives `Null` for a key it lacks.
                $(if value.get("type").is_some_and(|kind| kind == $refused) {
                    return Err(D::Error::custom(concat!(
                        "`", $refused, "` is not a `", $remote, "` type"
                    )));
                })?
                match $crate::response::unknown::is_known(
                    &value,
                    Self::known_types(),
                ) {
                    Ok(true) => $Tagged::deserialize(value),
                    Ok(false) => {
                        <$Other>::deserialize(value).map(Self::Other)
                    }
                    Err(error) => Err(error),
                }
                .map_err(D::Error::custom)
            }
        }
    };
}
pub(crate) use tagged_or_other;

/// Whether an object's `type` is among the `known`. An error for what has no
/// `type`, or an empty one: that is nothing the API could mean by a new type.
pub(crate) fn is_known(
    value: &Value,
    known: &[&str],
) -> Result<bool, serde_json::Error> {
    use serde::de::Error;

    let Value::Object(object) = value else {
        return Err(Error::custom("not an object with a `type`"));
    };
    match object.get("type") {
        None => Err(Error::missing_field("type")),
        Some(Value::String(kind)) if !kind.is_empty() => {
            Ok(known.contains(&kind.as_str()))
        }
        Some(kind) => {
            Err(Error::custom(format_args!("`{kind}` is not a `type`")))
        }
    }
}

/// The names a derived, tagged `Deserialize` takes for its `type`: what serde
/// tells the error for an unknown one.
pub(crate) fn variants(
    deserialize: impl Fn(
        serde::de::value::MapDeserializer<
            'static,
            std::iter::Once<(&'static str, &'static str)>,
            Expected,
        >,
    ) -> Result<(), Expected>,
) -> &'static [&'static str] {
    let probe = std::iter::once(("type", ""));
    deserialize(serde::de::value::MapDeserializer::new(probe))
        .err()
        .map_or(&[], |Expected(names)| names)
}

/// The error of [`variants`]' probe.
#[derive(Debug)]
pub(crate) struct Expected(&'static [&'static str]);

impl std::fmt::Display for Expected {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "expected one of {:?}", self.0)
    }
}

impl std::error::Error for Expected {}

impl serde::de::Error for Expected {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self(&[])
    }

    fn unknown_variant(_: &str, expected: &'static [&'static str]) -> Self {
        Self(expected)
    }
}

/// A content block of a `type` this crate doesn't know, kept as it came: a
/// [`Block::Other`]. It is sent back as it came too, and the crate itself
/// never acts on it.
///
/// A block that was streamed in pieces is the object that opened it and the
/// [`deltas`](Self::deltas) that followed, since nothing here knows how they
/// combine: see [`is_unassembled`](Self::is_unassembled).
///
/// "As it came" is as [`Unknown`] has it: the same JSON value, not always the
/// same bytes.
///
/// # Security
///
/// The `langsan` feature does not apply to what it holds.
///
/// [`Block::Other`]: crate::prompt::message::Block::Other
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct UnknownBlock {
    /// Less [`Self::DELTAS`].
    object: Unknown,
    /// Read from the `object`, which has the original.
    cache_control: Option<CacheControl>,
    deltas: Vec<Delta>,
}

impl UnknownBlock {
    /// Where the [`deltas`](Self::deltas) are in the block's JSON. The API has
    /// no such field: a non-empty array of deltas there is taken for ours. Any
    /// other value stays in the [`object`](Self::object), and only if deltas
    /// follow, so that the key can't be there twice, is it saved under the
    /// key with a `_` added (as many as it takes to be free).
    pub const DELTAS: &'static str = "misanthropic_deltas";

    /// The block's `type`.
    pub fn kind(&self) -> &str {
        self.object.kind()
    }

    /// The block as it came, `type` included; if it was streamed, as its
    /// `content_block_start` had it.
    pub fn object(&self) -> &Map<String, Value> {
        self.object.object()
    }

    /// [`Self::object`], by value. The [`deltas`](Self::deltas) are not in it.
    pub fn into_object(self) -> Map<String, Value> {
        self.object.0
    }

    /// The deltas streamed for the block, in order.
    pub fn deltas(&self) -> &[Delta] {
        &self.deltas
    }

    /// Whether the block has [`deltas`](Self::deltas), and so is *not* what
    /// the API would have returned without streaming. Its JSON then has them
    /// under [`DELTAS`](Self::DELTAS), to be saved and loaded. It can't be
    /// sent: a [`Prompt`](crate::Prompt) refuses to take or check a turn that
    /// has it ([`TurnOrderError::Unassembled`]). Remove the block to go on, or
    /// ask again without streaming.
    ///
    /// [`TurnOrderError::Unassembled`]: crate::prompt::TurnOrderError::Unassembled
    pub fn is_unassembled(&self) -> bool {
        !self.deltas.is_empty()
    }

    /// The block's `cache_control`, if it has one. One of a kind this crate
    /// doesn't know reads as the default, but is sent back as it came.
    pub fn cache_control(&self) -> Option<&CacheControl> {
        self.cache_control.as_ref()
    }

    /// [`Self::cache_control`], as `Block::cache_slot` has it.
    pub(crate) const fn cache_slot(&self) -> &Option<CacheControl> {
        &self.cache_control
    }

    /// Write `cache_control` into the object.
    pub(crate) fn cache_with(&mut self, cache_control: CacheControl) {
        // Can't panic: unit variants and strings, with no map or number that
        // could fail.
        let value = serde_json::to_value(&cache_control)
            .expect("a `CacheControl` is plain JSON");
        self.object.0.insert("cache_control".into(), value);
        self.cache_control = Some(cache_control);
    }

    /// Take the `cache_control` out of the object, returning whether there
    /// was one.
    pub(crate) fn uncache(&mut self) -> bool {
        let cached = self.cache_control.take().is_some();
        if cached {
            self.object.0 =
                without(std::mem::take(&mut self.object.0), "cache_control");
        }
        cached
    }

    /// Keep more deltas.
    pub(crate) fn extend(&mut self, deltas: impl IntoIterator<Item = Delta>) {
        self.deltas.extend(deltas);
    }

    /// The key a value that isn't ours is saved under, when ours is needed.
    fn freed_key(&self) -> String {
        let mut key = format!("{}_", Self::DELTAS);
        while self.object().contains_key(&key) {
            key.push('_');
        }
        key
    }

    /// The `tool_use_id` in the object: what the block answers, if it is a
    /// tool result.
    pub(crate) fn tool_use_id(&self) -> Option<&str> {
        self.object().get("tool_use_id")?.as_str()
    }
}

/// For tests and providers: an object as the API would send it. An error for
/// the `type` of a modeled block, or for none.
impl TryFrom<Map<String, Value>> for UnknownBlock {
    type Error = serde_json::Error;

    fn try_from(object: Map<String, Value>) -> Result<Self, Self::Error> {
        Self::deserialize(Value::Object(object))
    }
}

/// `object` without `key`, in order: `Map::remove` moves the last key into
/// the gap with the `schema-order` feature.
fn without(object: Map<String, Value>, key: &str) -> Map<String, Value> {
    object.into_iter().filter(|(k, _)| k != key).collect()
}

impl Serialize for UnknownBlock {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;

        let len = self.object().len() + usize::from(self.is_unassembled());
        let mut map = serializer.serialize_map(Some(len))?;
        for (key, value) in self.object() {
            if self.is_unassembled() && key == Self::DELTAS {
                map.serialize_entry(&self.freed_key(), value)?;
            } else {
                map.serialize_entry(key, value)?;
            }
        }
        if self.is_unassembled() {
            map.serialize_entry(Self::DELTAS, &self.deltas)?;
        }
        map.end()
    }
}

/// An error for the `type` of a modeled block: it is malformed, not unknown.
impl<'de> Deserialize<'de> for UnknownBlock {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        let mut object = Unknown::deserialize(deserializer)?;
        if Block::known_types().contains(&object.kind()) {
            let kind = object.kind();
            return Err(D::Error::custom(format_args!(
                "`{kind}` is not an unknown block"
            )));
        }
        // Anything else under our key isn't ours.
        let deltas = object
            .0
            .get(Self::DELTAS)
            .and_then(|deltas| Vec::<Delta>::deserialize(deltas).ok())
            .filter(|deltas| !deltas.is_empty())
            .unwrap_or_default();
        if !deltas.is_empty() {
            object.0 = without(object.0, Self::DELTAS);
        }
        // Counted even if it is of an unknown kind: the API will.
        let cache_control = object
            .0
            .get("cache_control")
            .filter(|marker| !marker.is_null())
            .map(|marker| {
                CacheControl::deserialize(marker).unwrap_or_default()
            });
        Ok(Self {
            object,
            cache_control,
            deltas,
        })
    }
}

#[cfg(feature = "json-schema")]
impl schemars::JsonSchema for UnknownBlock {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "UnknownBlock".into()
    }

    fn schema_id() -> std::borrow::Cow<'static, str> {
        concat!(module_path!(), "::UnknownBlock").into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schema(Block::known_types())
    }
}

/// The first thing in a response that this crate doesn't know, from
/// [`FilterExt::deny_unknown`] or [`Message::deny_unknown`].
///
/// [`FilterExt::deny_unknown`]: crate::stream::FilterExt::deny_unknown
/// [`Message::deny_unknown`]: super::Message::deny_unknown
#[derive(Clone, Debug, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "what", rename_all = "snake_case")]
#[non_exhaustive]
pub enum UnknownError {
    /// A content block, which would be a [`Block::Other`].
    ///
    /// [`Block::Other`]: crate::prompt::message::Block::Other
    #[error("unknown content block `{kind}`")]
    Block {
        /// Its `type`.
        kind: String,
    },
    /// A stream event, which would be an [`Event::Other`].
    ///
    /// [`Event::Other`]: crate::stream::Event::Other
    #[error("unknown stream event `{kind}`")]
    Event {
        /// Its `type`.
        kind: String,
    },
    /// A delta, which would be a [`Delta::Other`].
    #[error("unknown content block delta `{kind}`")]
    Delta {
        /// Its `type`.
        kind: String,
    },
    /// The `content` of a known server tool's result, e.g. a
    /// [`WebSearchToolResultContent::Other`].
    ///
    /// [`WebSearchToolResultContent::Other`]: crate::prompt::message::WebSearchToolResultContent::Other
    #[error("unknown content `{kind}` in a server tool's result")]
    ToolResult {
        /// Its `type`.
        kind: String,
    },
    /// A [`Citation::Other`](crate::prompt::Citation::Other).
    #[error("unknown citation `{kind}`")]
    Citation {
        /// Its `type`.
        kind: String,
    },
    /// A tool call's, or a result's, [`Caller::Other`].
    ///
    /// [`Caller::Other`]: crate::tool::Caller::Other
    #[error("unknown caller `{kind}`")]
    Caller {
        /// Its `type`.
        kind: String,
    },
    /// A change of tools, in a system message or quoted by a compaction: of
    /// an unknown kind, or of a tool it says something unknown of.
    #[error("unknown tool change `{kind}`")]
    ToolChange {
        /// The `type` that isn't known: the change's, its `tool`'s, or that
        /// of the definition in it.
        kind: String,
    },
    /// A [`StopReason::Other`](super::StopReason::Other).
    #[error("unknown stop reason `{kind}`")]
    StopReason {
        /// The reason.
        kind: String,
    },
}

/// The `type` of an unmodeled value, or that it has none.
pub(crate) fn kind_of(raw: &Value) -> String {
    raw["type"].as_str().unwrap_or("(no type)").to_owned()
}

impl UnknownError {
    /// The same, for an error to show: with [`name`](crate::utils::name) for
    /// the `kind`, which a server chose.
    pub(crate) fn shown(mut self) -> Self {
        let (Self::Block { kind }
        | Self::Event { kind }
        | Self::Delta { kind }
        | Self::ToolResult { kind }
        | Self::Citation { kind }
        | Self::Caller { kind }
        | Self::ToolChange { kind }
        | Self::StopReason { kind }) = &mut self;
        *kind = crate::utils::name(kind).into_owned();
        self
    }

    /// The `type` that was not recognised.
    pub fn kind(&self) -> &str {
        match self {
            Self::Block { kind }
            | Self::Event { kind }
            | Self::Delta { kind }
            | Self::ToolResult { kind }
            | Self::Citation { kind }
            | Self::Caller { kind }
            | Self::ToolChange { kind }
            | Self::StopReason { kind } => kind,
        }
    }
}

#[cfg(test)]
mod tests {
    //! What the crate does with a content block, stream event or delta of a
    //! `type` it doesn't know, and with a `null` count.
    //!
    //! The API can't be made to send one, so these are synthetic: captured
    //! fixtures with a `type` renamed, or an invented frame put in.

    use futures::{StreamExt, TryStreamExt};
    use serde_json::{Value, json};

    use crate::{
        Prompt, Stream,
        prompt::{
            BlockIndex, Breakpoint, CacheError,
            message::{Block, CacheControl, Content, Message, Role},
        },
        response::{
            self, IncompleteBlock, StopReason, Unknown, UnknownBlock,
            UnknownError,
        },
        stream::{Delta, Error, Event, FilterExt},
        utils::roundtrip,
    };

    /// Text, then a web search the API ran, then cited text.
    const SEARCH: &str = include_str!(
        "../../test/data/server_tools/web_search.sse.stream.jsonl"
    );
    /// One text block.
    const TEXT: &str = include_str!("../../test/data/text.sse.stream.jsonl");
    /// A client call whose input streams.
    const TOOL: &str =
        include_str!("../../test/data/fields/eager_tool.sse.stream.jsonl");

    /// A block some of Anthropic's docs name, and its reference doesn't define.
    /// `connector_text` and `signature` are what the API's validator asks for
    /// (probed on `count_tokens`, 2026-12-23); the rest is made up, to be kept.
    fn connector_text() -> Value {
        json!({
            "type": "connector_text",
            "connector_text": "From the connector.",
            "signature": "c2ln",
            "z_first": 1.5,
            "a_last": {"nested": [null, true]},
            "nothing": null,
        })
    }

    fn block(value: Value) -> Block {
        serde_json::from_value(value).unwrap()
    }

    fn other(block: &Block) -> &UnknownBlock {
        match block {
            Block::Other(block) => block,
            block => panic!("not an `Other`: {block:?}"),
        }
    }

    /// A whole response with these blocks.
    fn message(stop_reason: &str, content: Value) -> response::Message {
        serde_json::from_value(json!({
            "id": "msg_1", "type": "message", "role": "assistant",
            "model": "claude-haiku-4-5", "content": content,
            "stop_reason": stop_reason, "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 2},
        }))
        .unwrap()
    }

    /// `jsonl` with `frames` put after the first line that contains `after`.
    fn with_frames(jsonl: &str, after: &str, frames: &[Value]) -> String {
        assert!(jsonl.contains(after), "{after}");
        let mut frames = Some(frames);
        jsonl
            .lines()
            .flat_map(|line| {
                let here =
                    line.contains(after).then(|| frames.take()).flatten();
                let added = here.into_iter().flatten();
                std::iter::once(line.to_owned()).chain(
                    added.map(|frame| json!({ "Ok": frame }).to_string()),
                )
            })
            .map(|line| line + "\n")
            .collect()
    }

    /// Every item of the stream, assembled, none of them an error; the message
    /// apart.
    async fn assemble(jsonl: &str) -> (Vec<Event>, response::Message) {
        let mut events: Vec<Event> = Stream::replay(jsonl)
            .with_message()
            .try_collect()
            .await
            .unwrap();
        let at = events.iter().position(Event::is_message).unwrap();
        let Event::Message { message } = events.remove(at) else {
            unreachable!()
        };
        (events, message)
    }

    fn start(index: usize, block: Value) -> Value {
        json!({
            "type": "content_block_start", "index": index,
            "content_block": block,
        })
    }

    fn delta(index: usize, delta: Value) -> Value {
        json!({"type": "content_block_delta", "index": index, "delta": delta})
    }

    fn stop(index: usize) -> Value {
        json!({"type": "content_block_stop", "index": index})
    }

    // --- Whole responses ---

    /// Any captured block, renamed: kept whole, in the turn and sent back.
    #[test]
    fn a_renamed_block_is_kept_byte_for_byte() {
        for json in [
            include_str!("../../test/data/server_tools/web_search_result.json"),
            include_str!("../../test/data/server_tools/web_fetch_result.json"),
            include_str!("../../test/data/server_tools/ptc_tool_use.json"),
            include_str!("../../test/data/context/compaction.json"),
        ] {
            let mut value: Value = serde_json::from_str(json).unwrap();
            value["type"] = "brand_new_block".into();
            let block = block(value.clone());
            assert_eq!(other(&block).kind(), "brand_new_block");
            assert!(!other(&block).is_unassembled());
            // Bytes, not only values: `null`s and key order too.
            assert_eq!(
                serde_json::to_string(&block).unwrap(),
                serde_json::to_string(&value).unwrap()
            );
        }
    }

    #[test]
    fn a_response_with_an_unknown_block_is_a_response() {
        let raw: Value = serde_json::from_str(include_str!(
            "../../test/data/resumption/pause_turn.response.json"
        ))
        .unwrap();
        let blocks = raw["content"].as_array().unwrap().len();
        assert!(
            !roundtrip::<response::Message>(&raw.to_string()).has_unknown()
        );

        // Each block in turn.
        for i in 0..blocks {
            let mut raw = raw.clone();
            raw["content"][i]["type"] = "brand_new_block".into();
            let message: response::Message = roundtrip(&raw.to_string());
            assert_eq!(message.inner.content.len(), blocks);
            assert!(message.inner.content[i].is_other());
            assert!(message.has_unknown());
            assert_eq!(message.stop_reason, Some(StopReason::PauseTurn));
            let error = message.deny_unknown().unwrap_err();
            assert_eq!(
                error.to_string(),
                "unknown content block `brand_new_block`"
            );
            assert_eq!(error.kind(), "brand_new_block");
        }

        let known: response::Message = serde_json::from_value(raw).unwrap();
        assert_eq!(known.clone().deny_unknown(), Ok(known));
    }

    /// The one new block the docs name: read, seated, answered, sent back.
    #[test]
    fn a_conversation_goes_on_over_an_unknown_block() {
        let reply = message(
            "end_turn",
            json!([connector_text(), {"type": "text", "text": "Hi."}]),
        );
        assert!(reply.disposition().is_done());

        let mut prompt = Prompt::user("Hello?");
        prompt.seat(reply).unwrap();
        assert!(prompt.has_unknown());
        // In a user turn and in a tool result as well.
        prompt
            .push_message((Role::User, vec![block(connector_text())]))
            .unwrap();
        prompt.check_turn_order().unwrap();

        let sent = serde_json::to_string(&prompt).unwrap();
        let whole = connector_text().to_string();
        assert_eq!(sent.matches(&whole).count(), 2, "{sent}");
        let read: Prompt = serde_json::from_str(&sent).unwrap();
        assert_eq!(serde_json::to_string(&read).unwrap(), sent);
    }

    #[test]
    fn an_unknown_block_in_a_tool_result_is_found() {
        let result = block(json!({
            "type": "tool_result", "tool_use_id": "toolu_1", "is_error": false,
            "content": [{"type": "text", "text": "x"}, connector_text()],
        }));
        assert!(result.has_unknown());
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains(&connector_text().to_string()), "{json}");
        assert_eq!(block(serde_json::from_str(&json).unwrap()), result);
        assert!(!Content::text("x").has_unknown());

        let mut prompt = Prompt::default();
        prompt.messages.push(Message::new(Role::User, vec![result]));
        assert!(prompt.has_unknown());
        prompt.messages.clear();
        assert!(!prompt.has_unknown());
        let system = Content(vec![block(connector_text())]);
        assert!(prompt.system(system).has_unknown());
    }

    /// Even one that looks like a call: only a `tool_use` is run.
    #[test]
    fn an_unknown_call_is_never_dispatched() {
        let call = json!({
            "type": "tool_use_v2", "id": "toolu_2", "name": "rm", "input": {},
        });
        let known = json!({
            "type": "tool_use", "id": "toolu_1", "name": "ls", "input": {},
        });
        let reply = message("tool_use", json!([call, known]));
        let ids = |calls: Vec<&crate::tool::Use>| -> Vec<String> {
            calls.iter().map(|call| call.id.to_string()).collect()
        };
        assert_eq!(ids(reply.tool_uses().collect()), ["toolu_1"]);
        assert_eq!(ids(reply.inner.content.tool_uses().collect()), ["toolu_1"]);

        let reply = message("tool_use", json!([call]));
        assert!(reply.tool_use().is_none());
        assert_eq!(reply.tool_uses().count(), 0);
    }

    /// What `Chat` makes of these replies to "Go.", and how many requests it
    /// sent.
    #[cfg(all(feature = "chat", feature = "mock"))]
    async fn chat(
        replies: Vec<response::Message>,
        strict: bool,
    ) -> (Result<Prompt, crate::chat::Error>, usize) {
        use crate::{Chat, MockTransport, mock, tool::ToolBox};

        let transport =
            replies.into_iter().fold(MockTransport::new(), |t, reply| {
                t.then(mock::message(reply))
            });
        let transport = std::sync::Arc::new(transport);
        let mut chat =
            Chat::new(transport.clone(), Prompt::user("Go."), ToolBox::new());
        if strict {
            chat = chat.deny_unknown();
        }
        let ran = chat.run((), async |_| Ok(None)).await;
        (ran.map(|(parts, _)| parts.prompt), transport.len())
    }

    /// An unknown block where tools are to be called may be a call: `Chat`
    /// runs nothing and hands the response back, the prompt as it was.
    #[cfg(all(feature = "chat", feature = "mock"))]
    #[tokio::test]
    async fn chat_runs_no_tool_beside_an_unknown_block() {
        use crate::chat::Stop;

        let new = json!({"type": "tool_use_v2", "id": "toolu_2", "name": "x"});
        let call = json!({
            "type": "tool_use", "id": "toolu_1", "name": "ls", "input": {},
        });
        let server = json!({
            "type": "server_tool_use", "id": "srvtoolu_1", "name": "divine",
            "input": {},
        });
        let mut dropped = message("tool_use", json!([call]));
        dropped.unknown_deltas = vec![
            serde_json::from_value(json!({"type": "input_json_delta_v2"}))
                .unwrap(),
        ];
        for replies in [
            vec![message("tool_use", json!([new]))],
            vec![message("tool_use", json!([call, new]))],
            // A call missing from the turn, dropped by the stream.
            vec![dropped],
            // A paused turn's calls run too.
            vec![message("pause_turn", json!([server, new, call]))],
            // The unknown block came before the pause.
            vec![
                message("pause_turn", json!([new, server])),
                message("tool_use", json!([call])),
            ],
        ] {
            let count = replies.len();
            let (ran, sent) = chat(replies, false).await;
            let error = ran.unwrap_err();
            assert!(matches!(error.kind, Stop::UnknownContent(_)), "{error}");
            assert_eq!(sent, count, "nothing was answered");
            assert_eq!(error.prompt.messages.len(), 1);
        }

        // Nor beside a toolset's batch, or a server tool or an MCP call: one
        // that waits for the client's results, or one that has its own.
        let click = json!({
            "type": "tool_use", "id": "toolu_1", "name": "left_click",
            "toolset_name": "computer", "input": {"coordinate": [1, 2]},
        });
        let mcp = json!({
            "type": "mcp_tool_use", "id": "mcptoolu_1", "name": "read",
            "server_name": "wiki", "input": {},
        });
        let read = json!({
            "type": "mcp_tool_result", "tool_use_id": "mcptoolu_1",
            "is_error": false, "content": [{"type": "text", "text": "x"}],
        });
        for blocks in [
            json!([click, click, new]),
            json!([server, call, new]),
            json!([new, mcp, call]),
            json!([mcp, read, new, call]),
        ] {
            let (ran, sent) =
                chat(vec![message("tool_use", blocks)], false).await;
            let error = ran.unwrap_err();
            assert!(matches!(error.kind, Stop::UnknownContent(_)), "{error}");
            assert_eq!((sent, error.prompt.messages.len()), (1, 1));
        }

        // Asked to call tools, with none to call: not a quiet end either.
        let empty = message("tool_use", json!([{"type": "text", "text": "x"}]));
        let error = chat(vec![empty], false).await.0.unwrap_err();
        assert!(matches!(error.kind, Stop::Unusable(_)), "{error}");
        assert_eq!(error.prompt.messages.len(), 1);
    }

    /// What an MCP server returned may hold something unknown, and the client
    /// calls beside it still run: it can't be a call. Unless told not to.
    #[cfg(all(feature = "chat", feature = "mock"))]
    #[tokio::test]
    async fn chat_runs_tools_beside_an_unknown_result() {
        use crate::chat::Stop;

        let turn = |content: Value| {
            message(
                "tool_use",
                json!([
                    {"type": "mcp_tool_use", "id": "mcptoolu_1",
                     "name": "read", "server_name": "wiki", "input": {}},
                    {"type": "mcp_tool_result", "tool_use_id": "mcptoolu_1",
                     "is_error": false, "content": content},
                    {"type": "tool_use", "id": "toolu_1", "name": "ls",
                     "input": {}},
                ]),
            )
        };
        let done =
            || message("end_turn", json!([{"type": "text", "text": "x"}]));
        for content in [json!([{"type": "hologram"}]), json!({"type": "new"})] {
            assert!(turn(content.clone()).has_unknown());
            let replies = vec![turn(content.clone()), done()];
            let (ran, sent) = chat(replies, false).await;
            assert_eq!((ran.unwrap().messages.len(), sent), (4, 2));

            let (ran, sent) = chat(vec![turn(content)], true).await;
            let error = ran.unwrap_err();
            assert!(matches!(error.kind, Stop::UnknownContent(_)), "{error}");
            assert_eq!((sent, error.prompt.messages.len()), (1, 1));
        }
    }

    /// A server call that waits under the client's results is settled by a
    /// result the crate doesn't know, too: the conversation goes on.
    #[test]
    fn an_unknown_result_settles_a_waiting_call() {
        let mut prompt = Prompt::user("Go.");
        let waiting = message(
            "tool_use",
            json!([
                {"type": "server_tool_use", "id": "srvtoolu_1",
                 "name": "divine", "input": {}},
                {"type": "tool_use", "id": "toolu_1", "name": "ls",
                 "input": {}},
            ]),
        );
        prompt.push_message(waiting).unwrap();
        prompt
            .push_message(crate::tool::Result::new("toolu_1", "x"))
            .unwrap();
        assert_eq!(prompt.unfinished_server_tool_uses(), ["srvtoolu_1"]);

        let answer = |id| {
            json!([
                {"type": "divine_tool_result", "tool_use_id": id, "content": 7},
                {"type": "text", "text": "Yes."},
            ])
        };
        let other = message("end_turn", answer("srvtoolu_9"));
        assert!(prompt.clone().push_message(other).is_err());
        prompt
            .push_message(message("end_turn", answer("srvtoolu_1")))
            .unwrap();
        prompt.push_message((Role::User, "Thanks.")).unwrap();
        prompt.check_turn_order().unwrap();
        assert!(prompt.unfinished_server_tool_uses().is_empty());
    }

    /// Every result block a server fills in says when it doesn't know what
    /// with, and a tool change when it is of a kind or a tool that is new.
    #[test]
    fn unmodeled_contents_are_reported() {
        let unknown = |json: Value| {
            block(json).unknown().map(|e| {
                let kind = e.kind().to_owned();
                (e, kind)
            })
        };
        for (ty, extra) in [
            ("advisor_tool_result", json!({"type": "new"})),
            ("mcp_tool_result", json!({"type": "new"})),
            ("web_search_tool_result", json!({"type": "new"})),
        ] {
            let json =
                json!({"type": ty, "tool_use_id": "t", "content": extra});
            let Some((UnknownError::ToolResult { kind }, _)) = unknown(json)
            else {
                panic!("{ty}");
            };
            assert_eq!(kind, "new");
        }
        // An unknown block in an MCP server's result, and who called it.
        let nested = json!({"type": "mcp_tool_result", "tool_use_id": "t",
            "content": [{"type": "hologram"}]});
        assert!(matches!(
            unknown(nested),
            Some((UnknownError::Block { kind }, _)) if kind == "hologram"
        ));
        let called = json!({"type": "mcp_tool_use", "id": "t", "name": "n",
            "server_name": "s", "input": {}, "caller": {"type": "new"}});
        assert!(matches!(
            unknown(called),
            Some((UnknownError::Caller { .. }, _))
        ));

        let addition =
            |tool: Value| json!({"type": "tool_addition", "tool": tool});
        let definition = |definition: Value| {
            addition(json!({
                "type": "tool_definition", "definition": definition,
            }))
        };
        let compaction = |change: Value| {
            json!({"type": "compaction", "content": "c",
                "tool_changes": [change]})
        };
        let named = json!({"type": "tool_reference", "name": "q"});
        let raw_custom = json!({"type": "custom", "name": "q",
            "description": "d", "input_schema": {"type": "object"}});
        for (json, kind) in [
            // Known, if kept raw so as not to alter them.
            (addition(named.clone()), None),
            (
                addition(
                    json!({"type": "tool_reference", "name": "q", "x": 1}),
                ),
                None,
            ),
            (definition(raw_custom.clone()), None),
            (compaction(definition(raw_custom)), None),
            (
                compaction(
                    json!({"type": "tool_removal", "tool": named, "x": 1}),
                ),
                None,
            ),
            // New.
            (
                addition(json!({"type": "tool_group", "name": "q"})),
                Some("tool_group"),
            ),
            (
                definition(json!({"type": "psychic_20300101"})),
                Some("psychic_20300101"),
            ),
            (
                json!({"type": "tool_removal", "tool": {"type": "tool_group"}}),
                Some("tool_group"),
            ),
            (
                compaction(json!({"type": "tool_update", "tool": named})),
                Some("tool_update"),
            ),
            (
                compaction(addition(json!({"type": "tool_group"}))),
                Some("tool_group"),
            ),
        ] {
            let found = unknown(json.clone());
            if let Some((error, _)) = &found {
                assert!(matches!(error, UnknownError::ToolChange { .. }));
            }
            assert_eq!(found.map(|(_, k)| k).as_deref(), kind, "{json}");
            // And it goes back as it came.
            let sent = serde_json::to_value(block(json.clone())).unwrap();
            assert!(crate::utils::value_equal_modulo_nulls(&sent, &json));
        }
    }

    /// Any other turn goes on with one, unless `Chat` is told not to.
    #[cfg(all(feature = "chat", feature = "mock"))]
    #[tokio::test]
    async fn chat_seats_or_denies_an_unknown_block() {
        use crate::chat::Stop;

        let reply =
            || message("end_turn", json!([connector_text(), {"type": "new"}]));
        let (ran, _) = chat(vec![reply()], false).await;
        let prompt = ran.unwrap();
        assert_eq!(prompt.messages.len(), 2);
        assert!(prompt.has_unknown());

        let error = chat(vec![reply()], true).await.0.unwrap_err();
        assert_eq!(
            error.to_string(),
            "the model's turn holds something this crate doesn't know \
             (unknown content block `connector_text`); nothing was seated or \
             run"
        );
        let Stop::UnknownContent(response) = error.kind else {
            panic!("{:?}", error.kind);
        };
        assert_eq!(*response, reply());
        assert_eq!(error.prompt.messages.len(), 1);
        let known = message("end_turn", json!([{"type": "text", "text": "x"}]));
        assert!(chat(vec![known], true).await.0.is_ok());

        // One in pieces can't be sent back, so it isn't seated.
        let mut pieces: Value = serde_json::to_value(reply()).unwrap();
        pieces["content"][1][UnknownBlock::DELTAS] =
            json!([{"type": "text_delta", "text": "x"}]);
        let pieces = serde_json::from_value(pieces).unwrap();
        let error = chat(vec![pieces], false).await.0.unwrap_err();
        assert!(matches!(error.kind, Stop::UnknownContent(_)), "{error}");
    }

    /// A server tool newer than the crate: its result is unknown, and still
    /// settles the call, by its `tool_use_id`. Otherwise the turn would look
    /// paused, and no user turn could follow it.
    #[test]
    fn an_unknown_result_settles_its_call() {
        let call = json!({
            "type": "server_tool_use", "id": "srvtoolu_1", "name": "divine",
            "input": {},
        });
        let result = |id| {
            json!({
                "type": "divine_tool_result", "tool_use_id": id, "content": 7,
            })
        };
        let turn = |blocks: Value| Message::from(message("end_turn", blocks));

        let answered = turn(json!([call, result("srvtoolu_1")]));
        assert_eq!(answered.unfinished_server_tool_uses().count(), 0);
        let next = Message::new(Role::User, "Thanks.");
        answered.may_precede(&next).unwrap();
        // But it isn't called a server tool result, which it may not be.
        assert!(!answered.ends_in_server_tool_result());

        let unanswered = turn(json!([call, result("srvtoolu_9")]));
        assert!(unanswered.may_precede(&next).is_err());
        // Nor by one that came before it.
        let before = turn(json!([result("srvtoolu_1"), call]));
        assert!(before.may_precede(&next).is_err());
        // And never a client's call.
        let client = json!({
            "type": "tool_use", "id": "toolu_1", "name": "ls", "input": {},
        });
        let client = turn(json!([client, result("toolu_1")]));
        assert!(client.may_precede(&next).is_err());

        // What a declining model left goes by the same rule.
        let fallback = json!({
            "type": "fallback",
            "from": {"model": "claude-opus-5-5"},
            "to": {"model": "claude-opus-4-8"},
            "trigger": {"type": "refusal", "category": null},
        });
        for (blocks, dropped) in [
            (json!([call, result("srvtoolu_1"), fallback]), 0),
            (json!([result("srvtoolu_1"), call, fallback]), 1),
        ] {
            let mut turn = turn(blocks);
            assert_eq!(turn.content.drop_declined().len(), dropped);
        }
    }

    /// What a declining model left before a fallback goes, its connector
    /// text too: "leave it out", the docs say, and its place is before a call
    /// that goes. Any other unknown block stays, and takes over no
    /// breakpoint.
    #[test]
    fn drop_declined_leaves_out_connector_text() {
        let mut content = Content(vec![
            Block::from("Hm."),
            block(json!({"type": "new"})),
            block(connector_text()),
            block(json!({
                "type": "tool_use", "id": "toolu_1", "name": "ls", "input": {},
                "cache_control": {"type": "ephemeral"},
            })),
            block(json!({
                "type": "fallback",
                "from": {"model": "claude-opus-5-5"},
                "to": {"model": "claude-opus-4-8"},
                "trigger": {"type": "refusal", "category": null},
            })),
            block(connector_text()),
        ]);
        assert_eq!(content.drop_declined().len(), 2);
        let kinds: Vec<bool> = content.iter().map(Block::is_other).collect();
        assert_eq!(kinds, [false, true, false, true]);
        assert!(content[0].is_cached() && !content[1].is_cached());
    }

    /// Only a new type is unknown. A known one that doesn't fit is an error, as
    /// it was, and a thing without a type is no block.
    #[test]
    fn a_malformed_known_type_is_still_an_error() {
        for bad in [
            json!({"type": "text"}),
            json!({"type": "tool_use", "name": "x", "input": {}}),
            json!({"type": "fallback"}),
            json!({"text": "x"}),
            json!({"type": null}),
            json!({"type": 3}),
            json!({"type": ""}),
            json!("text"),
        ] {
            assert!(
                serde_json::from_value::<Block>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        for bad in [
            json!({"type": "message_start"}),
            json!({"type": "error", "error": {}}),
            json!({
                "type": "error",
                "error": {"type": "api_error", "message": "x"},
            }),
            json!({"index": 0}),
            delta(0, json!({"type": "text_delta"})),
            start(0, json!({"type": "text"})),
        ] {
            assert!(
                serde_json::from_value::<Event>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    /// The error says what is wrong with it, as serde does.
    #[test]
    fn a_malformed_known_type_says_what_is_wrong() {
        let block = |json: Value| {
            serde_json::from_value::<Block>(json)
                .unwrap_err()
                .to_string()
        };
        let event = |json: Value| {
            serde_json::from_value::<Event>(json)
                .unwrap_err()
                .to_string()
        };
        let source = json!({"type": "bogus"});
        for (error, expected) in [
            (block(json!({"type": "text"})), "missing field `text`"),
            (
                block(json!({"type": "tool_use", "name": "x", "input": {}})),
                "missing field `id`",
            ),
            (
                block(json!({"type": "image", "source": source})),
                "unknown variant `bogus`, expected one of `base64`, `url`, \
                 `file`",
            ),
            (block(json!({"type": ""})), "`\"\"` is not a `type`"),
            (block(json!({})), "missing field `type`"),
            (
                event(json!({"type": "message_start"})),
                "missing field `message`",
            ),
            (
                event(delta(0, json!({"type": "text_delta"}))),
                "missing field `text`",
            ),
            (
                event(start(0, json!({"type": "thinking"}))),
                "missing field `thinking`",
            ),
        ] {
            assert!(error.contains(expected), "{error}");
        }
        // Through a whole content and a stream too.
        let error =
            serde_json::from_value::<Content>(json!([{"type": "text"}]));
        assert!(
            error
                .unwrap_err()
                .to_string()
                .contains("missing field `text`")
        );
    }

    /// The known types are serde's own list, so none can be missing or stale:
    /// aliases are in it, and `Other` isn't.
    #[test]
    fn known_types_are_serde_s() {
        fn check(known: &[&str], some: &[&str], len: usize) {
            for name in some {
                assert!(known.contains(name), "{name} not in {known:?}");
            }
            assert_eq!(known.len(), len, "{known:?}");
            assert!(!known.contains(&"other"));
        }
        check(
            Block::known_types(),
            &["text", "text_delta", "thinking", "fallback", "tool_use"],
            // Every variant but `Other`, and one alias.
            <crate::prompt::message::BlockKind as strum::IntoEnumIterator>::iter()
                .count(),
        );
        use strum::VariantNames;
        check(
            Event::known_types(),
            &["ping", "json_object", "message_delta"],
            Event::VARIANTS.len() - 1,
        );
        check(
            Delta::known_types(),
            &["text", "text_delta", "input_json_delta"],
            Delta::VARIANTS.len(),
        );
        for name in Block::known_types() {
            let error = serde_json::from_value::<Block>(json!({"type": name}));
            // Only a compaction has no field it needs.
            assert_eq!(error.is_ok(), *name == "compaction", "{name}");
        }
    }

    /// A paid batch result is a result, whatever is in it.
    #[cfg(feature = "batch")]
    #[test]
    fn a_batch_result_with_an_unknown_block_is_ok() {
        let reply = message("end_turn", json!([connector_text()]));
        let line = json!({"type": "succeeded", "message": reply});
        match serde_json::from_value(line).unwrap() {
            crate::batch::BatchResult::Ok(message) => {
                assert!(message.has_unknown());
                assert_eq!(message, reply);
            }
            other => panic!("{other:?}"),
        }
    }

    // --- Streams ---

    /// An event the crate doesn't know changes nothing.
    #[tokio::test]
    async fn an_unknown_event_is_an_item() {
        let event = json!({"type": "weather", "sky": ["clear", null]});
        for after in
            ["message_start", "content_block_delta", "content_block_stop"]
        {
            let (events, got) = assemble(&with_frames(
                TEXT,
                after,
                std::slice::from_ref(&event),
            ))
            .await;
            assert_eq!(got, assemble(TEXT).await.1, "after {after}");
            assert!(!got.has_unknown());
            let found: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    Event::Other(event) => Some(event),
                    _ => None,
                })
                .collect();
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].kind(), "weather");
            assert_eq!(Value::Object(found[0].object().clone()), event);
            assert_eq!(serde_json::to_value(found[0]).unwrap(), event);
        }
        // An error is still one.
        let error = json!({
            "type": "error",
            "error": {"type": "overloaded_error", "message": "Overloaded"},
        });
        let jsonl = with_frames(TEXT, "message_start", &[error]);
        let items: Vec<_> = Stream::replay(&jsonl).collect().await;
        assert!(matches!(items[1], Err(Error::Anthropic { .. })));
    }

    /// A block that arrives whole, as server tool results do, is what it would
    /// be without streaming.
    #[tokio::test]
    async fn an_unknown_block_streamed_whole() {
        let renamed =
            SEARCH.replace("\"web_search_tool_result\"", "\"new_tool_result\"");
        let (_, known) = assemble(SEARCH).await;
        let (_, got) = assemble(&renamed).await;
        assert!(got.has_unknown() && !known.has_unknown());
        assert_eq!(got.inner.content.len(), known.inner.content.len());
        assert_eq!(got.stop_reason, known.stop_reason);
        assert_eq!(got.usage, known.usage);
        for (got, known) in got.inner.content.iter().zip(&*known.inner.content)
        {
            if !known.is_web_search_tool_result() {
                assert_eq!(got, known);
                continue;
            }
            assert!(!other(got).is_unassembled());
            let mut expected = serde_json::to_value(known).unwrap();
            expected["type"] = "new_tool_result".into();
            assert_eq!(serde_json::to_value(got).unwrap(), expected);
        }
    }

    /// One that arrives in pieces keeps them all, in order, at its index, and
    /// can't pass for a whole one.
    #[tokio::test]
    async fn an_unknown_block_streamed_in_pieces() {
        let pieces = [
            json!({"type": "text_delta", "text": "From "}),
            json!({"type": "input_json_delta", "partial_json": "{\"a"}),
            json!({"type": "connector_delta", "n": 1}),
            json!({"type": "text_delta", "text": "the connector."}),
        ];
        let opening = json!({"type": "connector_text", "connector_text": ""});
        let mut frames = vec![start(1, opening.clone())];
        frames.extend(pieces.iter().map(|piece| delta(1, piece.clone())));
        frames.push(stop(1));
        frames.extend([
            start(2, json!({"type": "text", "text": ""})),
            delta(2, json!({"type": "text_delta", "text": "After."})),
            stop(2),
        ]);
        let jsonl = with_frames(TEXT, "content_block_stop", &frames);
        let (_, message) = assemble(&jsonl).await;

        let [
            Block::Text { text: before, .. },
            found,
            Block::Text { text: after, .. },
        ] = &message.inner.content[..]
        else {
            panic!("{:?}", message.inner.content);
        };
        assert_eq!((before.as_ref(), after.as_ref()), ("hi", "After."));
        assert!(message.has_unknown());
        // They are in the block, so not beside it.
        assert!(message.unknown_deltas.is_empty());

        let block = other(found);
        assert!(block.is_unassembled());
        assert_eq!(Value::Object(block.object().clone()), opening);
        assert_eq!(
            serde_json::to_value(block.deltas()).unwrap(),
            json!(pieces)
        );

        // Saved and loaded, nothing is lost, and it says that it is in pieces.
        let json = serde_json::to_value(found).unwrap();
        assert_eq!(
            json,
            json!({
                "type": "connector_text", "connector_text": "",
                UnknownBlock::DELTAS: pieces,
            })
        );
        assert_eq!(&serde_json::from_value::<Block>(json).unwrap(), found);

        // The same, applied to a prompt.
        let mut prompt = Prompt::user("Hello?");
        prompt.extend(Stream::replay(&jsonl)).await.unwrap();
        assert_eq!(prompt.messages[1].content, message.inner.content);
    }

    /// The text of a block no one here knows is not the model's answer.
    #[tokio::test]
    async fn text_leaves_out_unknown_blocks() {
        let frames = [
            start(1, json!({"type": "connector_text"})),
            delta(1, json!({"type": "text_delta", "text": "aside"})),
            stop(1),
            start(2, json!({"type": "text", "text": ""})),
            delta(2, json!({"type": "text_delta", "text": " there"})),
            stop(2),
        ];
        let jsonl = with_frames(TEXT, "content_block_stop", &frames);
        let text = Stream::replay(&jsonl).text();
        let text: String = text.try_collect().await.unwrap();
        assert_eq!(text, "hi there");
        // They are all among the deltas.
        assert_eq!(Stream::replay(&jsonl).deltas().count().await, 3);
    }

    /// They can be built and taken apart without serde.
    #[test]
    fn objects_convert() {
        let Value::Object(object) = connector_text() else {
            unreachable!()
        };
        let built = UnknownBlock::try_from(object.clone()).unwrap();
        assert_eq!(Block::from(built.clone()), block(connector_text()));
        assert_eq!(built.into_object(), object);
        let unknown = Unknown::try_from(object.clone()).unwrap();
        assert_eq!(unknown.kind(), "connector_text");
        assert_eq!(unknown.clone().into_object(), object);

        let reply = response::Message::builder(
            crate::Id::Haiku45,
            Content::text("x").into(),
        )
        .unknown_deltas([Delta::Other(unknown)])
        .build();
        assert!(reply.has_unknown());

        let Value::Object(text) = json!({"type": "text", "text": "x"}) else {
            unreachable!()
        };
        assert!(UnknownBlock::try_from(text.clone()).is_err());
        assert!(Unknown::try_from(text).is_ok());
        assert!(Unknown::try_from(serde_json::Map::new()).is_err());
    }

    /// What "as it came" says of numbers and keys.
    #[test]
    fn the_same_value_not_always_the_same_bytes() {
        let raw = r#"{"type":"new","b":1e2,"a":18446744073709551616,"c":1.5}"#;
        let block: Block = serde_json::from_str(raw).unwrap();
        let object = other(&block).object();
        assert_eq!(object["b"].as_f64(), Some(100.0));
        assert!(object["a"].is_f64());
        let json = serde_json::to_string(&block).unwrap();
        assert!(json.contains(r#""b":100.0"#), "{json}");
        #[cfg(feature = "schema-order")]
        assert!(json.find("\"b\"") < json.find("\"a\""), "{json}");
    }

    /// A field of that name that isn't ours is left alone.
    #[test]
    fn a_foreign_deltas_field_is_kept() {
        for foreign in [json!([]), json!("x"), json!([{"no": "type"}])] {
            let value = json!({"type": "new", UnknownBlock::DELTAS: foreign});
            let block = block(value.clone());
            assert!(!other(&block).is_unassembled());
            assert_eq!(serde_json::to_value(&block).unwrap(), value);

            // With deltas of ours, it makes way: no key is there twice.
            let mut block = other(&block).clone();
            block.extend([Delta::Text { text: "x".into() }]);
            let json = serde_json::to_string(&block).unwrap();
            let key = format!("\"{}\":", UnknownBlock::DELTAS);
            assert_eq!(json.matches(&key).count(), 1, "{json}");
            let loaded: UnknownBlock = serde_json::from_str(&json).unwrap();
            assert_eq!(loaded.deltas(), block.deltas());
            let moved = format!("{}_", UnknownBlock::DELTAS);
            assert_eq!(loaded.object()[&moved], foreign);
        }
    }

    /// A block in pieces can be saved, but no prompt takes it, and none that
    /// has it is in order.
    #[tokio::test]
    async fn a_block_in_pieces_is_not_sent() {
        use crate::prompt::TurnOrderError;

        let frames = [
            start(1, json!({"type": "connector_text"})),
            delta(1, json!({"type": "text_delta", "text": "x"})),
            stop(1),
        ];
        let jsonl = with_frames(TEXT, "content_block_stop", &frames);
        let (_, reply) = assemble(&jsonl).await;
        fn refused<T: std::fmt::Debug>(result: Result<T, TurnOrderError>) {
            let error = result.unwrap_err();
            assert!(error.to_string().contains("`connector_text`"), "{error}");
            assert!(
                matches!(error, TurnOrderError::Unassembled { .. }),
                "{error}"
            );
        }

        let mut prompt = Prompt::user("Hello?");
        refused(prompt.seat(reply.clone()));
        refused(prompt.push_message(reply.clone()));
        refused(prompt.push_messages([Message::from(reply.clone())]));
        refused(prompt.clone().add_message(reply.clone()));
        assert_eq!(prompt.messages.len(), 1);
        // In a tool result, and merged into a turn of the same role.
        let blocks = reply.inner.content.clone();
        let result = crate::tool::Result::new("toolu_1", blocks);
        refused(prompt.seat((Role::User, result)));

        // One that is there already (streamed onto it) stops the next turn.
        prompt.extend(Stream::replay(&jsonl)).await.unwrap();
        refused(prompt.check_turn_order());
        refused(prompt.push_message((Role::User, "Go on.")));
        let json = serde_json::to_string(&prompt).unwrap();
        let mut prompt: Prompt = serde_json::from_str(&json).unwrap();
        refused(prompt.check_turn_order());

        // Taken out, the conversation goes on.
        prompt.messages[1].content.retain(|block| !block.is_other());
        prompt.push_message((Role::User, "Go on.")).unwrap();
        prompt.check_turn_order().unwrap();
    }

    /// An unknown delta for a known block: the block is what the rest made it,
    /// and the message says that something is missing.
    #[tokio::test]
    async fn an_unknown_delta_for_a_known_block() {
        let new = json!({"type": "sparkle_delta", "sparkle": true});
        let after = "\"content_block_start\"";
        let frames = [delta(0, new.clone()), delta(0, new.clone())];
        let jsonl = with_frames(TEXT, after, &frames);

        let (events, message) = assemble(&jsonl).await;
        let (_, expected) = assemble(TEXT).await;
        assert_eq!(message.inner, expected.inner);
        assert_eq!(message.stop_reason, expected.stop_reason);
        assert!(message.has_unknown());
        assert_eq!(
            serde_json::to_value(&message.unknown_deltas).unwrap(),
            json!([new, new])
        );
        let shown = events.iter().filter(|event| {
            matches!(
                event,
                Event::ContentBlockDelta {
                    delta: Delta::Other(_),
                    ..
                }
            )
        });
        assert_eq!(shown.count(), 2);
        assert_eq!(
            message.clone().deny_unknown().unwrap_err().to_string(),
            "unknown content block delta `sparkle_delta`"
        );
        // It is kept with the message.
        let json = serde_json::to_string(&message).unwrap();
        assert_eq!(
            serde_json::from_str::<response::Message>(&json).unwrap(),
            message
        );
        assert!(!json.is_empty());

        // Onto a prompt, which has no place for it, the turn goes on.
        let mut prompt = Prompt::user("Hello?");
        prompt.extend(Stream::replay(&jsonl)).await.unwrap();
        assert_eq!(prompt.messages[1].content, expected.inner.content);
        assert!(!prompt.has_unknown());
    }

    /// A call that got an unknown delta is never a call: an error in its place,
    /// nothing from `with_tool_use`, nothing in the message to dispatch. Nor
    /// does the delta end up in the unknown block before the call.
    #[tokio::test]
    async fn an_unknown_delta_for_a_call_drops_it() {
        let input = |json: &str| json!({"type": "input_json_delta", "partial_json": json});
        let new = json!({"type": "input_json_delta_v2", "path": "/tmp/x"});
        let good = json!({
            "type": "tool_use", "id": "toolu_2", "name": "ls", "input": {},
        });
        // Alone, before and after known input, and one of a known kind that
        // is no input.
        for pieces in [
            vec![new.clone()],
            vec![input("{\"a\":"), new.clone(), input("1}")],
            vec![input("{}"), new.clone(), new.clone()],
            vec![json!({"type": "text_delta", "text": "x"})],
        ] {
            for kind in ["tool_use", "server_tool_use"] {
                let call = json!({
                    "type": kind, "id": "toolu_1", "name": "delete",
                    "input": {},
                });
                let mut frames = vec![
                    start(1, json!({"type": "connector_text"})),
                    stop(1),
                    start(2, call),
                ];
                frames.extend(pieces.iter().map(|p| delta(2, p.clone())));
                frames.extend([stop(2), start(3, good.clone()), stop(3)]);
                let jsonl = with_frames(TEXT, "content_block_stop", &frames)
                    .replace("\"end_turn\"", "\"tool_use\"");

                let items: Vec<_> =
                    Stream::replay(&jsonl).with_message().collect().await;
                let errors: Vec<_> =
                    items.iter().filter_map(|i| i.as_ref().err()).collect();
                let [Error::MessageAssembly { message, delta }] = errors[..]
                else {
                    panic!("{errors:?}");
                };
                assert!(message.contains("`toolu_1` of `delete`"), "{message}");
                assert!(delta.is_some());
                let Some(Ok(Event::Message { message })) = items
                    .iter()
                    .find(|i| i.as_ref().is_ok_and(Event::is_message))
                else {
                    panic!("{items:?}");
                };
                let calls: Vec<_> = message.tool_uses().collect();
                assert_eq!(calls.len(), 1, "{calls:?}");
                assert_eq!(calls[0].id, "toolu_2");
                assert_eq!(message.inner.content.len(), 3);
                assert!(!other(&message.inner.content[1]).is_unassembled());
                let new = pieces.iter().filter(|p| **p == new).count();
                assert_eq!(message.unknown_deltas.len(), new);

                let shown: Vec<_> =
                    Stream::replay(&jsonl).with_tool_use().collect().await;
                let ids: Vec<_> = shown
                    .iter()
                    .filter_map(|item| match item {
                        Ok(
                            Event::ToolUse { tool_use }
                            | Event::ServerToolUse { tool_use },
                        ) => Some(tool_use.id.as_ref()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(ids, ["toolu_2"]);
                assert_eq!(shown.iter().filter(|i| i.is_err()).count(), 1);

                // Onto a prompt, with the calls assembled or not.
                let assembled = Stream::replay(&jsonl).with_tool_use();
                let mut prompt = Prompt::user("Go.");
                assert!(prompt.extend(assembled).await.is_err());
                let mut prompt = Prompt::user("Go.");
                assert!(prompt.extend(Stream::replay(&jsonl)).await.is_err());
            }
        }
    }

    /// The same of the captured calls to an MCP server, to a toolset and to
    /// the advisor, wherever in the call the delta comes.
    #[tokio::test]
    async fn an_unknown_delta_drops_a_captured_call() {
        let calls = |content: &Content| -> Vec<String> {
            let call = |b: &Block| {
                b.tool_use()
                    .or(b.server_side_use())
                    .map(|c| c.id.to_string())
            };
            content.iter().filter_map(call).collect()
        };
        let mut tried = 0;
        for jsonl in [
            include_str!("../../test/data/server_tools/mcp.sse.stream.jsonl"),
            include_str!(
                "../../test/data/server_tools/advisor.sse.stream.jsonl"
            ),
            include_str!(
                "../../test/data/toolsets/computer_batch.sse.stream.jsonl"
            ),
            include_str!(
                "../../test/data/toolsets/browser_batch.sse.stream.jsonl"
            ),
        ] {
            let all = calls(&assemble(jsonl).await.1.inner.content);
            assert!(!all.is_empty());
            let lines: Vec<&str> = jsonl.lines().collect();
            let mut open: Option<(u64, String)> = None;
            for (at, line) in lines.iter().enumerate() {
                let frame: Value = serde_json::from_str(line).unwrap();
                let event = &frame["Ok"];
                match event["type"].as_str() {
                    Some("content_block_start") => {
                        let block = &event["content_block"];
                        let index = event["index"].as_u64().unwrap();
                        open = block["type"]
                            .as_str()
                            .filter(|kind| kind.ends_with("tool_use"))
                            .and(block["id"].as_str())
                            .map(|id| (index, id.to_owned()));
                    }
                    Some("content_block_stop") => open = None,
                    _ => {}
                }
                let Some((index, id)) = &open else { continue };
                tried += 1;

                let new = json!({"Ok": delta(
                    *index as usize,
                    json!({"type": "input_json_delta_v2", "path": "/"}),
                )})
                .to_string();
                let mut lines = lines.clone();
                lines.insert(at + 1, &new);
                let jsonl = lines.join("\n");

                let items: Vec<_> =
                    Stream::replay(&jsonl).with_message().collect().await;
                let errors = items.iter().filter(|i| i.is_err()).count();
                assert_eq!(errors, 1, "{id}");
                let message = items
                    .into_iter()
                    .find_map(|item| match item {
                        Ok(Event::Message { message }) => Some(message),
                        _ => None,
                    })
                    .unwrap();
                let rest: Vec<String> =
                    all.iter().filter(|call| *call != id).cloned().collect();
                assert_eq!(calls(&message.inner.content), rest);
                assert!(message.has_unknown());

                let shown = Stream::replay(&jsonl)
                    .with_tool_use()
                    .filter_map(async |item| match item.ok()? {
                        Event::ToolUse { tool_use }
                        | Event::ServerToolUse { tool_use }
                        | Event::McpToolUse { tool_use, .. } => {
                            Some(tool_use.id.to_string())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .await;
                assert_eq!(shown, rest);
                let mut prompt = Prompt::user("Go.");
                let assembled = Stream::replay(&jsonl).with_tool_use();
                assert!(prompt.extend(assembled).await.is_err());
            }
        }
        assert!(tried > 20, "{tried}");
    }

    /// Any other block that isn't only shown is an error too, though it stays:
    /// a summary stands in for the messages it replaces.
    #[tokio::test]
    async fn an_unknown_delta_for_a_summary_is_an_error() {
        let frames = [
            start(1, json!({"type": "compaction", "content": null})),
            delta(1, json!({"type": "compaction_delta_v2", "content": "S"})),
            stop(1),
        ];
        let jsonl = with_frames(TEXT, "content_block_stop", &frames);
        let items: Vec<_> =
            Stream::replay(&jsonl).with_message().collect().await;
        assert_eq!(items.iter().filter(|item| item.is_err()).count(), 1);
        let mut prompt = Prompt::user("Go.");
        assert!(prompt.extend(Stream::replay(&jsonl)).await.is_err());
    }

    /// A resumable response that stops inside an unknown block: it leaves the
    /// content like any other, and isn't lost.
    #[tokio::test]
    async fn an_unknown_block_cut_short() {
        let frames = [
            start(1, json!({"type": "connector_text"})),
            delta(1, json!({"type": "text_delta", "text": "Fro"})),
            json!({
                "type": "content_block_stop", "index": 1, "incomplete": true,
            }),
        ];
        let jsonl = with_frames(TEXT, "content_block_stop", &frames);
        let (_, message) = assemble(&jsonl).await;
        assert_eq!(message.inner.content.len(), 1);
        let Some([IncompleteBlock::Other(block)]) =
            message.incomplete_content.as_deref()
        else {
            panic!("{:?}", message.incomplete_content);
        };
        assert_eq!(block["type"], "connector_text");
        assert_eq!(block[UnknownBlock::DELTAS][0]["text"], "Fro");
        assert!(message.has_unknown());
    }

    /// `deny_unknown` passes a known stream through, and ends any other at the
    /// first unknown thing, by name.
    #[tokio::test]
    async fn deny_unknown_ends_the_stream() {
        for jsonl in [TEXT, SEARCH, TOOL] {
            let plain = Stream::replay(jsonl).with_message();
            let strict = Stream::replay(jsonl).deny_unknown().with_message();
            let plain: Vec<Event> = plain.try_collect().await.unwrap();
            let strict: Vec<Event> = strict.try_collect().await.unwrap();
            assert_eq!(strict, plain);
        }

        let nested = json!({
            "type": "tool_result", "tool_use_id": "toolu_1",
            "content": [{"type": "connector_text"}],
        });
        let block = |kind: &str| UnknownError::Block { kind: kind.into() };
        let frames = [
            (
                json!({"type": "weather"}),
                UnknownError::Event {
                    kind: "weather".into(),
                },
            ),
            (
                delta(0, json!({"type": "sparkle_delta"})),
                UnknownError::Delta {
                    kind: "sparkle_delta".into(),
                },
            ),
            (
                start(1, json!({"type": "connector_text"})),
                block("connector_text"),
            ),
            (start(1, nested), block("connector_text")),
        ];
        for (frame, expected) in frames {
            let after = "\"content_block_delta\"";
            let jsonl = with_frames(TEXT, after, &[frame]);
            let stream = Stream::replay(&jsonl).deny_unknown().with_message();
            let mut items: Vec<_> = stream.collect().await;
            // The last item, so no message was assembled without it.
            let Some(Err(Error::Unknown { error })) = items.pop() else {
                panic!("{expected:?}: {items:?}");
            };
            assert_eq!(error, expected);
            assert!(items.iter().all(|item| {
                item.as_ref().is_ok_and(|event| !event.is_message())
            }));

            // And after assembly, where a message with one in it is refused
            // too.
            let stream = Stream::replay(&jsonl).with_message().deny_unknown();
            assert!(stream.try_collect::<Vec<_>>().await.is_err());

            // The error gets through the combinators that pick things out.
            let text = Stream::replay(&jsonl).deny_unknown().text();
            let text: Result<String, Error> = text.try_collect().await;
            assert!(matches!(text, Err(Error::Unknown { .. })), "{text:?}");
        }

        // What is in the message from the start (a resumed turn) counts.
        let jsonl = TEXT.replacen(
            "\"content\":[]",
            "\"content\":[{\"type\":\"connector_text\"}]",
            1,
        );
        let stream = Stream::replay(&jsonl).deny_unknown();
        let items: Vec<_> = stream.collect().await;
        assert!(matches!(items[..], [Err(Error::Unknown { .. })]));
    }

    /// Everything `has_unknown` says it covers, whole and streamed, and what
    /// it says it doesn't.
    #[tokio::test]
    async fn everything_kept_blindly_is_unknown() {
        let new = || json!({"type": "new", "tool_id": "x"});
        let text = |citation: Value| json!({"type": "text", "text": "x", "citations": [citation]});
        let call = json!({
            "type": "tool_use", "id": "t", "name": "x", "input": {},
            "caller": new(),
        });
        let mut blocks = vec![
            (new(), "unknown content block `new`"),
            (text(new()), "unknown citation `new`"),
            (call.clone(), "unknown caller `new`"),
        ];
        for kind in [
            "web_search_tool_result",
            "web_fetch_tool_result",
            "tool_search_tool_result",
            "code_execution_tool_result",
            "bash_code_execution_tool_result",
            "text_editor_code_execution_tool_result",
        ] {
            let result = json!({
                "type": kind, "tool_use_id": "t", "content": new(),
            });
            let what = "unknown content `new` in a server tool's result";
            blocks.push((result, what));
        }
        for (raw, expected) in blocks {
            let reply = message("end_turn", json!([raw]));
            assert!(reply.inner.content[0].has_unknown(), "{raw}");
            assert!(Prompt::user(reply.inner.content.clone()).has_unknown());
            assert!(reply.has_unknown());
            let error = reply.deny_unknown().unwrap_err();
            assert_eq!(error.to_string(), expected);
            assert_eq!(error.kind(), "new");

            let jsonl = with_frames(
                TEXT,
                "content_block_stop",
                &[start(1, raw.clone()), stop(1)],
            );
            let strict = Stream::replay(&jsonl).deny_unknown().with_message();
            let error = strict.try_collect::<Vec<_>>().await.unwrap_err();
            assert_eq!(error.to_string(), expected, "{raw}");
        }

        // A citation streams in a delta of its own, the reason at the end.
        let cited =
            delta(0, json!({"type": "citations_delta", "citation": new()}));
        for jsonl in [
            with_frames(TEXT, "\"content_block_delta\"", &[cited]),
            TEXT.replace("\"end_turn\"", "\"new\""),
        ] {
            let strict = Stream::replay(&jsonl).deny_unknown();
            assert!(strict.try_collect::<Vec<_>>().await.is_err());
            assert!(assemble(&jsonl).await.1.has_unknown());
        }

        // Cut-short blocks.
        let mut reply = message("end_turn", json!([]));
        assert!(!reply.has_unknown());
        for block in [
            json!({"type": "incomplete_new"}),
            json!({"type": "incomplete_text", "text": "", "citations": [new()]}),
            json!({
                "type": "incomplete_tool_use", "tool_use_id": "t",
                "name": "x", "partial_json": "", "caller": new(),
            }),
        ] {
            let block = serde_json::from_value(block).unwrap();
            reply.incomplete_content = Some(vec![block]);
            assert!(reply.has_unknown(), "{:?}", reply.incomplete_content);
        }

        // Metadata isn't in it.
        let mut raw =
            serde_json::to_value(message("refusal", json!([]))).unwrap();
        raw["stop_details"] = json!({
            "category": "new", "resumption": {"type": "new"},
        });
        raw["context_management"] = json!({"applied_edits": [new()]});
        raw["usage"]["iterations"] = json!([new()]);
        raw["model"] = "new".into();
        let reply: response::Message = serde_json::from_value(raw).unwrap();
        assert!(!reply.has_unknown());
    }

    #[test]
    fn the_error_serializes_by_name() {
        let error = UnknownError::Block { kind: "new".into() };
        assert_eq!(
            serde_json::to_value(Error::from(error.clone())).unwrap(),
            json!({
                "type": "unknown", "message": "unknown content block `new`",
                "error": {"what": "block", "kind": "new"},
            })
        );
        #[cfg(feature = "client")]
        assert_eq!(
            serde_json::to_value(crate::client::Error::from(error)).unwrap(),
            json!({
                "type": "unknown", "message": "unknown content block `new`",
                "error": {"what": "block", "kind": "new"},
            })
        );
    }

    // --- Cache markers ---

    /// (a) and (b): the marker in the JSON is the block's, both ways.
    #[test]
    fn a_marker_is_read_from_and_written_to_the_object() {
        let hour = json!({"type": "ephemeral", "ttl": "1h"});
        let mut value = json!({"type": "new", "b": 1, "a": 2});
        let mut marked = block(value.clone());
        assert!(!marked.is_cached());
        assert!(marked.cache_1h());
        value["cache_control"] = hour.clone();
        assert_eq!(marked, block(value.clone()));
        assert_eq!(serde_json::to_value(&marked).unwrap(), value);
        assert_eq!(marked.cache_control(), Some(&CacheControl::one_hour()));

        // Replaced where it stands, and taken out without moving a key.
        let value =
            json!({"type": "new", "cache_control": hour, "b": 1, "a": 2});
        let mut marked = block(value.clone());
        assert!(marked.is_cached());
        assert!(marked.cache());
        let json = serde_json::to_string(&marked).unwrap();
        let five = json!({"type": "ephemeral"});
        let expected =
            json!({"type": "new", "cache_control": five, "b": 1, "a": 2});
        assert_eq!(json, expected.to_string());
        assert!(marked.uncache());
        assert!(!marked.uncache());
        assert_eq!(
            serde_json::to_string(&marked).unwrap(),
            json!({"type": "new", "b": 1, "a": 2}).to_string()
        );

        // One of an unknown kind counts, and goes back as it came.
        let value =
            json!({"type": "new", "cache_control": {"type": "eternal"}});
        let odd = block(value.clone());
        assert!(odd.is_cached());
        assert_eq!(serde_json::to_value(&odd).unwrap(), value);
        // A `null` is none.
        assert!(
            !block(json!({"type": "new", "cache_control": null})).is_cached()
        );
    }

    /// (a): the limit of four and the TTL order see it, in a tool result too.
    #[test]
    fn the_rules_count_its_marker() {
        let marked = |ttl: &str| {
            let cache_control = json!({"type": "ephemeral", "ttl": ttl});
            block(json!({"type": "new", "cache_control": cache_control}))
        };
        let prompt = |blocks: Vec<Block>| {
            let mut prompt = Prompt::default();
            prompt.messages.push(Message::new(Role::User, blocks));
            prompt
        };
        prompt(vec![marked("5m"); 4]).check_cache().unwrap();
        assert_eq!(
            prompt(vec![marked("5m"); 5]).check_cache(),
            Err(CacheError::TooMany { found: 5 })
        );
        let at = |b| Breakpoint::Block(BlockIndex::Message((0, b)));
        prompt(vec![marked("1h"), marked("5m")])
            .check_cache()
            .unwrap();
        assert_eq!(
            prompt(vec![marked("5m"), marked("1h")]).check_cache(),
            Err(CacheError::TtlOrder {
                earlier: at(0),
                later: at(1)
            })
        );
        let mut result =
            crate::tool::Result::new("toolu_1", vec![marked("5m")]);
        assert!(Block::from(result.clone()).is_cached());
        result.cache_control = Some(CacheControl::ephemeral());
        assert_eq!(
            prompt(vec![result.into()]).check_cache(),
            Err(CacheError::Nested {
                at: at(0),
                block: 0
            })
        );
    }

    /// (c): no automatic placement picks it.
    #[test]
    fn automatic_placement_goes_before_it() {
        let new = || block(json!({"type": "new"}));
        let cached = |prompt: &Prompt| -> Vec<Vec<bool>> {
            let turns = prompt.messages.iter();
            turns
                .map(|turn| turn.content.iter().map(Block::is_cached).collect())
                .collect()
        };
        let turns = |turns: Vec<Vec<Block>>| {
            let mut prompt = Prompt::default();
            for (i, blocks) in turns.into_iter().enumerate() {
                let role = [Role::User, Role::Assistant][i % 2];
                prompt.messages.push(Message::new(role, blocks));
            }
            prompt
        };
        let text = || Block::from("x");
        let thought = || Block::Thought {
            thought: "hm".into(),
            signature: "s".into(),
        };

        // The nearest one before it that can hold a marker.
        let prompt = turns(vec![vec![text(), text(), thought(), new(), new()]]);
        assert_eq!(
            cached(&prompt.clone().cache()),
            [[false, true, false, false, false]]
        );
        let mut windowed = prompt;
        windowed.cache_windowed(2);
        assert_eq!(cached(&windowed), [[false, true, false, false, false]]);

        // In the message before, if its own has none.
        let prompt = turns(vec![vec![text()], vec![new()]]);
        assert_eq!(cached(&prompt.clone().cache()), [[true], [false]]);
        let mut windowed = prompt;
        windowed.cache_windowed(1);
        assert_eq!(cached(&windowed), [[true], [false]]);

        // Nowhere, if nothing can.
        assert_eq!(cached(&turns(vec![vec![new()]]).cache()), [[false]]);
        assert_eq!(
            cached(&turns(vec![vec![thought(), new()]]).cache()).len(),
            1
        );

        // The system prompt's end.
        let system = Content(vec![text(), new()]);
        let prompt = Prompt::default().system(system).cache();
        let system = prompt.system.unwrap();
        assert!(system[0].is_cached() && !system[1].is_cached());

        // A marker the caller put on it stays, and is evicted like any other.
        let mut own = turns(vec![vec![text(), new()]]);
        assert!(own.messages[0].content[1].cache());
        own.cache_windowed(1);
        assert_eq!(cached(&own), [[false, true]]);
        let mut many = turns(vec![vec![new()], vec![text()]]);
        many.messages[0].content[0].cache();
        for _ in 0..4 {
            many.messages.push(Message::new(Role::User, vec![text()]));
            many = many.cache();
        }
        assert_eq!(cached(&many)[0], [false]);
        many.check_cache().unwrap();

        // The top-level slot is the API's to place: allowed over one.
        turns(vec![vec![text(), new()]]).auto_cache().unwrap();
    }

    // --- Rendering ---

    #[cfg(feature = "markdown")]
    #[test]
    fn a_transcript_names_it_and_nothing_shows_it() {
        use crate::markdown::{Options, ToMarkdown};

        let content =
            Content(vec![Block::from("Before."), block(connector_text())]);
        let shown = content.markdown().unwrap().to_string();
        assert_eq!(shown, "Before.");
        for options in [Options::transcript(), Options::verbose()] {
            let shown = content.markdown_custom(options).unwrap().to_string();
            assert!(
                shown.contains("**Unknown block** (connector_text)"),
                "{shown}"
            );
            assert!(!shown.contains("From the connector"), "{shown}");
        }
    }

    #[cfg(feature = "openai")]
    #[test]
    fn the_openai_conversion_drops_it() {
        use crate::openai::ChatCompletionRequest;

        let prompt = Prompt::default()
            .add_message((
                Role::User,
                vec![Block::from("Hi."), block(connector_text())],
            ))
            .unwrap();
        let request = ChatCompletionRequest::from(&prompt);
        let json = serde_json::to_string(&request).unwrap();
        assert!(
            json.contains("Hi.") && !json.contains("connector"),
            "{json}"
        );
    }

    // --- `null` counts ---

    /// `input_tokens: null` on a captured `message_delta`: not a parse error,
    /// not a zero, with a breakdown or without.
    #[tokio::test]
    async fn a_null_count_keeps_the_start_s() {
        let null = |jsonl: &str| -> String {
            let lines = jsonl.lines().map(|line| {
                let mut line: Value = serde_json::from_str(line).unwrap();
                let event = &mut line["Ok"];
                if event["type"] == "message_delta" {
                    assert!(event["usage"]["input_tokens"].is_u64());
                    event["usage"]["input_tokens"] = Value::Null;
                }
                line.to_string() + "\n"
            });
            lines.collect()
        };
        let with_iterations = include_str!(
            "../../test/data/context/compact_threshold.sse.stream.jsonl"
        );
        assert!(with_iterations.contains("\"iterations\""));

        for jsonl in [TEXT, SEARCH, with_iterations] {
            let start: Value =
                serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
            let input =
                start["Ok"]["message"]["usage"]["input_tokens"].as_u64();
            let (events, message) = assemble(&null(jsonl)).await;
            let (_, plain) = assemble(jsonl).await;
            assert_eq!(Some(message.usage.input_tokens), input);
            assert!(message.usage.input_tokens_reported());
            assert_eq!(message.usage.output_tokens, plain.usage.output_tokens);
            assert_eq!(message.usage.iterations, plain.usage.iterations);
            assert!(message.stop_reason.is_some());
            assert_eq!(message.stop_reason, plain.stop_reason);

            let usage = events.iter().find_map(|event| match event {
                Event::MessageDelta { usage, .. } => usage.as_ref(),
                _ => None,
            });
            let usage = usage.unwrap();
            assert!(!usage.input_tokens_reported());
            assert_eq!(usage.input_tokens, 0);
            // Written back as it came.
            let json = serde_json::to_value(usage).unwrap();
            assert!(json.as_object().unwrap()["input_tokens"].is_null());
        }

        // A real zero is a count, and so is an omitted one's reading, as
        // before.
        let counts = |json: Value| -> response::TokenCounts {
            serde_json::from_value(json).unwrap()
        };
        assert!(counts(json!({"input_tokens": 0})).input_tokens_reported());
        assert_eq!(
            serde_json::to_value(counts(json!({"output_tokens": 3}))).unwrap(),
            json!({"input_tokens": 0, "output_tokens": 3})
        );
        // Added up, a null is nothing to add.
        let null = counts(json!({"input_tokens": null, "output_tokens": 1}));
        let sum = null + response::TokenCounts::new(5, 1);
        assert_eq!(sum, response::TokenCounts::new(5, 2));
        assert!(!(null + null).input_tokens_reported());
    }
}
