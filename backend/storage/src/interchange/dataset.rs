//! Interchange v2 carries the producer's generic dataset alongside the legacy projection.
use super::{invalid, ImportError};
use crate::facts::{DatasetSpec, FactError, FactStore, FactWriter};
use crate::GraphSource;
use graphite_schema::{decode_item, decode_record, FactRecord, TreeToken, Value, MAX_WIRE_BYTES};
use serde::de::{Error, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;

pub(super) const CAPABILITY: &str = "graphite.dataset/1";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Dataset {
    producer_node_scope: String,
    spec: Box<RawValue>,
    records: Records,
}

/// Stage wire rows as they arrive. The graph binding is only known after encoding the legacy base;
/// retaining all typed rows or their raw JSON until then would scale with the full dataset size.
#[derive(Debug)]
struct Records {
    file: File,
    count: u64,
}

impl<'de> Deserialize<'de> for Records {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Rows;
        impl<'de> Visitor<'de> for Rows {
            type Value = Records;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an array of typed dataset records")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut array: A) -> Result<Records, A::Error> {
                let mut file = tempfile::tempfile().map_err(A::Error::custom)?;
                let mut count = 0u64;
                {
                    let mut out = BufWriter::new(&mut file);
                    while let Some(raw) = array.next_element::<Box<RawValue>>()? {
                        let bytes = raw.get().as_bytes();
                        if bytes.len() > MAX_WIRE_BYTES {
                            return Err(A::Error::custom("record exceeds the wire item limit"));
                        }
                        out.write_all(&(bytes.len() as u32).to_be_bytes())
                            .map_err(A::Error::custom)?;
                        out.write_all(bytes).map_err(A::Error::custom)?;
                        count = count
                            .checked_add(1)
                            .ok_or_else(|| A::Error::custom("record count overflow"))?;
                    }
                    out.flush().map_err(A::Error::custom)?;
                }
                file.rewind().map_err(A::Error::custom)?;
                Ok(Records { file, count })
            }
        }
        deserializer.deserialize_seq(Rows)
    }
}

impl Records {
    fn rows(self) -> impl Iterator<Item = Result<FactRecord, FactError>> {
        let mut reader = BufReader::new(self.file);
        let mut bytes = Vec::new();
        (0..self.count).map(move |_| {
            let mut size = [0; 4];
            reader.read_exact(&mut size)?;
            bytes.resize(u32::from_be_bytes(size) as usize, 0);
            reader.read_exact(&mut bytes)?;
            Ok(decode_record(&bytes)?)
        })
    }
}

impl Dataset {
    pub(super) fn write(self, stage: &Path) -> Result<(), ImportError> {
        let local = self.producer_node_scope.as_str();
        if !local.starts_with("producer:")
            || local.len() <= "producer:".len()
            || local.len() > 4096
            || local.chars().any(char::is_control)
        {
            return Err(invalid("expected an explicit producer: node scope"));
        }
        let mut spec: DatasetSpec =
            decode_item(self.spec.get().as_bytes()).map_err(FactError::from)?;
        if !spec.dependencies.is_empty() {
            return Err(invalid(
                "interchange import has no supplied dependency snapshots",
            ));
        }
        let binding = FactStore::base_binding(&GraphSource::Dir(stage.to_owned()))?;
        if spec.base_binding != local && spec.base_binding != binding {
            return Err(invalid(
                "dataset base binding differs from the staged graph and producerNodeScope",
            ));
        }
        spec.base_binding.clone_from(&binding);
        let records = self.records.rows().map(|result| {
            let mut row = result?;
            for value in row.roles.values_mut() {
                bind_nodes(value, local, &binding)?;
            }
            Ok(row)
        });
        FactWriter::write(stage, spec, records)?;
        Ok(())
    }
}

fn bind_nodes(value: &mut Value, local: &str, base: &str) -> Result<(), FactError> {
    match value {
        Value::NodeRef(node) if node.scope == local => base.clone_into(&mut node.scope),
        Value::NodeRef(node) if node.scope != base => {
            return Err(FactError::Invalid(
                "node reference outside producer and staged base scopes".into(),
            ));
        }
        Value::List(values) => {
            for v in values {
                bind_nodes(v, local, base)?;
            }
        }
        Value::Record(fields) => {
            for v in fields.values_mut() {
                bind_nodes(v, local, base)?;
            }
        }
        Value::ListTree(tokens) => {
            for token in tokens {
                if let TreeToken::Leaf { value: leaf, .. } = token {
                    bind_nodes(leaf, local, base)?;
                }
            }
        }
        // RecordRefs have their own dataset scope. User strings and opaque values are never remapped.
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::FactInventory;
    use crate::interchange::import_json;
    use serde_json::json;

    fn document() -> serde_json::Value {
        let id = json!({"namespace":"third.party","name":"Projection","version":"2.4"});
        let empty = json!({"name":"Empty","namespace":"third.party","version":"1"});
        let leaf_type = json!({"kind":"record","fields":{"node":{"required":true,"value_type":{"kind":"node_ref"}}}});
        let def = json!({"id":id,"meaning":"test leaf","identity":[],"dependencies":[],"roles":{
            "items":{"required":true,"value_type":{"kind":"list","ordered":true,"allow_duplicates":true,
                "element":{"kind":"list_tree","variants":{"source":leaf_type}}}}
        }});
        let leaf = json!({"op":"leaf","variant":"source","value":{"kind":"record","value":{
            "node":{"kind":"node_ref","value":{"scope":"producer:saved","id":0}}
        }}});
        let tree = json!({"kind":"list_tree","value":[{"op":"begin_list"},leaf,{"op":"end_list"}]});
        json!({"version":2,"requiredCapabilities":["graphite.dataset/1"],"methods":[],"edges":[],
        "nodes":[{"id":0,"kind":"StringConstant","value":"ok"}],
        "facts":{"producerNodeScope":"producer:saved","spec":{
            "scope":"input:run","base_binding":"producer:saved",
            "families":[{"definition":def,"count":1},{"definition":{
                "id":empty,"meaning":"independently inventoried","roles":{},"identity":[],"dependencies":[]
            },"count":0}],"runs":[],"coverage":[]
        },"records":[{"reference":{"scope":"input:run","definition":id,"id":"x"},"roles":{
            "items":{"kind":"list","value":[tree]}
        }}]}})
    }

    #[test]
    fn third_party_inventory_and_nested_node_references_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let doc = document();
        let path = temp.path().join("graph");
        import_json(doc.to_string().as_bytes(), &path).unwrap();
        let store = FactStore::open(&GraphSource::Dir(path)).unwrap().unwrap();
        let spec = store.spec();
        assert_eq!(spec.scope, "input:run");
        let family = &spec.families[0].definition.id;
        assert_eq!(
            store
                .scan(family, &mut |row| {
                    let mut expected = doc["facts"]["records"][0].clone();
                    expected["roles"]["items"]["value"][0]["value"][1]["value"]["value"]["node"]
                        ["value"]["scope"] = json!(spec.base_binding);
                    assert_eq!(serde_json::to_value(row).unwrap(), expected);
                    Ok(())
                })
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .scan(&spec.families[1].definition.id, &mut |_| panic!("empty"))
                .unwrap(),
            0
        );
        let mut bound = doc;
        bound["facts"]["spec"]["base_binding"] = json!(spec.base_binding);
        import_json(bound.to_string().as_bytes(), &temp.path().join("prebound")).unwrap();
    }

    #[test]
    fn required_capability_scopes_references_and_inventory_are_checked_before_publication() {
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("graph");
        let invalids = [
            ("/requiredCapabilities/0", json!("unimplemented/9")),
            ("/version", json!(1)),
            ("/facts/spec/base_binding", json!("sha256:wrong")),
            ("/facts/producerNodeScope", json!("sha256:wrong")),
            ("/facts/spec/families/0/count", json!(2)),
            ("/facts/records/0/reference/scope", json!("foreign")),
            (
                "/facts/records/0/roles/items/value/0/value/1/value/value/node/value/scope",
                json!("foreign"),
            ),
            (
                "/facts/records/0/roles/items/value/0/value/1/value/value/node/value/id",
                json!(7),
            ),
        ];
        for (pointer, value) in invalids {
            let mut doc = document();
            *doc.pointer_mut(pointer).unwrap() = value;
            assert!(
                import_json(doc.to_string().as_bytes(), &output).is_err(),
                "{pointer}"
            );
            assert!(!output.exists(), "{pointer}");
        }
        let mut dependent = document();
        dependent["facts"]["spec"]["dependencies"] = json!([{
            "scope":"external", "base_binding": "1".repeat(64), "catalog_sha256":"2".repeat(64)
        }]);
        assert!(import_json(dependent.to_string().as_bytes(), &output).is_err());
        assert!(!output.exists());
        for extra in [r#""requiredCapabilities":null"#, r#""facts":null"#] {
            let doc = format!(r#"{{"version":1,"methods":[],"nodes":[],"edges":[],{extra}}}"#);
            assert!(import_json(doc.as_bytes(), &output).is_err());
            assert!(!output.exists());
        }
    }
}
