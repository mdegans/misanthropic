//! What the fuzz targets share: a mutator that knows JSON, and the checks that
//! hold for any type of the wire.
use libfuzzer_sys::fuzzer_mutate;
use misanthropic::{Prompt, prompt::Message};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{path::Path, sync::LazyLock};

/// Every object and array in the captured data, to build new inputs from: so
/// a mutation can put any block, delta or result anywhere.
static PARTS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../test/data");
    let mut texts = Vec::new();
    collect(&data, &mut texts);
    let mut parts: Vec<Value> = texts
        .iter()
        .flat_map(|text| match serde_json::from_str(text) {
            Ok(value) => vec![value],
            Err(_) => text.lines().filter_map(line).collect(),
        })
        .flat_map(|value| {
            let mut nodes = Vec::new();
            gather(&value, &mut nodes);
            nodes
        })
        .collect();
    parts.sort_by_cached_key(Value::to_string);
    parts.dedup();
    assert!(!parts.is_empty(), "no data in {}", data.display());
    parts
});

/// The JSON of a line of a recording or of a captured stream.
fn line(line: &str) -> Option<Value> {
    serde_json::from_str(line.strip_prefix("data:").unwrap_or(line)).ok()
}

fn collect(dir: &Path, texts: &mut Vec<String>) {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .expect("the test data is in the repository")
        .map(|entry| entry.expect("readable").path())
        .collect();
    // For the same order on every machine
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect(&path, texts);
        } else if path
            .extension()
            .is_some_and(|e| e == "json" || e == "jsonl" || e == "txt")
        {
            texts.extend(std::fs::read_to_string(path));
        }
    }
}

fn gather(value: &Value, parts: &mut Vec<Value>) {
    /// Longer ones are mostly text and images.
    const MAX: usize = 4096;

    let children: Vec<&Value> = match value {
        Value::Object(fields) => fields.values().collect(),
        Value::Array(items) => items.iter().collect(),
        _ => return,
    };
    if value.to_string().len() <= MAX {
        parts.push(value.clone());
    }
    children.into_iter().for_each(|child| gather(child, parts));
}

/// SplitMix64: enough to choose by, and the same for the same seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) as usize % sides.max(1)
    }

    fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.roll(of.len())]
    }

    fn value(&mut self) -> Value {
        match self.roll(10) {
            0 => Value::Null,
            1 => true.into(),
            2 => u64::MAX.into(),
            3 => i64::MIN.into(),
            4 => (self.roll(5) as i64 - 1).into(),
            5 => 1e308.into(),
            6 => "".into(),
            7 => "\u{0}\u{202e}é\n\"\\</script>".into(),
            _ => self.pick(&PARTS).clone(),
        }
    }
}

/// Change one thing in `value`, at any depth.
fn change(value: &mut Value, dice: &mut Dice) {
    let size = match value {
        Value::Object(fields) => fields.len(),
        Value::Array(items) => items.len(),
        _ => 0,
    };
    // Mostly go further in, where most of it is.
    if size > 0 && dice.roll(4) > 0 {
        let at = dice.roll(size);
        let child = match value {
            Value::Object(fields) => fields.values_mut().nth(at),
            Value::Array(items) => items.get_mut(at),
            _ => None,
        };
        return change(child.expect("below the size"), dice);
    }
    match value {
        Value::Object(fields) => match dice.roll(4) {
            // A field of something else, if possible one like it
            0 | 1 => {
                let other = dice.pick(&PARTS).as_object().cloned();
                let other: Vec<_> = other.into_iter().flatten().collect();
                if !other.is_empty() {
                    let (name, value) = dice.pick(&other).clone();
                    fields.insert(name, value);
                }
            }
            2 => {
                let name = fields.keys().nth(dice.roll(size)).cloned();
                name.and_then(|name| fields.remove(&name));
            }
            _ => *value = dice.value(),
        },
        Value::Array(items) => match dice.roll(5) {
            0 | 1 => items.insert(dice.roll(size + 1), dice.value()),
            2 if size > 0 => {
                items.remove(dice.roll(size));
            }
            3 if size > 0 => {
                let again = items[dice.roll(size)].clone();
                items.insert(dice.roll(size + 1), again);
            }
            4 if size > 0 => items.swap(dice.roll(size), dice.roll(size)),
            _ => *value = dice.value(),
        },
        // Most must stay numbers for the rest to be read at all
        Value::Number(_) if dice.roll(4) > 0 => {
            *value = match dice.roll(6) {
                0 | 1 => u64::MAX.into(),
                2 => i64::MAX.into(),
                3 => u32::MAX.into(),
                4 => (dice.roll(5) as i64 - 1).into(),
                _ => 0.5.into(),
            };
        }
        Value::String(text) if dice.roll(3) > 0 => {
            // By libFuzzer, with its dictionary
            let mut bytes = std::mem::take(text).into_bytes();
            let len = bytes.len();
            bytes.resize(len + 32, 0);
            let new = fuzzer_mutate(&mut bytes, len, len + 32);
            bytes.truncate(new);
            *text = String::from_utf8_lossy(&bytes).into_owned();
        }
        _ => *value = dice.value(),
    }
}

/// Mutate `data`, lines of JSON after a `head` of bytes that mean something
/// else: half the time as JSON, else as the bytes they are.
pub fn mutate(
    data: &mut [u8],
    size: usize,
    max_size: usize,
    seed: u32,
    head: usize,
) -> usize {
    let mut dice = Dice(seed.into());
    if size >= head && dice.roll(2) == 0 {
        let text = String::from_utf8_lossy(&data[head..size]).into_owned();
        let mut lines: Vec<String> = text.lines().map(Into::into).collect();
        let at = dice.roll(lines.len());
        match dice.roll(8) {
            0 => {
                let new = dice.pick(&PARTS).to_string();
                lines.insert(dice.roll(lines.len() + 1), new);
            }
            1 if lines.len() > 1 => {
                lines.remove(at);
            }
            2 if !lines.is_empty() => lines.insert(at, lines[at].clone()),
            3 if !lines.is_empty() => {
                let other = dice.roll(lines.len());
                lines.swap(at, other);
            }
            _ => {
                if let Some(line) = lines.get_mut(at)
                    && let Ok(mut value) = serde_json::from_str(line)
                {
                    for _ in 0..=dice.roll(3) {
                        change(&mut value, &mut dice);
                    }
                    *line = value.to_string();
                }
            }
        }
        let new = lines.join("\n");
        let end = head + new.len();
        if end <= max_size && new != text {
            data[head..end].copy_from_slice(new.as_bytes());
            return end;
        }
    }
    fuzzer_mutate(data, size, max_size)
}

/// Seat `message` as a chat does, and check that the conversation is still one
/// the API takes, and can be saved.
pub fn seat(prompt: &mut Prompt, message: impl Into<Message>) {
    let was_legal = prompt.check_turn_order().is_ok();
    let seated = prompt.seat(message).is_ok();
    if was_legal && seated {
        let order = prompt.check_turn_order();
        assert!(order.is_ok(), "seated out of order: {order:?}");
    }
    saved(prompt);
}

/// What `json` is as a `T`, if it is one, after checking that it can be shown
/// and that nothing is lost when it is saved and read again.
pub fn round_trip<T>(json: &str) -> Option<T>
where
    T: Serialize + DeserializeOwned + std::fmt::Debug,
{
    // As it comes, which must not panic. But a name that is there twice can be
    // read as something else than when it is there once, as in what is saved.
    let value: T = serde_json::from_str(json).ok()?;
    let _shown = format!("{value:?}");
    let once: Value = serde_json::from_str(json).ok()?;
    let value: T = serde_json::from_str(&once.to_string()).ok()?;
    saved(&value);
    Some(value)
}

/// `value`, saved and read again, after checking that it says the same.
pub fn saved<T>(value: &T) -> T
where
    T: Serialize + DeserializeOwned + std::fmt::Debug,
{
    let shown = format!("{value:?}");
    let json = serde_json::to_string(value).expect("serializes");
    let again: T = serde_json::from_str(&json)
        .unwrap_or_else(|e| panic!("does not read back: {e}\n{json}"));
    assert_eq!(shown, format!("{again:?}"), "changed by saving: {json}");
    let second = serde_json::to_string(&again).expect("serializes");
    assert_eq!(json, second, "saved differently the second time");
    again
}
