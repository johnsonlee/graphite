// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.

/// Indexed call-site string properties in the persisted index column order.
pub const CALL_SITE_PROPERTY_NAMES: [&str; 4] =
    ["caller_class", "caller_name", "callee_class", "callee_name"];

pub const TAG_INT_CONSTANT: u8 = 0;
pub const TAG_STRING_CONSTANT: u8 = 1;
pub const TAG_LONG_CONSTANT: u8 = 2;
pub const TAG_FLOAT_CONSTANT: u8 = 3;
pub const TAG_DOUBLE_CONSTANT: u8 = 4;
pub const TAG_BOOLEAN_CONSTANT: u8 = 5;
pub const TAG_NULL_CONSTANT: u8 = 6;
pub const TAG_ENUM_CONSTANT: u8 = 7;
pub const TAG_LOCAL_VARIABLE: u8 = 8;
pub const TAG_FIELD_NODE: u8 = 9;
pub const TAG_PARAMETER_NODE: u8 = 10;
pub const TAG_RETURN_NODE: u8 = 11;
pub const TAG_CALL_SITE_NODE: u8 = 12;
pub const TAG_ANNOTATION_NODE: u8 = 13;
pub const TAG_RESOURCE_VALUE_NODE: u8 = 14;
pub const TAG_RESOURCE_FILE_NODE: u8 = 15;
pub const TAG_CLASS_CONSTANT: u8 = 16;
pub const TAG_COUNT: usize = 17;

/// Legacy literal constants, in tag order. ResourceValueNode is a separate projection.
pub const CONSTANT_TAGS: [u8; 9] = [
    TAG_INT_CONSTANT,
    TAG_STRING_CONSTANT,
    TAG_LONG_CONSTANT,
    TAG_FLOAT_CONSTANT,
    TAG_DOUBLE_CONSTANT,
    TAG_BOOLEAN_CONSTANT,
    TAG_NULL_CONSTANT,
    TAG_ENUM_CONSTANT,
    TAG_CLASS_CONSTANT,
];

pub fn is_constant_tag(tag: u8) -> bool {
    matches!(
        tag,
        TAG_INT_CONSTANT
            | TAG_STRING_CONSTANT
            | TAG_LONG_CONSTANT
            | TAG_FLOAT_CONSTANT
            | TAG_DOUBLE_CONSTANT
            | TAG_BOOLEAN_CONSTANT
            | TAG_NULL_CONSTANT
            | TAG_ENUM_CONSTANT
            | TAG_CLASS_CONSTANT
    )
}

pub fn tag_type_name(tag: u8) -> &'static str {
    const NAMES: [&str; TAG_COUNT] = [
        "IntConstant",
        "StringConstant",
        "LongConstant",
        "FloatConstant",
        "DoubleConstant",
        "BooleanConstant",
        "NullConstant",
        "EnumConstant",
        "LocalVariable",
        "FieldNode",
        "ParameterNode",
        "ReturnNode",
        "CallSiteNode",
        "AnnotationNode",
        "ResourceValueNode",
        "ResourceFileNode",
        "ClassConstant",
    ];
    NAMES.get(usize::from(tag)).copied().unwrap_or("Node")
}
