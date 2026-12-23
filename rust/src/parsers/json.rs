//! Read only the fields needed for accounting. Serde skips unknown values (including
//! transcript bodies) without allocating their strings, arrays or object trees.
use serde::de::{
    value::MapAccessDeserializer, DeserializeOwned, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use serde::{Deserialize, Deserializer};
use std::fmt;

/// The log formats are not strict schemas. As with `Value::as_object`, a string,
/// array or other non-object in an optional object slot means no object. In
/// particular, don't let serde interpret an array as positional struct fields.
#[derive(Default)]
pub(super) struct Object<T>(pub Option<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(|fields| Object(Some(fields)))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Object(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(Object(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(Object(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(Object(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(Object(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(Object(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(Object(None))
            }
        }

        deserializer.deserialize_any(ObjectVisitor(std::marker::PhantomData))
    }
}

pub(super) fn project<T: DeserializeOwned>(line: &[u8]) -> Option<T> {
    // IgnoredAny doesn't validate UTF-8 inside skipped strings.
    let line = std::str::from_utf8(line).ok()?;
    match serde_json::from_str::<Object<T>>(line) {
        Ok(Object(fields)) => fields,
        // Derived structs reject duplicate keys. Resolve them last-write-wins
        // as in the original Value parser, only on these exceptional lines.
        Err(err) if err.is_data() => {
            let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
            Object::<T>::deserialize(value).ok()?.0
        }
        Err(_) => None,
    }
}
