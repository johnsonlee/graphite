//! Validate one bounded node record without constructing its model or allocating from its counts.

use super::{legacy_record, AnyValue, Cursor, MethodDesc, Node, NodeDecodeError, NodeId};
use crate::facts::{FactControl, FactError};

/// Checks semantic references without materializing a node or portable fact.
pub(crate) trait FrameReferences {
    fn string(&self, id: u32) -> Result<(), NodeDecodeError>;
    fn node(&self, id: u32) -> Result<(), NodeDecodeError>;
}

/// End of a legacy field comprising fixed IDs, a signed count, the counted
/// IDs, and a fixed suffix. The ordinary walker reports precise errors on miss.
#[inline]
pub(super) fn legacy_counted_field_end(
    frame: &[u8],
    start: usize,
    prefix: usize,
    suffix: usize,
) -> Option<usize> {
    let count_at = start.checked_add(prefix)?;
    let items_at = count_at.checked_add(4)?;
    let raw = frame.get(count_at..items_at)?;
    let count = i32::from_be_bytes(raw.try_into().unwrap()).max(0) as usize;
    items_at
        .checked_add(count.checked_mul(4)?)?
        .checked_add(suffix)
}

impl Node {
    /// Validate the payload of one indexed node. The caller supplies its exact frame boundary.
    pub fn validate_frame(
        frame: &[u8],
        version: u8,
        expected_id: NodeId,
    ) -> Result<(), NodeDecodeError> {
        Self::check_frame(frame, version, expected_id, None, &())
    }

    pub(crate) fn validate_controlled(
        frame: &[u8],
        version: u8,
        id: NodeId,
        control: &dyn FactControl,
    ) -> Result<(), FactError> {
        Self::check_frame(frame, version, id, None, control).map_err(|e| match e {
            NodeDecodeError::Interrupted => FactError::Interrupted,
            _ => FactError::Integrity(format!("invalid referenced node {id}: {e}")),
        })
    }
    /// Check portable element limits while the allocation-free frame walker still has its
    /// physical counts. Other historical readers may consume larger valid legacy records.
    pub(crate) fn read_for_projection(
        frame: &[u8],
        version: u8,
        expected_id: NodeId,
        control: &dyn FactControl,
    ) -> Result<Node, crate::facts::FactError> {
        let error = |error| match error {
            NodeDecodeError::Interrupted => FactError::Interrupted,
            NodeDecodeError::ProjectionLimit => {
                graphite_schema::SchemaError::Limit("fields and values per item").into()
            }
            other => {
                crate::facts::FactError::Integrity(format!("invalid node {expected_id}: {other}"))
            }
        };
        Self::check_frame(
            frame,
            version,
            expected_id,
            Some(graphite_schema::MAX_ELEMENTS),
            control,
        )
        .map_err(error)?;
        Self::read(frame, 0, version).map_err(error)
    }

    /// Historical decoding policy: preserve negative-as-empty counts, header aliases,
    /// unknown-literal string fallback and the existing legacy nesting limit.
    pub(crate) fn validate_legacy_frame(
        frame: &[u8],
        version: u8,
        references: Option<&dyn FrameReferences>,
        control: &dyn FactControl,
    ) -> Result<(), NodeDecodeError> {
        // Simple method-bearing records can prove their complete physical
        // extent without walking each fixed field. No values or references
        // are inspected here, so other policies use the ordinary walker.
        if references.is_none()
            && (crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION)
                .contains(&version)
            && legacy_record::legacy_method_frame_extent(frame) == Some(frame.len())
        {
            return Ok(());
        }
        // Select once for the whole record. Structural walkers never resolve
        // references, so their generated field handlers can skip them in bulk.
        let end = if references.is_some() {
            Self::walk_legacy::<true>(frame, version, references, control)?
        } else {
            Self::walk_legacy::<false>(frame, version, None, control)?
        };
        if end != frame.len() {
            return Err(NodeDecodeError::InvalidFrame {
                offset: end,
                reason: "trailing bytes in node record",
            });
        }
        Ok(())
    }

    pub(crate) fn legacy_frame_prefix_len(
        data: &[u8],
        version: u8,
        control: &dyn FactControl,
    ) -> Result<usize, NodeDecodeError> {
        Self::walk_legacy::<false>(data, version, None, control)
    }

    fn walk_legacy<const CHECK_REFERENCES: bool>(
        data: &[u8],
        version: u8,
        references: Option<&dyn FrameReferences>,
        control: &dyn FactControl,
    ) -> Result<usize, NodeDecodeError> {
        let mut walker = NodeFrame::<CHECK_REFERENCES> {
            cursor: Cursor::new(data),
            version,
            remaining_elements: None,
            control,
            legacy: true,
            references,
            checked_strings_in_batch: 0,
        };
        if !(crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION).contains(&version)
        {
            return Err(walker.invalid("unsupported node record version"));
        }
        walker.cursor.u32()?;
        let tag = walker.cursor.u8()?;
        legacy_record::validate_fields(tag, &mut walker)?;
        Ok(walker.cursor.position())
    }

    fn check_frame(
        frame: &[u8],
        version: u8,
        expected_id: NodeId,
        remaining_elements: Option<usize>,
        control: &dyn FactControl,
    ) -> Result<(), NodeDecodeError> {
        let end = Self::walk_frame(
            frame,
            version,
            Some(expected_id),
            remaining_elements,
            control,
        )?;
        if end != frame.len() {
            return Err(NodeDecodeError::InvalidFrame {
                offset: end,
                reason: "trailing bytes in node record",
            });
        }
        Ok(())
    }

    /// Measure the first complete record in a historical sequential node stream that
    /// has no separate offset inventory. No fields are materialized.
    pub(crate) fn frame_prefix_len(
        data: &[u8],
        version: u8,
        control: &dyn FactControl,
    ) -> Result<usize, NodeDecodeError> {
        Self::walk_frame(data, version, None, None, control)
    }

    fn walk_frame(
        data: &[u8],
        version: u8,
        expected_id: Option<NodeId>,
        remaining_elements: Option<usize>,
        control: &dyn FactControl,
    ) -> Result<usize, NodeDecodeError> {
        let mut frame = NodeFrame::<false> {
            cursor: Cursor::new(data),
            version,
            remaining_elements,
            control,
            legacy: false,
            references: None,
            checked_strings_in_batch: 0,
        };
        if !(crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION).contains(&version)
        {
            return Err(frame.invalid("unsupported node record version"));
        }
        let id = frame.cursor.u32()?;
        if expected_id.is_some_and(|expected| expected != id) {
            return Err(frame.invalid("node id does not match the index"));
        }
        let tag = frame.cursor.u8()?;
        legacy_record::validate_fields(tag, &mut frame)?;
        Ok(frame.cursor.position())
    }
}

pub(super) struct NodeFrame<'a, const CHECK_REFERENCES: bool> {
    pub(super) cursor: Cursor<'a>,
    control: &'a dyn FactControl,
    pub(super) version: u8,
    remaining_elements: Option<usize>,
    pub(super) legacy: bool,
    references: Option<&'a dyn FrameReferences>,
    // Shared across fields and nested values of this record; bounded to 0..1023.
    checked_strings_in_batch: u16,
}

impl<const CHECK_REFERENCES: bool> NodeFrame<'_, CHECK_REFERENCES> {
    pub(super) fn invalid(&self, reason: &'static str) -> NodeDecodeError {
        NodeDecodeError::InvalidFrame {
            offset: self.cursor.position(),
            reason,
        }
    }

    fn count(&mut self, min_item_bytes: usize) -> Result<usize, NodeDecodeError> {
        let signed = self.cursor.i32()?;
        let count = if self.legacy {
            signed.max(0) as usize
        } else {
            usize::try_from(signed).map_err(|_| self.invalid("negative element count"))?
        };
        if count > self.cursor.remaining() / min_item_bytes {
            return Err(self.invalid("element count exceeds record boundary"));
        }
        if let Some(remaining) = &mut self.remaining_elements {
            *remaining = remaining
                .checked_sub(count)
                .ok_or(NodeDecodeError::ProjectionLimit)?;
        }
        Ok(count)
    }

    pub(super) fn string_id(&mut self) -> Result<(), NodeDecodeError> {
        self.string_ids(1)
    }

    pub(super) fn string_ids(&mut self, count: usize) -> Result<(), NodeDecodeError> {
        if let Some(references) = self.references.filter(|_| CHECK_REFERENCES) {
            for _ in 0..count {
                if self.checked_strings_in_batch == 0 {
                    self.poll()?;
                }
                references.string(self.cursor.u32()?)?;
                self.checked_strings_in_batch = (self.checked_strings_in_batch + 1) % 1024;
            }
        } else {
            self.cursor.skip(count * 4)?;
        }
        Ok(())
    }

    fn poll(&self) -> Result<(), NodeDecodeError> {
        self.control
            .checkpoint(1, 0)
            .map_err(|_| NodeDecodeError::Interrupted)
    }

    pub(super) fn optional_node(&mut self) -> Result<(), NodeDecodeError> {
        let raw = self.cursor.i32()?;
        if raw != -1 {
            if let Some(references) = self.references.filter(|_| CHECK_REFERENCES) {
                references.node(raw as u32)?;
            }
        }
        Ok(())
    }

    pub(super) fn optional_string(&mut self) -> Result<(), NodeDecodeError> {
        if self.cursor.bool()? {
            self.string_id()?;
        }
        Ok(())
    }

    #[inline]
    pub(super) fn method(&mut self) -> Result<(), NodeDecodeError> {
        if !CHECK_REFERENCES && self.legacy && self.remaining_elements.is_none() {
            // Structural legacy scans only need the extent. Check the two
            // leading IDs and count together, then the parameters and return ID.
            // Fall through on failure to keep the original error and byte offset.
            let mut cursor = self.cursor.clone();
            if let Ok(header) = cursor.bytes(12) {
                let parameters =
                    i32::from_be_bytes(header[8..].try_into().unwrap()).max(0) as usize;
                if let Some(bytes) = (parameters + 1).checked_mul(4) {
                    if cursor.skip(bytes).is_ok() {
                        self.cursor = cursor;
                        return Ok(());
                    }
                }
            }
        }
        self.string_ids(2)?;
        let count = self.count(4)?;
        self.string_ids(count)?;
        self.string_id()
    }

    pub(super) fn node_ids(&mut self) -> Result<(), NodeDecodeError> {
        let count = self.count(4)?;
        if let Some(references) = self.references.filter(|_| CHECK_REFERENCES) {
            for i in 0..count {
                if i % 1024 == 0 {
                    self.poll()?;
                }
                references.node(self.cursor.u32()?)?;
            }
        } else {
            self.cursor.skip(count * 4)?;
        }
        Ok(())
    }

    pub(super) fn values(&mut self, depth: usize) -> Result<(), NodeDecodeError> {
        let count = self.count(1)?;
        for i in 0..count {
            if i % 1024 == 0 {
                self.control
                    .checkpoint((count - i).min(1024) as u64, 0)
                    .map_err(|_| NodeDecodeError::Interrupted)?;
            }
            self.value(depth)?;
        }
        Ok(())
    }

    pub(super) fn annotation_values(&mut self) -> Result<(), NodeDecodeError> {
        let count = self.count(if self.version == 1 { 8 } else { 5 })?;
        for i in 0..count {
            if i % 1024 == 0 {
                self.control
                    .checkpoint((count - i).min(1024) as u64, 0)
                    .map_err(|_| NodeDecodeError::Interrupted)?;
            }
            self.string_id()?;
            if self.version == 1 {
                self.string_id()?;
            } else {
                self.value(0)?;
            }
        }
        Ok(())
    }
}

fn primitive_error(error: NodeDecodeError) -> FactError {
    match error {
        NodeDecodeError::ProjectionLimit => {
            graphite_schema::SchemaError::Limit("fields and values per item").into()
        }
        other => FactError::Integrity(format!("invalid legacy projection value: {other}")),
    }
}

impl MethodDesc {
    /// Bound the parameter count before constructing a portable projection's method value.
    pub(crate) fn read_for_projection(cursor: &mut Cursor<'_>) -> Result<Self, FactError> {
        let mut check = NodeFrame::<false> {
            cursor: cursor.clone(),
            control: &(),
            version: 3,
            remaining_elements: Some(graphite_schema::MAX_ELEMENTS),
            legacy: false,
            references: None,
            checked_strings_in_batch: 0,
        };
        check.method().map_err(primitive_error)?;
        Ok(Self::read(cursor)?)
    }
}

impl AnyValue {
    /// Walk the tagged union and recursive counts before allocating a projected value.
    /// A v1 annotation is a bare dictionary index and bypasses the union.
    pub(crate) fn read_for_projection(
        cursor: &mut Cursor<'_>,
        version: u8,
        annotation: bool,
    ) -> Result<Self, FactError> {
        if !(crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION).contains(&version)
        {
            return Err(FactError::Unsupported(format!(
                "legacy literal format {version}"
            )));
        }
        if annotation && version == 1 {
            return Ok(Self::read_annotation(cursor, version)?);
        }
        let mut check = NodeFrame::<false> {
            cursor: cursor.clone(),
            control: &(),
            version,
            remaining_elements: Some(graphite_schema::MAX_ELEMENTS),
            legacy: false,
            references: None,
            checked_strings_in_batch: 0,
        };
        check.value(0).map_err(primitive_error)?;
        Ok(Self::read(cursor, version)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{AnyValue, MethodDesc, NodeKind, MAX_VALUE_LIST_DEPTH};

    struct SidProbe {
        seen: std::cell::RefCell<Vec<u32>>,
        polls: std::cell::RefCell<Vec<usize>>,
        cancel_after: Option<usize>,
    }
    impl SidProbe {
        fn new(cancel_after: Option<usize>) -> Self {
            Self {
                seen: Default::default(),
                polls: Default::default(),
                cancel_after,
            }
        }
    }
    impl FrameReferences for SidProbe {
        fn string(&self, id: u32) -> Result<(), NodeDecodeError> {
            self.seen.borrow_mut().push(id);
            if id == u32::MAX {
                Err(NodeDecodeError::InvalidString(id))
            } else {
                Ok(())
            }
        }
        fn node(&self, _: u32) -> Result<(), NodeDecodeError> {
            panic!("SID-only fixture must not access node references")
        }
    }
    impl FactControl for SidProbe {
        fn checkpoint(&self, _: u64, _: u64) -> Result<(), FactError> {
            let count = self.seen.borrow().len();
            self.polls.borrow_mut().push(count);
            if self.cancel_after.is_some_and(|limit| count >= limit) {
                Err(FactError::Interrupted)
            } else {
                Ok(())
            }
        }
    }
    fn sid_frame<'a, const CHECK_REFERENCES: bool>(
        data: &'a [u8],
        probe: &'a SidProbe,
    ) -> NodeFrame<'a, CHECK_REFERENCES> {
        NodeFrame {
            cursor: Cursor::new(data),
            control: probe,
            version: 3,
            remaining_elements: None,
            legacy: true,
            references: CHECK_REFERENCES.then_some(probe as &dyn FrameReferences),
            checked_strings_in_batch: 0,
        }
    }
    fn sid_bytes(count: u32) -> Vec<u8> {
        (0..count).flat_map(u32::to_be_bytes).collect()
    }

    #[test]
    fn structural_legacy_method_preserves_extent_and_truncation_offsets() {
        let probe = SidProbe::new(Some(0));
        for count in [i32::MIN, -1, 0, 1, 3, i32::MAX] {
            let bytes: Vec<_> = [99i32, 0, 1, count, 2, 3, 4, 5, 6]
                .into_iter()
                .flat_map(i32::to_be_bytes)
                .collect();
            for end in 4..=bytes.len() {
                let data = &bytes[..end];
                let mut structural = sid_frame::<false>(data, &probe);
                let mut ordinary = sid_frame::<true>(data, &probe);
                ordinary.references = None;
                structural.cursor.skip(4).unwrap();
                ordinary.cursor.skip(4).unwrap();
                let result = structural.method().map_err(|error| error.to_string());
                let expected = ordinary.method().map_err(|error| error.to_string());
                assert_eq!(result, expected, "count={count}, length={end}");
                assert_eq!(structural.cursor.position(), ordinary.cursor.position());
            }
        }
        assert!(probe.seen.borrow().is_empty());
        assert!(probe.polls.borrow().is_empty());
    }

    #[test]
    fn sid_batches_span_fixed_helpers_and_reset_for_each_record() {
        let data = sid_bytes(2049);
        let probe = SidProbe::new(None);
        let mut frame = sid_frame::<true>(&data, &probe);
        frame.string_ids(2).unwrap();
        for _ in 0..1021 {
            frame.string_id().unwrap();
        }
        frame.string_ids(2).unwrap();
        frame.string_ids(1024).unwrap();
        assert_eq!(*probe.seen.borrow(), (0..2049).collect::<Vec<_>>());
        assert_eq!(*probe.polls.borrow(), vec![0, 1024, 2048]);
        assert_eq!(frame.cursor.position(), data.len());
        let mut next = sid_frame::<true>(&data, &probe);
        next.string_id().unwrap();
        assert_eq!(*probe.polls.borrow(), vec![0, 1024, 2048, 2049]);
        assert_eq!(probe.seen.borrow().last(), Some(&0));
    }

    #[test]
    fn sid_batch_cancellation_precedes_the_next_boundary_sid_across_helpers() {
        let data = sid_bytes(2049);
        let probe = SidProbe::new(Some(1024));
        let mut frame = sid_frame::<true>(&data, &probe);
        frame.string_ids(1023).unwrap();
        frame.string_id().unwrap();
        assert!(matches!(
            frame.string_ids(2),
            Err(NodeDecodeError::Interrupted)
        ));
        assert_eq!(*probe.seen.borrow(), (0..1024).collect::<Vec<_>>());
        assert_eq!(*probe.polls.borrow(), vec![0, 1024]);
        assert_eq!(frame.cursor.position(), 4096);
        let cancelled = SidProbe::new(Some(0));
        let mut frame = sid_frame::<true>(&data, &cancelled);
        assert!(matches!(
            frame.string_id(),
            Err(NodeDecodeError::Interrupted)
        ));
        assert_eq!(frame.cursor.position(), 0);
        assert!(cancelled.seen.borrow().is_empty());
    }

    #[test]
    fn sid_batch_checks_every_value_including_bad_ids_around_boundaries() {
        for bad in [0usize, 1023, 1024, 1025, 2048] {
            let mut data = sid_bytes(2049);
            data[bad * 4..bad * 4 + 4].copy_from_slice(&u32::MAX.to_be_bytes());
            let probe = SidProbe::new(None);
            let mut frame = sid_frame::<true>(&data, &probe);
            let result = (|| {
                frame.string_id()?;
                frame.string_ids(1023)?;
                frame.string_ids(1025)
            })();
            assert!(matches!(
                result,
                Err(NodeDecodeError::InvalidString(u32::MAX))
            ));
            assert_eq!(probe.seen.borrow().len(), bad + 1);
            assert_eq!(
                &probe.seen.borrow()[..bad],
                (0..bad as u32).collect::<Vec<_>>()
            );
            assert_eq!(frame.cursor.position(), (bad + 1) * 4);
        }
    }

    #[test]
    fn sid_batch_does_not_poll_without_a_reference_resolver() {
        let data = sid_bytes(2049);
        let probe = SidProbe::new(Some(0));
        let mut frame = sid_frame::<false>(&data, &probe);
        frame.string_id().unwrap();
        frame.string_ids(2048).unwrap();
        assert_eq!(frame.cursor.position(), data.len());
        assert!(probe.seen.borrow().is_empty());
        assert!(probe.polls.borrow().is_empty());
    }

    #[test]
    fn sid_batch_nested_strings_accumulate_without_removing_value_list_polls() {
        let mut data = sid_bytes(1023);
        // A tagged list containing two tagged string values (legacy value tag 2).
        data.extend([8, 0, 0, 0, 2, 2]);
        data.extend(1023u32.to_be_bytes());
        data.push(2);
        data.extend(1024u32.to_be_bytes());
        let probe = SidProbe::new(None);
        let mut frame = sid_frame::<true>(&data, &probe);
        frame.string_ids(1023).unwrap();
        frame.value(0).unwrap();
        assert_eq!(*probe.seen.borrow(), (0..1025).collect::<Vec<_>>());
        // Existing values() poll at list entry remains, followed by SID batch boundary.
        assert_eq!(*probe.polls.borrow(), vec![0, 1023, 1024]);
        assert_eq!(frame.cursor.position(), data.len());
    }

    #[test]
    fn sid_batch_short_callsite_keeps_first_poll_and_checks_both_method_signatures() {
        let mut data = 3u32.to_be_bytes().to_vec();
        data.push(crate::node::TAG_CALL_SITE_NODE);
        for word in [0i32, 1, 0, 2, 3, 4, 0, 5, -1, -1, 0] {
            data.extend(word.to_be_bytes());
        }
        let probe = SidProbe::new(None);
        Node::validate_legacy_frame(&data, 3, Some(&probe), &probe).unwrap();
        assert_eq!(*probe.seen.borrow(), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(*probe.polls.borrow(), vec![0]);
        let cancelled = SidProbe::new(Some(0));
        assert!(matches!(
            Node::validate_legacy_frame(&data, 3, Some(&cancelled), &cancelled),
            Err(NodeDecodeError::Interrupted)
        ));
        assert!(cancelled.seen.borrow().is_empty());
        assert_eq!(*cancelled.polls.borrow(), vec![0]);
    }

    // An independent model oracle: swapping two same-width string fields must fail.
    fn expected_kind(tag: u8, version: u8) -> NodeKind {
        let method = || MethodDesc {
            declaring_class: 0,
            name: 1,
            parameter_types: vec![2],
            return_type: 0,
        };
        match tag {
            0 => NodeKind::IntConstant(-2),
            1 => NodeKind::StringConstant(2),
            2 => NodeKind::LongConstant(-2),
            3 => NodeKind::FloatConstant(1.5),
            4 => NodeKind::DoubleConstant(1.5),
            5 => NodeKind::BooleanConstant(true),
            6 => NodeKind::NullConstant,
            7 => NodeKind::EnumConstant {
                enum_type: 0,
                enum_name: 1,
                args: vec![AnyValue::Null, AnyValue::List(vec![AnyValue::Str(2)])],
            },
            8 => NodeKind::LocalVariable {
                name: 1,
                var_type: 2,
                method: method(),
            },
            9 => NodeKind::Field {
                declaring_class: 0,
                name: 1,
                field_type: 2,
                is_static: true,
            },
            10 => NodeKind::Parameter {
                index: 3,
                param_type: 2,
                method: method(),
            },
            11 => NodeKind::Return {
                method: method(),
                actual_type: Some(2),
            },
            12 => NodeKind::CallSite {
                caller: method(),
                callee: MethodDesc {
                    declaring_class: 0,
                    name: 1,
                    parameter_types: vec![],
                    return_type: 2,
                },
                line: None,
                receiver: Some(7),
                arguments: vec![7, 8],
                ordinal: None,
            },
            13 => NodeKind::Annotation {
                name: 0,
                class_name: 1,
                member_name: 2,
                values: vec![(
                    2,
                    match version {
                        1 => AnyValue::Str(0),
                        2 => AnyValue::List(vec![AnyValue::Null, AnyValue::Str(1)]),
                        _ => AnyValue::EnumRef {
                            enum_class: 0,
                            enum_name: 1,
                        },
                    },
                )],
            },
            14 => NodeKind::ResourceValue {
                path: 0,
                key: 1,
                value: AnyValue::Null,
                format: 2,
                profile: None,
            },
            15 => NodeKind::ResourceFile {
                path: 0,
                source: 1,
                format: 2,
                profile: Some(1),
            },
            16 => NodeKind::ClassConstant(2),
            _ => panic!("unexpected fixture tag {tag}"),
        }
    }

    #[test]
    fn all_legacy_frames_validate_and_only_the_exact_frame_is_accepted() {
        let records = include_str!(
            "../../../../frontend/jvm/webgraph/src/test/resources/legacy-node-records.txt"
        );
        let mut seen = [false; 17];
        for line in records
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let mut words = line.split_whitespace();
            let version = words.next().unwrap().parse().unwrap();
            let tag: u8 = words.next().unwrap().parse().unwrap();
            let mut record = vec![0, 0, 0, 42, tag];
            for word in words {
                for chunk in word.as_bytes().as_chunks::<2>().0 {
                    record
                        .push(u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap());
                }
            }
            Node::validate_frame(&record, version, 42).unwrap();
            Node::validate_legacy_frame(&record, version, None, &()).unwrap();
            if let Some(extent) = legacy_record::legacy_method_frame_extent(&record) {
                assert_eq!(
                    extent,
                    Node::walk_legacy::<false>(&record, version, None, &()).unwrap()
                );
                assert_eq!(extent, record.len());
            }
            if version == 3 {
                Node::validate_frame(&record, 4, 42).unwrap();
                assert_eq!(
                    Node::read(&record, 0, 4).unwrap(),
                    Node::read(&record, 0, 3).unwrap()
                );
                assert!(Node::validate_frame(&record, 5, 42).is_err());
            }
            let decoded = Node::read(&record, 0, version).unwrap();
            assert_eq!(decoded.tag(), tag);
            assert_eq!(decoded.kind, expected_kind(tag, version));
            crate::node::projection::tests::check_fixture_record(&decoded, tag, version);
            seen[usize::from(tag)] = true;
            for end in 0..record.len() {
                assert!(Node::validate_frame(&record[..end], version, 42).is_err());
                assert!(Node::validate_legacy_frame(&record[..end], version, None, &()).is_err());
            }
            assert!(Node::validate_frame(&record, version, 43).is_err());
            let end = record.len();
            record.extend([0, 0, 0, 43, 6]); // Another complete record (NullConstant).
            assert_eq!(Node::frame_prefix_len(&record, version, &()).unwrap(), end);
            assert_eq!(
                Node::frame_prefix_len(&record[end..], version, &()).unwrap(),
                5
            );
            assert!(Node::validate_frame(&record, version, 42).is_err());
            assert!(Node::validate_legacy_frame(&record, version, None, &()).is_err());
        }
        assert!(seen.into_iter().all(|present| present));
    }

    #[test]
    fn every_tagged_literal_retains_its_physical_type_and_exact_bits() {
        let corpus = include_str!(
            "../../../../frontend/jvm/webgraph/src/test/resources/legacy-literal-values.txt"
        );
        for line in corpus
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let mut parts = line.split_whitespace();
            let expected = match parts.next().unwrap() {
                "i32" => AnyValue::Int(-3),
                "i64" => AnyValue::Long(4_294_967_297),
                "string" => AnyValue::Str(0),
                "f32" => AnyValue::Float(-0.0),
                "f64" => AnyValue::Double(f64::INFINITY),
                "bool" => AnyValue::Bool(true),
                "null" => AnyValue::Null,
                "enum" => AnyValue::EnumRef {
                    enum_class: 0,
                    enum_name: 1,
                },
                "list" => AnyValue::List(vec![
                    AnyValue::Null,
                    AnyValue::List(vec![]),
                    AnyValue::Str(1),
                ]),
                other => panic!("unexpected fixture kind {other}"),
            };
            let bytes: Vec<_> = parts
                .flat_map(|word| word.as_bytes().as_chunks::<2>().0.iter())
                .map(|chunk| u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap())
                .collect();
            let mut cursor = Cursor::new(&bytes);
            let read = AnyValue::read_for_projection(&mut cursor, 3, false).unwrap();
            if let AnyValue::Float(value) = read {
                assert_eq!(value.to_bits(), 0x80000000);
            }
            assert_eq!(read, expected);
            assert_eq!(cursor.remaining(), 0);
        }
    }

    #[test]
    fn metadata_projection_primitives_check_counts_tags_and_version_before_materializing() {
        // Ordinary v2 annotation fallback can interpret an unfamiliar tag as a string.
        // An explicit schema projection must not invent that meaning for unknown bytes.
        let tagged = [99, 0, 0, 0, 1];
        for annotation in [false, true] {
            assert!(
                AnyValue::read_for_projection(&mut Cursor::new(&tagged), 2, annotation).is_err()
            );
        }
        let mut legacy = Cursor::new(&[0, 0, 0, 7, 99]);
        assert_eq!(
            AnyValue::read_for_projection(&mut legacy, 1, true).unwrap(),
            AnyValue::Str(7)
        );
        assert_eq!(legacy.position(), 4);
        let count = graphite_schema::MAX_ELEMENTS + 1;
        let mut method = vec![0; 8];
        method.extend((count as i32).to_be_bytes());
        method.resize(16 + 4 * count, 0);
        let mut cursor = Cursor::new(&method);
        assert!(matches!(
            MethodDesc::read_for_projection(&mut cursor),
            Err(FactError::Schema(graphite_schema::SchemaError::Limit(_)))
        ));
        assert_eq!(cursor.position(), 0);
        let mut list = vec![8];
        list.extend((count as i32).to_be_bytes());
        list.resize(5 + count, 6);
        let mut cursor = Cursor::new(&list);
        assert!(matches!(
            AnyValue::read_for_projection(&mut cursor, 3, false),
            Err(FactError::Schema(graphite_schema::SchemaError::Limit(_)))
        ));
        assert_eq!(cursor.position(), 0);
    }

    #[test]
    fn hostile_counts_and_deep_lists_are_rejected_without_count_sized_allocations() {
        let header = [0, 0, 0, 42, 14, 0, 0, 0, 0, 0, 0, 0, 1]; // ResourceValue(path, key, ...)
        for count in [i32::MAX, -1] {
            let mut bytes = header.to_vec();
            bytes.push(8);
            bytes.extend(count.to_be_bytes());
            assert!(Node::validate_frame(&bytes, 3, 42).is_err());
            assert!(Node::read(&bytes, 0, 3).is_err());
        }
        let record = |depth| {
            let mut bytes = header.to_vec();
            for _ in 0..depth {
                bytes.extend([8, 0, 0, 0, 1]);
            }
            bytes.extend([6, 0, 0, 0, 2, 0]); // null nested value, format, no profile
            bytes
        };
        let boundary = record(MAX_VALUE_LIST_DEPTH);
        Node::validate_frame(&boundary, 3, 42).unwrap();
        assert!(matches!(
            Node::read(&boundary, 0, 3).unwrap().kind,
            NodeKind::ResourceValue { .. }
        ));
        let deep = record(MAX_VALUE_LIST_DEPTH + 1);
        assert!(Node::validate_frame(&deep, 3, 42).is_err());
        assert!(Node::read(&deep, 0, 3).is_err());
        assert!(Node::validate_frame(&record(1), 1, 42).is_err());
    }
}
