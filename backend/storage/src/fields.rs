//! Optional columns for five families of persisted records, sharing the tail
//! of graph.nodedata. The sealed field directory, not a scan of the records,
//! determines where the core ends. Ordinary graphs keep their original bytes.

use crate::field_ids::{FIRST_EXTENSION, INDEX, NODE, SPARSE_I32};
use crate::manifest::{hex, GraphManifest};
use crate::Bytes;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

pub(crate) const DIRECTORY: &str = "field-directory";
pub(crate) const MARKER: u8 = 0x80;
const ENTRY: usize = 64;
const FOOTER: usize = 24;
const MAX_FIELDS: usize = u16::MAX as usize;
const PAIR: usize = 12;
const MAGIC: &[u8; 4] = b"GFX1";

/// Stable field address. The namespace is per kind within each family.
/// IDs below FIRST_EXTENSION belong to the fixed record schema.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct FieldKey {
    pub family: u8,
    pub kind: u32,
    pub field: u32,
}

impl FieldKey {
    pub const fn new(family: u8, kind: u32, field: u32) -> Self {
        Self {
            family,
            kind,
            field,
        }
    }

    fn validate(self, wire: u8) -> Result<(), String> {
        if !(NODE..=INDEX).contains(&self.family)
            || self.kind > i32::MAX as u32
            || !(FIRST_EXTENSION..=i32::MAX as u32).contains(&self.field)
            || wire == 0
            || crate::field_ids::registered_wire(self.family, self.kind, self.field)
                .is_some_and(|w| w != wire)
        {
            return Err(format!("invalid field {self:?} with wire type {wire}"));
        }
        Ok(())
    }
}

/// A writer's optional payload. Opaque payloads may use a future wire type.
/// Sparse integers are encoded once, with an explicit row key so zero is a value.
pub struct FieldColumn {
    key: FieldKey,
    wire: u8,
    data: Vec<u8>,
}

impl FieldColumn {
    pub fn raw(key: FieldKey, wire: u8, data: Vec<u8>) -> Result<Self, String> {
        key.validate(wire)?;
        if wire == SPARSE_I32 {
            validate_rows(&data, |_| Ok(()))?;
        }
        Ok(Self { key, wire, data })
    }

    pub fn sparse_i32(key: FieldKey, rows: &[(u64, i32)]) -> Result<Self, String> {
        let mut data = Vec::with_capacity(rows.len() * PAIR);
        for (row, value) in rows {
            data.extend(row.to_be_bytes());
            data.extend(value.to_be_bytes());
        }
        Self::raw(key, SPARSE_I32, data)
    }
}

/// A checked column of the loaded graph generation. Lookups do not reread
/// the manifest, hash again or allocate a per-row index.
pub trait Field: Send + Sync {
    fn wire_type(&self) -> u8;
    fn bytes(&self) -> &[u8];
    fn get_i32(&self, row: u64) -> Result<Option<i32>, String>;
}

/// The directory is negotiated at load. Actual payloads are verified on
/// demand. Unknown optional encodings are still available as checked bytes.
pub trait GraphFields {
    fn field_keys(&self) -> impl Iterator<Item = FieldKey>;
    fn field(&self, key: FieldKey) -> Result<Option<&dyn Field>, String>;
}

fn long(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes[..8].try_into().unwrap())
}

fn int(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

fn offset(bytes: &[u8]) -> Result<usize, String> {
    let value = long(bytes);
    if value > i64::MAX as u64 {
        return Err("field offset exceeds signed range".into());
    }
    usize::try_from(value).map_err(|_| "field offset exceeds address space".into())
}

fn validate_rows(
    data: &[u8],
    mut check: impl FnMut(u64) -> Result<(), String>,
) -> Result<(), String> {
    let (rows, remainder) = data.as_chunks::<PAIR>();
    if !remainder.is_empty() {
        return Err("truncated sparse field".into());
    }
    let mut previous = None;
    for bytes in rows {
        let row = long(bytes);
        if row > i64::MAX as u64 || previous.is_some_and(|prior| row <= prior) {
            return Err("invalid or unordered sparse field row".into());
        }
        check(row)?;
        previous = Some(row);
    }
    Ok(())
}

fn check_payload(
    key: FieldKey,
    wire: u8,
    bytes: &[u8],
    core: &[u8],
    offsets: &[u8],
) -> Result<(), String> {
    if wire != SPARSE_I32 {
        return Ok(());
    }
    validate_rows(bytes, |row| {
        if key.family != NODE {
            return Ok(());
        }
        let bad = || format!("field {key:?} references missing or mismatched node {row}");
        if offsets.len() < 8 || row >= u64::from(int(&offsets[4..])) {
            return Err(bad());
        }
        let pos = usize::try_from(row + 1)
            .ok()
            .and_then(|n| n.checked_mul(8))
            .ok_or_else(bad)?;
        let raw = offsets
            .get(pos..)
            .filter(|b| b.len() >= 8)
            .ok_or_else(bad)?;
        let start = offset(raw)?
            .checked_sub(1)
            .filter(|p| *p >= 8)
            .ok_or_else(bad)?;
        let node = core.get(start..).filter(|b| b.len() >= 5).ok_or_else(bad)?;
        if u64::from(int(node)) != row || u32::from(node[4]) != key.kind {
            return Err(bad());
        }
        Ok(())
    })
}

struct Column {
    key: FieldKey,
    wire: u8,
    data: Bytes,
    digest: [u8; 32],
    verified: OnceLock<Result<(), String>>,
}

impl Column {
    fn verify(&self, core: &[u8], offsets: &[u8]) -> Result<(), String> {
        let key = self.key;
        self.verified
            .get_or_init(|| {
                if Sha256::digest(&self.data[..])[..] != self.digest {
                    return Err(format!("field {key:?} digest mismatch"));
                }
                check_payload(key, self.wire, &self.data, core, offsets)
            })
            .clone()
    }
}

impl Field for Column {
    fn wire_type(&self) -> u8 {
        self.wire
    }
    fn bytes(&self) -> &[u8] {
        &self.data
    }
    fn get_i32(&self, row: u64) -> Result<Option<i32>, String> {
        if self.wire != SPARSE_I32 {
            return Err(format!("field wire type {} is not sparse i32", self.wire));
        }
        let (mut low, mut high) = (0, self.data.len() / PAIR);
        while low < high {
            let mid = low + (high - low) / 2;
            let entry = &self.data[mid * PAIR..];
            match long(entry).cmp(&row) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return Ok(Some(int(&entry[8..]) as i32)),
            }
        }
        Ok(None)
    }
}

pub(crate) struct FieldSet {
    // Already sorted on disk. Keep a compact array for direct binary search.
    columns: Vec<Column>,
    pub(crate) mapped: usize,
}

impl FieldSet {
    pub(crate) fn keys(&self) -> impl Iterator<Item = FieldKey> + '_ {
        self.columns.iter().map(|column| column.key)
    }

    pub(crate) fn get(
        &self,
        key: FieldKey,
        core: &[u8],
        offsets: &[u8],
    ) -> Result<Option<&dyn Field>, String> {
        let Ok(at) = self.columns.binary_search_by_key(&key, |column| column.key) else {
            return Ok(None);
        };
        let column = &self.columns[at];
        column.verify(core, offsets)?;
        Ok(Some(column))
    }

    pub(crate) fn check_offsets(&self, core: &[u8], offsets: &[u8]) -> Result<(), String> {
        use crate::io::{check_header, MAGIC_NODEOFFSETS};
        if offsets.len() < 8
            || !matches!(
                check_header(int(offsets) as i32, MAGIC_NODEOFFSETS),
                Some(1..=3)
            )
        {
            return Err("invalid node offset header".into());
        }
        let (entries, remainder) = offsets[8..].as_chunks::<8>();
        let capacity = int(&offsets[4..]);
        if capacity > i32::MAX as u32 || !remainder.is_empty() || capacity as usize != entries.len()
        {
            return Err("invalid node offset count".into());
        }
        for entry in entries {
            let stored = long(entry);
            if stored != 0 && !(9..=core.len() as u64 - 4).contains(&stored) {
                return Err("node offset outside the core record area".into());
            }
        }
        Ok(())
    }
}

pub(crate) fn marked(data: &[u8]) -> bool {
    data.starts_with(b"GRN") && data.get(3).is_some_and(|v| v & MARKER != 0)
}

fn parse(data: &Bytes, expected: Option<&str>) -> Result<(Bytes, Box<FieldSet>, String), String> {
    let bad = || "invalid graph.nodedata field directory bounds".to_string();
    let end = data.len().checked_sub(FOOTER).ok_or_else(bad)?;
    let footer = &data[end..];
    if &footer[..4] != MAGIC
        || !(1..=crate::node::NEWEST_NODE_FORMAT).contains(&(data[3] & !MARKER))
    {
        return Err("unsupported field directory or node version".into());
    }
    let count = int(&footer[4..]) as usize;
    let core = offset(&footer[8..])?;
    let start = offset(&footer[16..])?;
    if !(1..=MAX_FIELDS).contains(&count)
        || core < 8
        || core > start
        || end.checked_sub(start) != Some(count * ENTRY)
    {
        return Err(bad());
    }
    let digest = hex(&Sha256::digest(&data[start..]));
    if expected.is_some_and(|s| s != digest) {
        return Err("field directory digest mismatch".into());
    }
    let mut columns: Vec<Column> = Vec::with_capacity(count);
    let mut next = core;
    for entry in data[start..end].as_chunks::<ENTRY>().0 {
        let key = FieldKey::new(entry[0], int(&entry[4..]), int(&entry[8..]));
        let wire = entry[1];
        key.validate(wire)?;
        if entry[2] == 1 {
            return Err(format!("unsupported required field {key:?}"));
        }
        if entry[2] != 0
            || entry[3] != 0
            || int(&entry[12..]) != 0
            || columns.last().is_some_and(|prev| prev.key >= key)
        {
            return Err("invalid flags or unordered field keys".into());
        }
        let pos = offset(&entry[16..])?;
        let len = offset(&entry[24..])?;
        if pos != next || len > start - next {
            return Err(bad());
        }
        next += len;
        columns.push(Column {
            key,
            wire,
            data: data.range(pos..next),
            digest: entry[32..].try_into().unwrap(),
            verified: OnceLock::new(),
        });
    }
    if next != start {
        return Err(bad());
    }
    Ok((
        data.range(0..core),
        Box::new(FieldSet {
            columns,
            mapped: data.len() - core,
        }),
        digest,
    ))
}

/// A directory is mandatory exactly when the file opts in. Never reinterpret a
/// legacy record tail by guessing at magic bytes.
pub(crate) fn open(
    data: Bytes,
    manifest: Option<&GraphManifest>,
) -> Result<(Bytes, Option<Box<FieldSet>>), String> {
    match (
        marked(&data),
        manifest.and_then(|m| m.attributes.get(DIRECTORY)),
    ) {
        (false, None) => Ok((data, None)),
        (true, Some(expected)) => {
            let (core, fields, _) = parse(&data, Some(expected))?;
            Ok((core, Some(fields)))
        }
        _ => Err("graph.nodedata marker and sealed field directory disagree".into()),
    }
}

pub(crate) fn verify(
    data: &Bytes,
    manifest: Option<&GraphManifest>,
    offsets: impl FnOnce() -> Result<Bytes, String>,
) -> Result<(), String> {
    let expected = manifest.and_then(|m| m.attributes.get(DIRECTORY));
    if marked(data) != expected.is_some() {
        return Err("graph.nodedata marker and sealed field directory disagree".into());
    }
    if let Some(digest) = expected {
        validate_all(data, &offsets()?, Some(digest))?;
    }
    Ok(())
}

/// Verify all columns when sealing, republishing or explicitly verifying.
/// Only a writer creating a fresh seal can omit the expected digest.
pub(crate) fn validate_all(
    data: &Bytes,
    offsets: &[u8],
    expected: Option<&str>,
) -> Result<String, String> {
    if !marked(data) {
        return Err("graph.nodedata has no field marker".into());
    }
    let (core, fields, digest) = parse(data, expected)?;
    fields.check_offsets(&core, offsets)?;
    for column in &fields.columns {
        column.verify(&core, offsets)?;
    }
    Ok(digest)
}

/// Finalize before calculating graph layout bindings. A graph with no
/// extensions keeps the exact legacy header, records and offsets.
pub(crate) fn append<'a>(
    data: &mut Vec<u8>,
    offsets: &[u8],
    columns: impl IntoIterator<Item = &'a FieldColumn>,
) -> Result<(), String> {
    let mut fields: Vec<_> = columns.into_iter().take(MAX_FIELDS + 1).collect();
    if fields.is_empty() {
        return Ok(());
    }
    if fields.len() > MAX_FIELDS {
        return Err("too many graph fields".into());
    }
    fields.sort_unstable_by_key(|f| f.key);
    let core = data.len();
    // A small column on a very large core should not double the backing buffer.
    let directory_bytes = ENTRY * fields.len();
    let extra = fields
        .iter()
        .try_fold(directory_bytes + FOOTER, |n, column| {
            n.checked_add(column.data.len())
        })
        .ok_or("graph fields exceed address space")?;
    data.try_reserve_exact(extra)
        .map_err(|err| format!("cannot reserve graph fields: {err}"))?;
    let mut directory = Vec::with_capacity(directory_bytes);
    data[3] |= MARKER;
    let mut previous = None;
    for column in &fields {
        let key = column.key;
        if previous == Some(key) {
            return Err(format!("duplicate field {key:?}"));
        }
        previous = Some(key);
        check_payload(key, column.wire, &column.data, &data[..core], offsets)?;
        directory.extend([key.family, column.wire, 0, 0]);
        directory.extend(key.kind.to_be_bytes());
        directory.extend(key.field.to_be_bytes());
        directory.extend(0u32.to_be_bytes());
        directory.extend((data.len() as u64).to_be_bytes());
        directory.extend((column.data.len() as u64).to_be_bytes());
        directory.extend(Sha256::digest(&column.data));
        data.extend(&column.data);
    }
    let start = data.len();
    data.extend(directory);
    data.extend(MAGIC);
    data.extend((fields.len() as u32).to_be_bytes());
    data.extend((core as u64).to_be_bytes());
    data.extend((start as u64).to_be_bytes());
    Ok(())
}

#[cfg(test)]
mod tests;
