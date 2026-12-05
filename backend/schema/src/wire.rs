use crate::{FactRecord, SchemaError};
use serde::de::{Error, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write};
use std::marker::PhantomData;

pub const MAX_WIRE_BYTES: usize = 4 * 1024 * 1024;
const MAX_WIRE_DEPTH: usize = 96;

pub fn decode_record(bytes: &[u8]) -> Result<FactRecord, SchemaError> {
    decode_item(bytes)
}

/// Read one bounded JSON item such as a definition, claim or record.
pub fn decode_item<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, SchemaError> {
    check_wire_limits(bytes)?;
    Ok(serde_json::from_slice(bytes)?)
}

fn check_wire_limits(bytes: &[u8]) -> Result<(), SchemaError> {
    if bytes.len() > MAX_WIRE_BYTES {
        return Err(SchemaError::Limit("wire record bytes"));
    }
    // Serde's tagged representation can buffer intermediate values. Bound
    // nesting in the actual input before deserializing or dropping such trees.
    let mut depth = 0usize;
    let (mut quoted, mut escaped) = (false, false);
    for &byte in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > MAX_WIRE_DEPTH {
                        return Err(SchemaError::Limit("wire nesting depth"));
                    }
                }
                b'}' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    Ok(())
}

pub fn encode_record(record: &FactRecord) -> Result<Vec<u8>, SchemaError> {
    // Check typed values before recursive serialization of caller-built records.
    check_value_shape(&record.roles)?;
    encode_bounded(record)
}

pub(crate) fn check_value_shape(roles: &BTreeMap<String, crate::Value>) -> Result<(), SchemaError> {
    let mut remaining = super::registry::MAX_ELEMENTS;
    check_values(roles.values(), &mut remaining)
}

pub(crate) fn check_values<'a>(
    values: impl Iterator<Item = &'a crate::Value>,
    remaining: &mut usize,
) -> Result<(), SchemaError> {
    let mut pending = Vec::new();
    for v in values {
        *remaining = remaining
            .checked_sub(1)
            .ok_or(SchemaError::Limit("fields and values per item"))?;
        pending.push((v, 1));
    }
    while let Some((value, level)) = pending.pop() {
        if level > super::registry::MAX_VALUE_DEPTH {
            return Err(SchemaError::Limit("value nesting depth"));
        }
        let children = match value {
            crate::Value::List(values) => values.len(),
            crate::Value::ListTree(tokens) => tokens.len(),
            crate::Value::Record(fields) => fields.len(),
            _ => 0,
        };
        *remaining = remaining
            .checked_sub(children)
            .ok_or(SchemaError::Limit("fields and values per item"))?;
        match value {
            crate::Value::ListTree(tokens) => {
                crate::visit_tree_leaves(tokens, |_, value| {
                    *remaining = remaining
                        .checked_sub(1)
                        .ok_or(SchemaError::Limit("fields and values per item"))?;
                    pending.push((value, level + 1));
                    Ok(())
                })?;
            }
            crate::Value::List(values) => pending.extend(values.iter().map(|v| (v, level + 1))),
            crate::Value::Record(fields) => pending.extend(fields.values().map(|v| (v, level + 1))),
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn encode_bounded<T: Serialize>(item: &T) -> Result<Vec<u8>, SchemaError> {
    struct Bounded(Vec<u8>);
    impl Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > MAX_WIRE_BYTES - self.0.len() {
                return Err(io::Error::other("wire record size limit"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut out = Bounded(Vec::new());
    serde_json::to_writer(&mut out, item)?;
    check_wire_limits(&out.0)?;
    Ok(out.0)
}

// Serde's default internally tagged *unit* visitor discards all extra fields,
// even on a deny_unknown_fields enum. Never discard a semantic type modifier.
pub(super) fn no_fields<'de, D: Deserializer<'de>>(de: D) -> Result<(), D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    Empty::deserialize(de).map(|_| ())
}

pub(super) fn unique_map<'de, D, V>(de: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Unique<V>(PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object with unique field names")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut values = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, V>()? {
                if values.insert(key, value).is_some() {
                    return Err(A::Error::custom("duplicate map key"));
                }
            }
            Ok(values)
        }
    }
    de.deserialize_map(Unique(PhantomData))
}

pub(super) fn optional_unique_map<'de, D, V>(de: D) -> Result<Option<BTreeMap<String, V>>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct OptionalUnique<V>(PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for OptionalUnique<V> {
        type Value = Option<BTreeMap<String, V>>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("null or an object with unique field names")
        }
        fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
            unique_map(de).map(Some)
        }
    }
    de.deserialize_option(OptionalUnique(PhantomData))
}

macro_rules! string_number {
    ($module:ident, $ty:ty, $render:expr, $parse:expr) => {
        pub(super) mod $module {
            use super::*;
            pub fn serialize<S: Serializer>(value: &$ty, ser: S) -> Result<S::Ok, S::Error> {
                ($render)(*value).serialize(ser)
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<$ty, D::Error> {
                let text = String::deserialize(de)?;
                let value = ($parse)(&text).map_err(D::Error::custom)?;
                if ($render)(value) != text {
                    return Err(D::Error::custom("non-canonical numeric representation"));
                }
                Ok(value)
            }
        }
    };
}
string_number!(i64_decimal, i64, |n: i64| n.to_string(), str::parse::<i64>);
string_number!(u64_decimal, u64, |n: u64| n.to_string(), str::parse::<u64>);
string_number!(f32_bits, u32, |n: u32| format!("{n:08x}"), |s: &str| {
    u32::from_str_radix(s, 16)
});
string_number!(f64_bits, u64, |n: u64| format!("{n:016x}"), |s: &str| {
    u64::from_str_radix(s, 16)
});

pub(crate) mod compact;
