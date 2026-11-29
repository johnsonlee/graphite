//! Wire definitions and coverage selectors for the static-route observation profile.
use crate::{Definition, DefinitionId};
use std::{collections::BTreeMap, sync::OnceLock};
pub const NAMESPACE: &str = "graphite.system.static-route";
pub const REVISION: &str = "1";
pub const RULE: &str = "graphite.system.exact-route/highest-priority/1";
/// Shared with non-Rust writers; consumers compare the complete declaration.
pub fn definitions() -> &'static [Definition] {
    static DEFS: OnceLock<Vec<Definition>> = OnceLock::new();
    DEFS.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../../schema/system-static-route-v1.json"
        ))
        .expect("static-route profile definitions")
    })
}
pub fn definition_id(name: &str) -> DefinitionId {
    DefinitionId {
        namespace: NAMESPACE.into(),
        name: name.into(),
        version: REVISION.into(),
    }
}
pub fn coverage_conditions(environment: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("profile".into(), format!("{NAMESPACE}/{REVISION}")),
        ("rule".into(), RULE.into()),
        ("environment".into(), environment.into()),
    ])
}
