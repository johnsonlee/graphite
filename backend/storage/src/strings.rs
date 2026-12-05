//! `graph.strings`: a `FrontCodedStringList` persisted through Java serialization.
//! Decoded eagerly into a compact arena for zero-copy lookups.

use crate::facts::{FactControl, FactError};
use crate::javaser::{read_object, JavaSerError, Value};
use crate::source::GraphSource;
use sha2::{Digest, Sha256};
use std::sync::Arc;

const SEARCH_CHUNK_BYTES: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum StringTableError {
    #[error(transparent)]
    Control(#[from] FactError),
    #[error("io error on {0}: {1}")]
    Io(String, std::io::Error),
    #[error("java serialization: {0}")]
    Ser(#[from] JavaSerError),
    #[error("unexpected string table layout: {0}")]
    Layout(String),
}

#[derive(Clone, Debug)]
pub struct StringTable {
    backing: Arc<StringBacking>,
    identity: Option<[u8; 32]>,
    /// SHA-256 of the serialized bytes this table was decoded from, bound at decode or by
    /// [`Self::bind_serialized`] when a GTY03–GTY05 table is first read.
    serialized_digest: std::sync::OnceLock<[u8; 32]>,
}

#[derive(Debug)]
struct StringBacking {
    arena: Vec<u8>,
    /// `offsets[i]..offsets[i+1]` is string i (UTF-8).
    offsets: Vec<u32>,
    /// IDs whose text the decode could only render lossily (an unpaired UTF-16 surrogate, or
    /// invalid UTF-8 in a table decoded without verification). Recorded on every decode, so a
    /// table the graph loaded for ordinary reads and bound to its bytes later refuses them too.
    invalid_text: Vec<usize>,
    /// Whether the dictionary is strictly ascending in Java order, decided once on first
    /// use: the writer always sorts and deduplicates, and a reader may then equate IDs
    /// with texts and binary-search by text.
    canonical: std::sync::OnceLock<bool>,
}

impl StringTable {
    pub fn load(src: &GraphSource) -> Result<Self, StringTableError> {
        Self::load_mode(src, false, false)
    }

    /// Bind the serialized bytes used for the ordinary, loss-tolerant decode.
    pub(crate) fn load_with_serialized_digest(
        src: &GraphSource,
        bind: bool,
    ) -> Result<Self, StringTableError> {
        Self::load_mode(src, false, bind)
    }

    /// Bind GTY03–GTY05 to the exact serialized bytes used by this decode, not a sidecar.
    pub fn load_for_declared_types(src: &GraphSource) -> Result<Self, StringTableError> {
        Self::load_mode(src, true, false)
    }

    fn load_mode(src: &GraphSource, verified: bool, bind: bool) -> Result<Self, StringTableError> {
        let data = src
            .require("graph.strings")
            .map_err(|(path, e)| StringTableError::Io(path, e))?;
        let digest = bind.then(|| Sha256::digest(&data).into());
        let mut table = Self::decode_with(&data, verified, digest, None)?;
        if let Ok(Some(bytes)) = src.bytes("graph.strings.identity") {
            if bytes.len() == 32 {
                table.identity = Some(bytes[..].try_into().unwrap());
            }
        }
        Ok(table)
    }

    pub fn from_serialized(data: &[u8]) -> Result<Self, StringTableError> {
        Self::decode_serialized(data, false)
    }

    pub fn from_serialized_for_declared_types(data: &[u8]) -> Result<Self, StringTableError> {
        Self::decode_serialized(data, true)
    }

    fn decode_serialized(data: &[u8], verified: bool) -> Result<Self, StringTableError> {
        Self::decode_with(data, verified, None, None)
    }

    /// The caller already verified the serialized digest of this private input.
    pub(crate) fn from_verified_for_facts(
        data: &[u8],
        digest: [u8; 32],
        control: &dyn FactControl,
    ) -> Result<Self, FactError> {
        Self::decode_with(data, true, Some(digest), Some(control)).map_err(|e| match e {
            StringTableError::Control(e) => e,
            StringTableError::Ser(JavaSerError::Control(e)) => *e,
            e => FactError::Integrity(format!("invalid graph.strings: {e}")),
        })
    }

    fn decode_with(
        data: &[u8],
        verified: bool,
        digest: Option<[u8; 32]>,
        control: Option<&dyn FactControl>,
    ) -> Result<Self, StringTableError> {
        let root = if control.is_some() {
            crate::javaser::read_object_with(data, control)?
        } else {
            read_object(data)?
        };
        let utf8 = matches!(root.field("utf8"), Some(Value::Bool(true)));
        let inner = if utf8 {
            root.field("byteFrontCodedList")
        } else {
            root.field("charFrontCodedList")
                .or_else(|| root.field("list"))
        }
        .ok_or_else(|| StringTableError::Layout("missing front-coded list field".into()))?;
        let n = match inner.field("n") {
            Some(Value::Int(n)) => {
                usize::try_from(*n).map_err(|_| layout("negative string count"))?
            }
            _ => return Err(StringTableError::Layout("missing n".into())),
        };
        let ratio = match inner.field("ratio") {
            Some(Value::Int(r)) => usize::try_from(*r)
                .ok()
                .filter(|r| *r > 0)
                .ok_or_else(|| layout("invalid front-coding ratio"))?,
            _ => return Err(StringTableError::Layout("missing ratio".into())),
        };
        let mut arena = Vec::new();
        let mut invalid_text = Vec::new();
        // Every entry needs at least one encoded length unit. Bound the offsets only
        // after reading the actual array, rather than trusting a serialized count.
        let mut offsets = Vec::new();
        offsets.push(0u32);
        if utf8 {
            let mut segs: Vec<&[u8]> = Vec::new();
            match inner.field("array") {
                Some(Value::ObjArray(items)) => {
                    for it in items {
                        if let Some(c) = control {
                            c.checkpoint(1, 0)?;
                        }
                        match it.resolved() {
                            Value::ByteArray(b) => segs.push(b),
                            _ => return Err(StringTableError::Layout("bad byte segment".into())),
                        }
                    }
                }
                Some(Value::ByteArray(b)) => segs.push(b),
                _ => return Err(StringTableError::Layout("missing array".into())),
            }
            let flat = flatten_segments(&segs, control)?;
            reserve_offsets(&mut offsets, n, flat.len())?;
            let mut invalid_utf8 = false;
            decode_front_coded(
                &flat,
                n,
                ratio,
                read_byte_length,
                control,
                &mut |bytes: &[u8]| {
                    if let Some(c) = control {
                        let end = arena
                            .len()
                            .checked_add(bytes.len())
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or_else(|| layout("decoded string arena exceeds 32-bit offsets"))?;
                        // Split only at whole UTF-8 scalars. An incomplete (at most three-byte)
                        // suffix is carried into the next window, including on the final window.
                        let mut left = bytes;
                        while !left.is_empty() {
                            let chunk = &left[..left.len().min(65536)];
                            c.checkpoint(1, chunk.len() as u64)?;
                            let used = match std::str::from_utf8(chunk) {
                                Ok(_) => chunk.len(),
                                Err(e) if e.error_len().is_none() && chunk.len() < left.len() => {
                                    e.valid_up_to()
                                }
                                _ => return Err(layout("invalid UTF-8 in shared string table")),
                            };
                            arena
                                .try_reserve(used)
                                .map_err(|_| layout("cannot allocate string arena"))?;
                            arena.extend_from_slice(&left[..used]);
                            left = &left[used..];
                        }
                        offsets.push(end);
                        return Ok(());
                    }
                    match std::str::from_utf8(bytes) {
                        Ok(text) => append_text(&mut arena, &mut offsets, text)?,
                        Err(_) => {
                            // A verified table refuses invalid UTF-8 outright; an ordinary load
                            // keeps a lossy rendering and marks the ID, never unchecked bytes.
                            invalid_utf8 = true;
                            invalid_text.push(offsets.len() - 1);
                            append_text(&mut arena, &mut offsets, &String::from_utf8_lossy(bytes))?;
                        }
                    }
                    Ok(())
                },
            )?;
            if verified && invalid_utf8 {
                return Err(StringTableError::Layout(
                    "invalid UTF-8 in shared string table".into(),
                ));
            }
        } else {
            let mut segs: Vec<&[u16]> = Vec::new();
            match inner.field("array") {
                Some(Value::ObjArray(items)) => {
                    for it in items {
                        if let Some(c) = control {
                            c.checkpoint(1, 0)?;
                        }
                        match it.resolved() {
                            Value::CharArray(c) => segs.push(c),
                            _ => return Err(StringTableError::Layout("bad char segment".into())),
                        }
                    }
                }
                Some(Value::CharArray(c)) => segs.push(c),
                _ => return Err(StringTableError::Layout("missing array".into())),
            }
            let flat = flatten_segments(&segs, control)?;
            reserve_offsets(&mut offsets, n, flat.len())?;
            decode_front_coded(
                &flat,
                n,
                ratio,
                read_char_length,
                control,
                &mut |units: &[u16]| {
                    if let Some(c) = control {
                        let mut invalid = false;
                        for (i, scalar) in char::decode_utf16(units.iter().copied()).enumerate() {
                            if i % 8192 == 0 {
                                c.checkpoint(1, 0)?;
                            }
                            let ch = scalar.unwrap_or_else(|_| {
                                invalid = true;
                                char::REPLACEMENT_CHARACTER
                            });
                            let mut utf8 = [0; 4];
                            let text = ch.encode_utf8(&mut utf8);
                            if arena.len() > u32::MAX as usize - text.len() {
                                return Err(layout("decoded string arena exceeds 32-bit offsets"));
                            }
                            arena
                                .try_reserve(text.len())
                                .map_err(|_| layout("cannot allocate string arena"))?;
                            arena.extend_from_slice(text.as_bytes());
                        }
                        if invalid {
                            invalid_text.push(offsets.len() - 1);
                        }
                        offsets.push(arena.len() as u32);
                        return Ok(());
                    }
                    if char::decode_utf16(units.iter().copied()).any(|unit| unit.is_err()) {
                        invalid_text.push(offsets.len() - 1);
                    }
                    append_text(&mut arena, &mut offsets, &String::from_utf16_lossy(units))
                },
            )?;
        }
        if control.is_none() {
            arena.shrink_to_fit();
        }
        Ok(StringTable {
            backing: Arc::new(StringBacking {
                arena,
                offsets,
                invalid_text,
                canonical: std::sync::OnceLock::new(),
            }),
            identity: None,
            serialized_digest: {
                let bound = std::sync::OnceLock::new();
                let digest = digest.or_else(|| verified.then(|| Sha256::digest(data).into()));
                if let Some(digest) = digest {
                    let _ = bound.set(digest);
                }
                bound
            },
        })
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.backing.offsets.len() - 1
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, i: usize) -> &str {
        let s = self.backing.offsets[i] as usize;
        let e = self.backing.offsets[i + 1] as usize;
        // SAFETY: arena is built from valid UTF-8 strings at these boundaries.
        unsafe { std::str::from_utf8_unchecked(&self.backing.arena[s..e]) }
    }

    /// Available only when the same serialized input was fully hashed and decoded.
    pub fn serialized_digest(&self) -> Option<&[u8; 32]> {
        self.serialized_digest.get()
    }

    /// Binds an unbound table only when a fresh decode of `data` establishes the
    /// same strings at every ID and the same lossy text markers.
    pub fn bind_serialized(&self, data: &[u8]) {
        if self.serialized_digest.get().is_some() {
            return;
        }
        let Ok(decoded) = Self::decode_serialized(data, false) else {
            return;
        };
        if self.backing.arena == decoded.backing.arena
            && self.backing.offsets == decoded.backing.offsets
            && self.backing.invalid_text == decoded.backing.invalid_text
        {
            let _ = self.serialized_digest.set(Sha256::digest(data).into());
        }
    }

    pub fn strict_get(&self, i: usize) -> Result<&str, StringTableError> {
        if self.serialized_digest.get().is_none() {
            return Err(StringTableError::Layout(
                "unverified shared string table".into(),
            ));
        }
        if i >= self.len() || self.backing.invalid_text.binary_search(&i).is_ok() {
            return Err(StringTableError::Layout(
                "invalid shared string ID or lossy UTF-16/UTF-8 text".into(),
            ));
        }
        // Lossy IDs were marked when the table was decoded, verified or not; a table bound to
        // its bytes after an ordinary load rejects the same referenced IDs a verified load does.
        Ok(self.get(i))
    }

    pub fn identity(&self) -> Option<&[u8; 32]> {
        self.identity.as_ref()
    }

    /// Conservative substring presence in the complete dictionary, without
    /// allocating or visiting individual strings. Matches crossing string
    /// boundaries are allowed: only `false` proves absence from every string.
    ///
    /// Check cancellation between bounded windows, including before and after
    /// a successful match. Windows overlap by `needle.len() - 1`, so a match
    /// spanning a window boundary cannot be missed. Very long needles increase
    /// the window size proportionally, but never cause an arena-sized copy.
    pub fn try_any_contains<E>(
        &self,
        needle: &str,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, E> {
        check()?;
        let found = if needle.is_empty() {
            !self.is_empty()
        } else if needle.len() > self.backing.arena.len() {
            false
        } else {
            let finder = memchr::memmem::Finder::new(needle.as_bytes());
            let chunk = SEARCH_CHUNK_BYTES.max(needle.len());
            let mut found = false;
            for start in (0..self.backing.arena.len()).step_by(chunk) {
                check()?;
                let end = start
                    .saturating_add(chunk)
                    .saturating_add(needle.len() - 1)
                    .min(self.backing.arena.len());
                if finder.find(&self.backing.arena[start..end]).is_some() {
                    found = true;
                    break;
                }
            }
            found
        };
        check()?;
        Ok(found)
    }

    /// SHA-256 over count + each string (length-prefixed), as the Kotlin writer computes it.
    pub fn compute_identity(&self) -> [u8; 32] {
        let mut d = Sha256::new();
        d.update((self.len() as u32).to_be_bytes());
        for i in 0..self.len() {
            let s = self.get(i).as_bytes();
            d.update((s.len() as u32).to_be_bytes());
            d.update(s);
        }
        d.finalize().into()
    }

    /// A strictly ascending dictionary (the writer's `toSortedSet()`): two IDs are equal
    /// exactly when their texts are, and [`Self::index_of`] finds every text it holds.
    pub fn canonical_dictionary(&self) -> bool {
        *self.backing.canonical.get_or_init(|| {
            (1..self.len())
                .all(|i| java_cmp(self.get(i - 1), self.get(i)) == std::cmp::Ordering::Less)
        })
    }

    /// Prove dictionary ordering while allowing a query to cancel first-use work.
    /// A cancelled proof is never cached; immutable successful proofs are shared.
    pub fn try_canonical_dictionary<E>(
        &self,
        mut poll: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, E> {
        poll()?;
        if let Some(answer) = self.backing.canonical.get() {
            return Ok(*answer);
        }
        let mut answer = true;
        for i in 1..self.len() {
            if i & 1023 == 0 {
                poll()?;
            }
            if java_cmp(self.get(i - 1), self.get(i)) != std::cmp::Ordering::Less {
                answer = false;
                break;
            }
        }
        poll()?;
        let _ = self.backing.canonical.set(answer);
        Ok(answer)
    }

    /// Binary search (strings are sorted by Java `String.compareTo`, i.e. UTF-16 order).
    pub fn index_of(&self, s: &str) -> Option<usize> {
        let (mut lo, mut hi) = (0usize, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match java_cmp(self.get(mid), s) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }
}

/// Compare like Java `String.compareTo` (UTF-16 code unit order).
pub fn java_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn layout(message: &str) -> StringTableError {
    StringTableError::Layout(message.into())
}

fn flatten_segments<T: Copy>(
    segments: &[&[T]],
    control: Option<&dyn FactControl>,
) -> Result<Vec<T>, StringTableError> {
    let mut length = 0usize;
    for segment in segments {
        if let Some(c) = control {
            c.checkpoint(1, std::mem::size_of_val(*segment) as u64)?;
        }
        length = length
            .checked_add(segment.len())
            .ok_or_else(|| layout("front-coded array is too large"))?;
    }
    let mut flat = Vec::new();
    flat.try_reserve_exact(length)
        .map_err(|_| layout("cannot allocate front-coded array"))?;
    for segment in segments {
        append_units(&mut flat, segment, control)?;
    }
    Ok(flat)
}

fn append_units<T: Copy>(
    buf: &mut Vec<T>,
    units: &[T],
    control: Option<&dyn FactControl>,
) -> Result<(), StringTableError> {
    if let Some(c) = control {
        for chunk in units.chunks(65536 / std::mem::size_of::<T>()) {
            c.checkpoint(1, std::mem::size_of_val(chunk) as u64)?;
            buf.extend_from_slice(chunk);
        }
    } else {
        buf.extend_from_slice(units);
    }
    Ok(())
}

fn reserve_offsets(
    offsets: &mut Vec<u32>,
    count: usize,
    encoded_units: usize,
) -> Result<(), StringTableError> {
    if count > encoded_units {
        return Err(layout("string count exceeds front-coded array"));
    }
    offsets
        .try_reserve_exact(count)
        .map_err(|_| layout("cannot allocate string offsets"))
}

fn append_text(
    arena: &mut Vec<u8>,
    offsets: &mut Vec<u32>,
    text: &str,
) -> Result<(), StringTableError> {
    let end = arena
        .len()
        .checked_add(text.len())
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| layout("decoded string arena exceeds 32-bit offsets"))?;
    arena
        .try_reserve(text.len())
        .map_err(|_| layout("cannot allocate string arena"))?;
    arena.extend_from_slice(text.as_bytes());
    offsets.push(end);
    Ok(())
}

fn read_unit<T: Copy>(array: &[T], position: &mut usize) -> Result<T, StringTableError> {
    let unit = array
        .get(*position)
        .copied()
        .ok_or_else(|| layout("truncated front-coded length"))?;
    *position += 1;
    Ok(unit)
}

fn read_byte_length(array: &[u8], position: &mut usize) -> Result<usize, StringTableError> {
    // fastutil stores continuation digits as -(digit + 1), not standard unsigned vByte.
    let mut value = 0usize;
    for _ in 0..5 {
        let byte = read_unit(array, position)?;
        let continuation = byte & 0x80 != 0;
        let digit = if continuation { !byte & 0x7f } else { byte };
        value = value
            .checked_mul(128)
            .and_then(|n| n.checked_add(digit as usize))
            .filter(|n| *n <= i32::MAX as usize)
            .ok_or_else(|| layout("front-coded length overflows"))?;
        if !continuation {
            return Ok(value);
        }
    }
    Err(layout("front-coded length exceeds five bytes"))
}

fn read_char_length(array: &[u16], position: &mut usize) -> Result<usize, StringTableError> {
    let first = read_unit(array, position)?;
    if first < 0x8000 {
        return Ok(first as usize);
    }
    let second = read_unit(array, position)?;
    Ok((((first & 0x7fff) as usize) << 16) | second as usize)
}

fn decode_front_coded<T: Copy>(
    flat: &[T],
    n: usize,
    ratio: usize,
    read_length: impl Fn(&[T], &mut usize) -> Result<usize, StringTableError>,
    control: Option<&dyn FactControl>,
    emit: &mut dyn FnMut(&[T]) -> Result<(), StringTableError>,
) -> Result<(), StringTableError> {
    if ratio == 0 {
        return Err(layout("invalid front-coding ratio"));
    }
    let mut position = 0usize;
    let mut previous = Vec::new();
    let mut buffer = Vec::new();
    for index in 0..n {
        let suffix_length = read_length(flat, &mut position)?;
        let common = if index % ratio == 0 {
            0
        } else {
            read_length(flat, &mut position)?
        };
        let prefix = previous
            .get(..common)
            .ok_or_else(|| layout("front-coded prefix exceeds previous string"))?;
        let end = position
            .checked_add(suffix_length)
            .ok_or_else(|| layout("front-coded suffix overflows"))?;
        let suffix = flat
            .get(position..end)
            .ok_or_else(|| layout("truncated front-coded suffix"))?;
        let length = common
            .checked_add(suffix_length)
            .ok_or_else(|| layout("front-coded string overflows"))?;
        if let Some(c) = control {
            c.checkpoint(1, (length * std::mem::size_of::<T>()) as u64)?;
        }
        buffer.clear();
        buffer
            .try_reserve(length)
            .map_err(|_| layout("cannot allocate front-coded string"))?;
        append_units(&mut buffer, prefix, control)?;
        append_units(&mut buffer, suffix, control)?;
        position = end;
        emit(&buffer)?;
        std::mem::swap(&mut previous, &mut buffer);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(strings: &[&str]) -> StringTable {
        let mut arena = Vec::new();
        let mut offsets = vec![0];
        for string in strings {
            arena.extend_from_slice(string.as_bytes());
            offsets.push(arena.len() as u32);
        }
        StringTable {
            backing: Arc::new(StringBacking {
                arena,
                offsets,
                invalid_text: Vec::new(),
                canonical: std::sync::OnceLock::new(),
            }),
            identity: None,
            serialized_digest: std::sync::OnceLock::new(),
        }
    }

    fn contains(table: &StringTable, needle: &str) -> bool {
        table.try_any_contains(needle, || Ok::<_, ()>(())).unwrap()
    }

    #[test]
    fn arena_search_has_no_false_negatives_at_chunk_or_string_boundaries() {
        let padding = "x".repeat(SEARCH_CHUNK_BYTES - 2);
        let text = format!("{padding}类型needle尾");
        let strings = table(&[&text, "alpha", "beta"]);
        for needle in ["类型", "类型needle尾", "needle", "尾", "alpha", "beta"] {
            assert!(contains(&strings, needle), "{needle:?}");
        }
        assert!(!contains(&strings, "missing"));
        // Concatenated-arena matches are intentionally conservative: callers
        // must still evaluate the original predicate when this returns true.
        assert!(contains(&strings, "alphabeta"));
    }

    #[test]
    fn arena_search_handles_empty_tables_strings_and_long_needles() {
        assert!(!contains(&table(&[]), ""));
        assert!(contains(&table(&[""]), ""));
        assert!(!contains(&table(&[""]), "x"));
        assert!(!contains(&table(&["short"]), "longer than arena"));
        let needle = format!("{}z", "a".repeat(SEARCH_CHUNK_BYTES + 13));
        let padding = "x".repeat(needle.len() - 2);
        let text = format!("{padding}{needle}suffix");
        assert!(contains(&table(&[&text]), &needle));
        assert!(!contains(&table(&[&text]), &format!("{needle}absent")));
    }

    #[test]
    fn arena_search_checks_cancellation_before_during_and_after_search() {
        let text = "x".repeat(SEARCH_CHUNK_BYTES * 3);
        let strings = table(&[&text]);
        for stop in [1, 2, 3, 4, 5] {
            let mut checks = 0;
            let result = strings.try_any_contains("absent", || {
                checks += 1;
                if checks == stop {
                    Err(stop)
                } else {
                    Ok(())
                }
            });
            assert_eq!(result, Err(stop));
            assert_eq!(checks, stop);
        }
        let mut checks = 0;
        assert_eq!(
            strings.try_any_contains("x", || {
                checks += 1;
                if checks == 3 {
                    Err("after match")
                } else {
                    Ok(())
                }
            }),
            Err("after match")
        );
        assert_eq!(checks, 3);
        let mut checks = 0;
        assert_eq!(
            table(&[]).try_any_contains("", || {
                checks += 1;
                if checks == 2 {
                    Err("after empty")
                } else {
                    Ok(())
                }
            }),
            Err("after empty")
        );
    }
    #[test]
    fn cancellable_dictionary_proof_keeps_utf16_order_and_retries_after_cancellation() {
        let strings = table(&["a", "\u{10000}", "\u{e000}"]);
        assert_eq!(
            strings.try_canonical_dictionary(|| Err("cancelled")),
            Err("cancelled")
        );
        assert!(strings.backing.canonical.get().is_none());
        assert!(strings
            .try_canonical_dictionary(|| Ok::<_, ()>(()))
            .unwrap());
        assert_eq!(strings.backing.canonical.get(), Some(&true));
        assert!(!table(&["b", "a"])
            .try_canonical_dictionary(|| Ok::<_, ()>(()))
            .unwrap());
        assert!(!table(&["a", "a"])
            .try_canonical_dictionary(|| Ok::<_, ()>(()))
            .unwrap());
        assert!(table(&[])
            .try_canonical_dictionary(|| Ok::<_, ()>(()))
            .unwrap());
        assert_eq!(
            strings.try_canonical_dictionary(|| Err("hot cancellation")),
            Err("hot cancellation")
        );
    }
}

#[cfg(test)]
#[path = "strings_decode_tests.rs"]
mod decode_tests;
