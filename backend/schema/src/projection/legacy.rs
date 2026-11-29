use super::{DefinitionId, OperationId, ProjectionId};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Built-in, interface-specific node projections. Their published contracts come from the
/// catalogue used to generate the existing engines. They are executed by those engines.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyCapability {
    pub id: ProjectionId,
    pub interface: String,
    pub engine: String,
    pub operation: OperationId,
    pub sources: Vec<DefinitionId>,
    /// Catalogue-owned legacy vocabulary (labels, aliases, property and display bindings).
    pub contract: serde_json::Value,
}

pub fn legacy_capabilities() -> &'static [LegacyCapability] {
    static CAPS: OnceLock<Vec<LegacyCapability>> = OnceLock::new();
    CAPS.get_or_init(|| {
        serde_json::from_str(include_str!("legacy_capabilities.json"))
            .expect("generated legacy capabilities must match their catalogue")
    })
}
