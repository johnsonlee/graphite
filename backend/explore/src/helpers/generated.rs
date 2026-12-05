// Generated from schema/legacy-public-nodes.json, legacy-nodes.json and legacy-edges.json.
use super::*;

pub(super) const DECLARATION_KEYS: &[&str] = &["generic_type", "type_info"];

#[rustfmt::skip]
pub fn node_to_map(g: &Graph, node: &Node) -> J {
    let mut m = Map::new();
    match &node.kind {
        NodeKind::CallSite { callee: p_callee, caller: p_caller, .. } => {
            m.insert("type".into(), json!("CallSiteNode"));
            m.insert("id".into(), json!(node.id));
            m.insert("caller".into(), json!(p_caller.signature(g.strings())));
            m.insert("callee".into(), json!(p_callee.signature(g.strings())));
            m.insert("label".into(), json!(format!("{}.{}", simple_name(g.str(p_callee.declaring_class)), g.str(p_callee.name))));
        }
        NodeKind::IntConstant(p_value) => {
            m.insert("type".into(), json!("IntConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("value".into(), json!(p_value));
            m.insert("label".into(), json!(p_value.to_string()));
        }
        NodeKind::StringConstant(p_value) => {
            m.insert("type".into(), json!("StringConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("value".into(), json!(g.str(*p_value)));
            m.insert("label".into(), json!(format!("\"{}\"", g.str(*p_value))));
        }
        NodeKind::LongConstant(p_value) => {
            m.insert("type".into(), json!("LongConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("value".into(), json!(p_value));
            m.insert("label".into(), json!(format!("{}L", p_value)));
        }
        NodeKind::FloatConstant(p_value) => {
            m.insert("type".into(), json!("FloatConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("value".into(), json!(f64::from(*p_value)));
            m.insert("label".into(), json!(format!("{}f", graphite_cypher::semantics::java_float_to_string(*p_value))));
        }
        NodeKind::DoubleConstant(p_value) => {
            m.insert("type".into(), json!("DoubleConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("value".into(), json!(p_value));
            m.insert("label".into(), json!(format!("{}d", graphite_cypher::semantics::java_double_to_string(*p_value))));
        }
        NodeKind::BooleanConstant(p_value) => {
            m.insert("type".into(), json!("BooleanConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("value".into(), json!(p_value));
            m.insert("label".into(), json!(p_value.to_string()));
        }
        NodeKind::NullConstant => {
            m.insert("type".into(), json!("NullConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("label".into(), json!("null"));
        }
        NodeKind::EnumConstant { enum_name: p_enum_name, enum_type: p_enum_type, .. } => {
            m.insert("type".into(), json!("EnumConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("enumType".into(), json!(g.str(*p_enum_type)));
            m.insert("enumName".into(), json!(g.str(*p_enum_name)));
            m.insert("label".into(), json!(format!("{}.{}", simple_name(g.str(*p_enum_type)), g.str(*p_enum_name))));
        }
        NodeKind::ClassConstant(p_value) => {
            m.insert("type".into(), json!("ClassConstant"));
            m.insert("id".into(), json!(node.id));
            m.insert("value".into(), json!(g.str(*p_value)));
            m.insert("label".into(), json!(format!("{}.class", simple_name(&class_literal_type_name(g.str(*p_value))))));
        }
        NodeKind::LocalVariable { method: p_method, name: p_name, var_type: p_var_type, .. } => {
            m.insert("type".into(), json!("LocalVariable"));
            m.insert("id".into(), json!(node.id));
            m.insert("name".into(), json!(g.str(*p_name)));
            m.insert("varType".into(), json!(g.str(*p_var_type)));
            m.insert("method".into(), json!(p_method.signature(g.strings())));
            m.insert("label".into(), json!(g.str(*p_name)));
        }
        NodeKind::Field { declaring_class: p_declaring_class, field_type: p_field_type, name: p_name, .. } => {
            m.insert("type".into(), json!("FieldNode"));
            m.insert("id".into(), json!(node.id));
            m.insert("class".into(), json!(g.str(*p_declaring_class)));
            m.insert("name".into(), json!(g.str(*p_name)));
            m.insert("fieldType".into(), json!(g.str(*p_field_type)));
            m.insert("label".into(), json!(format!("{}.{}", simple_name(g.str(*p_declaring_class)), g.str(*p_name))));
            declared_fields(g, node, &mut m);
        }
        NodeKind::Parameter { index: p_index, method: p_method, param_type: p_param_type, .. } => {
            m.insert("type".into(), json!("ParameterNode"));
            m.insert("id".into(), json!(node.id));
            m.insert("index".into(), json!(p_index));
            m.insert("paramType".into(), json!(g.str(*p_param_type)));
            m.insert("method".into(), json!(p_method.signature(g.strings())));
            m.insert("label".into(), json!(format!("param#{}", p_index)));
            declared_fields(g, node, &mut m);
        }
        NodeKind::Return { method: p_method, .. } => {
            m.insert("type".into(), json!("ReturnNode"));
            m.insert("id".into(), json!(node.id));
            m.insert("method".into(), json!(p_method.signature(g.strings())));
            m.insert("label".into(), json!("return"));
            declared_fields(g, node, &mut m);
        }
        NodeKind::ResourceFile { format: p_format, path: p_path, profile: p_profile, source: p_source, .. } => {
            m.insert("type".into(), json!("ResourceFileNode"));
            m.insert("id".into(), json!(node.id));
            m.insert("path".into(), json!(g.str(*p_path)));
            m.insert("source".into(), json!(g.str(*p_source)));
            m.insert("format".into(), json!(g.str(*p_format)));
            put(&mut m, "profile", json!(p_profile.map(|id| g.str(id))));
            m.insert("label".into(), json!(g.str(*p_path)));
        }
        NodeKind::ResourceValue { format: p_format, key: p_key, path: p_path, profile: p_profile, value: p_value, .. } => {
            m.insert("type".into(), json!("ResourceValueNode"));
            m.insert("id".into(), json!(node.id));
            m.insert("path".into(), json!(g.str(*p_path)));
            m.insert("key".into(), json!(g.str(*p_key)));
            put(&mut m, "value", any_json(g, p_value));
            m.insert("format".into(), json!(g.str(*p_format)));
            put(&mut m, "profile", json!(p_profile.map(|id| g.str(id))));
            m.insert("label".into(), json!(format!("{}={}", g.str(*p_key), graphite_cypher::engine::props::any_to_kotlin_string(g, p_value))));
        }
        NodeKind::Annotation { class_name: p_class_name, member_name: p_member_name, name: p_name, values: p_values, .. } => {
            m.insert("type".into(), json!("AnnotationNode"));
            m.insert("id".into(), json!(node.id));
            m.insert("name".into(), json!(g.str(*p_name)));
            m.insert("class".into(), json!(g.str(*p_class_name)));
            m.insert("member".into(), json!(g.str(*p_member_name)));
            m.insert("label".into(), json!(format!("@{}", simple_name(g.str(*p_name)))));
            for (k, v) in p_values {
                put(&mut m, g.str(*k), any_json(g, v));
            }
        }
    }
    J::Object(m)
}

#[rustfmt::skip]
pub fn edge_to_map(e: &Edge) -> J {
    let mut m = Map::new();
    m.insert("from".into(), json!(e.from));
    m.insert("to".into(), json!(e.to));
    m.insert("type".into(), json!(e.rest_type()));
    match e.family() {
        EdgeFamily::DataFlow => {
            put(&mut m, "kind", json!(e.kind_name()));
        }
        EdgeFamily::Call => {
            put(&mut m, "virtual", json!(e.is_virtual()));
            put(&mut m, "dynamic", json!(e.is_dynamic()));
        }
        EdgeFamily::Type => {
            put(&mut m, "kind", json!(e.kind_name()));
        }
        EdgeFamily::ControlFlow => {
            put(&mut m, "kind", json!(e.kind_name()));
        }
        EdgeFamily::Resource => {
            put(&mut m, "kind", json!(e.kind_name()));
        }
    }
    J::Object(m)
}
