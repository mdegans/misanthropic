//! The elements `with_json` finds are those of the JSON, however its text is
//! cut; and a tool call that is clipped anywhere has nothing in it that the
//! model did not write.
#![no_main]
use futures::{StreamExt, executor::block_on, stream};
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::{
    Prompt,
    prompt::message::{AssistantMessage, Block, Content},
    response,
    response::StopReason,
    stream::{Delta, Event, FilterExt, MessageDelta},
    tool,
};
use serde::{
    Deserialize,
    de::{Deserializer, MapAccess, Visitor},
};
use serde_json::Value;
use std::collections::BTreeSet;

/// The fields of an object, in order, the repeated ones too.
struct Fields(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(json: D) -> Result<Self, D::Error> {
        struct Reader;

        impl<'de> Visitor<'de> for Reader {
            type Value = Fields;

            fn expecting(
                &self,
                f: &mut std::fmt::Formatter,
            ) -> std::fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Fields, A::Error> {
                let mut fields = Vec::new();
                while let Some(field) = map.next_entry()? {
                    fields.push(field);
                }
                Ok(Fields(fields))
            }
        }

        json.deserialize_map(Reader)
    }
}

/// `text` in pieces of `size` characters.
fn pieces(text: &str, size: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(size.max(1)).map(String::from_iter).collect()
}

/// What `json_items` yields for a block whose deltas are `pieces`: the
/// elements, and the error after them if there is one.
fn items(block: Block, deltas: Vec<Delta>) -> (Vec<Value>, Option<String>) {
    let events = std::iter::once(Event::ContentBlockStart {
        index: 0,
        content_block: block,
    })
    .chain(deltas.into_iter().map(|d| Event::content_block_delta(0, d)))
    .chain([Event::content_block_stop(0)])
    .map(Ok);
    let read = block_on(
        stream::iter(events)
            .json_items::<Value>()
            .collect::<Vec<_>>(),
    );
    let mut found = Vec::new();
    let mut error = None;
    for item in read {
        assert!(error.is_none(), "an item after the error: {item:?}");
        match item {
            Ok(value) => found.push(value),
            Err(e) => error = Some(e.to_string()),
        }
    }
    (found, error)
}

/// The input of a call whose arguments stop after `input`.
fn clipped(input: &str) -> Value {
    let start: response::Message = response::Message::builder(
        misanthropic::Id::Haiku45,
        AssistantMessage::from(Content(vec![])),
    )
    .build();
    let events = [
        Event::MessageStart { message: start },
        Event::ContentBlockStart {
            index: 0,
            content_block: tool::Use::new("save", Value::Null).into(),
        },
        Event::content_block_delta(
            0,
            Delta::Json {
                partial_json: input.to_owned().into(),
            },
        ),
        Event::message_delta(
            MessageDelta::default().stop_reason(StopReason::MaxTokens),
            None,
        ),
        Event::MessageStop,
    ];
    let read = stream::iter(events.map(Ok)).with_message();
    let message = block_on(read.collect::<Vec<_>>())
        .into_iter()
        .find_map(|item| match item.expect("nothing is wrong with it") {
            Event::Message { message } => Some(message),
            _ => None,
        })
        .expect("it has an end");
    // As it is seated, which must not fail for its call either
    misanthropic_fuzz::seat(&mut Prompt::user("Hi!"), message.clone());
    let call = message.inner.content.tool_uses().next().cloned();
    call.expect("a clipped call is kept").input
}

fuzz_target!(|input: (u8, &str)| {
    let (size, text) = input;
    let text_block = || Block::text("");
    let as_text = |size| {
        let deltas = pieces(text, size).into_iter();
        let deltas = deltas.map(|text| Delta::Text { text: text.into() });
        items(text_block(), deltas.collect())
    };
    let whole = as_text(usize::MAX);
    assert_eq!(whole, as_text(usize::from(size)), "cut by {size}");
    assert_eq!(whole, as_text(1), "a character at a time");

    let call = tool::Use::new("save", Value::Object(Default::default()));
    let json = pieces(text, usize::from(size)).into_iter();
    let json = json.map(|json| Delta::Json {
        partial_json: json.into(),
    });
    assert_eq!(whole, items(call.into(), json.collect()), "as a call");

    let fields = serde_json::from_str::<Fields>(text).ok();
    let expected = match serde_json::from_str(text) {
        Ok(Value::Array(items)) => Some(items),
        Ok(Value::Object(_)) => {
            let fields = fields.iter().flat_map(|fields| &fields.0);
            let mut lists = fields.filter_map(|(_, field)| field.as_array());
            Some(lists.next().cloned().unwrap_or_default())
        }
        Ok(_) => Some(vec![]),
        Err(_) => None,
    };
    if let Some(expected) = expected {
        assert_eq!(whole, (expected, None), "not what the JSON says");
    }

    // A clip, anywhere
    let end = text.floor_char_boundary(usize::from(size));
    let Value::Object(kept) = clipped(&text[..end]) else {
        return;
    };
    let Some(Fields(fields)) = fields else { return };
    // Of a name that is there twice, which value is kept depends on the clip
    let names: BTreeSet<&String> = fields.iter().map(|(n, _)| n).collect();
    if names.len() < fields.len() {
        return;
    }
    for (at, (name, value)) in kept.iter().enumerate() {
        // The last can be cut, inside
        let is_last = at + 1 == kept.len();
        assert!(
            fields
                .iter()
                .any(|(n, v)| n == name && (is_last || v == value)),
            "made up {name:?}: {value}"
        );
    }
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 1)
});
