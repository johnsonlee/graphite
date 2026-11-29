// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
use super::*;

pub(super) fn project_kind(
    cx: &impl ProjectionContext,
    node: &Node,
    mut put: impl FnMut(&str, Value),
) -> Result<(), FactError> {
    match &node.kind {
        NodeKind::IntConstant(value) => {
            put("value", Value::I32(*value));
        }
        NodeKind::StringConstant(value) => {
            put("value", text(cx, *value)?);
        }
        NodeKind::LongConstant(value) => {
            put("value", Value::I64(*value));
        }
        NodeKind::FloatConstant(value) => {
            put("value", Value::F32(value.to_bits()));
        }
        NodeKind::DoubleConstant(value) => {
            put("value", Value::F64(value.to_bits()));
        }
        NodeKind::BooleanConstant(value) => {
            put("value", Value::Bool(*value));
        }
        NodeKind::NullConstant => {
            put("value", Value::Null);
        }
        NodeKind::EnumConstant {
            enum_type,
            enum_name,
            args,
        } => {
            put("enum_type", text(cx, *enum_type)?);
            put("enum_name", text(cx, *enum_name)?);
            put("constructor_arguments", literal_list(cx, args)?);
        }
        NodeKind::LocalVariable {
            name,
            var_type,
            method,
        } => {
            put("name", text(cx, *name)?);
            put("type", text(cx, *var_type)?);
            put("method", method_value(cx, method)?);
        }
        NodeKind::Field {
            declaring_class,
            name,
            field_type,
            is_static,
        } => {
            put(
                "descriptor",
                field_value(cx, *declaring_class, *name, *field_type)?,
            );
            put("is_static", Value::Bool(*is_static));
        }
        NodeKind::Parameter {
            index,
            param_type,
            method,
        } => {
            put("index", Value::I32(*index));
            put("type", text(cx, *param_type)?);
            put("method", method_value(cx, method)?);
        }
        NodeKind::Return {
            method,
            actual_type,
        } => {
            put("method", method_value(cx, method)?);
            if let Some(v) = actual_type {
                put("actual_type", text(cx, *v)?);
            }
        }
        NodeKind::CallSite {
            caller,
            callee,
            line,
            receiver,
            arguments,
            ..
        } => {
            put("caller", method_value(cx, caller)?);
            put("callee", method_value(cx, callee)?);
            if let Some(v) = line {
                put("line_number", Value::I32(*v));
            }
            if let Some(v) = receiver {
                put("receiver", checked_node(cx, *v)?);
            }
            put("arguments", node_list(cx, arguments)?);
            let (ordinal, origin) = cx.call_site_metadata(node.id)?;
            verify_origin(ordinal, origin)?;
            if let Some(v) = ordinal.as_ref() {
                put("ordinal", Value::I32(*v));
            }
            if let Some(v) = origin.as_ref() {
                put("origin", checked_node(cx, *v)?);
            }
        }
        NodeKind::Annotation {
            name,
            class_name,
            member_name,
            values,
        } => {
            put("name", text(cx, *name)?);
            put("class_name", text(cx, *class_name)?);
            put("member_name", text(cx, *member_name)?);
            put("attributes", attributes(cx, values)?);
        }
        NodeKind::ResourceValue {
            path,
            key,
            value,
            format,
            profile,
        } => {
            put("path", text(cx, *path)?);
            put("key", text(cx, *key)?);
            put("value", literal(cx, value)?);
            put("format", text(cx, *format)?);
            if let Some(v) = profile {
                put("profile", text(cx, *v)?);
            }
        }
        NodeKind::ResourceFile {
            path,
            source,
            format,
            profile,
        } => {
            put("path", text(cx, *path)?);
            put("source", text(cx, *source)?);
            put("format", text(cx, *format)?);
            if let Some(v) = profile {
                put("profile", text(cx, *v)?);
            }
        }
        NodeKind::ClassConstant(value) => {
            put("descriptor", text(cx, *value)?);
        }
    }
    Ok(())
}
