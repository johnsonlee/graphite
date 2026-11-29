// Generated from schema/legacy-values.json by schema/generate_legacy_nodes.py.
use super::*;

pub(super) fn append_literal(
    cx: &impl ProjectionContext,
    value: &AnyValue,
    depth: usize,
    tokens: &mut Vec<TreeToken>,
) -> Result<(), FactError> {
    cx.reserve(1, 0)?;
    let (variant, value) = match value {
        AnyValue::Int(v) => ("i32", Value::I32(*v)),
        AnyValue::Long(v) => ("i64", Value::I64(*v)),
        AnyValue::Str(id) => ("string", text(cx, *id)?),
        AnyValue::Float(v) => ("f32", Value::F32(v.to_bits())),
        AnyValue::Double(v) => ("f64", Value::F64(v.to_bits())),
        AnyValue::Bool(v) => ("bool", Value::Bool(*v)),
        AnyValue::Null => ("null", Value::Null),
        AnyValue::EnumRef {
            enum_class,
            enum_name,
        } => (
            "enum",
            named([
                ("enum_class", text(cx, *enum_class)?),
                ("enum_name", text(cx, *enum_name)?),
            ]),
        ),
        AnyValue::List(items) => {
            if depth >= graphite_schema::MAX_LIST_TREE_DEPTH {
                return Err(graphite_schema::SchemaError::Limit("list tree nesting depth").into());
            }
            cx.reserve(1, 0)?;
            tokens.push(TreeToken::BeginList);
            for item in items {
                append_literal(cx, item, depth + 1, tokens)?;
            }
            tokens.push(TreeToken::EndList);
            return Ok(());
        }
    };
    tokens.push(TreeToken::Leaf {
        variant: variant.to_owned(),
        value,
    });
    Ok(())
}
