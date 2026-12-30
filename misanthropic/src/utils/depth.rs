//! [`json_depth`].
use serde::ser::{
    Serialize, SerializeMap, SerializeSeq, SerializeStruct,
    SerializeStructVariant, SerializeTuple, SerializeTupleStruct,
    SerializeTupleVariant, Serializer,
};

/// How deep the JSON of `value` is nested. It is not written: a string costs
/// nothing, however long, as an image in base64 is.
pub(crate) fn json_depth<T: Serialize + ?Sized>(value: &T) -> usize {
    // What can't be written can't be read again either.
    value.serialize(Depth).unwrap_or(usize::MAX)
}

/// Serializes a value into how deep it is, laid out as [`serde_json`] does it.
struct Depth;

/// It is never made here, but a value's own `Serialize` can.
type Error = serde::de::value::Error;

/// An array or object.
struct Nested {
    /// How many brackets are around the values in it.
    around: usize,
    /// The deepest of those so far.
    deepest: usize,
}

impl Nested {
    fn new(around: usize) -> Self {
        Self { around, deepest: 0 }
    }

    fn add<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        self.deepest = self.deepest.max(value.serialize(Depth)?);
        Ok(())
    }

    fn depth(self) -> usize {
        self.deepest.saturating_add(self.around)
    }
}

/// What has no brackets.
macro_rules! flat {
    ($($name:ident($($arg:ty),*);)*) => {
        $(fn $name(self, $(_: $arg),*) -> Result<usize, Error> {
            Ok(0)
        })*
    };
}

impl Serializer for Depth {
    type Ok = usize;
    type Error = Error;
    type SerializeSeq = Nested;
    type SerializeTuple = Nested;
    type SerializeTupleStruct = Nested;
    type SerializeTupleVariant = Nested;
    type SerializeMap = Nested;
    type SerializeStruct = Nested;
    type SerializeStructVariant = Nested;

    flat! {
        serialize_bool(bool);
        serialize_i8(i8);
        serialize_i16(i16);
        serialize_i32(i32);
        serialize_i64(i64);
        serialize_i128(i128);
        serialize_u8(u8);
        serialize_u16(u16);
        serialize_u32(u32);
        serialize_u64(u64);
        serialize_u128(u128);
        serialize_f32(f32);
        serialize_f64(f64);
        serialize_char(char);
        serialize_str(&str);
        serialize_none();
        serialize_unit();
        serialize_unit_struct(&'static str);
        serialize_unit_variant(&'static str, u32, &'static str);
    }

    /// An array of numbers.
    fn serialize_bytes(self, _: &[u8]) -> Result<usize, Error> {
        Ok(1)
    }

    fn serialize_some<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> Result<usize, Error> {
        value.serialize(self)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<usize, Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        value: &T,
    ) -> Result<usize, Error> {
        Ok(value.serialize(self)?.saturating_add(1))
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Nested, Error> {
        Ok(Nested::new(1))
    }

    fn serialize_tuple(self, _: usize) -> Result<Nested, Error> {
        Ok(Nested::new(1))
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Nested, Error> {
        Ok(Nested::new(1))
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Nested, Error> {
        Ok(Nested::new(2))
    }

    fn serialize_map(self, _: Option<usize>) -> Result<Nested, Error> {
        Ok(Nested::new(1))
    }

    fn serialize_struct(
        self,
        name: &'static str,
        _: usize,
    ) -> Result<Nested, Error> {
        // How `serde_json` hands itself a number, if another crate turns on its
        // `arbitrary_precision`.
        let is_number = name == "$serde_json::private::Number";
        Ok(Nested::new(usize::from(!is_number)))
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Nested, Error> {
        Ok(Nested::new(2))
    }
}

/// The traits whose values come one by one, without a name.
macro_rules! list {
    ($($kind:ident::$add:ident),*) => {$(
        impl $kind for Nested {
            type Ok = usize;
            type Error = Error;

            fn $add<T: Serialize + ?Sized>(
                &mut self,
                value: &T,
            ) -> Result<(), Error> {
                self.add(value)
            }

            fn end(self) -> Result<usize, Error> {
                Ok(self.depth())
            }
        }
    )*};
}

list!(
    SerializeSeq::serialize_element,
    SerializeTuple::serialize_element,
    SerializeTupleStruct::serialize_field,
    SerializeTupleVariant::serialize_field
);

/// Those whose values have a name each.
macro_rules! fields {
    ($($kind:ident),*) => {$(
        impl $kind for Nested {
            type Ok = usize;
            type Error = Error;

            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                _: &'static str,
                value: &T,
            ) -> Result<(), Error> {
                self.add(value)
            }

            fn end(self) -> Result<usize, Error> {
                Ok(self.depth())
            }
        }
    )*};
}

fields!(SerializeStruct, SerializeStructVariant);

impl SerializeMap for Nested {
    type Ok = usize;
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(
        &mut self,
        _: &T,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), Error> {
        self.add(value)
    }

    fn end(self) -> Result<usize, Error> {
        Ok(self.depth())
    }
}

#[cfg(test)]
mod tests {
    use serde::Serialize;

    use super::json_depth;
    use crate::Prompt;

    /// By the brackets of the JSON itself.
    fn written<T: Serialize>(value: &T) -> usize {
        fn depth(value: &serde_json::Value) -> usize {
            use serde_json::Value;
            let deepest = match value {
                Value::Array(values) => values.iter().map(depth).max(),
                Value::Object(values) => values.values().map(depth).max(),
                _ => return 0,
            };
            deepest.unwrap_or_default() + 1
        }
        depth(&serde_json::to_value(value).unwrap())
    }

    #[derive(Serialize)]
    enum Shape {
        Unit,
        Newtype(Vec<Shape>),
        Tuple(u8, Option<Vec<u8>>),
        Struct {
            shape: Box<Shape>,
            more: (u8, Inner),
        },
    }

    #[derive(Serialize)]
    struct Inner(std::collections::BTreeMap<u8, [char; 1]>);

    #[test]
    fn it_is_that_of_the_json() {
        let inner = |n: u8| Inner((0..n).map(|n| (n, ['a'])).collect());
        for shape in [
            Shape::Unit,
            Shape::Newtype(vec![]),
            Shape::Newtype(vec![Shape::Tuple(1, None), Shape::Unit]),
            Shape::Tuple(1, Some(vec![1])),
            Shape::Struct {
                shape: Box::new(Shape::Unit),
                more: (1, inner(0)),
            },
            Shape::Struct {
                shape: Box::new(Shape::Newtype(vec![Shape::Unit])),
                more: (1, inner(2)),
            },
        ] {
            let json = serde_json::to_string(&shape).unwrap();
            assert_eq!(json_depth(&shape), written(&shape), "{json}");
        }
        // Brackets in a string are none.
        assert_eq!(json_depth("[[{"), 0);
    }

    /// Of all that was captured, flattened and tagged in every way there is.
    #[test]
    fn it_is_that_of_every_captured_message() {
        let mut files = vec![std::path::PathBuf::from("test/data")];
        let mut read = 0;
        while let Some(path) = files.pop() {
            if path.is_dir() {
                let entries = std::fs::read_dir(path).unwrap();
                files.extend(entries.map(|entry| entry.unwrap().path()));
                continue;
            }
            let Ok(json) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Ok(prompt) = serde_json::from_str::<Prompt>(&json) {
                assert_eq!(json_depth(&prompt), written(&prompt), "{path:?}");
                read += 1;
            }
            type Reply = crate::response::Message;
            if let Ok(reply) = serde_json::from_str::<Reply>(&json) {
                assert_eq!(json_depth(&reply), written(&reply), "{path:?}");
                read += 1;
            }
        }
        assert!(read > 20, "{read}");
    }

    /// The bug: every check wrote all of the messages as JSON, images and all.
    #[test]
    fn images_cost_a_check_nothing() {
        use crate::prompt::{
            Message,
            message::{Block, Image, MediaType, Role},
        };

        let image =
            Image::from_parts(MediaType::Png, "A".repeat(10_000_000).into());
        let message = Message::from((Role::User, [Block::from(image)]));
        let mut prompt = Prompt::default().add_message(message).unwrap();
        prompt.push_message((Role::Assistant, "Nice.")).unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        // In a thread, to not wait for the bug, which took minutes.
        std::thread::spawn(move || {
            for _ in 0..1000 {
                prompt.check_turn_order().unwrap();
            }
            done.send(()).unwrap();
        });
        finished
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("in time");
    }
}
