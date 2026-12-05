//! Typed projection of the directed arcs stored in the legacy forward graph.

use crate::facts::FactError;
use crate::graph::{Edge, EdgeFamily};
use crate::metadata::BranchComparison;
use crate::node::projection::ProjectionContext;
use graphite_schema::{Definition, FactRecord, NodeRef, RecordRef, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

mod generated;

/// Indexed by the validated family bits, independently of the label format version.
pub fn definitions() -> &'static [Definition] {
    static DEFINITIONS: OnceLock<Vec<Definition>> = OnceLock::new();
    DEFINITIONS.get_or_init(|| {
        serde_json::from_str(include_str!("edge_projection/definitions.json"))
            .expect("invalid generated legacy edge definitions")
    })
}

fn checked_family(edge: &Edge) -> Result<EdgeFamily, FactError> {
    edge.checked_family().ok_or_else(|| {
        FactError::Integrity(format!(
            "invalid {} relationship label 0x{:02x} on {} -> {}",
            if edge.v2 { "v1/v2" } else { "v3" },
            edge.label,
            edge.from,
            edge.to
        ))
    })
}

pub fn family_index(edge: &Edge) -> Result<usize, FactError> {
    Ok(checked_family(edge)? as usize)
}

/// The occurrence is the absolute arc position in forward successor order. Both endpoints,
/// and the optional comparison operand, retain the same immutable base's identifier domain.
pub fn project(
    edge: &Edge,
    occurrence: u64,
    comparison: Option<BranchComparison>,
    cx: &impl ProjectionContext,
) -> Result<FactRecord, FactError> {
    let family = checked_family(edge)?;
    let mut roles = BTreeMap::from([
        ("source".into(), reference(cx, edge.from)?),
        ("target".into(), reference(cx, edge.to)?),
        (
            "relationship_type".into(),
            Value::String(edge.rel_type().into()),
        ),
    ]);
    generated::project_fields(edge, family, comparison, cx, &mut roles)?;
    Ok(FactRecord {
        reference: RecordRef {
            scope: cx.scope().to_owned(),
            definition: definitions()[family as usize].id.clone(),
            id: occurrence.to_string(),
        },
        roles,
    })
}

fn reference(cx: &impl ProjectionContext, id: u32) -> Result<Value, FactError> {
    cx.require_node(id)?;
    Ok(Value::NodeRef(NodeRef {
        scope: cx.base_binding().to_owned(),
        id,
    }))
}

fn put_kind(roles: &mut BTreeMap<String, Value>, edge: &Edge) -> Result<(), FactError> {
    let kind = edge
        .kind_name()
        .ok_or_else(|| FactError::Integrity("unrecognized relationship kind".into()))?;
    roles.insert("kind".into(), Value::String(kind.into()));
    Ok(())
}

fn reject_comparison(comparison: Option<BranchComparison>) -> Result<(), FactError> {
    if comparison.is_some() {
        return Err(FactError::Integrity(
            "comparison attached to non-control-flow arc".into(),
        ));
    }
    Ok(())
}

fn comparison_value(
    cx: &impl ProjectionContext,
    comparison: BranchComparison,
) -> Result<Value, FactError> {
    Ok(Value::Record(BTreeMap::from([
        (
            "operator".into(),
            Value::String(comparison.op.name().into()),
        ),
        ("comparand".into(), reference(cx, comparison.comparand)?),
    ])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::ComparisonOp;
    use crate::node::{NodeId, StrId};
    use graphite_schema::Registry;
    use std::collections::BTreeSet;

    struct Context;
    impl ProjectionContext for Context {
        fn scope(&self) -> &str {
            "snapshot"
        }
        fn base_binding(&self) -> &str {
            "base"
        }
        fn node_version(&self) -> u8 {
            3
        }
        fn string(&self, _: StrId) -> Result<&str, FactError> {
            unreachable!()
        }
        fn require_node(&self, id: NodeId) -> Result<(), FactError> {
            if [5, 9].contains(&id) {
                Ok(())
            } else {
                Err(FactError::Integrity("missing endpoint".into()))
            }
        }
        fn call_site_metadata(
            &self,
            _: NodeId,
        ) -> Result<(Option<i32>, Option<NodeId>), FactError> {
            unreachable!()
        }
    }

    #[test]
    fn every_canonical_label_agrees_across_versions_and_reserved_labels_fail() {
        let corpus = include_str!(
            "../../../frontend/jvm/webgraph/src/test/resources/legacy-edge-labels.txt"
        );
        let registry = Registry::new(definitions().to_vec()).unwrap();
        let mut allowed = [BTreeSet::new(), BTreeSet::new()];
        for line in corpus
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let columns: Vec<_> = line.split_whitespace().collect();
            let mut previous = None;
            for (format, raw) in columns[..2].iter().enumerate().filter(|(_, s)| **s != "-") {
                let edge = Edge {
                    from: 5,
                    to: 9,
                    label: u8::from_str_radix(raw, 16).unwrap(),
                    v2: format == 1,
                };
                assert!(allowed[format].insert(edge.label));
                assert_eq!(edge.rest_type(), columns[2]);
                assert_eq!(edge.rel_type(), columns[3]);
                assert!(edge.matches_type(&columns[3].to_lowercase()));
                let row = project(&edge, 123, None, &Context).unwrap();
                registry.validate_structure(&row).unwrap();
                assert_eq!(row.reference.definition.name, format!("{}Edge", columns[2]));
                assert_eq!(row.reference.id, "123");
                assert_eq!(
                    row.roles["source"],
                    Value::NodeRef(NodeRef {
                        scope: "base".into(),
                        id: 5
                    })
                );
                assert_eq!(
                    row.roles["target"],
                    Value::NodeRef(NodeRef {
                        scope: "base".into(),
                        id: 9
                    })
                );
                assert_eq!(
                    row.roles["relationship_type"],
                    Value::String(columns[3].into())
                );
                if columns[2] == "Call" {
                    let (virt, dynamic) = columns[4].split_once(',').unwrap();
                    assert_eq!(row.roles["virtual"], Value::Bool(virt == "true"));
                    assert_eq!(row.roles["dynamic"], Value::Bool(dynamic == "true"));
                } else {
                    assert_eq!(row.roles["kind"], Value::String(columns[4].into()));
                }
                if let Some(v3) = previous {
                    assert_eq!(row, v3);
                }
                previous = Some(row);
            }
        }
        for (version, valid) in allowed.iter().enumerate() {
            for label in 0..=255 {
                let edge = Edge {
                    from: 5,
                    to: 9,
                    label,
                    v2: version == 1,
                };
                assert_eq!(family_index(&edge).is_ok(), valid.contains(&label));
            }
        }
    }

    #[test]
    fn comparison_operator_operand_and_arc_occurrence_are_preserved() {
        let edge = Edge {
            from: 5,
            to: 9,
            label: 11,
            v2: false,
        };
        let registry = Registry::new(definitions().to_vec()).unwrap();
        for (ordinal, name) in ["EQ", "NE", "LT", "GE", "GT", "LE"].iter().enumerate() {
            let op = ComparisonOp::checked_from_ordinal(ordinal as i32).unwrap();
            let comparison = BranchComparison { op, comparand: 9 };
            let first = project(&edge, 1, Some(comparison), &Context).unwrap();
            let second = project(&edge, 2, Some(comparison), &Context).unwrap();
            assert_ne!(first.reference, second.reference);
            assert_eq!(first.roles, second.roles);
            assert_eq!(
                first.roles["comparison"],
                Value::Record(BTreeMap::from([
                    ("operator".into(), Value::String((*name).into())),
                    (
                        "comparand".into(),
                        Value::NodeRef(NodeRef {
                            scope: "base".into(),
                            id: 9
                        })
                    ),
                ]))
            );
            registry.validate_structure(&first).unwrap();
            assert!(project(&Edge { label: 0, ..edge }, 1, Some(comparison), &Context).is_err());
            assert!(project(
                &edge,
                1,
                Some(BranchComparison { op, comparand: 99 }),
                &Context
            )
            .is_err());
        }
        assert!(ComparisonOp::checked_from_ordinal(6).is_none());
        assert!(project(&Edge { from: 99, ..edge }, 1, None, &Context).is_err());
    }
}
