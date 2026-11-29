//! Typed, versioned output of the exact-route rule over one selected system view.
use crate::{Definition, DefinitionId};
use std::sync::OnceLock;

pub const NAMESPACE: &str = "graphite.system.exact-route.result";
pub fn definition_id(name: &str) -> DefinitionId {
    DefinitionId {
        namespace: NAMESPACE.into(),
        name: name.into(),
        version: "1".into(),
    }
}
pub fn definitions() -> &'static [Definition] {
    static DEFS: OnceLock<Vec<Definition>> = OnceLock::new();
    DEFS.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../../schema/system-exact-route-results-v1.json"
        ))
        .expect("exact-route result profile definitions")
    })
}
