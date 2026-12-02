//! Minimal parser for the Java Object Serialization Stream Protocol, sufficient
//! to read `it.unimi.dsi.util.FrontCodedStringList` written via `BinIO.storeObject`.

use crate::facts::{FactControl, FactError};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum JavaSerError {
    #[error(transparent)]
    Control(Box<FactError>),
    #[error("truncated java serialization stream")]
    Truncated,
    #[error("bad magic/version in java serialization stream")]
    BadMagic,
    #[error("unsupported type code 0x{0:02x} at offset {1}")]
    Unsupported(u8, usize),
    #[error("unresolved handle {0}")]
    BadHandle(u32),
    #[error("{0}")]
    Other(String),
}

impl From<FactError> for JavaSerError {
    fn from(error: FactError) -> Self {
        Self::Control(Box::new(error))
    }
}

type R<T> = Result<T, JavaSerError>;

#[derive(Debug, Clone)]
pub struct FieldDesc {
    pub type_code: u8,
    pub name: Arc<str>,
    pub class_name: Option<Arc<str>>,
}

#[derive(Debug, Clone)]
pub struct ClassDesc {
    pub name: Arc<str>,
    pub flags: u8,
    pub fields: Vec<FieldDesc>,
    pub super_desc: Option<Arc<ClassDesc>>,
    inheritance_depth: usize,
}

#[derive(Debug, Clone)]
pub enum Value {
    /// Java object identity stays shared; decoding a reference never expands a tree.
    Reference(Arc<SharedValue>),
    Null,
    Str(Arc<str>),
    Object {
        class: Arc<str>,
        fields: HashMap<Arc<str>, Value>,
    },
    CharArray(Vec<u16>),
    ByteArray(Vec<u8>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
    ObjArray(Vec<Value>),
    Bool(bool),
    Byte(i8),
    Char(u16),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
}

impl Value {
    pub fn resolved(&self) -> &Value {
        let mut value = self;
        while let Value::Reference(target) = value {
            value = target;
        }
        value
    }

    fn graph_depth(&self) -> usize {
        match self {
            Value::Reference(target) => target.depth,
            Value::Object { fields, .. } => {
                1 + fields.values().map(Value::graph_depth).max().unwrap_or(0)
            }
            Value::ObjArray(values) => 1 + values.iter().map(Value::graph_depth).max().unwrap_or(0),
            _ => 1,
        }
    }

    pub fn field(&self, name: &str) -> Option<&Value> {
        match self.resolved() {
            Value::Object { fields, .. } => fields.get(name).map(Value::resolved),
            _ => None,
        }
    }
}

const MAX_NESTING: usize = 128;

/// Cached graph depth follows aliases without repeatedly walking their shared contents.
#[derive(Debug)]
pub struct SharedValue {
    value: Value,
    depth: usize,
}

impl std::ops::Deref for SharedValue {
    type Target = Value;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl SharedValue {
    fn new(value: Value) -> R<Arc<Self>> {
        let depth = value.graph_depth();
        if depth > MAX_NESTING {
            return Err(JavaSerError::Other(format!(
                "Java object graph nesting exceeds {MAX_NESTING}"
            )));
        }
        Ok(Arc::new(Self { value, depth }))
    }
}

#[derive(Clone)]
enum Handle {
    Class(Arc<ClassDesc>),
    Value(Arc<SharedValue>),
}

struct Parser<'a> {
    data: &'a [u8],
    control: Option<&'a dyn FactControl>,
    next_poll: usize,
    pos: usize,
    handles: Vec<Handle>,
    depth: usize,
}

const TC_NULL: u8 = 0x70;
const TC_REFERENCE: u8 = 0x71;
const TC_CLASSDESC: u8 = 0x72;
const TC_OBJECT: u8 = 0x73;
const TC_STRING: u8 = 0x74;
const TC_ARRAY: u8 = 0x75;
const TC_CLASS: u8 = 0x76;
const TC_BLOCKDATA: u8 = 0x77;
const TC_ENDBLOCKDATA: u8 = 0x78;
const TC_RESET: u8 = 0x79;
const TC_BLOCKDATALONG: u8 = 0x7A;
const TC_LONGSTRING: u8 = 0x7C;
const TC_PROXYCLASSDESC: u8 = 0x7D;
const TC_ENUM: u8 = 0x7E;
const BASE_HANDLE: u32 = 0x7E0000;
const SC_WRITE_METHOD: u8 = 0x01;
const SC_BLOCK_DATA: u8 = 0x08;
const SC_EXTERNALIZABLE: u8 = 0x04;

impl<'a> Parser<'a> {
    fn enter(&mut self) -> R<()> {
        if self.depth >= MAX_NESTING {
            return Err(JavaSerError::Other(
                "Java serialization nesting exceeds 128".into(),
            ));
        }
        self.depth += 1;
        Ok(())
    }

    fn set_handle(&mut self, handle: u32, value: Handle) -> R<()> {
        let slot = self
            .handles
            .get_mut(handle.wrapping_sub(BASE_HANDLE) as usize)
            .ok_or(JavaSerError::BadHandle(handle))?;
        *slot = value;
        Ok(())
    }

    fn u8(&mut self) -> R<u8> {
        if self.pos >= self.next_poll {
            if let Some(control) = self.control {
                control.checkpoint(1, (self.data.len() - self.pos).min(4096) as u64)?;
            }
            self.next_poll = self.pos.saturating_add(4096);
        }
        let b = *self.data.get(self.pos).ok_or(JavaSerError::Truncated)?;
        self.pos += 1;
        Ok(b)
    }
    fn u16(&mut self) -> R<u16> {
        Ok(((self.u8()? as u16) << 8) | self.u8()? as u16)
    }
    fn i32(&mut self) -> R<i32> {
        Ok(((self.u16()? as i32) << 16) | self.u16()? as i32)
    }
    fn i64(&mut self) -> R<i64> {
        Ok(((self.i32()? as i64) << 32) | (self.i32()? as u32 as i64))
    }
    fn bytes(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(JavaSerError::Truncated)?;
        let s = self
            .data
            .get(self.pos..end)
            .ok_or(JavaSerError::Truncated)?;
        self.pos = end;
        Ok(s)
    }
    fn utf(&mut self) -> R<String> {
        let n = self.u16()? as usize;
        let b = self.bytes(n)?;
        decode_modified_utf8(b, self.control)
    }
    fn long_utf(&mut self) -> R<String> {
        let n = usize::try_from(self.i64()?)
            .map_err(|_| JavaSerError::Other("negative string length".into()))?;
        let b = self.bytes(n)?;
        decode_modified_utf8(b, self.control)
    }
    fn new_handle(&mut self, h: Handle) -> u32 {
        self.handles.push(h);
        BASE_HANDLE + (self.handles.len() as u32 - 1)
    }
    fn handle(&self, h: u32) -> R<&Handle> {
        self.handles
            .get(h.wrapping_sub(BASE_HANDLE) as usize)
            .ok_or(JavaSerError::BadHandle(h))
    }

    fn array<T, const N: usize>(
        &mut self,
        count: usize,
        decode: impl Fn([u8; N]) -> T,
    ) -> R<Vec<T>> {
        let input = self.bytes(count.checked_mul(N).ok_or(JavaSerError::Truncated)?)?;
        let mut out = Vec::new();
        out.try_reserve_exact(count)
            .map_err(|_| JavaSerError::Other("cannot allocate Java array".into()))?;
        for chunk in input.as_chunks::<N>().0.chunks(65536 / N) {
            if let Some(control) = self.control {
                control.checkpoint(1, (chunk.len() * N) as u64)?;
            }
            out.extend(chunk.iter().copied().map(&decode));
        }
        Ok(out)
    }
    fn store_aggregate(&mut self, idx: u32, v: Value) -> R<Value> {
        if let Some(control) = self.control {
            // Children are shared handles, so their depth is available in constant time.
            let mut depth = 1;
            let mut measure = |child: &Value| -> R<()> {
                control.checkpoint(1, 0)?;
                depth = depth.max(1 + child.graph_depth());
                Ok(())
            };
            match &v {
                Value::Object { fields, .. } => {
                    for child in fields.values() {
                        measure(child)?;
                    }
                }
                Value::ObjArray(items) => {
                    for child in items {
                        measure(child)?;
                    }
                }
                _ => {}
            }
            if depth > MAX_NESTING {
                return Err(JavaSerError::Other(
                    "Java object graph nesting exceeds 128".into(),
                ));
            }
            let value = Arc::new(SharedValue { value: v, depth });
            self.set_handle(idx, Handle::Value(value.clone()))?;
            Ok(Value::Reference(value))
        } else {
            self.set_handle(idx, Handle::Value(SharedValue::new(v.clone())?))?;
            Ok(v)
        }
    }

    fn class_desc(&mut self) -> R<Option<Arc<ClassDesc>>> {
        self.enter()?;
        let result = self.class_desc_inner();
        self.depth -= 1;
        result
    }

    fn class_desc_inner(&mut self) -> R<Option<Arc<ClassDesc>>> {
        let tc = self.u8()?;
        match tc {
            TC_NULL => Ok(None),
            TC_REFERENCE => {
                let h = self.i32()? as u32;
                match self.handle(h)? {
                    Handle::Class(c) => Ok(Some(c.clone())),
                    _ => Err(JavaSerError::BadHandle(h)),
                }
            }
            TC_CLASSDESC => {
                let name: Arc<str> = self.utf()?.into();
                let _uid = self.i64()?;
                // Reserve handle before reading fields (the JDK assigns it here).
                let idx = self.new_handle(Handle::Class(Arc::new(ClassDesc {
                    name: name.clone(),
                    flags: 0,
                    fields: vec![],
                    super_desc: None,
                    inheritance_depth: 1,
                })));
                let flags = self.u8()?;
                let nfields = self.u16()? as usize;
                let mut fields = Vec::with_capacity(nfields);
                for _ in 0..nfields {
                    let type_code = self.u8()?;
                    let fname: Arc<str> = self.utf()?.into();
                    let class_name = if type_code == b'L' || type_code == b'[' {
                        match self.value()?.resolved() {
                            Value::Str(s) => Some(s.clone()),
                            _ => return Err(JavaSerError::Other("bad field class name".into())),
                        }
                    } else {
                        None
                    };
                    fields.push(FieldDesc {
                        type_code,
                        name: fname,
                        class_name,
                    });
                }
                self.skip_annotation()?;
                let super_desc = self.class_desc()?;
                // A reference to an earlier descriptor adds no parser recursion, but still
                // extends the owned superclass chain that Clone and Drop must traverse.
                let inheritance_depth = 1 + super_desc
                    .as_ref()
                    .map_or(0, |parent| parent.inheritance_depth);
                if inheritance_depth > MAX_NESTING {
                    return Err(JavaSerError::Other(format!(
                        "Java superclass nesting exceeds {MAX_NESTING}"
                    )));
                }
                let desc = Arc::new(ClassDesc {
                    name,
                    flags,
                    fields,
                    super_desc,
                    inheritance_depth,
                });
                self.set_handle(idx, Handle::Class(desc.clone()))?;
                Ok(Some(desc))
            }
            TC_PROXYCLASSDESC => Err(JavaSerError::Unsupported(tc, self.pos - 1)),
            _ => Err(JavaSerError::Unsupported(tc, self.pos - 1)),
        }
    }

    fn skip_annotation(&mut self) -> R<()> {
        loop {
            let tc = self.u8()?;
            match tc {
                TC_ENDBLOCKDATA => return Ok(()),
                TC_BLOCKDATA => {
                    let n = self.u8()? as usize;
                    self.bytes(n)?;
                }
                TC_BLOCKDATALONG => {
                    let n = self.i32()? as usize;
                    self.bytes(n)?;
                }
                _ => {
                    self.pos -= 1;
                    self.value()?;
                }
            }
        }
    }

    fn primitive(&mut self, type_code: u8) -> R<Value> {
        Ok(match type_code {
            b'B' => Value::Byte(self.u8()? as i8),
            b'C' => Value::Char(self.u16()?),
            b'D' => Value::Double(f64::from_bits(self.i64()? as u64)),
            b'F' => Value::Float(f32::from_bits(self.i32()? as u32)),
            b'I' => Value::Int(self.i32()?),
            b'J' => Value::Long(self.i64()?),
            b'S' => Value::Short(self.u16()? as i16),
            b'Z' => Value::Bool(self.u8()? != 0),
            _ => return Err(JavaSerError::Other(format!("bad primitive {type_code}"))),
        })
    }

    fn value(&mut self) -> R<Value> {
        self.enter()?;
        let result = self.value_inner();
        self.depth -= 1;
        result
    }

    fn value_inner(&mut self) -> R<Value> {
        let tc = self.u8()?;
        match tc {
            TC_NULL => Ok(Value::Null),
            TC_REFERENCE => {
                let h = self.i32()? as u32;
                match self.handle(h)? {
                    Handle::Value(v) => Ok(Value::Reference(v.clone())),
                    Handle::Class(c) => Ok(Value::Str(c.name.clone())),
                }
            }
            TC_STRING => {
                let s: Arc<str> = self.utf()?.into();
                self.new_handle(Handle::Value(SharedValue::new(Value::Str(s.clone()))?));
                Ok(Value::Str(s))
            }
            TC_LONGSTRING => {
                let s: Arc<str> = self.long_utf()?.into();
                self.new_handle(Handle::Value(SharedValue::new(Value::Str(s.clone()))?));
                Ok(Value::Str(s))
            }
            TC_CLASS => {
                let d = self.class_desc()?;
                let name = d.map(|d| d.name.clone()).unwrap_or_default();
                self.new_handle(Handle::Value(SharedValue::new(Value::Str(name.clone()))?));
                Ok(Value::Str(name))
            }
            TC_ENUM => {
                let _d = self.class_desc()?;
                let idx = self.new_handle(Handle::Value(SharedValue::new(Value::Null)?));
                let name = match self.value()?.resolved() {
                    Value::Str(s) => s.clone(),
                    _ => return Err(JavaSerError::Other("bad enum".into())),
                };
                self.set_handle(
                    idx,
                    Handle::Value(SharedValue::new(Value::Str(name.clone()))?),
                )?;
                Ok(Value::Str(name))
            }
            TC_ARRAY => {
                let desc = self
                    .class_desc()?
                    .ok_or_else(|| JavaSerError::Other("array without class".into()))?;
                let idx = self.new_handle(Handle::Value(SharedValue::new(Value::Null)?));
                let length = self.i32()?;
                let n = usize::try_from(length)
                    .map_err(|_| JavaSerError::Other("negative array length".into()))?;
                let elem = desc
                    .name
                    .strip_prefix('[')
                    .and_then(|name| name.as_bytes().first())
                    .copied()
                    .ok_or_else(|| JavaSerError::Other("invalid array class".into()))?;
                let width = match elem {
                    b'B' | b'Z' | b'L' | b'[' => 1,
                    b'C' | b'S' => 2,
                    b'I' | b'F' => 4,
                    b'J' | b'D' => 8,
                    _ => return Err(JavaSerError::Other("invalid array element type".into())),
                };
                let bytes = n.checked_mul(width).ok_or(JavaSerError::Truncated)?;
                if bytes > self.data.len() - self.pos {
                    return Err(JavaSerError::Truncated);
                }
                let v = match elem {
                    b'C' => Value::CharArray(self.array(n, u16::from_be_bytes)?),
                    b'B' => Value::ByteArray(self.array(n, |[b]| b)?),
                    b'I' => Value::IntArray(self.array(n, i32::from_be_bytes)?),
                    b'J' => Value::LongArray(self.array(n, i64::from_be_bytes)?),
                    b'Z' | b'S' | b'F' | b'D' => {
                        let mut items = Vec::new();
                        if let Some(c) = self.control {
                            c.checkpoint(1, (n as u64) * std::mem::size_of::<Value>() as u64)?;
                        }
                        items.try_reserve_exact(n).map_err(|_| {
                            JavaSerError::Other("cannot allocate Java array".into())
                        })?;
                        for _ in 0..n {
                            items.push(self.primitive(elem)?);
                        }
                        Value::ObjArray(items)
                    }
                    _ => {
                        let mut items = Vec::new();
                        if let Some(c) = self.control {
                            c.checkpoint(1, (n as u64) * std::mem::size_of::<Value>() as u64)?;
                        }
                        items.try_reserve_exact(n).map_err(|_| {
                            JavaSerError::Other("cannot allocate Java array".into())
                        })?;
                        for _ in 0..n {
                            items.push(self.value()?);
                        }
                        Value::ObjArray(items)
                    }
                };
                self.store_aggregate(idx, v)
            }
            TC_OBJECT => {
                let desc = self
                    .class_desc()?
                    .ok_or_else(|| JavaSerError::Other("object without class".into()))?;
                let idx = self.new_handle(Handle::Value(SharedValue::new(Value::Null)?));
                let mut fields = HashMap::new();
                // Collect class chain from the topmost superclass down.
                let mut chain = vec![];
                let mut cur = Some(desc.as_ref());
                while let Some(c) = cur {
                    chain.push(c);
                    cur = c.super_desc.as_deref();
                }
                for c in chain.iter().rev() {
                    if c.flags & SC_EXTERNALIZABLE != 0 {
                        return Err(JavaSerError::Unsupported(TC_OBJECT, self.pos));
                    }
                    for f in &c.fields {
                        let v = if f.type_code == b'L' || f.type_code == b'[' {
                            self.value()?
                        } else {
                            self.primitive(f.type_code)?
                        };
                        fields.insert(f.name.clone(), v);
                    }
                    if c.flags & SC_WRITE_METHOD != 0 || c.flags & SC_BLOCK_DATA != 0 {
                        self.skip_annotation()?;
                    }
                }
                let v = Value::Object {
                    class: desc.name.clone(),
                    fields,
                };
                self.store_aggregate(idx, v)
            }
            TC_RESET => {
                self.handles.clear();
                self.value()
            }
            _ => Err(JavaSerError::Unsupported(tc, self.pos - 1)),
        }
    }
}

/// Decodes Java's modified UTF-8 (`DataOutput.writeUTF`).
pub fn decode_java_utf(b: &[u8]) -> String {
    decode_modified_utf8(b, None).expect("uncontrolled UTF decoding cannot fail")
}

/// `DataOutputStream.writeUTF`: a two-byte length, then modified UTF-8 (NUL as `C0 80`, a
/// supplementary character as two three-byte surrogates). `None` when the encoding is longer
/// than the 65,535 bytes the length can name, which `writeUTF` refuses too.
pub fn encode_java_utf(s: &str) -> Option<Vec<u8>> {
    let mut body = Vec::with_capacity(s.len());
    for unit in s.encode_utf16() {
        match unit {
            0x0001..=0x007F => body.push(unit as u8),
            0x0000 | 0x0080..=0x07FF => {
                body.push(0xC0 | (unit >> 6) as u8);
                body.push(0x80 | (unit & 0x3F) as u8);
            }
            _ => {
                body.push(0xE0 | (unit >> 12) as u8);
                body.push(0x80 | ((unit >> 6) & 0x3F) as u8);
                body.push(0x80 | (unit & 0x3F) as u8);
            }
        }
    }
    let length = u16::try_from(body.len()).ok()?;
    let mut out = length.to_be_bytes().to_vec();
    out.extend(body);
    Some(out)
}

fn decode_modified_utf8(b: &[u8], control: Option<&dyn FactControl>) -> R<String> {
    // Modified UTF-8: like UTF-8 but NUL is encoded as C0 80 and supplementary
    // characters as surrogate pairs. Decode into UTF-16 units then to String.
    let mut units: Vec<u16> = Vec::with_capacity(b.len());
    let mut i = 0;
    let mut next_poll = 0;
    while i < b.len() {
        if i >= next_poll {
            if let Some(c) = control {
                c.checkpoint(1, (b.len() - i).min(65536) as u64)?;
            }
            next_poll = i + 65536;
        }
        let c = b[i];
        if c & 0x80 == 0 {
            units.push(c as u16);
            i += 1;
        } else if c & 0xE0 == 0xC0 && i + 1 < b.len() {
            units.push((((c & 0x1F) as u16) << 6) | (b[i + 1] & 0x3F) as u16);
            i += 2;
        } else if c & 0xF0 == 0xE0 && i + 2 < b.len() {
            units.push(
                (((c & 0x0F) as u16) << 12)
                    | (((b[i + 1] & 0x3F) as u16) << 6)
                    | (b[i + 2] & 0x3F) as u16,
            );
            i += 3;
        } else {
            units.push(0xFFFD);
            i += 1;
        }
    }
    if let Some(c) = control {
        let mut text = String::new();
        for (i, ch) in char::decode_utf16(units).enumerate() {
            if i % 8192 == 0 {
                c.checkpoint(1, 0)?;
            }
            text.push(ch.unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        Ok(text)
    } else {
        Ok(String::from_utf16_lossy(&units))
    }
}

/// Parse the first object of a Java serialization stream.
pub fn read_object(data: &[u8]) -> R<Value> {
    read_object_with(data, None)
}
pub(crate) fn read_object_with(data: &[u8], control: Option<&dyn FactControl>) -> R<Value> {
    let mut p = Parser {
        data,
        control,
        next_poll: 0,
        pos: 0,
        handles: Vec::new(),
        depth: 0,
    };
    if p.u16()? != 0xACED || p.u16()? != 0x0005 {
        return Err(JavaSerError::BadMagic);
    }
    p.value()
}

#[cfg(test)]
#[path = "javaser_reference_tests.rs"]
mod reference_tests;

#[cfg(test)]
mod utf_tests {
    use super::*;

    #[test]
    fn java_utf_round_trips_and_refuses_what_write_utf_refuses() {
        for text in ["", "plain", "src/测试.js", "nul\u{0}inside", "🌍 and é"] {
            let bytes = encode_java_utf(text).unwrap();
            let length = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
            assert_eq!(length, bytes.len() - 2, "{text:?}");
            assert_eq!(decode_java_utf(&bytes[2..]), text);
        }
        // NUL is two bytes, never a zero byte; a supplementary character is two surrogates.
        assert_eq!(encode_java_utf("\u{0}").unwrap(), [0, 2, 0xC0, 0x80]);
        assert_eq!(
            encode_java_utf("🌍").unwrap(),
            [0, 6, 0xED, 0xA0, 0xBC, 0xED, 0xBC, 0x8D]
        );
        assert_eq!(encode_java_utf(&"x".repeat(65_535)).unwrap().len(), 65_537);
        assert_eq!(encode_java_utf(&"x".repeat(65_536)), None);
        assert_eq!(encode_java_utf(&"é".repeat(32_768)), None);
    }
}
