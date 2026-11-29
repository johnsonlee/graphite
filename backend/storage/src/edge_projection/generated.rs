// Generated from schema/legacy-edges.json by schema/generate_legacy_nodes.py.
use super::*;

pub(super) fn project_fields(
    edge: &Edge,
    family: EdgeFamily,
    comparison: Option<BranchComparison>,
    cx: &impl ProjectionContext,
    roles: &mut BTreeMap<String, Value>,
) -> Result<(), FactError> {
    match family {
        EdgeFamily::DataFlow => {
            put_kind(roles, edge)?;
            reject_comparison(comparison)?;
        }
        EdgeFamily::Call => {
            roles.insert("virtual".into(), Value::Bool(edge.is_virtual()));
            roles.insert("dynamic".into(), Value::Bool(edge.is_dynamic()));
            reject_comparison(comparison)?;
        }
        EdgeFamily::Type => {
            put_kind(roles, edge)?;
            reject_comparison(comparison)?;
        }
        EdgeFamily::ControlFlow => {
            put_kind(roles, edge)?;
            if let Some(cmp) = comparison {
                roles.insert("comparison".into(), comparison_value(cx, cmp)?);
            }
        }
        EdgeFamily::Resource => {
            put_kind(roles, edge)?;
            reject_comparison(comparison)?;
        }
    }
    Ok(())
}
