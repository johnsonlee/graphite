//! Interchange v2 carries the producer's generic dataset alongside the legacy projection.
use super::{invalid, ImportError};
use crate::facts::{
    federate, DatasetSpec, FactError, FactFederation, FactInventory, FactStore, FactWriter,
};
use crate::GraphSource;
use graphite_schema::{decode_item, decode_record, FactRecord, TreeToken, Value, MAX_WIRE_BYTES};
use serde::de::{Error, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;

pub(super) const QUALIFIED_CAPABILITY: &str = "graphite.dataset/2";
pub(super) const CAPABILITY: &str = "graphite.dataset/1";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Dataset {
    producer_node_scope: String,
    spec: Box<RawValue>,
    records: Records,
    #[serde(default, deserialize_with = "super::present")]
    qualification_items: Option<Records>,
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
    fn rows<T>(
        self,
        decode: fn(&[u8]) -> Result<T, graphite_schema::SchemaError>,
    ) -> impl Iterator<Item = Result<T, FactError>> {
        let mut reader = BufReader::new(self.file);
        let mut bytes = Vec::new();
        (0..self.count).map(move |_| {
            let mut size = [0; 4];
            reader.read_exact(&mut size)?;
            bytes.resize(u32::from_be_bytes(size) as usize, 0);
            reader.read_exact(&mut bytes)?;
            Ok(decode(&bytes)?)
        })
    }
}

impl Dataset {
    pub(super) fn write(
        self,
        stage: &Path,
        version: u32,
        dependencies: &[&FactStore],
    ) -> Result<(), ImportError> {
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
        if version == 2
            && (spec.qualification.is_some()
                || !spec.projections.is_empty()
                || !spec.projection_applicability.is_empty()
                || self.qualification_items.is_some())
        {
            return Err(invalid(
                "qualifications and projections require interchange v3",
            ));
        }
        if self.qualification_items.is_some() != spec.qualification.is_some() {
            return Err(invalid(
                "qualificationItems must match the declared qualification inventory",
            ));
        }
        let binding = FactStore::base_binding(&GraphSource::Dir(stage.to_owned()))?;
        if spec.base_binding != local && spec.base_binding != binding {
            return Err(invalid(
                "dataset base binding differs from the staged graph and producerNodeScope",
            ));
        }
        let declared_bases = spec
            .dependencies
            .iter()
            .map(|d| d.base_binding.clone())
            .collect();
        let bind = Binder {
            local,
            base: &binding,
            external: declared_bases,
            producer: spec.base_binding == local,
        };
        for projection in &mut spec.projections {
            for b in &mut projection.bindings {
                bind.value(&mut b.plan.parameters, true)?;
            }
        }
        let records = self.records.rows(decode_record).map(|result| {
            let mut row: FactRecord = result?;
            for value in row.roles.values_mut() {
                bind.value(value, false)?;
            }
            Ok(row)
        });
        let items = self
            .qualification_items
            .into_iter()
            .flat_map(|items| items.rows(decode_item))
            .map(|item| {
                let mut item = item?;
                bind.qualification(&mut item)?;
                Ok(item)
            });
        // The declaration is first published after this producer-local binding. A previously
        // bound projection retains its complete immutable parameters on every subsequent exchange.
        spec.base_binding.clone_from(&binding);
        FactWriter::write_qualified_controlled(stage, spec, records, items, dependencies, &())?;
        Ok(())
    }
}

struct Binder<'a> {
    local: &'a str,
    base: &'a str,
    external: std::collections::BTreeSet<String>,
    producer: bool,
}
impl Binder<'_> {
    fn node(&self, node: &mut graphite_schema::NodeRef, immutable: bool) -> Result<(), FactError> {
        if node.scope == self.local && (!immutable || self.producer) {
            self.base.clone_into(&mut node.scope);
        } else if node.scope != self.base && !self.external.contains(&node.scope) {
            return Err(FactError::Invalid(
                "node reference outside the staged base and its declared dependencies".into(),
            ));
        }
        Ok(())
    }
    fn qualification(
        &self,
        item: &mut graphite_schema::qualification::Item,
    ) -> Result<(), FactError> {
        use graphite_schema::qualification::{Basis, DomainKey, Item, Subject};
        let typed = match item {
            Item::Basis {
                source:
                    Basis::Direct {
                        locator: Some(locator),
                        ..
                    },
                ..
            } => {
                if let Subject::Node { reference } = &mut locator.subject {
                    self.node(reference, false)?;
                }
                Some(&mut locator.details)
            }
            Item::Basis {
                source: Basis::Derived { context, .. },
                ..
            } => Some(context),
            Item::Domain { key, .. } => match key {
                DomainKey::Node { reference } => {
                    self.node(reference, false)?;
                    None
                }
                DomainKey::Named { key } => Some(key),
                _ => None,
            },
            _ => None,
        };
        if let Some(t) = typed {
            for v in t.roles.values_mut() {
                self.value(v, false)?;
            }
        }
        Ok(())
    }
    fn value(&self, value: &mut Value, immutable: bool) -> Result<(), FactError> {
        match value {
            Value::NodeRef(node) => self.node(node, immutable)?,
            Value::List(values) => {
                for v in values {
                    self.value(v, immutable)?;
                }
            }
            Value::Record(fields) => {
                for v in fields.values_mut() {
                    self.value(v, immutable)?;
                }
            }
            Value::ListTree(tokens) => {
                for token in tokens {
                    if let TreeToken::Leaf { value: leaf, .. } = token {
                        self.value(leaf, immutable)?;
                    }
                }
            }
            // RecordRefs have their own dataset scope. User strings and opaque values are never remapped.
            _ => {}
        }
        Ok(())
    }
}

/// Stream the complete `facts` member of a frontend interchange document. The caller supplies
/// its matching physical base and publishes the output only after this function succeeds.
/// Returns the required outer document version. Existing immutable bindings are retained.
pub fn export_dataset_json(
    mut output: impl Write,
    store: &FactStore,
    dependencies: &[&FactStore],
) -> Result<u32, FactError> {
    let spec = store.spec();
    let stores: Vec<_> = std::iter::once(store)
        .chain(dependencies.iter().copied())
        .collect();
    let federation = federate(&stores, &())?;
    if spec.qualification.is_some() {
        crate::facts::qualification::qualified_view(&stores, &spec.scope, &())?;
    }
    output.write_all(br#"{"producerNodeScope":"producer:bound","spec":"#)?;
    serde_json::to_writer(&mut output, spec)?;
    output.write_all(br#","records":["#)?;
    let mut first = true;
    for f in &spec.families {
        federation.scan(&spec.scope, &f.definition.id, &(), &mut |row| {
            if !first {
                output.write_all(b",")?;
            }
            first = false;
            output.write_all(&graphite_schema::encode_record(row)?)?;
            Ok(())
        })?;
    }
    output.write_all(b"]")?;
    if spec.qualification.is_some() {
        output.write_all(br#","qualificationItems":["#)?;
        let mut first = true;
        store.scan_qualification_controlled(&(), &mut |item| {
            if !first {
                output.write_all(b",")?;
            }
            first = false;
            output.write_all(&graphite_schema::qualification::encode_item(item)?)?;
            Ok(())
        })?;
        output.write_all(b"]")?;
    }
    output.write_all(b"}")?;
    Ok(
        if spec.qualification.is_some()
            || !spec.projections.is_empty()
            || !spec.projection_applicability.is_empty()
        {
            3
        } else {
            2
        },
    )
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
    #[test]
    fn v3_remaps_only_typed_producer_references_before_first_publication() {
        use graphite_schema::projection::{resolve_projection, ProjectionError};
        let tmp = tempfile::tempdir().unwrap();
        let mut doc = document();
        doc["version"] = json!(3);
        doc["requiredCapabilities"] = json!([QUALIFIED_CAPABILITY]);
        let mut projection = serde_json::from_str::<serde_json::Value>(include_str!(
            "../../../schema/tests/fixtures/projection_v1.json"
        ))
        .unwrap()["future"]
            .clone();
        let local = json!({"scope":"producer:saved","id":0});
        projection["bindings"][0]["plan"]["parameters"] = json!({"kind":"record","value":{
            "target":{"kind":"node_ref","value":local},"literal":{"kind":"string","value":"producer:saved"}
        }});
        doc["facts"]["spec"]["projections"] = json!([projection]);
        doc["facts"]["spec"]["qualification"] = json!({"version":1,"counts":{"runs":0,"bases":0,"batches":0,"batch_members":0,"assignments":0,"domains":2,"claims":0}});
        doc["facts"]["qualificationItems"] = json!([
            {"kind":"domain","id":"all","key":{"kind":"scope"},"parent":null,"split":null},
            {"kind":"domain","id":"specific node","key":{"kind":"node","reference":local},"parent":"all","split":null}
        ]);
        let load = |directory: &str, doc: &serde_json::Value| {
            let path = tmp.path().join(directory);
            import_json(doc.to_string().as_bytes(), &path).unwrap();
            FactStore::open(&GraphSource::capture(&path).unwrap())
                .unwrap()
                .unwrap()
        };
        let a = load("a", &doc);
        let published = &a.spec().projections;
        let params = serde_json::to_value(&published[0].bindings[0].plan.parameters).unwrap();
        assert_eq!(
            params["value"]["target"]["value"]["scope"],
            a.spec().base_binding
        );
        assert_eq!(params["value"]["literal"]["value"], "producer:saved");
        let mut items = Vec::new();
        a.scan_qualification_controlled(&(), &mut |i| {
            items.push(serde_json::to_value(i)?);
            Ok(())
        })
        .unwrap();
        assert_eq!(items[1]["key"]["reference"]["scope"], a.spec().base_binding);
        let mut prebound = doc.clone();
        prebound["facts"]["spec"]["base_binding"] = json!(a.spec().base_binding);
        // An already published projection cannot acquire a new meaning by rebinding an alias.
        assert!(import_json(prebound.to_string().as_bytes(), &tmp.path().join("invalid")).is_err());
        prebound["facts"]["spec"]["projections"] = serde_json::to_value(published).unwrap();
        assert_eq!(load("replayed", &prebound).spec().projections, *published);
        let mut encoded = Vec::new();
        assert_eq!(export_dataset_json(&mut encoded, &a, &[]).unwrap(), 3);
        prebound["facts"] = serde_json::from_slice(&encoded).unwrap();
        let restored = load("exported", &prebound);
        assert_eq!(restored.snapshot(), a.snapshot());
        let mut independent = doc.clone();
        independent["nodes"][0]["value"] = json!("different base");
        let b = load("b", &independent);
        assert!(matches!(
            resolve_projection(
                &published[0].id,
                [published.first(), b.spec().projections.first()]
            ),
            Err(ProjectionError::Conflict(_))
        ));
        for (name, changed) in [
            ("wrong-version", {
                let mut d = doc.clone();
                d["version"] = json!(2);
                d["requiredCapabilities"] = json!([CAPABILITY]);
                d
            }),
            ("no-items", {
                let mut d = doc.clone();
                d["facts"]
                    .as_object_mut()
                    .unwrap()
                    .remove("qualificationItems");
                d
            }),
            ("foreign", {
                let mut d = doc.clone();
                d["facts"]["qualificationItems"][1]["key"]["reference"]["scope"] =
                    json!("undeclared");
                d
            }),
        ] {
            let out = tmp.path().join(name);
            assert!(import_json(changed.to_string().as_bytes(), &out).is_err());
            assert!(!out.exists());
        }
    }
    #[test]
    fn interchange_preserves_authorized_external_nodes_and_requires_exact_snapshot_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("foreign");
        let mut producer = document();
        producer["facts"]["spec"]["scope"] = json!("B");
        producer["facts"]["records"][0]["reference"]["scope"] = json!("B");
        import_json(producer.to_string().as_bytes(), &base).unwrap();
        let foreign = FactStore::open(&GraphSource::capture(&base).unwrap())
            .unwrap()
            .unwrap();
        let mut d = document();
        d["version"] = json!(3);
        d["requiredCapabilities"] = json!([QUALIFIED_CAPABILITY]);
        d["nodes"][0]["value"] = json!("different local node zero");
        d["facts"]["spec"]["dependencies"] = json!([foreign.snapshot()]);
        let path = "/facts/records/0/roles/items/value/0/value/1/value/value/node/value/scope";
        *d.pointer_mut(path).unwrap() = json!(foreign.spec().base_binding);
        let out = tmp.path().join("external");
        assert!(import_json(d.to_string().as_bytes(), &out).is_err());
        super::super::import_json_with_dependencies(d.to_string().as_bytes(), &out, &[&foreign])
            .unwrap();
        let stored = FactStore::open(&GraphSource::capture(&out).unwrap())
            .unwrap()
            .unwrap();
        let mut export = vec![];
        assert_eq!(
            export_dataset_json(&mut export, &stored, &[&foreign]).unwrap(),
            2
        );
        let out: serde_json::Value = serde_json::from_slice(&export).unwrap();
        assert_eq!(out["records"], d["facts"]["records"]);
        d["facts"]["spec"]["dependencies"][0]["catalog_sha256"] = json!("f".repeat(64));
        assert!(super::super::import_json_with_dependencies(
            d.to_string().as_bytes(),
            &tmp.path().join("wrong"),
            &[&foreign]
        )
        .is_err());
    }
}
