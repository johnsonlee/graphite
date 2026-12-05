// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
use super::RawStringField;
use crate::node::*;

#[rustfmt::skip]
pub const RAW_STRING_FIELDS: &[RawStringField] = &[
    RawStringField { tag: TAG_STRING_CONSTANT, property: "value", offset: 0 },
    RawStringField { tag: TAG_ENUM_CONSTANT, property: "enum_type", offset: 0 },
    RawStringField { tag: TAG_ENUM_CONSTANT, property: "name", offset: 4 },
    RawStringField { tag: TAG_LOCAL_VARIABLE, property: "name", offset: 0 },
    RawStringField { tag: TAG_LOCAL_VARIABLE, property: "type", offset: 4 },
    RawStringField { tag: TAG_FIELD_NODE, property: "class", offset: 0 },
    RawStringField { tag: TAG_FIELD_NODE, property: "name", offset: 4 },
    RawStringField { tag: TAG_FIELD_NODE, property: "type", offset: 8 },
    RawStringField { tag: TAG_PARAMETER_NODE, property: "type", offset: 4 },
    RawStringField { tag: TAG_RESOURCE_FILE_NODE, property: "path", offset: 0 },
    RawStringField { tag: TAG_RESOURCE_FILE_NODE, property: "source", offset: 4 },
    RawStringField { tag: TAG_RESOURCE_FILE_NODE, property: "format", offset: 8 },
    RawStringField { tag: TAG_RESOURCE_VALUE_NODE, property: "path", offset: 0 },
    RawStringField { tag: TAG_RESOURCE_VALUE_NODE, property: "key", offset: 4 },
    RawStringField { tag: TAG_ANNOTATION_NODE, property: "name", offset: 0 },
    RawStringField { tag: TAG_ANNOTATION_NODE, property: "class", offset: 4 },
    RawStringField { tag: TAG_ANNOTATION_NODE, property: "member", offset: 8 },
    RawStringField { tag: TAG_CLASS_CONSTANT, property: "value", offset: 0 },
];
