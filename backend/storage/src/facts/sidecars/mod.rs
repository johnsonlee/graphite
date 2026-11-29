//! Optional authoritative legacy inventories. Presence describes physical bytes;
//! no row here establishes extraction coverage.
mod branches;
pub(super) mod completeness;
mod generated;
mod resources;
pub(super) mod types;
use super::{base::LegacyDomain, FactControl, FactError};
use crate::Bytes;
use graphite_schema::{
    Definition, DefinitionId, FactRecord, NodeRef, OpaqueValue, RecordRef, Value,
};
use std::{collections::BTreeMap, sync::OnceLock};

const NS: &str = "graphite.legacy.sidecar";
pub(super) fn definition_id(namespace: &str, name: &str) -> DefinitionId {
    DefinitionId {
        namespace: namespace.into(),
        name: name.into(),
        version: "1".into(),
    }
}
fn hex_value(bytes: &[u8]) -> Value {
    Value::Opaque(OpaqueValue {
        grammar: "lowercase-hex".into(),
        text: super::hex(bytes),
    })
}
fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Record(
        fields
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    )
}
pub(super) fn definitions() -> &'static [Definition] {
    static ALL: OnceLock<Vec<Definition>> = OnceLock::new();
    ALL.get_or_init(|| {
        serde_json::from_str(include_str!("definitions.json"))
            .expect("generated sidecar definitions")
    })
}
fn fact_ref(scope: &str, namespace: &str, name: &str, id: impl ToString) -> RecordRef {
    RecordRef {
        scope: scope.into(),
        definition: definition_id(namespace, name),
        id: id.to_string(),
    }
}
fn node(scope: &str, id: u32) -> Value {
    Value::NodeRef(NodeRef {
        scope: scope.into(),
        id,
    })
}
fn invalid(message: &str) -> FactError {
    FactError::Integrity(message.into())
}
struct Output<'a> {
    scope: &'a str,
    control: &'a dyn FactControl,
    counts: Vec<u64>,
    selected: Option<&'a str>,
    count_only: bool,
    visit: &'a mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
}
impl Output<'_> {
    fn row<const N: usize>(
        &mut self,
        name: &str,
        id: impl ToString,
        fields: impl FnOnce() -> [(&'static str, Value); N],
    ) -> Result<(), FactError> {
        self.try_row(name, id, || Ok(fields()))
    }
    fn try_row<const N: usize>(
        &mut self,
        name: &str,
        id: impl ToString,
        fields: impl FnOnce() -> Result<[(&'static str, Value); N], FactError>,
    ) -> Result<(), FactError> {
        self.control.checkpoint(1, 0)?;
        let slot = definitions()
            .iter()
            .position(|d| d.id.name == name)
            .expect("defined family");
        self.counts[slot] += 1;
        if !self.count_only && self.selected.is_none_or(|n| n == name) {
            let row = FactRecord {
                reference: fact_ref(self.scope, NS, name, id),
                roles: fields()?
                    .into_iter()
                    .map(|(n, v)| (n.into(), v))
                    .collect::<BTreeMap<_, _>>(),
            };
            static REGISTRY: OnceLock<graphite_schema::Registry> = OnceLock::new();
            let registry = REGISTRY.get_or_init(|| {
                graphite_schema::Registry::new(
                    definitions()
                        .iter()
                        .chain(crate::metadata_projection::definitions())
                        .cloned(),
                )
                .expect("sidecar projection schema")
            });
            registry.validate_structure(&row)?;
            graphite_schema::encode_record(&row)?;
            (self.visit)(&row)?;
        }
        Ok(())
    }
}
pub(super) struct Sidecars {
    evidence_present: bool,
    evidence: Option<completeness::Evidence>,
    types_present: bool,
    types: Option<types::Types>,
    resources: Option<Bytes>,
    branches: Option<branches::Branches>,
}
impl Sidecars {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        evidence: (bool, Option<completeness::Evidence>),
        types: (bool, Option<types::Types>),
        resources: Option<Bytes>,
        branches: Option<Bytes>,
        branch_binding: Option<&str>,
        scope_count: u64,
        nodes: &LegacyDomain,
        control: &dyn FactControl,
    ) -> Result<Self, FactError> {
        let branches = match (branches, branch_binding) {
            (None, None) => None,
            (Some(bytes), Some(digest)) => Some(branches::Branches::open(
                bytes,
                digest,
                scope_count,
                nodes,
                control,
            )?),
            _ => {
                return Err(invalid(
                    "branch-definition sidecar disagrees with its metadata binding",
                ))
            }
        };
        Ok(Self {
            evidence_present: evidence.0,
            evidence: evidence.1,
            types_present: types.0,
            types: types.1,
            resources,
            branches,
        })
    }
    pub fn scan(
        &self,
        scope: &str,
        selected: Option<&str>,
        nodes: &LegacyDomain,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<Vec<u64>, FactError> {
        self.walk(scope, selected, false, nodes, control, visit)
    }
    pub fn counts(
        &self,
        scope: &str,
        nodes: &LegacyDomain,
        control: &dyn FactControl,
    ) -> Result<Vec<u64>, FactError> {
        self.walk(scope, None, true, nodes, control, &mut |_| Ok(()))
    }
    fn walk(
        &self,
        scope: &str,
        selected: Option<&str>,
        count_only: bool,
        nodes: &LegacyDomain,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<Vec<u64>, FactError> {
        let mut out = Output {
            count_only,
            scope,
            control,
            selected,
            counts: vec![0; definitions().len()],
            visit,
        };
        for (name, present, attached) in [
            (
                "graph.resources",
                self.resources.is_some(),
                self.resources.is_some(),
            ),
            (
                "graph.branchdefs",
                self.branches.is_some(),
                self.branches.is_some(),
            ),
            ("graph.types", self.types_present, self.types.is_some()),
            (
                "graph.completeness",
                self.evidence_present,
                self.evidence.is_some(),
            ),
        ] {
            out.row("StoredComponent", name, || {
                generated::StoredComponent {
                    name: Value::String(name.into()),
                    present: Value::Bool(present),
                    attached: Value::Bool(attached),
                }
                .fields()
            })?;
        }
        if let Some(bytes) = &self.resources {
            if selected.is_none_or(generated::is_resources) {
                resources::scan(bytes, &mut out)?;
            }
        }
        if let Some(branches) = &self.branches {
            if selected.is_none_or(generated::is_branches) {
                branches.scan(&mut out)?;
            }
        }
        if let Some(types) = &self.types {
            if selected.is_none_or(generated::is_types) {
                types.scan(&mut out)?;
            }
        }
        if let Some(evidence) = &self.evidence {
            if selected.is_none_or(generated::is_completeness) {
                evidence.scan(nodes, &mut out)?;
            }
        }
        control.checkpoint(0, 0)?;
        Ok(out.counts)
    }
}
