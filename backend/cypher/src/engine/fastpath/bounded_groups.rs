//! Complete certified counts, with rows/provenance allocated only for bounded output.
use super::*;
use crate::value::SourceIdx;
use hashbrown::{hash_table::Entry, HashTable};
use std::collections::{hash_map::RandomState, BinaryHeap, HashMap};
use std::hash::BuildHasher;

const MAX_GROUPED_OUTPUT_ROWS: usize = 65_536;

#[derive(Clone, Copy)]
struct Group {
    count: i64,
    first: (usize, u32),
}

/// A direct CallSite string group and count(*) have total arguments once every
/// source's complete property/index/dictionary proof succeeds. Keep their global
/// state compact, select the requested complete-count winners, and only then
/// materialize the ordinary row format. A declined proof leaves the raw path intact.
pub(in crate::engine) fn bounded_call_site_groups(
    ex: &Executor,
    field: usize,
    columns: &[String],
    limit: usize,
    minimum_exclusive: Option<i64>,
    descending_count: bool,
) -> CypherResult<Option<QueryResult>> {
    #[cfg(test)]
    if DISABLED.with(std::cell::Cell::get) {
        return Ok(None);
    }
    if field >= CALL_SITE_FIELDS.len()
        || limit > MAX_GROUPED_OUTPUT_ROWS
        || minimum_exclusive.is_some_and(|n| n < 0)
        || columns.len() != 2
        || columns[0] == columns[1]
        || columns
            .iter()
            .any(|name| name.is_empty() || super::super::pipeline::is_internal_key(name))
    {
        return Ok(None);
    }
    ex.cancel.check()?;
    // This also proves that no global positive group count can overflow i64.
    let mut total = 0i64;
    for source in &ex.sources {
        ex.cancel.check()?;
        let inventory = source.inventory(ex, Some(&[TAG_CALL_SITE_NODE]))?;
        if !inventory.current_unique {
            return Ok(None);
        }
        let Ok(count) = i64::try_from(inventory.occurrences) else {
            return Ok(None);
        };
        let Some(sum) = total.checked_add(count) else {
            return Ok(None);
        };
        total = sum;
    }
    for source in &ex.sources {
        ex.cancel.check()?;
        if source.graph.count_by_tag(TAG_CALL_SITE_NODE) != 0
            && ex
                .validated_ordered_call_site(&source.graph, field, || ex.cancel.check())?
                .is_none()
        {
            return Ok(None);
        }
    }
    // Cross-graph grouping uses a table keyed by text across source dictionaries.
    // Budgeted requests retain their existing checkpoint order.
    let mut winners = BinaryHeap::new();
    // Complete proofs make first source/node ranks unique. Preserve raw encounter
    // order (including count ties), never the merge's dictionary order. The max
    // heap retains the worst selected rank; smaller ranks are better.
    let mut select = |value, group: Group| -> CypherResult<()> {
        ex.tick()?;
        if limit == 0 || minimum_exclusive.is_some_and(|min| group.count <= min) {
            return Ok(());
        }
        let rank = (
            if descending_count { -group.count } else { 0 },
            group.first.0,
            group.first.1,
        );
        let winner = (rank, value, group.count);
        if winners.len() < limit {
            winners.push(winner);
        } else if rank < winners.peek().unwrap().0 {
            *winners.peek_mut().unwrap() = winner;
        }
        Ok(())
    };
    if ex.cross
        && !ex.has_work_budget()
        && SourceIdx::try_from(ex.sources.len().saturating_sub(1)).is_ok()
    {
        // Keep the full hash beside the text so table growth need not hash
        // that text again. Hashing remains randomized for each query.
        let seed = RandomState::new();
        let mut groups = HashTable::new();
        if visit_group_headers(ex, field, |value, group| {
            insert_hashed_group(&mut groups, seed.hash_one(value), value, group)
        })?
        .is_none()
        {
            return Ok(None);
        }
        for group in groups {
            select(
                group.text,
                Group {
                    count: group.count,
                    first: (group.first.0 as usize, group.first.1),
                },
            )?;
        }
    } else if ex.has_work_budget() || ex.cross {
        let mut groups: HashMap<&str, Group> = HashMap::new();
        if visit_group_headers(ex, field, |value, group| {
            match groups.entry(value) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    let existing = entry.get_mut();
                    existing.count = existing.count.checked_add(group.count)?;
                    existing.first = existing.first.min(group.first);
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(group);
                }
            }
            Some(())
        })?
        .is_none()
        {
            return Ok(None);
        }
        for (value, group) in groups {
            select(value, group)?;
        }
    } else if merge_groups(ex, field, &mut select)?.is_none() {
        return Ok(None);
    }
    let mut selected = Vec::with_capacity(winners.len());
    while let Some(winner) = winners.pop() {
        ex.tick()?;
        selected.push(winner);
    }
    let mut rows = Vec::with_capacity(selected.len());
    for (_, value, count) in selected.into_iter().rev() {
        ex.tick()?;
        let mut row = Row::from([
            (columns[0].clone(), Value::str(value)),
            (columns[1].clone(), Value::Int(count)),
        ]);
        if ex.cross {
            // Complete provenance is needed only for surviving groups. Presence
            // lookup uses already certified dictionaries and CSR group headers;
            // no posting run or omitted row is enumerated.
            for source in &ex.sources {
                ex.cancel.check()?;
                if source.graph.count_by_tag(TAG_CALL_SITE_NODE) == 0 {
                    continue;
                }
                let Some(sid) = source.graph.strings().index_of(value) else {
                    continue;
                };
                let Some(index) = source.graph.call_site_index() else {
                    return Ok(None);
                };
                if index
                    .postings(field, sid)
                    .is_some_and(|nodes| !nodes.is_empty())
                {
                    add_provenance_id(&mut row, source.id.clone());
                }
            }
        }
        rows.push(row);
    }
    ex.cancel.check()?;
    Ok(Some(QueryResult {
        columns: columns.to_vec(),
        rows,
        compact: None,
        more: false,
    }))
}

struct HashedGroup<'a> {
    text: &'a str,
    hash: u64,
    count: i64,
    first: (SourceIdx, u32),
}

fn insert_hashed_group<'a>(
    groups: &mut HashTable<HashedGroup<'a>>,
    hash: u64,
    text: &'a str,
    group: Group,
) -> Option<()> {
    // The caller has bounded source ordinals to the engine's SourceIdx.
    let first = (group.first.0 as SourceIdx, group.first.1);
    match groups.entry(
        hash,
        |item| item.hash == hash && item.text == text,
        |item| item.hash,
    ) {
        Entry::Occupied(mut entry) => {
            let existing = entry.get_mut();
            existing.count = existing.count.checked_add(group.count)?;
            existing.first = existing.first.min(first);
        }
        Entry::Vacant(entry) => {
            entry.insert(HashedGroup {
                text,
                hash,
                count: group.count,
                first,
            });
        }
    }
    Some(())
}

fn visit_group_headers<'a>(
    ex: &'a Executor,
    field: usize,
    mut visit: impl FnMut(&'a str, Group) -> Option<()>,
) -> CypherResult<Option<()>> {
    for (source_number, source) in ex.sources.iter().enumerate() {
        ex.cancel.check()?;
        if source.graph.count_by_tag(TAG_CALL_SITE_NODE) == 0 {
            continue;
        }
        let Some(index) = source.graph.call_site_index() else {
            return Ok(None);
        };
        let Some(values) = index.property_values(field, false) else {
            return Ok(None);
        };
        for (sid, nodes) in values {
            ex.tick()?;
            let Some(first_node) = nodes.first() else {
                return Ok(None);
            };
            let Ok(count) = i64::try_from(nodes.len()) else {
                return Ok(None);
            };
            let first = (source_number, first_node);
            if visit(source.graph.str(sid), Group { count, first }).is_none() {
                return Ok(None);
            }
        }
    }
    Ok(Some(()))
}

/// One current header per source. Java's UTF-16 order differs from UTF-8 order
/// for supplementary characters, so only two ASCII strings use byte ordering.
#[derive(Clone, Copy)]
struct Header<'a> {
    value: &'a str,
    ascii: bool,
    source: usize,
    group: Group,
}

impl PartialEq for Header<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.value == other.value
    }
}
impl Eq for Header<'_> {}
impl PartialOrd for Header<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Header<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let text = if self.ascii && other.ascii {
            self.value.cmp(other.value)
        } else {
            graphite_storage::strings::java_cmp(self.value, other.value)
        };
        // BinaryHeap is a max heap; source ordinal makes equal text deterministic.
        text.then_with(|| self.source.cmp(&other.source)).reverse()
    }
}

fn merge_groups<'a>(
    ex: &'a Executor,
    field: usize,
    select: &mut impl FnMut(&'a str, Group) -> CypherResult<()>,
) -> CypherResult<Option<()>> {
    #[cfg(test)]
    MERGES.with(|count| count.set(count.get() + 1));
    let mut cursors = Vec::with_capacity(ex.sources.len());
    let mut heads = BinaryHeap::new();
    for (number, source) in ex.sources.iter().enumerate() {
        ex.cancel.check()?;
        let cursor = if source.graph.count_by_tag(TAG_CALL_SITE_NODE) == 0 {
            None
        } else {
            let Some(index) = source.graph.call_site_index() else {
                return Ok(None);
            };
            let Some(values) = index.property_values(field, false) else {
                return Ok(None);
            };
            Some(values)
        };
        cursors.push(cursor);
        if !advance_header(ex, number, &mut cursors[number], |header| {
            heads.push(header)
        })? {
            return Ok(None);
        }
    }
    while let Some(header) = heads.peek().copied() {
        let value = header.value;
        let mut group = header.group;
        if !consume_min(ex, &mut cursors[header.source], &mut heads)? {
            return Ok(None);
        }
        while heads.peek().is_some_and(|next| next.value == value) {
            let next = *heads.peek().unwrap();
            let Some(count) = group.count.checked_add(next.group.count) else {
                return Ok(None);
            };
            group.count = count;
            group.first = group.first.min(next.group.first);
            if !consume_min(ex, &mut cursors[next.source], &mut heads)? {
                return Ok(None);
            }
        }
        select(value, group)?;
    }
    ex.cancel.check()?;
    Ok(Some(()))
}

/// Advance the current source with one heap repair. The caller consumes its
/// header (including checked aggregation) before requesting the next one.
fn consume_min<'a>(
    ex: &'a Executor,
    cursor: &mut Option<graphite_storage::callsite_index::PropertyValues<'a>>,
    heads: &mut BinaryHeap<Header<'a>>,
) -> CypherResult<bool> {
    let mut head = heads.peek_mut().expect("caller has a current header");
    let source = head.source;
    let mut has_next = false;
    if !advance_header(ex, source, cursor, |next| {
        *head = next;
        has_next = true;
    })? {
        return Ok(false);
    }
    if has_next {
        // Restore heap order before the caller compares the next text.
        drop(head);
    } else {
        std::collections::binary_heap::PeekMut::pop(head);
    }
    Ok(true)
}

fn advance_header<'a>(
    ex: &'a Executor,
    source: usize,
    cursor: &mut Option<graphite_storage::callsite_index::PropertyValues<'a>>,
    accept: impl FnOnce(Header<'a>),
) -> CypherResult<bool> {
    let Some((sid, nodes)) = cursor.as_mut().and_then(Iterator::next) else {
        return Ok(true);
    };
    ex.tick()?;
    let Some(first) = nodes.first() else {
        return Ok(false);
    };
    let Ok(count) = i64::try_from(nodes.len()) else {
        return Ok(false);
    };
    let value = ex.sources[source].graph.str(sid);
    accept(Header {
        value,
        ascii: value.is_ascii(),
        source,
        group: Group {
            count,
            first: (source, first),
        },
    });
    Ok(true)
}

#[cfg(test)]
thread_local! {
    pub(super) static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static MERGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "bounded_groups_tests.rs"]
mod tests;
