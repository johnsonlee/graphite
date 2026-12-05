// Generated from schema/legacy-public-nodes.json and schema/legacy-nodes.json.
use super::*;

#[rustfmt::skip]
pub(super) fn public_node_property(g: &Graph, node: &Node, key: &str) -> Value {
    match &node.kind {
        NodeKind::CallSite { callee: p_callee, caller: p_caller, line: p_line, ordinal: p_ordinal, .. } => match key {
            "callee_class" => s(g, p_callee.declaring_class),
            "callee_name" => s(g, p_callee.name),
            "callee_signature" => sig(g, p_callee),
            "callee_descriptor" => Value::str(p_callee.descriptor(g.strings())),
            "caller_class" => s(g, p_caller.declaring_class),
            "caller_name" => s(g, p_caller.name),
            "caller_signature" => sig(g, p_caller),
            "caller_descriptor" => Value::str(p_caller.descriptor(g.strings())),
            "line" => p_line.map(|v| Value::Int(v as i64)).unwrap_or(Value::Null),
            "ordinal" => p_ordinal.map(|v| Value::Int(v as i64)).unwrap_or(Value::Null),
            _ => Value::Null,
        },
        NodeKind::IntConstant(p_value) => match key {
            "value" => Value::Int(*p_value as i64),
            _ => Value::Null,
        },
        NodeKind::StringConstant(p_value) => match key {
            "value" => s(g, *p_value),
            _ => Value::Null,
        },
        NodeKind::LongConstant(p_value) => match key {
            "value" => Value::Int(*p_value),
            _ => Value::Null,
        },
        NodeKind::FloatConstant(p_value) => match key {
            "value" => Value::Float32(*p_value),
            _ => Value::Null,
        },
        NodeKind::DoubleConstant(p_value) => match key {
            "value" => Value::Float(*p_value),
            _ => Value::Null,
        },
        NodeKind::BooleanConstant(p_value) => match key {
            "value" => Value::Bool(*p_value),
            _ => Value::Null,
        },
        NodeKind::NullConstant => Value::Null,
        NodeKind::EnumConstant { args: p_args, enum_name: p_enum_name, enum_type: p_enum_type, .. } => match key {
            "value" => p_args.first().map(|v| any_to_value(g, v)).unwrap_or(Value::Null),
            "name" => s(g, *p_enum_name),
            "enum_type" => s(g, *p_enum_type),
            _ => Value::Null,
        },
        NodeKind::ClassConstant(p_value) => match key {
            "value" => s(g, *p_value),
            _ => Value::Null,
        },
        NodeKind::LocalVariable { method: p_method, name: p_name, var_type: p_var_type, .. } => match key {
            "name" => s(g, *p_name),
            "type" => s(g, *p_var_type),
            "method" => sig(g, p_method),
            _ => Value::Null,
        },
        NodeKind::Field { declaring_class: p_declaring_class, field_type: p_field_type, is_static: p_is_static, name: p_name, .. } => match key {
            "name" => s(g, *p_name),
            "type" => s(g, *p_field_type),
            "class" => s(g, *p_declaring_class),
            "static" => Value::Bool(*p_is_static),
            "generic_type" | "type_info" => declared_node_property(g, node, key),
            _ => Value::Null,
        },
        NodeKind::Parameter { index: p_index, method: p_method, param_type: p_param_type, .. } => match key {
            "index" => Value::Int(*p_index as i64),
            "type" => s(g, *p_param_type),
            "method" => sig(g, p_method),
            "generic_type" | "type_info" => declared_node_property(g, node, key),
            _ => Value::Null,
        },
        NodeKind::Return { actual_type: p_actual_type, method: p_method, .. } => match key {
            "method" => sig(g, p_method),
            "actual_type" => p_actual_type.map(|v| s(g, v)).unwrap_or(Value::Null),
            "generic_type" | "type_info" => declared_node_property(g, node, key),
            _ => Value::Null,
        },
        NodeKind::ResourceFile { format: p_format, path: p_path, profile: p_profile, source: p_source, .. } => match key {
            "path" => s(g, *p_path),
            "source" => s(g, *p_source),
            "format" => s(g, *p_format),
            "profile" => p_profile.map(|v| s(g, v)).unwrap_or(Value::Null),
            _ => Value::Null,
        },
        NodeKind::ResourceValue { format: p_format, key: p_key, path: p_path, profile: p_profile, value: p_value, .. } => match key {
            "path" => s(g, *p_path),
            "key" => s(g, *p_key),
            "value" => any_to_value(g, p_value),
            "format" => s(g, *p_format),
            "profile" => p_profile.map(|v| s(g, v)).unwrap_or(Value::Null),
            _ => Value::Null,
        },
        NodeKind::Annotation { class_name: p_class_name, member_name: p_member_name, name: p_name, values: p_values, .. } => match key {
            "name" => s(g, *p_name),
            "class" => s(g, *p_class_name),
            "member" => s(g, *p_member_name),
            "values" => Value::str(annotation_values_to_string(g, p_values)),
            _ => p_values.iter().find(|(k, _)| g.str(*k) == key)
                .map(|(_, v)| any_to_value(g, v)).unwrap_or(Value::Null),
        },
    }
}

#[rustfmt::skip]
pub(super) fn append_properties(
    g: &Graph, node: &Node, m: &mut IndexMap<String, Value>, include_details: bool,
) {
    match &node.kind {
        NodeKind::CallSite { callee: p_callee, caller: p_caller, line: p_line, ordinal: p_ordinal, .. } => {
            m.insert("callee_class".into(), s(g, p_callee.declaring_class));
            m.insert("callee_name".into(), s(g, p_callee.name));
            if !include_details { check_method_detail_strings(g, p_callee); }
            if include_details { m.insert("callee_signature".into(), sig(g, p_callee)); }
            if include_details { m.insert("callee_descriptor".into(), Value::str(p_callee.descriptor(g.strings()))); }
            m.insert("caller_class".into(), s(g, p_caller.declaring_class));
            m.insert("caller_name".into(), s(g, p_caller.name));
            if !include_details { check_method_detail_strings(g, p_caller); }
            if include_details { m.insert("caller_signature".into(), sig(g, p_caller)); }
            if include_details { m.insert("caller_descriptor".into(), Value::str(p_caller.descriptor(g.strings()))); }
            m.insert("line".into(), p_line.map(|v| Value::Int(v as i64)).unwrap_or(Value::Null));
            m.insert("ordinal".into(), p_ordinal.map(|v| Value::Int(v as i64)).unwrap_or(Value::Null));
        }
        NodeKind::IntConstant(p_value) => {
            m.insert("value".into(), Value::Int(*p_value as i64));
        }
        NodeKind::StringConstant(p_value) => {
            m.insert("value".into(), s(g, *p_value));
        }
        NodeKind::LongConstant(p_value) => {
            m.insert("value".into(), Value::Int(*p_value));
        }
        NodeKind::FloatConstant(p_value) => {
            m.insert("value".into(), Value::Float32(*p_value));
        }
        NodeKind::DoubleConstant(p_value) => {
            m.insert("value".into(), Value::Float(*p_value));
        }
        NodeKind::BooleanConstant(p_value) => {
            m.insert("value".into(), Value::Bool(*p_value));
        }
        NodeKind::NullConstant => {
            m.insert("value".into(), Value::Null);
        }
        NodeKind::EnumConstant { args: p_args, enum_name: p_enum_name, enum_type: p_enum_type, .. } => {
            m.insert("value".into(), p_args.first().map(|v| any_to_value(g, v)).unwrap_or(Value::Null));
            m.insert("name".into(), s(g, *p_enum_name));
            m.insert("enum_type".into(), s(g, *p_enum_type));
        }
        NodeKind::ClassConstant(p_value) => {
            m.insert("value".into(), s(g, *p_value));
        }
        NodeKind::LocalVariable { method: p_method, name: p_name, var_type: p_var_type, .. } => {
            m.insert("name".into(), s(g, *p_name));
            m.insert("type".into(), s(g, *p_var_type));
            m.insert("method".into(), sig(g, p_method));
        }
        NodeKind::Field { declaring_class: p_declaring_class, field_type: p_field_type, is_static: p_is_static, name: p_name, .. } => {
            m.insert("name".into(), s(g, *p_name));
            m.insert("type".into(), s(g, *p_field_type));
            m.insert("class".into(), s(g, *p_declaring_class));
            m.insert("static".into(), Value::Bool(*p_is_static));
        }
        NodeKind::Parameter { index: p_index, method: p_method, param_type: p_param_type, .. } => {
            m.insert("index".into(), Value::Int(*p_index as i64));
            m.insert("type".into(), s(g, *p_param_type));
            m.insert("method".into(), sig(g, p_method));
        }
        NodeKind::Return { actual_type: p_actual_type, method: p_method, .. } => {
            m.insert("method".into(), sig(g, p_method));
            m.insert("actual_type".into(), p_actual_type.map(|v| s(g, v)).unwrap_or(Value::Null));
        }
        NodeKind::ResourceFile { format: p_format, path: p_path, profile: p_profile, source: p_source, .. } => {
            m.insert("path".into(), s(g, *p_path));
            m.insert("source".into(), s(g, *p_source));
            m.insert("format".into(), s(g, *p_format));
            m.insert("profile".into(), p_profile.map(|v| s(g, v)).unwrap_or(Value::Null));
        }
        NodeKind::ResourceValue { format: p_format, key: p_key, path: p_path, profile: p_profile, value: p_value, .. } => {
            m.insert("path".into(), s(g, *p_path));
            m.insert("key".into(), s(g, *p_key));
            m.insert("value".into(), any_to_value(g, p_value));
            m.insert("format".into(), s(g, *p_format));
            m.insert("profile".into(), p_profile.map(|v| s(g, v)).unwrap_or(Value::Null));
        }
        NodeKind::Annotation { class_name: p_class_name, member_name: p_member_name, name: p_name, values: p_values, .. } => {
            m.insert("name".into(), s(g, *p_name));
            m.insert("class".into(), s(g, *p_class_name));
            m.insert("member".into(), s(g, *p_member_name));
            for (k, v) in p_values { m.insert(g.str(*k).into(), any_to_value(g, v)); }
        }
    }
}

#[rustfmt::skip]
pub(super) fn filter_display(node: &Node, m: &mut IndexMap<String, Value>) {
    m.shift_remove("callee_signature");
    m.shift_remove("callee_descriptor");
    m.shift_remove("caller_signature");
    m.shift_remove("caller_descriptor");
    if matches!(node.kind, NodeKind::LocalVariable { .. }) {
        m.shift_remove("method");
    }
}

#[rustfmt::skip]
pub fn node_labels(tag: u8) -> Vec<&'static str> {
    match tag {
        TAG_CALL_SITE_NODE => vec!["CallSiteNode"],
        TAG_INT_CONSTANT => vec!["IntConstant", "Constant"],
        TAG_STRING_CONSTANT => vec!["StringConstant", "Constant"],
        TAG_LONG_CONSTANT => vec!["LongConstant", "Constant"],
        TAG_FLOAT_CONSTANT => vec!["FloatConstant", "Constant"],
        TAG_DOUBLE_CONSTANT => vec!["DoubleConstant", "Constant"],
        TAG_BOOLEAN_CONSTANT => vec!["BooleanConstant", "Constant"],
        TAG_NULL_CONSTANT => vec!["NullConstant", "Constant"],
        TAG_ENUM_CONSTANT => vec!["EnumConstant", "Constant"],
        TAG_CLASS_CONSTANT => vec!["ClassConstant", "Constant"],
        TAG_LOCAL_VARIABLE => vec!["LocalVariable"],
        TAG_FIELD_NODE => vec!["FieldNode"],
        TAG_PARAMETER_NODE => vec!["ParameterNode"],
        TAG_RETURN_NODE => vec!["ReturnNode"],
        TAG_RESOURCE_FILE_NODE => vec!["ResourceFileNode", "ResourceFile"],
        TAG_RESOURCE_VALUE_NODE => vec!["ResourceValueNode", "ResourceValue", "Resource"],
        TAG_ANNOTATION_NODE => vec!["AnnotationNode", "Annotation"],
        _ => vec![],
    }
}

#[rustfmt::skip]
pub fn label_tags(label: &str) -> Option<Vec<u8>> {
    Some(match label.to_ascii_lowercase().as_str() {
        "callsitenode" | "callsite" => vec![TAG_CALL_SITE_NODE],
        "intconstant" => vec![TAG_INT_CONSTANT],
        "stringconstant" => vec![TAG_STRING_CONSTANT],
        "longconstant" => vec![TAG_LONG_CONSTANT],
        "floatconstant" => vec![TAG_FLOAT_CONSTANT],
        "doubleconstant" => vec![TAG_DOUBLE_CONSTANT],
        "booleanconstant" => vec![TAG_BOOLEAN_CONSTANT],
        "nullconstant" => vec![TAG_NULL_CONSTANT],
        "enumconstant" => vec![TAG_ENUM_CONSTANT],
        "classconstant" => vec![TAG_CLASS_CONSTANT],
        "localvariable" | "local" => vec![TAG_LOCAL_VARIABLE],
        "fieldnode" | "field" => vec![TAG_FIELD_NODE],
        "parameternode" | "parameter" => vec![TAG_PARAMETER_NODE],
        "returnnode" | "return" => vec![TAG_RETURN_NODE],
        "resourcefilenode" | "resourcefile" => vec![TAG_RESOURCE_FILE_NODE],
        "resourcevaluenode" | "resourcevalue" | "resource" => vec![TAG_RESOURCE_VALUE_NODE],
        "annotationnode" | "annotation" => vec![TAG_ANNOTATION_NODE],
        "constant" | "constantnode" => CONSTANT_TAGS.to_vec(),
        "node" => (0..TAG_COUNT as u8).collect(),
        _ => return None,
    })
}

pub fn is_declaration_label(label: &str) -> bool {
    matches!(label, "FieldNode" | "ParameterNode" | "ReturnNode")
}

#[rustfmt::skip]
pub(in crate::engine) fn declaration_bearing(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Field { .. } | NodeKind::Parameter { .. } | NodeKind::Return { .. })
}

// False proves fixed-key absence without decoding a node's values.
#[rustfmt::skip]
pub(in crate::engine) fn property_may_exist(tag: u8, key: &str, cross_graph: bool) -> bool {
    if matches!(key, "id" | "type") { return true; }
    if cross_graph && matches!(key, "graphId" | "elementId" | "qualifiedId") { return true; }
    match tag {
        TAG_CALL_SITE_NODE => matches!(key, "callee_class" | "callee_name" | "callee_signature" | "callee_descriptor" | "caller_class" | "caller_name" | "caller_signature" | "caller_descriptor" | "line" | "ordinal"),
        TAG_INT_CONSTANT => matches!(key, "value"),
        TAG_STRING_CONSTANT => matches!(key, "value"),
        TAG_LONG_CONSTANT => matches!(key, "value"),
        TAG_FLOAT_CONSTANT => matches!(key, "value"),
        TAG_DOUBLE_CONSTANT => matches!(key, "value"),
        TAG_BOOLEAN_CONSTANT => matches!(key, "value"),
        TAG_NULL_CONSTANT => matches!(key, "value"),
        TAG_ENUM_CONSTANT => matches!(key, "value" | "name" | "enum_type"),
        TAG_CLASS_CONSTANT => matches!(key, "value"),
        TAG_LOCAL_VARIABLE => matches!(key, "name" | "method"),
        TAG_FIELD_NODE => matches!(key, "name" | "class" | "static" | "generic_type" | "type_info"),
        TAG_PARAMETER_NODE => matches!(key, "index" | "method" | "generic_type" | "type_info"),
        TAG_RETURN_NODE => matches!(key, "method" | "actual_type" | "generic_type" | "type_info"),
        TAG_RESOURCE_FILE_NODE => matches!(key, "path" | "source" | "format" | "profile"),
        TAG_RESOURCE_VALUE_NODE => matches!(key, "path" | "key" | "value" | "format" | "profile"),
        TAG_ANNOTATION_NODE => true,
        _ => true,
    }
}
pub(super) const PUBLIC_SCALAR_ID: &str = "id";
pub(super) const PUBLIC_TYPE_FALLBACK: &str = "type";
pub(in crate::engine) const GRAPH_ID_PROPERTY: &str = "graphId";
pub(in crate::engine) const ELEMENT_ID_PROPERTY: &str = "elementId";
pub(in crate::engine) const QUALIFIED_ID_PROPERTY: &str = "qualifiedId";

#[rustfmt::skip]
pub const DECLARATION_PROPERTIES: &[(&str, &str, bool)] = &[
    ("generic_type", "String", true),
    ("type_info", "Map", true),
];

#[rustfmt::skip]
pub(super) fn node_base_keys(tag: u8) -> &'static [&'static str] {
    match tag {
        TAG_CALL_SITE_NODE => &["id", "callee_class", "callee_name", "callee_signature", "callee_descriptor", "caller_class", "caller_name", "caller_signature", "caller_descriptor", "line", "ordinal"],
        TAG_INT_CONSTANT => &["id", "value"],
        TAG_STRING_CONSTANT => &["id", "value"],
        TAG_LONG_CONSTANT => &["id", "value"],
        TAG_FLOAT_CONSTANT => &["id", "value"],
        TAG_DOUBLE_CONSTANT => &["id", "value"],
        TAG_BOOLEAN_CONSTANT => &["id", "value"],
        TAG_NULL_CONSTANT => &["id", "value"],
        TAG_ENUM_CONSTANT => &["id", "value", "name", "enum_type"],
        TAG_CLASS_CONSTANT => &["id", "value"],
        TAG_LOCAL_VARIABLE => &["id", "name", "type", "method"],
        TAG_FIELD_NODE => &["id", "name", "type", "class", "static"],
        TAG_PARAMETER_NODE => &["id", "index", "type", "method"],
        TAG_RETURN_NODE => &["id", "method", "actual_type"],
        TAG_RESOURCE_FILE_NODE => &["id", "path", "source", "format", "profile"],
        TAG_RESOURCE_VALUE_NODE => &["id", "path", "key", "value", "format", "profile"],
        TAG_ANNOTATION_NODE => &["id", "name", "class", "member"],
        _ => &[],
    }
}

#[rustfmt::skip]
pub(super) fn check_property_dependencies(node: &Node, key: &str, read: &mut super::selected::SelectedRead<'_>) -> crate::CypherResult<()> {
    match &node.kind {
        NodeKind::CallSite { callee: p_callee, caller: p_caller, .. } => match key {
            "callee_class" => read.string(p_callee.declaring_class),
            "callee_name" => read.string(p_callee.name),
            "callee_signature" => read.method(p_callee, "signature"),
            "callee_descriptor" => read.method(p_callee, "descriptor"),
            "caller_class" => read.string(p_caller.declaring_class),
            "caller_name" => read.string(p_caller.name),
            "caller_signature" => read.method(p_caller, "signature"),
            "caller_descriptor" => read.method(p_caller, "descriptor"),
            "line" => Ok(()),
            "ordinal" => Ok(()),
            _ => Ok(()),
        },
        NodeKind::IntConstant(_) => Ok(()),
        NodeKind::StringConstant(p_value) => match key {
            "value" => read.string(*p_value),
            _ => Ok(()),
        },
        NodeKind::LongConstant(_) => Ok(()),
        NodeKind::FloatConstant(_) => Ok(()),
        NodeKind::DoubleConstant(_) => Ok(()),
        NodeKind::BooleanConstant(_) => Ok(()),
        NodeKind::NullConstant => Ok(()),
        NodeKind::EnumConstant { args: p_args, enum_name: p_enum_name, enum_type: p_enum_type, .. } => match key {
            "value" => p_args.first().map_or(Ok(()), |value| read.any(value)),
            "name" => read.string(*p_enum_name),
            "enum_type" => read.string(*p_enum_type),
            _ => Ok(()),
        },
        NodeKind::ClassConstant(p_value) => match key {
            "value" => read.string(*p_value),
            _ => Ok(()),
        },
        NodeKind::LocalVariable { method: p_method, name: p_name, var_type: p_var_type, .. } => match key {
            "name" => read.string(*p_name),
            "type" => read.string(*p_var_type),
            "method" => read.method(p_method, "signature"),
            _ => Ok(()),
        },
        NodeKind::Field { declaring_class: p_declaring_class, field_type: p_field_type, name: p_name, .. } => match key {
            "name" => read.string(*p_name),
            "type" => read.string(*p_field_type),
            "class" => read.string(*p_declaring_class),
            "static" => Ok(()),
            "generic_type" | "type_info" => read.declaration(node),
            _ => Ok(()),
        },
        NodeKind::Parameter { method: p_method, param_type: p_param_type, .. } => match key {
            "index" => Ok(()),
            "type" => read.string(*p_param_type),
            "method" => read.method(p_method, "signature"),
            "generic_type" | "type_info" => read.declaration(node),
            _ => Ok(()),
        },
        NodeKind::Return { actual_type: p_actual_type, method: p_method, .. } => match key {
            "method" => read.method(p_method, "signature"),
            "actual_type" => p_actual_type.map_or(Ok(()), |id| read.string(id)),
            "generic_type" | "type_info" => read.declaration(node),
            _ => Ok(()),
        },
        NodeKind::ResourceFile { format: p_format, path: p_path, profile: p_profile, source: p_source, .. } => match key {
            "path" => read.string(*p_path),
            "source" => read.string(*p_source),
            "format" => read.string(*p_format),
            "profile" => p_profile.map_or(Ok(()), |id| read.string(id)),
            _ => Ok(()),
        },
        NodeKind::ResourceValue { format: p_format, key: p_key, path: p_path, profile: p_profile, value: p_value, .. } => match key {
            "path" => read.string(*p_path),
            "key" => read.string(*p_key),
            "value" => read.any(p_value),
            "format" => read.string(*p_format),
            "profile" => p_profile.map_or(Ok(()), |id| read.string(id)),
            _ => Ok(()),
        },
        NodeKind::Annotation { class_name: p_class_name, member_name: p_member_name, name: p_name, values: p_values, .. } => match key {
            "name" => read.string(*p_name),
            "class" => read.string(*p_class_name),
            "member" => read.string(*p_member_name),
            "values" => read.annotations(p_values, None),
            _ => read.annotations(p_values, Some(key)),
        },
    }
}
