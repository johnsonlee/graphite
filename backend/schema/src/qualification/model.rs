//! Items of the graphite.qualification/1 capability.
use crate::{Coverage, DefinitionId, NodeRef, RecordRef, RunProvenance, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub scope: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedRoles {
    pub definition: DefinitionId,
    #[serde(deserialize_with = "crate::wire::unique_map")]
    pub roles: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RunSource {
    Inline { provenance: RunProvenance },
    LegacyIndex { index: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Subject {
    RunInput { index: u32 },
    Record { reference: RecordRef },
    Node { reference: NodeRef },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locator {
    pub subject: Subject,
    pub details: TypedRoles,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Premise {
    Record { reference: RecordRef },
    Coverage { reference: Key },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Basis {
    Direct {
        run: Key,
        locator: Option<Locator>,
    },
    Derived {
        rule: DefinitionId,
        premises: Vec<Premise>,
        context: TypedRoles,
        run: Option<Key>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    #[serde(deserialize_with = "crate::wire::no_fields")]
    Scope,
    Family {
        definition: DefinitionId,
    },
    Batch {
        id: String,
    },
    Record {
        reference: RecordRef,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Append,
    Replace,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DomainKey {
    #[serde(deserialize_with = "crate::wire::no_fields")]
    Scope,
    Record {
        reference: RecordRef,
    },
    Node {
        reference: NodeRef,
    },
    Named {
        key: TypedRoles,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Split {
    pub dimension: DefinitionId,
    pub branch: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Item {
    Run {
        id: String,
        source: RunSource,
    },
    Basis {
        id: String,
        source: Basis,
    },
    Batch {
        id: String,
        family: DefinitionId,
    },
    BatchMember {
        batch_id: String,
        record: RecordRef,
    },
    Assignment {
        target: Target,
        mode: Mode,
        bases: Vec<Key>,
    },
    Domain {
        id: String,
        key: DomainKey,
        parent: Option<String>,
        split: Option<Split>,
    },
    Claim {
        id: String,
        definition: DefinitionId,
        domain: String,
        #[serde(deserialize_with = "crate::wire::unique_map")]
        conditions: BTreeMap<String, String>,
        coverage: Coverage,
        bases: Vec<Key>,
        legacy_index: Option<u32>,
        legacy_domain: Option<String>,
    },
}

/// Bound caller-built typed values before invoking Serde's recursive serializer.
pub fn encode_item(item: &Item) -> Result<Vec<u8>, crate::SchemaError> {
    let typed = match item {
        Item::Basis {
            source:
                Basis::Direct {
                    locator: Some(locator),
                    ..
                },
            ..
        } => Some(&locator.details),
        Item::Basis {
            source: Basis::Derived { context, .. },
            ..
        } => Some(context),
        Item::Domain {
            key: DomainKey::Named { key },
            ..
        } => Some(key),
        _ => None,
    };
    if let Some(t) = typed {
        crate::wire::check_value_shape(&t.roles)?;
    }
    crate::wire::encode_bounded(item)
}
