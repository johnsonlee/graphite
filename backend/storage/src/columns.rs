//! Per-(node type, property) string columns for the raw string properties that are not
//! CallSite's — `StringConstant.value`, `Field.name`, `LocalVariable.type` and so on.
//!
//! A broad query on one of these used to decode every node of every type in every graph
//! to find the property's value, because only CallSite records had a raw path. The
//! Kotlin server reads such a property straight out of the record at a fixed offset and
//! keeps, per type and property, the string id of every node alongside the node ids, so
//! that "which nodes carry a matching string" is a walk over one flat array. This is the
//! same structure: built on first use from one pass over the type's records, and kept
//! for the life of the graph.
//!
//! The columns also carry what the CallSite index carries for its own strings: a
//! lowercase trigram index over the distinct strings of the column, so a `CONTAINS`
//! narrows to a handful of candidates before any string is decoded.

use crate::io::read_i32_at;
use crate::node::NODE_HEADER_BYTES;
use crate::strings::StringTable;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// A string-valued property that sits at a fixed offset in every record of its tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawStringField {
    pub tag: u8,
    pub property: &'static str,
    /// Byte offset of the big-endian string id after the 5-byte record header.
    pub offset: usize,
}

/// Every string id at a fixed offset of its tag's record, generated from the schema. CallSite
/// has none (its record starts with two methods); the CallSite index owns its four strings.
pub use crate::schema_generated::RAW_STRING_FIELDS;

/// The slot of `(tag, property)` in [`RAW_STRING_FIELDS`], if it is a raw string field.
pub fn raw_string_field(tag: u8, property: &str) -> Option<usize> {
    RAW_STRING_FIELDS
        .iter()
        .position(|f| f.tag == tag && f.property == property)
}

/// A distinct-strings trigram index is not built past this many postings; the column
/// then resolves a term by scanning its distinct strings, which is still only the
/// strings this property uses, never the whole dictionary.
const MAX_TRIGRAM_POSTINGS: usize = 4_000_000;
/// Resolved terms remembered per column, as the Kotlin column index remembers them.
const MAX_MATCH_CACHE_ENTRIES: usize = 32;
const MAX_MATCH_CACHE_IDS: usize = 512 * 1024;

/// One type's records projected to one string property: node ids ascending, the string
/// id each carries, and the distinct string ids sorted.
pub struct StringColumn {
    node_ids: Vec<u32>,
    string_ids: Vec<u32>,
    unique: Vec<u32>,
    literal_index: Mutex<LiteralState>,
    trigrams: OnceLock<Option<HashMap<i32, Vec<u32>>>>,
    /// `(op, transform, literal)` to the sorted string ids that matched, bounded.
    cache: Mutex<MatchCache>,
}

/// `(op, transform, literal)` as the caller encodes it.
pub type MatchKey = (u8, u8, String);

struct MatchCache {
    entries: Vec<(MatchKey, std::sync::Arc<Vec<u32>>)>,
    ids: usize,
}

enum LiteralState {
    Cold,
    Ready(Option<Arc<LiteralIndex>>),
    Normalized,
}

/// A byte trigram selects a sorted run of possible string IDs. Buckets may
/// collide, so only a full literal match can emit an ID. A flat array avoids
/// allocating a posting list for every distinct trigram in a new column.
struct LiteralIndex {
    ends: Vec<u32>,
    ids: Vec<u32>,
}

impl LiteralIndex {
    const MIN_VALUES: usize = 256;
    const BUCKETS: usize = 1 << 14;

    fn bucket(bytes: &[u8]) -> usize {
        let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]);
        (value.wrapping_mul(0x9e37_79b9) >> (32 - Self::BUCKETS.ilog2())) as usize
    }

    fn build<'a>(unique: &[u32], text: impl Fn(u32) -> &'a str, cap: usize) -> Option<Self> {
        // For small columns a direct scan costs less than a bucket table.
        if unique.len() < Self::MIN_VALUES {
            return None;
        }
        Self::build_buckets(unique, text, cap)
    }

    fn build_buckets<'a>(
        unique: &[u32],
        text: impl Fn(u32) -> &'a str,
        cap: usize,
    ) -> Option<Self> {
        let mut ends = vec![0u32; Self::BUCKETS];
        let mut total = 0;
        for &sid in unique {
            let bytes = text(sid).as_bytes();
            total += bytes.len().saturating_sub(2);
            if total > cap {
                return None;
            }
            for triple in bytes.windows(3) {
                ends[Self::bucket(triple)] += 1;
            }
        }
        if total == 0 {
            return None;
        }
        let mut offset = 0;
        for cursor in &mut ends {
            let count = *cursor;
            *cursor = offset;
            offset += count;
        }
        let mut ids = vec![0; total];
        for &sid in unique {
            for triple in text(sid).as_bytes().windows(3) {
                let cursor = &mut ends[Self::bucket(triple)];
                ids[*cursor as usize] = sid;
                *cursor += 1;
            }
        }
        Some(Self { ends, ids })
    }

    fn candidates(&self, literal: &str) -> Option<&[u32]> {
        literal
            .as_bytes()
            .windows(3)
            .map(|t| {
                let i = Self::bucket(t);
                let start = if i == 0 { 0 } else { self.ends[i - 1] };
                &self.ids[start as usize..self.ends[i] as usize]
            })
            .min_by_key(|run| run.len())
    }

    fn matches<'a>(&self, text: impl Fn(u32) -> &'a str, literal: &str, all: &[u32]) -> Vec<u32> {
        let finder = memchr::memmem::Finder::new(literal.as_bytes());
        let mut last = None;
        self.candidates(literal)
            .unwrap_or(all)
            .iter()
            .copied()
            .filter(|&id| {
                // The same trigram can occur many times in one value. Sorted
                // string IDs make all occurrences adjacent, even for collisions.
                if last == Some(id) {
                    return false;
                }
                last = Some(id);
                finder.find(text(id).as_bytes()).is_some()
            })
            .collect()
    }
}

impl StringColumn {
    /// Build from the records of `tag`, reading the string id at `offset` in each.
    pub fn build(
        data: &[u8],
        ids: &[u32],
        node_offset: &dyn Fn(u32) -> Option<usize>,
        field_offset: usize,
    ) -> StringColumn {
        let mut node_ids: Vec<u32> = ids.to_vec();
        node_ids.sort_unstable();
        let mut string_ids = Vec::with_capacity(node_ids.len());
        node_ids.retain(|&id| match node_offset(id) {
            Some(off) => {
                string_ids.push(read_i32_at(data, off + NODE_HEADER_BYTES + field_offset) as u32);
                true
            }
            None => false,
        });
        let mut unique = string_ids.clone();
        unique.sort_unstable();
        unique.dedup();
        StringColumn {
            node_ids,
            string_ids,
            unique,
            literal_index: Mutex::new(LiteralState::Cold),
            trigrams: OnceLock::new(),
            cache: Mutex::new(MatchCache {
                entries: Vec::new(),
                ids: 0,
            }),
        }
    }

    pub fn len(&self) -> usize {
        self.node_ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.node_ids.is_empty()
    }

    /// Node ids, ascending.
    pub fn node_ids(&self) -> &[u32] {
        &self.node_ids
    }

    /// The string id of each node in [`Self::node_ids`] order.
    pub fn string_ids(&self) -> &[u32] {
        &self.string_ids
    }

    /// The distinct string ids this column uses, ascending.
    pub fn unique(&self) -> &[u32] {
        &self.unique
    }

    /// Resolve literal substrings using a compact byte index. Reuse a
    /// previously built normalized index through the ordinary candidate path.
    pub fn literal_contains(&self, strings: &StringTable, literal: &str) -> Option<Vec<u32>> {
        let text = |id| strings.get(id as usize);
        let index = {
            let mut state = self.literal_index.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(*state, LiteralState::Cold) {
                *state = LiteralState::Ready(
                    LiteralIndex::build(&self.unique, text, MAX_TRIGRAM_POSTINGS).map(Arc::new),
                );
            }
            let LiteralState::Ready(index) = &*state else {
                return None;
            };
            index.clone()
        };
        if let Some(index) = index {
            return Some(index.matches(text, literal, &self.unique));
        }
        // Only tiny columns warrant a direct serial scan. If the byte index
        // exceeded its cap, let the resolver try normalized postings and
        // parallelize the distinct-value scan when those are unavailable.
        if self.unique.len() >= LiteralIndex::MIN_VALUES {
            return None;
        }
        let finder = memchr::memmem::Finder::new(literal.as_bytes());
        Some(
            self.unique
                .iter()
                .copied()
                .filter(|&id| finder.find(text(id).as_bytes()).is_some())
                .collect(),
        )
    }

    /// Distinct string ids among `unique` whose lowercase form holds every one of the
    /// given trigrams, or `None` when the column has no trigram index. A superset of
    /// the strings containing the term, to be verified by the caller.
    pub fn trigram_candidates(&self, strings: &StringTable, trigrams: &[i32]) -> Option<Vec<u32>> {
        let index = self.trigram_index(strings).as_ref()?;
        let mut lists: Vec<&Vec<u32>> = Vec::with_capacity(trigrams.len());
        for t in trigrams {
            lists.push(index.get(t)?);
        }
        lists.sort_by_key(|l| l.len());
        let mut candidates: Vec<u32> = lists[0].clone();
        for list in &lists[1..] {
            if candidates.len() <= 32 {
                break;
            }
            candidates.retain(|c| list.binary_search(c).is_ok());
        }
        Some(candidates)
    }

    fn trigram_index(&self, strings: &StringTable) -> &Option<HashMap<i32, Vec<u32>>> {
        self.trigrams.get_or_init(|| {
            // Drop the column's raw postings before building the normalized
            // index. In-flight readers may finish on their own snapshots.
            *self.literal_index.lock().unwrap_or_else(|e| e.into_inner()) =
                LiteralState::Normalized;
            let mut index: HashMap<i32, Vec<u32>> = HashMap::new();
            let mut postings = 0usize;
            let mut seen: Vec<i32> = Vec::new();
            for &sid in &self.unique {
                let lowered: String = strings
                    .get(sid as usize)
                    .chars()
                    .flat_map(|c| c.to_lowercase())
                    .collect();
                let units: Vec<u16> = lowered.encode_utf16().collect();
                if units.len() < crate::callsite_index::MIN_TRIGRAM_LENGTH {
                    continue;
                }
                seen.clear();
                for position in 0..=units.len() - crate::callsite_index::MIN_TRIGRAM_LENGTH {
                    let hash = crate::callsite_index::trigram_hash_units(&units, position);
                    if seen.contains(&hash) {
                        continue;
                    }
                    seen.push(hash);
                    index.entry(hash).or_default().push(sid);
                    postings += 1;
                    if postings > MAX_TRIGRAM_POSTINGS {
                        return None;
                    }
                }
            }
            // Distinct ids were visited ascending, so every posting list already is.
            Some(index)
        })
    }

    /// A remembered resolution of `(op, transform, literal)` on this column.
    pub fn cached(&self, key: &MatchKey) -> Option<std::sync::Arc<Vec<u32>>> {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    /// Remember a resolution; the oldest entries go when the bound is reached.
    pub fn remember(&self, key: MatchKey, ids: std::sync::Arc<Vec<u32>>) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        // Concurrent cold readers may resolve the same term before either
        // publishes it. Charge that result against the cache bounds once.
        if ids.len() > MAX_MATCH_CACHE_IDS || cache.entries.iter().any(|(k, _)| *k == key) {
            return;
        }
        cache.ids += ids.len();
        cache.entries.push((key, ids));
        while cache.entries.len() > MAX_MATCH_CACHE_ENTRIES || cache.ids > MAX_MATCH_CACHE_IDS {
            let (_, gone) = cache.entries.remove(0);
            cache.ids -= gone.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{TAG_CLASS_CONSTANT, TAG_FIELD_NODE, TAG_STRING_CONSTANT};

    /// Records laid out like the writer's: 5-byte header, then the string id.
    fn records(string_ids: &[u32]) -> (Vec<u8>, Vec<u32>, Vec<usize>) {
        let mut data = Vec::new();
        let mut ids = Vec::new();
        let mut offsets = Vec::new();
        for (i, &sid) in string_ids.iter().enumerate() {
            offsets.push(data.len());
            data.extend_from_slice(&(i as u32).to_be_bytes());
            data.push(TAG_STRING_CONSTANT);
            data.extend_from_slice(&(sid as i32).to_be_bytes());
            ids.push(i as u32);
        }
        (data, ids, offsets)
    }

    #[test]
    fn column_projects_records_and_dedups_strings() {
        let (data, ids, offsets) = records(&[3, 1, 3, 2, 1]);
        let col = StringColumn::build(&data, &ids, &|id| offsets.get(id as usize).copied(), 0);
        assert_eq!(col.node_ids(), &[0, 1, 2, 3, 4]);
        assert_eq!(col.string_ids(), &[3, 1, 3, 2, 1]);
        assert_eq!(col.unique(), &[1, 2, 3]);
        assert_eq!(raw_string_field(TAG_STRING_CONSTANT, "value"), Some(0));
        assert_eq!(raw_string_field(TAG_STRING_CONSTANT, "name"), None);
        assert_eq!(raw_string_field(TAG_FIELD_NODE, "type"), Some(7));
        assert_eq!(
            raw_string_field(TAG_CLASS_CONSTANT, "value"),
            Some(RAW_STRING_FIELDS.len() - 1)
        );
    }

    #[test]
    fn tiny_and_overflowing_columns_skip_literal_postings() {
        assert!(LiteralIndex::build(&[], |_| "", 0).is_none());
        assert!(LiteralIndex::build(&[0], |_| "abc", 1).is_none());
        let ids = (0..256).collect::<Vec<_>>();
        assert!(LiteralIndex::build(&ids, |_| "", 0).is_none());
        assert!(LiteralIndex::build(&ids, |_| "abc", 255).is_none());
        assert_eq!(LiteralIndex::build(&ids, |_| "abc", 256).unwrap().ids, ids);
    }

    #[test]
    fn normalized_lookup_releases_raw_storage_and_preserves_concurrent_results() {
        let strings = StringTable::from_serialized(include_bytes!(
            "../fixtures/importer-graph/graph.strings"
        ))
        .unwrap();
        let (data, ids, offsets) = records(&[3, 2, 3, 0]);
        let col = StringColumn::build(&data, &ids, &|id| offsets.get(id as usize).copied(), 0);
        let index = Arc::new(
            LiteralIndex::build_buckets(
                &col.unique,
                |id| strings.get(id as usize),
                MAX_TRIGRAM_POSTINGS,
            )
            .unwrap(),
        );
        let weak = Arc::downgrade(&index);
        *col.literal_index.lock().unwrap() = LiteralState::Ready(Some(index));
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for i in 0..4 {
                let (col, strings, barrier) = (&col, &strings, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    if i % 2 == 0 {
                        assert!(col.trigram_index(strings).is_some());
                    } else if let Some(found) = col.literal_contains(strings, strings.get(3)) {
                        assert!(found.contains(&3));
                    }
                });
            }
        });
        assert!(weak.upgrade().is_none());
        assert!(col.literal_contains(&strings, "abc").is_none());
    }

    #[test]
    fn literal_buckets_preserve_complete_ordered_matches_across_collisions_and_repeats() {
        let strings = [
            "",
            "aaaa",
            "aaaaaa",
            "Abca",
            "🦀abc🦀",
            "abc",
            "ABC",
            "xyxyxy",
        ];
        let ids = [0, 1, 2, 3, 4, 5, 6, 7];
        let text = |i: u32| strings[i as usize];
        let total = strings
            .iter()
            .map(|s| s.len().saturating_sub(2))
            .sum::<usize>();
        assert!(LiteralIndex::build_buckets(&ids, text, total - 1).is_none());
        let index = LiteralIndex::build_buckets(&ids, text, total).unwrap();
        for literal in ["", "aa", "aaa", "aaaa", "abc", "ABC", "xyx", "🦀", "absent"] {
            let expected = ids
                .iter()
                .copied()
                .filter(|&id| text(id).contains(literal))
                .collect::<Vec<_>>();
            let actual = index.matches(text, literal, &ids);
            assert_eq!(actual, expected, "{literal}");
        }
        let collision = LiteralIndex {
            ends: vec![1; LiteralIndex::BUCKETS],
            ids: vec![0],
        };
        assert!(collision.matches(text, "\0\0\0", &ids).is_empty());
    }

    #[test]
    fn literal_substrings_use_only_column_values_without_normalized_postings() {
        let strings = StringTable::from_serialized(include_bytes!(
            "../fixtures/importer-graph/graph.strings"
        ))
        .unwrap();
        let (data, ids, offsets) = records(&[3, 2, 3, 0]);
        let col = StringColumn::build(&data, &ids, &|id| offsets.get(id as usize).copied(), 0);
        for literal in [strings.get(3), strings.get(1), "", "absent-needle", "类型"] {
            let expected = [0, 2, 3]
                .into_iter()
                .filter(|&i| strings.get(i as usize).contains(literal))
                .collect::<Vec<_>>();
            assert_eq!(col.literal_contains(&strings, literal), Some(expected));
            assert!(col.trigrams.get().is_none());
        }
        col.trigram_index(&strings);
        assert!(col.literal_contains(&strings, "needle").is_none());
    }

    #[test]
    fn concurrent_resolutions_of_one_term_do_not_evict_another_term() {
        let (data, ids, offsets) = records(&[2, 1, 2, 0]);
        let col = StringColumn::build(&data, &ids, &|id| offsets.get(id as usize).copied(), 0);
        let first = (1, 0, "first".to_owned());
        let other = (1, 0, "other".to_owned());
        col.remember(first.clone(), std::sync::Arc::new(vec![0, 2]));
        // Simulate readers that all missed before any of them published the result.
        for _ in 0..MAX_MATCH_CACHE_ENTRIES {
            col.remember(other.clone(), std::sync::Arc::new(vec![1]));
        }
        assert_eq!(col.cached(&first).as_deref(), Some(&vec![0, 2]));
        assert_eq!(col.cached(&other).as_deref(), Some(&vec![1]));
        let cache = col.cache.lock().unwrap();
        assert_eq!((cache.entries.len(), cache.ids), (2, 3));
    }

    #[test]
    fn match_cache_is_bounded_and_keyed() {
        let (data, ids, offsets) = records(&[0]);
        let col = StringColumn::build(&data, &ids, &|id| offsets.get(id as usize).copied(), 0);
        let key = (1u8, 0u8, "abc".to_string());
        assert!(col.cached(&key).is_none());
        col.remember(key.clone(), std::sync::Arc::new(vec![7]));
        assert_eq!(col.cached(&key).map(|v| v.to_vec()), Some(vec![7]));
        for i in 0..MAX_MATCH_CACHE_ENTRIES + 5 {
            col.remember((1, 0, format!("k{i}")), std::sync::Arc::new(vec![i as u32]));
        }
        // The first entry has aged out.
        assert!(col.cached(&key).is_none());
        assert!(col
            .cached(&(1, 0, format!("k{}", MAX_MATCH_CACHE_ENTRIES + 4)))
            .is_some());
    }
}
