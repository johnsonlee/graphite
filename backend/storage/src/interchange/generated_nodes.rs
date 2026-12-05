// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
use super::{JsonNodeFields, Method};
use crate::node::*;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all_fields = "camelCase")]
pub(super) enum InputNode {
    IntConstant {
        value: i32,
    },
    StringConstant {
        value: String,
    },
    DoubleConstant {
        value: f64,
    },
    BooleanConstant {
        value: bool,
    },
    NullConstant,
    ClassConstant {
        value: String,
    },
    LocalVariable {
        name: String,
        var_type: String,
        method: Method,
    },
    Field {
        declaring_class: String,
        name: String,
        field_type: String,
        is_static: bool,
    },
    Parameter {
        index: i32,
        param_type: String,
        method: Method,
    },
    Return {
        method: Method,
        actual_type: Option<String>,
    },
    CallSite {
        caller: Method,
        callee: Method,
        line: Option<i32>,
        receiver: Option<u32>,
        arguments: Vec<u32>,
    },
}

#[rustfmt::skip]
impl InputNode {
    pub(super) fn tag(&self) -> u8 {
        match self {
            Self::IntConstant { .. } => TAG_INT_CONSTANT,
            Self::StringConstant { .. } => TAG_STRING_CONSTANT,
            Self::DoubleConstant { .. } => TAG_DOUBLE_CONSTANT,
            Self::BooleanConstant { .. } => TAG_BOOLEAN_CONSTANT,
            Self::NullConstant => TAG_NULL_CONSTANT,
            Self::ClassConstant { .. } => TAG_CLASS_CONSTANT,
            Self::LocalVariable { .. } => TAG_LOCAL_VARIABLE,
            Self::Field { .. } => TAG_FIELD_NODE,
            Self::Parameter { .. } => TAG_PARAMETER_NODE,
            Self::Return { .. } => TAG_RETURN_NODE,
            Self::CallSite { .. } => TAG_CALL_SITE_NODE,
        }
    }

    pub(super) fn visit<'a>(&'a self, fields: &mut impl JsonNodeFields<'a>) {
        match self {
            Self::IntConstant { value } => {
                fields.integer(*value);
            }
            Self::StringConstant { value } => {
                fields.string(value);
            }
            Self::DoubleConstant { value } => {
                fields.double(*value);
            }
            Self::BooleanConstant { value } => {
                fields.boolean(*value);
            }
            Self::NullConstant => {},
            Self::ClassConstant { value } => {
                fields.string(value);
            }
            Self::LocalVariable { name, var_type, method } => {
                fields.string(name);
                fields.string(var_type);
                fields.method(method);
            }
            Self::Field { declaring_class, name, field_type, is_static } => {
                fields.string(declaring_class);
                fields.string(name);
                fields.string(field_type);
                fields.boolean(*is_static);
            }
            Self::Parameter { index, param_type, method } => {
                fields.integer(*index);
                fields.string(param_type);
                fields.method(method);
            }
            Self::Return { method, actual_type } => {
                fields.method(method);
                fields.optional_string(actual_type.as_deref());
            }
            Self::CallSite { caller, callee, line, receiver, arguments } => {
                fields.method(caller);
                fields.method(callee);
                fields.integer(line.unwrap_or(-1));
                fields.integer(receiver.map_or(-1, |id| id as i32));
                fields.node_ids(arguments);
            }
        }
    }
}
