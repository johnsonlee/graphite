//! Validate one bounded node record without constructing its model or allocating from its counts.

use super::{legacy_record, AnyValue, Cursor, MethodDesc, Node, NodeDecodeError, NodeId};
use crate::facts::{FactControl, FactError};

/// Checks semantic references without materializing a node or portable fact.
pub(crate) trait FrameReferences {
    fn string(&self, id: u32) -> Result<(), NodeDecodeError>;
    fn node(&self, id: u32) -> Result<(), NodeDecodeError>;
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
        let end = Self::walk_legacy(frame, version, references, control)?;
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
        Self::walk_legacy(data, version, None, control)
    }

    fn walk_legacy(
        data: &[u8],
        version: u8,
        references: Option<&dyn FrameReferences>,
        control: &dyn FactControl,
    ) -> Result<usize, NodeDecodeError> {
        let mut walker = NodeFrame {
            cursor: Cursor::new(data),
            version,
            remaining_elements: None,
            control,
            legacy: true,
            references,
        };
        if !(1..=3).contains(&version) {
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
        let mut frame = NodeFrame {
            cursor: Cursor::new(data),
            version,
            remaining_elements,
            control,
            legacy: false,
            references: None,
        };
        if !(1..=3).contains(&version) {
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

pub(super) struct NodeFrame<'a> {
    pub(super) cursor: Cursor<'a>,
    control: &'a dyn FactControl,
    pub(super) version: u8,
    remaining_elements: Option<usize>,
    pub(super) legacy: bool,
    references: Option<&'a dyn FrameReferences>,
}

impl NodeFrame<'_> {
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
        if let Some(references) = self.references {
            for i in 0..count {
                if i % 1024 == 0 {
                    self.poll()?;
                }
                references.string(self.cursor.u32()?)?;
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
            if let Some(references) = self.references {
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

    pub(super) fn method(&mut self) -> Result<(), NodeDecodeError> {
        self.string_ids(2)?;
        let count = self.count(4)?;
        self.string_ids(count)?;
        self.string_id()
    }

    pub(super) fn node_ids(&mut self) -> Result<(), NodeDecodeError> {
        let count = self.count(4)?;
        if let Some(references) = self.references {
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
        let mut check = NodeFrame {
            cursor: cursor.clone(),
            control: &(),
            version: 3,
            remaining_elements: Some(graphite_schema::MAX_ELEMENTS),
            legacy: false,
            references: None,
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
        if !(1..=3).contains(&version) {
            return Err(FactError::Unsupported(format!(
                "legacy literal format {version}"
            )));
        }
        if annotation && version == 1 {
            return Ok(Self::read_annotation(cursor, version)?);
        }
        let mut check = NodeFrame {
            cursor: cursor.clone(),
            control: &(),
            version,
            remaining_elements: Some(graphite_schema::MAX_ELEMENTS),
            legacy: false,
            references: None,
        };
        check.value(0).map_err(primitive_error)?;
        Ok(Self::read(cursor, version)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{AnyValue, MethodDesc, NodeKind, MAX_VALUE_LIST_DEPTH};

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
            let decoded = Node::read(&record, 0, version).unwrap();
            assert_eq!(decoded.tag(), tag);
            assert_eq!(decoded.kind, expected_kind(tag, version));
            crate::node::projection::tests::check_fixture_record(&decoded, tag, version);
            seen[usize::from(tag)] = true;
            for end in 0..record.len() {
                assert!(Node::validate_frame(&record[..end], version, 42).is_err());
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
