// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
use super::*;

pub(super) fn record_tag(kind: &NodeKind) -> u8 {
    match kind {
        NodeKind::IntConstant(_) => TAG_INT_CONSTANT,
        NodeKind::StringConstant(_) => TAG_STRING_CONSTANT,
        NodeKind::LongConstant(_) => TAG_LONG_CONSTANT,
        NodeKind::FloatConstant(_) => TAG_FLOAT_CONSTANT,
        NodeKind::DoubleConstant(_) => TAG_DOUBLE_CONSTANT,
        NodeKind::BooleanConstant(_) => TAG_BOOLEAN_CONSTANT,
        NodeKind::NullConstant => TAG_NULL_CONSTANT,
        NodeKind::EnumConstant { .. } => TAG_ENUM_CONSTANT,
        NodeKind::LocalVariable { .. } => TAG_LOCAL_VARIABLE,
        NodeKind::Field { .. } => TAG_FIELD_NODE,
        NodeKind::Parameter { .. } => TAG_PARAMETER_NODE,
        NodeKind::Return { .. } => TAG_RETURN_NODE,
        NodeKind::CallSite { .. } => TAG_CALL_SITE_NODE,
        NodeKind::Annotation { .. } => TAG_ANNOTATION_NODE,
        NodeKind::ResourceValue { .. } => TAG_RESOURCE_VALUE_NODE,
        NodeKind::ResourceFile { .. } => TAG_RESOURCE_FILE_NODE,
        NodeKind::ClassConstant(_) => TAG_CLASS_CONSTANT,
    }
}

pub(super) fn read_kind(
    tag: u8,
    c: &mut Cursor<'_>,
    version: u8,
) -> Result<NodeKind, NodeDecodeError> {
    Ok(match tag {
        TAG_INT_CONSTANT => NodeKind::IntConstant(c.i32()?),
        TAG_STRING_CONSTANT => NodeKind::StringConstant(c.u32()?),
        TAG_LONG_CONSTANT => NodeKind::LongConstant(c.i64()?),
        TAG_FLOAT_CONSTANT => NodeKind::FloatConstant(c.f32()?),
        TAG_DOUBLE_CONSTANT => NodeKind::DoubleConstant(c.f64()?),
        TAG_BOOLEAN_CONSTANT => NodeKind::BooleanConstant(c.bool()?),
        TAG_NULL_CONSTANT => NodeKind::NullConstant,
        TAG_ENUM_CONSTANT => NodeKind::EnumConstant {
            enum_type: c.u32()?,
            enum_name: c.u32()?,
            args: read_list(c, 1, |c| AnyValue::read(c, version))?,
        },
        TAG_LOCAL_VARIABLE => NodeKind::LocalVariable {
            name: c.u32()?,
            var_type: c.u32()?,
            method: MethodDesc::read(c)?,
        },
        TAG_FIELD_NODE => NodeKind::Field {
            declaring_class: c.u32()?,
            name: c.u32()?,
            field_type: c.u32()?,
            is_static: c.bool()?,
        },
        TAG_PARAMETER_NODE => NodeKind::Parameter {
            index: c.i32()?,
            param_type: c.u32()?,
            method: MethodDesc::read(c)?,
        },
        TAG_RETURN_NODE => NodeKind::Return {
            method: MethodDesc::read(c)?,
            actual_type: read_optional_string(c)?,
        },
        TAG_CALL_SITE_NODE => NodeKind::CallSite {
            caller: MethodDesc::read(c)?,
            callee: MethodDesc::read(c)?,
            line: read_sentinel_i32(c)?,
            receiver: read_sentinel_i32(c)?.map(|id| id as NodeId),
            arguments: read_list(c, 4, |c| c.u32())?,
            ordinal: None,
        },
        TAG_ANNOTATION_NODE => NodeKind::Annotation {
            name: c.u32()?,
            class_name: c.u32()?,
            member_name: c.u32()?,
            values: read_list(c, 5, |c| {
                Ok((c.u32()?, AnyValue::read_annotation(c, version)?))
            })?,
        },
        TAG_RESOURCE_VALUE_NODE => NodeKind::ResourceValue {
            path: c.u32()?,
            key: c.u32()?,
            value: AnyValue::read(c, version)?,
            format: c.u32()?,
            profile: read_optional_string(c)?,
        },
        TAG_RESOURCE_FILE_NODE => NodeKind::ResourceFile {
            path: c.u32()?,
            source: c.u32()?,
            format: c.u32()?,
            profile: read_optional_string(c)?,
        },
        TAG_CLASS_CONSTANT => NodeKind::ClassConstant(c.u32()?),
        other => return Err(NodeDecodeError::UnknownTag(other)),
    })
}

pub(crate) fn read_kind_bounded(
    c: &mut Cursor<'_>,
    tag: u8,
    method: impl Fn(&mut Cursor<'_>) -> Option<MethodDesc>,
) -> Option<NodeKind> {
    Some(match tag {
        TAG_FIELD_NODE => NodeKind::Field {
            declaring_class: c.u32().ok()?,
            name: c.u32().ok()?,
            field_type: c.u32().ok()?,
            is_static: c.bool().ok()?,
        },
        TAG_PARAMETER_NODE => NodeKind::Parameter {
            index: c.i32().ok()?,
            param_type: c.u32().ok()?,
            method: method(c)?,
        },
        TAG_RETURN_NODE => NodeKind::Return {
            method: method(c)?,
            actual_type: read_optional_string(c).ok()?,
        },
        _ => return None,
    })
}

pub(super) fn validate_fields<const CHECK_REFERENCES: bool>(
    tag: u8,
    frame: &mut NodeFrame<'_, CHECK_REFERENCES>,
) -> Result<(), NodeDecodeError> {
    match tag {
        TAG_INT_CONSTANT => {
            frame.cursor.skip(4)?;
        }
        TAG_STRING_CONSTANT => {
            frame.string_id()?;
        }
        TAG_LONG_CONSTANT => {
            frame.cursor.skip(8)?;
        }
        TAG_FLOAT_CONSTANT => {
            frame.cursor.skip(4)?;
        }
        TAG_DOUBLE_CONSTANT => {
            frame.cursor.skip(8)?;
        }
        TAG_BOOLEAN_CONSTANT => {
            frame.cursor.skip(1)?;
        }
        TAG_NULL_CONSTANT => {}
        TAG_ENUM_CONSTANT => {
            frame.string_id()?;
            frame.string_id()?;
            frame.values(0)?;
        }
        TAG_LOCAL_VARIABLE => {
            frame.string_id()?;
            frame.string_id()?;
            frame.method()?;
        }
        TAG_FIELD_NODE => {
            frame.string_ids(3)?;
            frame.cursor.skip(1)?;
        }
        TAG_PARAMETER_NODE => {
            frame.cursor.skip(4)?;
            frame.string_id()?;
            frame.method()?;
        }
        TAG_RETURN_NODE => {
            frame.method()?;
            frame.optional_string()?;
        }
        TAG_CALL_SITE_NODE => {
            frame.method()?;
            frame.method()?;
            frame.cursor.skip(4)?;
            frame.optional_node()?;
            frame.node_ids()?;
        }
        TAG_ANNOTATION_NODE => {
            frame.string_id()?;
            frame.string_id()?;
            frame.string_id()?;
            frame.annotation_values()?;
        }
        TAG_RESOURCE_VALUE_NODE => {
            frame.string_id()?;
            frame.string_id()?;
            frame.value(0)?;
            frame.string_id()?;
            frame.optional_string()?;
        }
        TAG_RESOURCE_FILE_NODE => {
            frame.string_id()?;
            frame.string_id()?;
            frame.string_id()?;
            frame.optional_string()?;
        }
        TAG_CLASS_CONSTANT => {
            frame.string_id()?;
        }
        other => return Err(NodeDecodeError::UnknownTag(other)),
    }
    Ok(())
}

#[inline]
pub(super) fn legacy_method_frame_extent(frame: &[u8]) -> Option<usize> {
    use super::frame::legacy_counted_field_end;
    match *frame.get(NODE_HEADER_BYTES - 1)? {
        TAG_LOCAL_VARIABLE | TAG_PARAMETER_NODE => {
            let pos = NODE_HEADER_BYTES.checked_add(8)?;
            let pos = legacy_counted_field_end(frame, pos, 8, 4)?;
            Some(pos)
        }
        TAG_RETURN_NODE => {
            let pos = legacy_counted_field_end(frame, NODE_HEADER_BYTES, 8, 4)?;
            let pos = pos.checked_add(if *frame.get(pos)? == 0 { 1 } else { 5 })?;
            Some(pos)
        }
        TAG_CALL_SITE_NODE => {
            let pos = legacy_counted_field_end(frame, NODE_HEADER_BYTES, 8, 4)?;
            let pos = legacy_counted_field_end(frame, pos, 8, 4)?;
            let pos = pos.checked_add(8)?;
            let pos = legacy_counted_field_end(frame, pos, 0, 0)?;
            Some(pos)
        }
        _ => None,
    }
}

// Method fields derive from TYPES["method"] in schema/legacy_semantic_projections.py.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodStringField {
    DeclaringClass,
    Name,
    ParameterTypes,
    ReturnType,
}

impl MethodDesc {
    pub(crate) fn visit_string_ids<E>(
        &self,
        mut selected: impl FnMut(MethodStringField) -> bool,
        mut visit: impl FnMut(StrId) -> Result<(), E>,
    ) -> Result<(), E> {
        if selected(MethodStringField::DeclaringClass) {
            visit(self.declaring_class)?;
        }
        if selected(MethodStringField::Name) {
            visit(self.name)?;
        }
        if selected(MethodStringField::ParameterTypes) {
            for &id in &self.parameter_types {
                visit(id)?;
            }
        }
        if selected(MethodStringField::ReturnType) {
            visit(self.return_type)?;
        }
        Ok(())
    }
}
