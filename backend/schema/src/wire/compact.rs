//! Experiment for the saved family payload. Public wire records retain their full references.

use super::{check_value_shape, decode_item, encode_bounded, unique_map, MAX_WIRE_BYTES};
use crate::{
    invalid, Definition, DefinitionId, FactRecord, RecordRef, SchemaError, Value, ValueType,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRecord {
    id: String,
    #[serde(deserialize_with = "unique_map")]
    roles: BTreeMap<String, Value>,
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    local_references: BTreeMap<String, String>,
}

const FULL_RECORD_PREFIX: &[u8] = b"{\"reference\":";
const REFERENCE_SYNTAX_BYTES: usize = 128;

pub struct CompactFactRecord<'a> {
    scope: &'a str,
    family: &'a Definition,
    own_expansion: usize,
    targets: BTreeMap<&'a str, (&'a DefinitionId, usize)>,
}

impl<'a> CompactFactRecord<'a> {
    pub fn new(scope: &'a str, family: &'a Definition) -> Result<Self, SchemaError> {
        let quoted_scope = quoted_size(scope)?;
        let expansion = |id: &DefinitionId| -> Result<usize, SchemaError> {
            Ok(REFERENCE_SYNTAX_BYTES
                + quoted_scope
                + quoted_size(&id.namespace)?
                + quoted_size(&id.name)?
                + quoted_size(&id.version)?)
        };
        let own_expansion = expansion(&family.id)?;
        let mut targets = BTreeMap::new();
        for (key, role) in &family.roles {
            if let ValueType::RecordRef { definition } = &role.value_type {
                targets.insert(key.as_str(), (definition, expansion(definition)?));
            }
        }
        Ok(Self {
            scope,
            family,
            own_expansion,
            targets,
        })
    }

    pub fn encode(&self, record: FactRecord) -> Result<Vec<u8>, SchemaError> {
        self.check_family(&record)?;
        check_value_shape(&record.roles)?;
        let mut compact = StoredRecord {
            id: record.reference.id,
            roles: BTreeMap::new(),
            local_references: BTreeMap::new(),
        };
        for (key, value) in record.roles {
            match value {
                Value::RecordRef(reference)
                    if reference.scope == self.scope
                        && self
                            .targets
                            .get(key.as_str())
                            .is_some_and(|(target, _)| **target == reference.definition) =>
                {
                    compact.local_references.insert(key, reference.id);
                }
                value => {
                    compact.roles.insert(key, value);
                }
            }
        }
        let bytes = encode_bounded(&compact)?;
        if self.within_limit(bytes.len(), &compact)? {
            Ok(bytes)
        } else {
            super::encode_record(&self.expand(compact)?)
        }
    }

    pub fn decode(&self, bytes: &[u8]) -> Result<FactRecord, SchemaError> {
        if bytes.starts_with(FULL_RECORD_PREFIX) {
            let record = super::decode_record(bytes)?;
            self.check_family(&record)?;
            return Ok(record);
        }
        let compact = decode_item(bytes)?;
        if !self.within_limit(bytes.len(), &compact)? {
            return Err(SchemaError::Limit("stored reference expansion"));
        }
        self.expand(compact)
    }

    fn within_limit(&self, bytes: usize, compact: &StoredRecord) -> Result<bool, SchemaError> {
        // Bound the omitted context before allocating expanded references.
        let mut length = bytes.saturating_add(self.own_expansion);
        for key in compact.local_references.keys() {
            let (_, expansion) = self.targets.get(key.as_str()).ok_or_else(|| {
                invalid("implicit reference without a declared target definition")
            })?;
            length = length.saturating_add(*expansion);
        }
        Ok(length <= MAX_WIRE_BYTES)
    }

    fn expand(&self, compact: StoredRecord) -> Result<FactRecord, SchemaError> {
        let mut roles = compact.roles;
        for (key, id) in compact.local_references {
            let (definition, _) = self.targets.get(key.as_str()).ok_or_else(|| {
                invalid("implicit reference without a declared target definition")
            })?;
            let reference = RecordRef {
                scope: self.scope.to_owned(),
                definition: (*definition).clone(),
                id,
            };
            if roles.insert(key, Value::RecordRef(reference)).is_some() {
                return Err(invalid("role supplied in both stored role maps"));
            }
        }
        check_value_shape(&roles)?;
        let reference = RecordRef {
            scope: self.scope.to_owned(),
            definition: self.family.id.clone(),
            id: compact.id,
        };
        reference.validate()?;
        Ok(FactRecord { reference, roles })
    }

    fn check_family(&self, record: &FactRecord) -> Result<(), SchemaError> {
        if record.reference.scope != self.scope || record.reference.definition != self.family.id {
            return Err(invalid("record outside declared scope or family"));
        }
        Ok(())
    }
}

// The JVM serializer escapes these separators even with HTML escaping disabled.
fn quoted_size(text: &str) -> Result<usize, SchemaError> {
    let separators = text
        .chars()
        .filter(|&ch| ch == '\u{2028}' || ch == '\u{2029}')
        .count();
    Ok(serde_json::to_vec(text)?.len() + separators * 3)
}

pub fn encode_stored_record(
    record: FactRecord,
    scope: &str,
    family: &Definition,
) -> Result<Vec<u8>, SchemaError> {
    CompactFactRecord::new(scope, family)?.encode(record)
}

pub fn decode_stored_record(
    bytes: &[u8],
    scope: &str,
    family: &Definition,
) -> Result<FactRecord, SchemaError> {
    CompactFactRecord::new(scope, family)?.decode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Role;

    fn family() -> (Definition, DefinitionId) {
        let id = DefinitionId {
            namespace: "fixture".into(),
            name: "owner".into(),
            version: "1".into(),
        };
        let owner = ValueType::RecordRef {
            definition: id.clone(),
        };
        let family = Definition {
            id: DefinitionId {
                name: "occurrence".into(),
                ..id.clone()
            },
            meaning: "fixture".into(),
            roles: BTreeMap::from([
                (
                    "local".into(),
                    Role {
                        value_type: owner.clone(),
                        required: true,
                    },
                ),
                (
                    "external".into(),
                    Role {
                        value_type: owner.clone(),
                        required: true,
                    },
                ),
                (
                    "nested".into(),
                    Role {
                        value_type: ValueType::List {
                            element: Box::new(owner),
                            ordered: true,
                            allow_duplicates: true,
                        },
                        required: true,
                    },
                ),
            ]),
            identity: Vec::new(),
            dependencies: [id.clone()].into(),
        };
        (family, id)
    }

    #[test]
    fn scope_and_definition_are_elided_only_when_the_role_supplies_both() {
        let (family, id) = family();
        let local = Value::RecordRef(RecordRef {
            scope: "local-snapshot".into(),
            definition: id.clone(),
            id: "same-key".into(),
        });
        let external = Value::RecordRef(RecordRef {
            scope: "other-snapshot".into(),
            definition: id,
            id: "same-key".into(),
        });
        let row = FactRecord {
            reference: RecordRef {
                scope: "local-snapshot".into(),
                definition: family.id.clone(),
                id: "arbitrary/id".into(),
            },
            roles: BTreeMap::from([
                ("local".into(), local.clone()),
                ("external".into(), external.clone()),
                (
                    "nested".into(),
                    Value::List(vec![external.clone(), local, external]),
                ),
            ]),
        };
        let bytes = encode_stored_record(row.clone(), "local-snapshot", &family).unwrap();
        let stored: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(stored["local_references"]["local"], "same-key");
        assert!(stored["roles"]["external"].is_object());
        assert!(stored["roles"]["nested"].is_object());
        assert_eq!(
            decode_stored_record(&bytes, "local-snapshot", &family).unwrap(),
            row
        );
        assert!(encode_stored_record(row, "other-snapshot", &family).is_err());
    }

    #[test]
    fn duplicate_and_untyped_local_reference_entries_are_rejected() {
        let (family, _) = family();
        for bytes in [
            br#"{"id":"x","roles":{},"local_references":{"local":"a","local":"b"}}"#.as_slice(),
            br#"{"id":"x","roles":{},"local_references":{"nested":"a"}}"#,
            br#"{"id":"x","roles":{"local":{"kind":"null"}},"local_references":{"local":"a"}}"#,
            br#"{"id":"x","roles":{},"local_references":{"missing":"a"}}"#,
        ] {
            assert!(decode_stored_record(bytes, "snapshot", &family).is_err());
        }
    }
    #[test]
    fn full_frames_at_the_wire_limit_remain_representable() {
        let (family, _) = family();
        let scope = "scope with \" and \u{2028}";
        let reference = RecordRef {
            scope: scope.into(),
            definition: family.id.clone(),
            id: "x".into(),
        };
        let mut record = FactRecord {
            reference,
            roles: BTreeMap::from([("v".into(), Value::String(String::new()))]),
        };
        let size = super::super::encode_record(&record).unwrap().len();
        record
            .roles
            .insert("v".into(), Value::String("a".repeat(MAX_WIRE_BYTES - size)));
        let codec = CompactFactRecord::new(scope, &family).unwrap();
        let bytes = codec.encode(record.clone()).unwrap();
        assert_eq!(bytes.len(), MAX_WIRE_BYTES);
        assert!(bytes.starts_with(FULL_RECORD_PREFIX));
        assert_eq!(codec.decode(&bytes).unwrap(), record);

        let mut too_large = StoredRecord {
            id: "x".into(),
            roles: BTreeMap::from([("v".into(), Value::String(String::new()))]),
            local_references: BTreeMap::new(),
        };
        let size = encode_bounded(&too_large).unwrap().len();
        too_large
            .roles
            .insert("v".into(), Value::String("a".repeat(MAX_WIRE_BYTES - size)));
        assert!(matches!(
            codec.decode(&encode_bounded(&too_large).unwrap()),
            Err(SchemaError::Limit(_))
        ));
    }
}
