use crate::{invalid, wire, SchemaError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefinitionId {
    pub namespace: String,
    pub name: String,
    pub version: String,
}

impl DefinitionId {
    pub fn validate(&self) -> Result<(), SchemaError> {
        name(&self.namespace)?;
        name(&self.name)?;
        name(&self.version)
    }
}

pub(crate) fn name(value: &str) -> Result<(), SchemaError> {
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(invalid(
            "an identifier is empty or contains control characters",
        ));
    }
    if value.len() > 4096 {
        return Err(SchemaError::Limit("identifier length"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: DefinitionId,
    pub meaning: String,
    #[serde(deserialize_with = "wire::unique_map")]
    pub roles: BTreeMap<String, Role>,
    /// Required roles forming the semantic key, in key order.
    /// Empty selects explicit occurrence identity (RecordRef).
    pub identity: Vec<String>,
    pub dependencies: BTreeSet<DefinitionId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub value_type: ValueType,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ValueType {
    #[serde(deserialize_with = "wire::no_fields")]
    Null,
    #[serde(deserialize_with = "wire::no_fields")]
    Bool,
    #[serde(deserialize_with = "wire::no_fields")]
    I32,
    #[serde(deserialize_with = "wire::no_fields")]
    I64,
    #[serde(deserialize_with = "wire::no_fields")]
    U32,
    #[serde(deserialize_with = "wire::no_fields")]
    U64,
    #[serde(deserialize_with = "wire::no_fields")]
    F32,
    #[serde(deserialize_with = "wire::no_fields")]
    F64,
    #[serde(deserialize_with = "wire::no_fields")]
    String,
    Nullable {
        inner: Box<ValueType>,
    },
    Opaque {
        grammar: String,
    },
    RecordRef {
        definition: DefinitionId,
    },
    #[serde(deserialize_with = "wire::no_fields")]
    NodeRef,
    List {
        element: Box<ValueType>,
        ordered: bool,
        allow_duplicates: bool,
    },
    /// A single named, typed leaf or an ordered list of such trees. Repetitions are significant.
    /// The finite leaf definitions do not recursively expand with the number of nested lists.
    ListTree {
        #[serde(deserialize_with = "wire::unique_map")]
        variants: BTreeMap<String, ValueType>,
    },
    Record {
        #[serde(deserialize_with = "wire::unique_map")]
        fields: BTreeMap<String, Role>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordRef {
    /// Concrete dataset/snapshot identity, never a mutable registry alias.
    pub scope: String,
    pub definition: DefinitionId,
    pub id: String,
}

impl RecordRef {
    pub fn validate(&self) -> Result<(), SchemaError> {
        name(&self.scope)?;
        self.definition.validate()?;
        name(&self.id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeRef {
    pub scope: String,
    pub id: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpaqueValue {
    pub grammar: String,
    pub text: String,
}

/// Flat preorder framing keeps logical list depth independent of JSON nesting depth.
/// A complete sequence encodes exactly one root. A leaf's branch is explicitly named;
/// structurally similar variants therefore do not compete during interpretation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum TreeToken {
    #[serde(deserialize_with = "wire::no_fields")]
    BeginList,
    #[serde(deserialize_with = "wire::no_fields")]
    EndList,
    Leaf {
        variant: String,
        value: Value,
    },
}

/// The legacy node codec accepts at most this many nested literal lists.
/// Other item/transport limits still apply to the full record.
pub const MAX_LIST_TREE_DEPTH: usize = 128;

pub(crate) fn visit_tree_leaves<'a>(
    tokens: &'a [TreeToken],
    mut leaf: impl FnMut(&'a str, &'a Value) -> Result<(), SchemaError>,
) -> Result<(), SchemaError> {
    let mut depth = 0usize;
    let mut started = false;
    for token in tokens {
        if depth == 0 && started {
            return Err(invalid("multiple list tree roots"));
        }
        started = true;
        match token {
            TreeToken::BeginList => {
                depth += 1;
                if depth > MAX_LIST_TREE_DEPTH {
                    return Err(SchemaError::Limit("recursive list depth"));
                }
            }
            TreeToken::EndList => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| invalid("unmatched end_list"))?;
            }
            TreeToken::Leaf { variant, value } => {
                name(variant)?;
                leaf(variant, value)?;
            }
        }
    }
    if !started || depth != 0 {
        return Err(invalid("missing or incomplete list tree"));
    }
    Ok(())
}

/// Numeric variants retain their widths. Floats use exact IEEE bits including
/// signed zero and NaN payloads. The wire represents those bits in fixed-width
/// lowercase hex; 64-bit integers are canonical decimal strings.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Value {
    Null,
    Bool(bool),
    I32(i32),
    I64(#[serde(with = "wire::i64_decimal")] i64),
    U32(u32),
    U64(#[serde(with = "wire::u64_decimal")] u64),
    F32(#[serde(with = "wire::f32_bits")] u32),
    F64(#[serde(with = "wire::f64_bits")] u64),
    String(String),
    Opaque(OpaqueValue),
    RecordRef(RecordRef),
    NodeRef(NodeRef),
    List(Vec<Value>),
    ListTree(Vec<TreeToken>),
    Record(#[serde(deserialize_with = "wire::unique_map")] BTreeMap<String, Value>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactRecord {
    pub reference: RecordRef,
    #[serde(deserialize_with = "wire::unique_map")]
    pub roles: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Coverage {
    #[serde(deserialize_with = "wire::no_fields")]
    Complete,
    Partial {
        gaps: Vec<String>,
    },
    #[default]
    #[serde(deserialize_with = "wire::no_fields")]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageClaim {
    pub scope: String,
    pub definition: DefinitionId,
    /// Domain within the scope, such as a specific method, artifact or inventory.
    pub domain: String,
    /// Options and assumptions under which enumeration was attempted.
    #[serde(deserialize_with = "wire::unique_map")]
    pub conditions: BTreeMap<String, String>,
    #[serde(default)]
    pub coverage: Coverage,
}

impl CoverageClaim {
    pub fn validate(&self, registry: &impl crate::SchemaRegistry) -> Result<(), SchemaError> {
        name(&self.scope)?;
        name(&self.domain)?;
        if registry.definition(&self.definition).is_none() {
            return Err(SchemaError::MissingDefinition(self.definition.clone()));
        }
        if let Coverage::Partial { gaps } = &self.coverage {
            if gaps.is_empty() || gaps.iter().any(|gap| gap.trim().is_empty()) {
                return Err(invalid("partial coverage requires a known gap"));
            }
        }
        Ok(())
    }
}

/// Absent optional fields represent unavailable provenance from historical graphs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunProvenance {
    pub run_id: Option<String>,
    pub producer: Option<String>,
    pub version: Option<String>,
    /// Input identities in producer order (for example a JVM classpath).
    pub inputs: Option<Vec<String>>,
    #[serde(default, deserialize_with = "wire::optional_unique_map")]
    pub options: Option<BTreeMap<String, String>>,
}
