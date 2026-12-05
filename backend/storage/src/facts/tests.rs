use super::*;
use graphite_schema::{NodeRef, RecordRef, Role, Value, ValueType};
use std::fs;
use std::path::Path;

pub(super) fn base(dir: &Path) {
    crate::interchange::import_json(&br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":2},{"id":1,"kind":"NullConstant"}],"edges":[]}"#[..],dir).unwrap();
}
fn src(dir: &Path) -> GraphSource {
    GraphSource::Dir(dir.to_owned())
}
fn id(name: &str) -> DefinitionId {
    DefinitionId {
        namespace: "test".into(),
        name: name.into(),
        version: "1".into(),
    }
}
fn family(
    name: &str,
    count: u64,
    roles: impl IntoIterator<Item = (&'static str, ValueType)>,
) -> FamilySpec {
    FamilySpec {
        definition: Definition {
            id: id(name),
            meaning: name.into(),
            roles: roles
                .into_iter()
                .map(|(s, value_type)| {
                    (
                        s.into(),
                        Role {
                            required: true,
                            value_type,
                        },
                    )
                })
                .collect(),
            identity: vec![],
            dependencies: BTreeSet::new(),
        },
        count,
    }
}
fn spec(dir: &Path, families: Vec<FamilySpec>) -> DatasetSpec {
    DatasetSpec {
        qualification: None,
        projections: Vec::new(),
        projection_applicability: Vec::new(),
        dependencies: Vec::new(),
        scope: "test-output".into(),
        base_binding: FactStore::base_binding(&src(dir)).unwrap(),
        families,
        runs: vec![],
        coverage: vec![],
    }
}
fn reference(family: &str, key: &str) -> RecordRef {
    RecordRef {
        scope: "test-output".into(),
        definition: id(family),
        id: key.into(),
    }
}
fn fact(
    family: &str,
    key: &str,
    roles: impl IntoIterator<Item = (&'static str, Value)>,
) -> FactRecord {
    FactRecord {
        reference: reference(family, key),
        roles: roles.into_iter().map(|(s, v)| (s.into(), v)).collect(),
    }
}
fn text(dir: &Path, s: &str) {
    let def = family("text", 1, [("value", ValueType::String)]);
    let data = spec(dir, vec![def]);
    FactWriter::write(
        dir,
        data,
        [Ok(fact("text", "a", [("value", Value::String(s.into()))]))],
    )
    .unwrap();
}
fn text_values(store: &FactStore) -> Vec<Value> {
    let mut values = vec![];
    assert_eq!(
        store
            .scan(&id("text"), &mut |r| {
                values.push(r.roles["value"].clone());
                Ok(())
            })
            .unwrap(),
        1
    );
    values
}

#[test]
fn forward_references_across_shards_include_zero_families_and_duplicate_argument_positions() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    let mut grouped = family(
        "caller",
        1,
        [(
            "args",
            ValueType::List {
                element: Box::new(ValueType::RecordRef {
                    definition: id("value"),
                }),
                ordered: true,
                allow_duplicates: true,
            },
        )],
    );
    grouped.definition.dependencies.insert(id("value"));
    let data = spec(
        &dir,
        vec![grouped, family("value", 1, []), family("unused", 0, [])],
    );
    let target = Value::RecordRef(reference("value", "x"));
    let call = fact(
        "caller",
        "c",
        [("args", Value::List(vec![target.clone(), target]))],
    );
    FactWriter::write(
        &dir,
        data.clone(),
        [Ok(call.clone()), Ok(fact("value", "x", []))],
    )
    .unwrap();
    let packed = root.path().join("g.graphite");
    crate::container::pack(&dir, &packed).unwrap();
    for source in [src(&dir), GraphSource::open(&packed).unwrap()] {
        let store = FactStore::open(&source).unwrap().unwrap();
        assert_eq!(store.catalog.version, COMPACT_CATALOG_VERSION);
        assert_eq!(store.spec(), &data);
        let mut rows = vec![];
        assert_eq!(
            store
                .scan(&id("caller"), &mut |r| {
                    rows.push(r.clone());
                    Ok(())
                })
                .unwrap(),
            1
        );
        assert_eq!(rows, std::slice::from_ref(&call));
        assert_eq!(
            store
                .scan(&id("unused"), &mut |_| panic!("empty family"))
                .unwrap(),
            0
        );
    }
}

#[test]
fn same_inode_rewrite_during_scan_cannot_report_success_but_directory_replacement_keeps_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    text(&dir, "old");
    let old = FactStore::open(&src(&dir)).unwrap().unwrap();
    let moved = root.path().join("old");
    fs::rename(&dir, &moved).unwrap();
    base(&dir);
    text(&dir, "new");
    let new = FactStore::open(&src(&dir)).unwrap().unwrap();
    assert_eq!(text_values(&old), [Value::String("old".into())]);
    assert_eq!(text_values(&new), [Value::String("new".into())]);
    // File::write truncates and rewrites the pinned old inode. The new payload
    // is otherwise valid and has exactly the same length and record identity.
    fs::write(
        moved.join(payload_name(0)),
        fs::read(dir.join(payload_name(0))).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        old.scan(&id("text"), &mut |_| Ok(())),
        Err(FactError::Integrity(_))
    ));
    assert_eq!(text_values(&new), [Value::String("new".into())]);
}

#[test]
fn mutation_from_visitor_is_detected_before_completion_when_unread_bytes_are_changed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    let def = family("text", 2, [("value", ValueType::String)]);
    let data = spec(&dir, vec![def]);
    let rows = [
        fact("text", "first", [("value", Value::String("a".into()))]),
        fact(
            "text",
            "second",
            [("value", Value::String("z".repeat(90000)))],
        ),
    ];
    FactWriter::write(&dir, data, rows.into_iter().map(Ok)).unwrap();
    let store = FactStore::open(&src(&dir)).unwrap().unwrap();
    let path = dir.join(payload_name(0));
    let mut changed = false;
    assert!(store
        .scan(&id("text"), &mut |_| {
            if !changed {
                let mut bytes = fs::read(&path)?;
                let i = bytes.iter().rposition(|c| *c == b'z').unwrap();
                bytes[i] = b'x';
                fs::write(&path, bytes)?;
                changed = true;
            }
            Ok(())
        })
        .is_err());
    assert!(changed);
}

#[test]
fn duplicate_semantic_identity_missing_target_wrong_scope_and_short_inventory_roll_back() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    let original = FactStore::base_binding(&src(&dir)).unwrap();
    let mut d = family("decl", 2, [("name", ValueType::String)]);
    d.definition.identity = vec!["name".into()];
    let row = |id| fact("decl", id, [("name", Value::String("same".into()))]);
    assert!(FactWriter::write(
        &dir,
        spec(&dir, vec![d.clone()]),
        [Ok(row("a")), Ok(row("b"))]
    )
    .is_err());
    assert!(FactWriter::write(&dir, spec(&dir, vec![d]), [Ok(row("a"))]).is_err());
    let d = family(
        "decl",
        1,
        [(
            "other",
            ValueType::RecordRef {
                definition: id("decl"),
            },
        )],
    );
    for (scope, key) in [("test-output", "missing"), ("another-output", "a")] {
        let mut target = reference("decl", key);
        target.scope = scope.into();
        let row = fact("decl", "a", [("other", Value::RecordRef(target))]);
        assert!(matches!(
            FactWriter::write(&dir, spec(&dir, vec![d.clone()]), [Ok(row)]),
            Err(FactError::Schema(SchemaError::MissingReference(_)))
        ));
    }
    assert_eq!(FactStore::base_binding(&src(&dir)).unwrap(), original);
    assert!(FactStore::open(&src(&dir)).unwrap().is_none());
}

#[test]
fn authoritative_files_affect_binding_but_derived_indexes_and_fact_files_do_not() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    let original = FactStore::base_binding(&src(&dir)).unwrap();
    fs::write(dir.join("graph.callsite-string-index"), b"cache").unwrap();
    text(&dir, "ok");
    assert_eq!(FactStore::base_binding(&src(&dir)).unwrap(), original);
    fs::write(
        dir.join("graph.resources"),
        b"changed authoritative content",
    )
    .unwrap();
    assert_ne!(FactStore::base_binding(&src(&dir)).unwrap(), original);
    assert!(matches!(
        FactStore::open(&src(&dir)),
        Err(FactError::Integrity(_))
    ));
}

#[test]
fn missing_seal_catalogue_or_family_is_corruption_not_an_undeclared_fact() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    text(&dir, "ok");
    for name in [SEAL_NAME, CATALOG_NAME, &payload_name(0)] {
        let path = dir.join(name);
        let data = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(matches!(
            FactStore::open(&src(&dir)),
            Err(FactError::Integrity(_))
        ));
        fs::write(path, data).unwrap();
    }
    fs::write(dir.join(CATALOG_NAME), b"{}").unwrap();
    assert!(matches!(
        FactStore::open(&src(&dir)),
        Err(FactError::Integrity(_))
    ));
}

#[test]
fn corrupt_independent_unselected_family_does_not_require_decoding_its_records() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    let data = spec(&dir, vec![family("first", 1, []), family("second", 1, [])]);
    FactWriter::write(
        &dir,
        data,
        [Ok(fact("first", "a", [])), Ok(fact("second", "b", []))],
    )
    .unwrap();
    let path = dir.join(payload_name(1));
    let mut bytes = fs::read(&path).unwrap();
    bytes[4] = b'x';
    fs::write(path, bytes).unwrap();
    let store = FactStore::open(&src(&dir)).unwrap().unwrap();
    assert_eq!(store.scan(&id("first"), &mut |_| Ok(())).unwrap(), 1);
    assert!(store.validate_all().is_err());
}

#[test]
fn legacy_node_references_check_sparse_nonmonotonic_physical_frames_and_reject_truncated_payload() {
    let root = tempfile::tempdir().unwrap();
    for broken in [true, false] {
        let dir = root.path().join(broken.to_string());
        base(&dir);
        // ID 7 is first physically, then ID 2. ID 3 has no record.
        let mut data = vec![];
        data.extend((crate::io::MAGIC_NODEDATA | 3).to_be_bytes());
        data.extend(2i32.to_be_bytes());
        data.extend(7u32.to_be_bytes());
        data.push(crate::node::TAG_INT_CONSTANT);
        if !broken {
            data.extend(42i32.to_be_bytes());
        }
        let pos = data.len();
        data.extend(2u32.to_be_bytes());
        data.push(crate::node::TAG_NULL_CONSTANT);
        fs::write(dir.join("graph.nodedata"), data).unwrap();
        let mut offs = vec![];
        offs.extend((crate::io::MAGIC_NODEOFFSETS | 3).to_be_bytes());
        offs.extend(8u32.to_be_bytes());
        for i in 0..8 {
            offs.extend(
                match i {
                    2 => pos as u64 + 1,
                    7 => 9,
                    _ => 0,
                }
                .to_be_bytes(),
            );
        }
        fs::write(dir.join("graph.nodeoffsets"), offs).unwrap();
        let d = family("ref", 1, [("node", ValueType::NodeRef)]);
        let specification = spec(&dir, vec![d]);
        let scope = specification.base_binding.clone();
        let node = |scope: &str, id| {
            fact(
                "ref",
                "r",
                [(
                    "node",
                    Value::NodeRef(NodeRef {
                        scope: scope.into(),
                        id,
                    }),
                )],
            )
        };
        for bad in [node(&scope, 3), node("test-output", 7)] {
            assert!(FactWriter::write(&dir, specification.clone(), [Ok(bad)]).is_err());
        }
        let result = FactWriter::write(&dir, specification, [Ok(node(&scope, 7))]);
        if broken {
            assert!(matches!(result, Err(FactError::Integrity(_))))
        } else {
            result.unwrap();
        }
    }
}

#[test]
fn temporary_key_index_is_exact_after_multiple_growths() {
    let mut index = super::keys::Keys::new(0, &()).unwrap();
    for i in 0u16..200 {
        index.insert(&i.to_be_bytes()).unwrap();
    }
    for i in 0u16..200 {
        assert!(index.contains(&i.to_be_bytes()).unwrap());
    }
    assert!(!index.contains(&200u16.to_be_bytes()).unwrap());
    assert!(index.insert(&8u16.to_be_bytes()).is_err());
}

#[test]
fn legacy_inventory_projects_pinned_values_and_includes_zero_families_without_claims() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    let packed = root.path().join("a.graphite");
    crate::container::pack(&dir, &packed).unwrap();
    let directory = LegacyFactStore::open(&src(&dir)).unwrap();
    let archive_source = GraphSource::open(&packed).unwrap();
    let archive = LegacyFactStore::open(&archive_source).unwrap();
    let GraphSource::Container(container) = &archive_source else {
        unreachable!()
    };
    let offset = container.entry("graph.nodedata").unwrap().offset;
    let mut archive_file = std::fs::OpenOptions::new()
        .write(true)
        .open(&packed)
        .unwrap();
    use std::io::{Seek, Write};
    archive_file
        .seek(std::io::SeekFrom::Start(offset + 13))
        .unwrap();
    archive_file.write_all(&42i32.to_be_bytes()).unwrap();
    assert!(LegacyFactStore::open(&archive_source).is_err());
    fs::write(dir.join("graph.nodedata"), b"damaged after open").unwrap();
    for store in [&directory, &archive] {
        let spec = store.spec();
        assert_eq!(spec, archive.spec());
        assert_eq!(spec.scope, spec.base_binding);
        assert!(spec.coverage.is_empty() && spec.runs.is_empty());
        assert_eq!(
            spec.families
                .iter()
                .filter(|f| f.definition.id.namespace == "graphite.legacy.node" && f.count > 0)
                .count(),
            2
        );
        assert_eq!(
            spec.families.len(),
            crate::node::TAG_COUNT
                + crate::edge_projection::definitions().len()
                + crate::metadata_projection::definitions().len()
                + super::sidecars::definitions().len()
        );
        let f = &spec.families[crate::node::TAG_INT_CONSTANT as usize];
        assert_eq!(f.count, 1);
        assert_eq!(
            store
                .scan(&f.definition.id, &mut |r| {
                    assert_eq!(r.reference.id, "0");
                    assert_eq!(r.roles["value"], Value::I32(2));
                    assert_eq!(
                        r.roles["source_node"],
                        Value::NodeRef(NodeRef {
                            scope: spec.scope.clone(),
                            id: 0
                        })
                    );
                    Ok(())
                })
                .unwrap(),
            1
        );
        store.validate_all().unwrap();
    }
}

#[test]
fn legacy_selection_checks_only_requested_values_and_refuses_unbound_ordinal_data() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    fs::write(dir.join("graph.callsite-ordinals"), b"unbound").unwrap();
    let path = dir.join("graph.nodedata");
    let mut data = fs::read(&path).unwrap();
    // IntConstant and StringConstant have one 4-byte payload. The new string ID is dangling.
    data[12] = crate::node::TAG_STRING_CONSTANT;
    data[13..17].copy_from_slice(&u32::MAX.to_be_bytes());
    fs::write(path, data).unwrap();
    let store = LegacyFactStore::open(&src(&dir)).unwrap();
    let scan = |tag: u8| {
        store.scan(
            &store.spec().families[usize::from(tag)].definition.id,
            &mut |_| Ok(()),
        )
    };
    assert_eq!(scan(crate::node::TAG_NULL_CONSTANT).unwrap(), 1);
    assert!(matches!(
        scan(crate::node::TAG_STRING_CONSTANT),
        Err(FactError::Integrity(_))
    ));
    assert!(matches!(
        scan(crate::node::TAG_CALL_SITE_NODE),
        Err(FactError::Integrity(_))
    ));
    assert!(store.validate_all().is_err());
}

#[test]
fn legacy_saved_node_families_export_and_reopen_through_generic_storage() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    let nodes = (0..crate::node::TAG_COUNT)
        .map(
            |id| serde_json::json!({"id":id,"kind":"StringConstant","value":(["a","b","c"][id%3])}),
        )
        .collect::<Vec<_>>();
    let graph = serde_json::json!({"version":1,"methods":[],"nodes":nodes,"edges":[]});
    crate::interchange::import_json(&serde_json::to_vec(&graph).unwrap()[..], &dir).unwrap();
    const FIXTURES: &str = include_str!(
        "../../../../frontend/jvm/webgraph/src/test/resources/legacy-node-records.txt"
    );
    let rows = FIXTURES.lines().filter(|line| line.starts_with("3 "));
    let count = crate::node::TAG_COUNT as u32;
    let mut data = (crate::io::MAGIC_NODEDATA | 3).to_be_bytes().to_vec();
    data.extend(count.to_be_bytes());
    let mut offsets = (crate::io::MAGIC_NODEOFFSETS | 3).to_be_bytes().to_vec();
    offsets.extend(count.to_be_bytes());
    for line in rows {
        let mut fields = line.split_whitespace().skip(1);
        let tag = fields.next().unwrap().parse::<u8>().unwrap();
        offsets.extend((data.len() as u64 + 1).to_be_bytes());
        data.extend(u32::from(tag).to_be_bytes());
        data.push(tag);
        for word in fields {
            for pair in word.as_bytes().as_chunks::<2>().0 {
                data.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap());
            }
        }
    }
    fs::write(dir.join("graph.nodedata"), data).unwrap();
    fs::write(dir.join("graph.nodeoffsets"), offsets).unwrap();
    let view = LegacyFactStore::open(&src(&dir)).unwrap();
    let mut rows = Vec::new();
    for family in &view.spec().families {
        if family.definition.id.namespace == "graphite.legacy.node" {
            assert_eq!(family.count, 1);
        }
        assert_eq!(
            view.scan(&family.definition.id, &mut |r| {
                rows.push(r.clone());
                Ok(())
            })
            .unwrap(),
            family.count
        );
    }
    FactWriter::write(&dir, view.spec().clone(), rows.clone().into_iter().map(Ok)).unwrap();
    let stored = FactStore::open(&src(&dir)).unwrap().unwrap();
    assert_eq!(view.spec(), stored.spec());
    assert_stored_rows(&stored, &rows);
}

#[test]
fn legacy_callsite_metadata_validates_ordinal_ownership_order_and_origins() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    let method =
        serde_json::json!({"declaringClass":"C","name":"m","returnType":"V","parameterTypes":[]});
    let call = |id| serde_json::json!({"id":id,"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]});
    let graph = serde_json::json!({"version":1,"methods":[method],"nodes":[call(0),call(1),{"id":2,"kind":"NullConstant"}],"edges":[]});
    crate::interchange::import_json(&serde_json::to_vec(&graph).unwrap()[..], &dir).unwrap();
    let metadata = fs::read(dir.join("graph.metadata")).unwrap();
    for (ordinals, origins, valid) in [
        (vec![(0, 1), (1, -1)], vec![(1, 0)], true),
        (vec![(1, -1), (0, 1)], vec![], false),
        (vec![(0, 0), (0, -1)], vec![], false),
        (vec![(0, 1), (1, 2)], vec![(1, 0)], false),
        (vec![(0, 1), (1, -1)], vec![(1, 2)], false),
        (vec![(2, 1)], vec![], false),
    ] {
        let pairs: Vec<(u32, i32)> = ordinals;
        let origins: Vec<(u32, i32)> = origins;
        let mut entries = Vec::new();
        for (id, value) in pairs.iter().chain(&origins) {
            entries.extend(id.to_be_bytes());
            entries.extend(value.to_be_bytes());
        }
        let mut index = (pairs.len() as u32).to_be_bytes().to_vec();
        index.extend((origins.len() as u32).to_be_bytes());
        index.extend(pairs[0].0.to_be_bytes());
        index.extend(Sha256::digest(&entries));
        let binding = Sha256::digest(&index);
        let mut raw = (crate::node::MAGIC_CALL_SITE_ORDINALS | 4)
            .to_be_bytes()
            .to_vec();
        raw.extend(binding);
        raw.extend(index);
        raw.extend(entries);
        let mut meta = metadata.clone();
        meta.extend((crate::metadata::MAGIC_CALL_SITE_ORDINALS_BINDING | 2).to_be_bytes());
        meta.extend(binding);
        fs::write(dir.join("graph.metadata"), meta).unwrap();
        fs::write(dir.join("graph.callsite-ordinals"), raw).unwrap();
        let store = LegacyFactStore::open(&src(&dir)).unwrap();
        let f = &store.spec().families[usize::from(crate::node::TAG_CALL_SITE_NODE)];
        let mut derived = None;
        let source = GraphSource::capture(&dir).unwrap();
        let lookup = node_projection(&source, &store.spec().base_binding, &()).unwrap();
        if valid {
            // Interrupt at the lazy metadata copy. The same lookup must retry successfully.
            struct CancelMetadata(usize);
            impl FactControl for CancelMetadata {
                fn checkpoint(&self, _: u64, bytes: u64) -> Result<(), FactError> {
                    if bytes == self.0 as u64 {
                        Err(FactError::Interrupted)
                    } else {
                        Ok(())
                    }
                }
            }
            let reference = NodeRef {
                scope: lookup.base_binding().into(),
                id: 1,
            };
            let metadata_len = fs::metadata(dir.join("graph.metadata")).unwrap().len() as usize;
            assert!(matches!(
                lookup.lookup(&reference, &CancelMetadata(metadata_len)),
                Err(FactError::Interrupted)
            ));
        }
        let pointed = lookup.lookup(
            &NodeRef {
                scope: lookup.base_binding().into(),
                id: 1,
            },
            &(),
        );
        let result = store.scan(&f.definition.id, &mut |r| {
            if r.reference.id == "1" {
                derived = Some(r.clone());
            }
            Ok(())
        });
        if valid {
            assert_eq!(result.unwrap(), 2);
            let row = derived.unwrap();
            assert_eq!(pointed.unwrap(), row);
            assert_eq!(row.roles["ordinal"], Value::I32(-1));
            assert_eq!(
                row.roles["origin"],
                Value::NodeRef(NodeRef {
                    scope: store.spec().scope.clone(),
                    id: 0
                })
            );
        } else {
            assert!(matches!(result, Err(FactError::Integrity(_))));
            assert!(matches!(pointed, Err(FactError::Integrity(_))));
            assert!(derived.is_none());
        }
    }
}

#[test]
fn independent_method_and_empty_enum_group_survive_with_no_node_or_edge_records() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    crate::interchange::import_json(&br#"{"version":1,"methods":[{"declaringClass":"Colors","name":"values","returnType":"Colors[]","parameterTypes":[]}],"nodes":[],"edges":[]}"#[..],&dir).unwrap();
    let source = src(&dir);
    let strings = crate::strings::StringTable::load_for_declared_types(&source).unwrap();
    let colors = strings.index_of("Colors").unwrap() as u32;
    let path = dir.join("graph.metadata");
    let mut data = fs::read(&path).unwrap();
    // Header with one parameterless method, followed by two empty hierarchy tables.
    let mut group = 1u32.to_be_bytes().to_vec();
    group.extend(colors.to_be_bytes());
    group.extend(0u32.to_be_bytes());
    data.splice(32..36, group);
    fs::write(&path, &data).unwrap();
    let store = LegacyFactStore::open(&source).unwrap();
    let mut rows = Vec::new();
    for f in &store.spec().families {
        assert_eq!(
            store
                .scan(&f.definition.id, &mut |r| {
                    rows.push(r.clone());
                    Ok(())
                })
                .unwrap(),
            f.count
        );
    }
    assert_eq!(
        rows.iter()
            .filter(|r| r.reference.definition.namespace == "graphite.legacy.metadata")
            .count(),
        2
    );
    assert_eq!(rows[0].reference.definition.name, "MethodDeclaration");
    let Value::Record(method) = &rows[0].roles["method"] else {
        panic!("missing method descriptor")
    };
    assert_eq!(method["return_type"], Value::String("Colors[]".into()));
    assert_eq!(rows[1].reference.definition.name, "EnumValueInventory");
    assert_eq!(rows[1].roles["key"], Value::String("Colors".into()));
    assert_eq!(rows[1].roles["values"], Value::List(Vec::new()));
    FactWriter::write(&dir, store.spec().clone(), rows.iter().cloned().map(Ok)).unwrap();
    let saved = FactStore::open(&source).unwrap().unwrap();
    assert_stored_rows(&saved, &rows);
    // A partial trailer is invalid for a fresh view; the open store's bytes remain pinned.
    data.extend([0x47, 0x52]);
    fs::write(path, data).unwrap();
    assert!(LegacyFactStore::open(&source).is_err());
    store.validate_all().unwrap();
}

#[test]
fn v1_physical_offsets_and_v2_missing_offsets_have_stable_distinct_hash_domains() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    for (name, bytes) in [
        ("forward.graph", b"G".as_slice()),
        ("forward.properties", b"nodes=8\n"),
        ("graph.labels", b"L"),
        ("graph.metadata", b"M"),
        ("graph.strings", b"S"),
    ] {
        fs::write(dir.join(name), bytes).unwrap();
    }
    let mut data = (crate::io::MAGIC_NODEDATA | 3).to_be_bytes().to_vec();
    data.extend(2u32.to_be_bytes());
    data.extend(7u32.to_be_bytes());
    data.push(crate::node::TAG_NULL_CONSTANT);
    data.extend(2u32.to_be_bytes());
    data.push(crate::node::TAG_INT_CONSTANT);
    data.extend(42i32.to_be_bytes());
    let path = dir.join("graph.nodedata");
    fs::write(&path, &data).unwrap();
    let offset_path = dir.join("graph.nodeoffsets");
    let mut offsets = (crate::io::MAGIC_NODEOFFSETS | 3).to_be_bytes().to_vec();
    offsets.extend(8u32.to_be_bytes());
    for offset in [0u64, 0, 14, 0, 0, 0, 0, 9] {
        offsets.extend(offset.to_be_bytes());
    }
    let source = src(dir);
    fs::write(&offset_path, &offsets).unwrap();
    assert_eq!(
        FactStore::base_binding(&source).unwrap(),
        "sha256:ca6d3b8553bcaadbc101c894f875238c955d2d5804768d6af65ae243b221df66"
    );
    fs::remove_file(&offset_path).unwrap();
    let expected = "sha256:e220270c539b102a128b80134818f7cc595c021cad5476c55ee79fc2ab80126f";
    assert_eq!(FactStore::base_binding(&source).unwrap(), expected);
    let store = BoundBase::open(&source).unwrap();
    let nodes = store.node_domain(&()).unwrap();
    assert_eq!(nodes.capacity(), 8);
    assert!(nodes.contains(7, &()).unwrap() && nodes.contains(2, &()).unwrap());
    for hole in [0, 3, 6, 8, u32::MAX] {
        assert!(!nodes.contains(hole, &()).unwrap());
    }
    let def = family("usage", 1, [("node", ValueType::NodeRef)]);
    let spec = spec(dir, vec![def]);
    let row = fact(
        "usage",
        "r",
        [(
            "node",
            Value::NodeRef(NodeRef {
                scope: expected.into(),
                id: 7,
            }),
        )],
    );
    FactWriter::write(dir, spec, [Ok(row)]).unwrap();
    FactStore::open(&source)
        .unwrap()
        .unwrap()
        .validate_all()
        .unwrap();
    assert!(!offset_path.exists());
    for (at, val) in [(4, 3u32), (13, 7), (13, 8)] {
        let mut bad = data.clone();
        bad[at..at + 4].copy_from_slice(&val.to_be_bytes());
        fs::write(&path, bad).unwrap();
        assert!(FactStore::base_binding(&source).is_err());
    }
    let mut bad = data.clone();
    bad.push(0);
    fs::write(&path, &bad).unwrap();
    assert!(FactStore::base_binding(&source).is_err());
    fs::write(&path, &data[..data.len() - 1]).unwrap();
    assert!(FactStore::base_binding(&source).is_err());
    let mut bad = data.clone();
    bad[12] = 255;
    fs::write(&path, bad).unwrap();
    assert!(FactStore::base_binding(&source).is_err());
    fs::write(&path, &data).unwrap();
    for invalid in [
        "nodes=8\nnodes:8",
        "nodes=-1",
        "nodes=2147483648",
        "#nodes=8\n",
    ] {
        fs::write(dir.join("forward.properties"), invalid).unwrap();
        assert!(FactStore::base_binding(&source).is_err());
    }
    assert!(!offset_path.exists());
}

#[test]
fn historical_dense_directory_round_trips_legacy_projection_without_creating_offsets() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    let source = src(&dir);
    let previous = LegacyFactStore::open(&source).unwrap();
    fs::remove_file(dir.join("graph.nodeoffsets")).unwrap();
    let view = LegacyFactStore::open(&source).unwrap();
    assert_ne!(previous.spec().base_binding, view.spec().base_binding);
    assert_eq!(previous.spec().families, view.spec().families);
    for f in &view.spec().families {
        assert_eq!(
            view.scan(&f.definition.id, &mut |r| {
                assert_eq!(r.reference.scope, view.spec().scope);
                if let Some(Value::NodeRef(node)) = r.roles.get("source_node") {
                    assert_eq!(node.scope, view.spec().base_binding);
                }
                Ok(())
            })
            .unwrap(),
            f.count
        );
    }
    view.validate_all().unwrap();
    assert!(!dir.join("graph.nodeoffsets").exists());
}

#[test]
fn native_graph_and_fact_readers_open_the_same_offsetless_directory_and_archive() {
    use crate::{
        container::{pack, Container},
        Graph,
    };
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    crate::interchange::import_json(&br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":42},{"id":1,"kind":"NullConstant"}],"edges":[{"from":0,"to":1,"kind":"ASSIGN"}]}"#[..],&dir).unwrap();
    let original = Graph::load(&dir).unwrap();
    let offset_path = dir.join("graph.nodeoffsets");
    fs::remove_file(&offset_path).unwrap();
    assert!(Graph::load(&dir).is_err());
    fs::remove_file(dir.join("graph.manifest")).unwrap();
    let def = family("use", 1, [("node", ValueType::NodeRef)]);
    let spec = spec(&dir, vec![def]);
    let row = fact(
        "use",
        "member",
        [(
            "node",
            Value::NodeRef(NodeRef {
                scope: spec.base_binding.clone(),
                id: 1,
            }),
        )],
    );
    FactWriter::write(&dir, spec.clone(), [Ok(row.clone())]).unwrap();
    // A same-length optional entry lets the corruption case below exercise a
    // syntactically valid manifest that advertises a physically absent offset file.
    fs::write(dir.join("x".repeat("graph.nodeoffsets".len())), b"fixture").unwrap();
    let packed = root.path().join("historical.graphite");
    pack(&dir, &packed).unwrap();
    let archive = Container::open(&packed).unwrap();
    assert!(archive.entry("graph.nodeoffsets").is_none());
    assert!(archive.verify().unwrap().ok());
    for path in [&dir, &packed] {
        let graph = Graph::load(path).unwrap();
        assert_eq!(graph.node_capacity(), original.node_capacity());
        assert_eq!(graph.node_count(), original.node_count());
        for id in [0, 1, 2] {
            assert_eq!(graph.node(id), original.node(id));
            assert_eq!(
                graph.outgoing(id).collect::<Vec<_>>(),
                original.outgoing(id).collect::<Vec<_>>()
            );
        }
        let source = GraphSource::open(path).unwrap();
        let facts = FactStore::open(&source).unwrap().unwrap();
        assert_eq!(facts.spec(), &spec);
        assert_eq!(
            facts
                .scan(&row.reference.definition, &mut |r| {
                    assert_eq!(r, &row);
                    Ok(())
                })
                .unwrap(),
            1
        );
    }
    let entry = archive.entry(crate::container::MANIFEST_NAME).unwrap();
    let mut raw = fs::read(&packed).unwrap();
    let name = b"graph.nodeoffsets";
    let placeholder = vec![b'x'; name.len()];
    let manifest = &mut raw[entry.offset as usize..(entry.offset + entry.size) as usize];
    let at = manifest
        .windows(name.len())
        .position(|word| word == placeholder)
        .unwrap();
    manifest[at..at + name.len()].copy_from_slice(name);
    let missing = root.path().join("manifest-missing.graphite");
    fs::write(&missing, raw).unwrap();
    assert!(Graph::load(&missing).is_err());
    assert!(FactStore::base_binding(&GraphSource::open(&missing).unwrap()).is_err());
    assert!(!offset_path.exists());
    fs::write(&offset_path, b"x").unwrap();
    assert!(Graph::load(&dir).is_err());
    assert_eq!(fs::read(&offset_path).unwrap(), b"x");
    fs::remove_file(&offset_path).unwrap();
    let data = dir.join("graph.nodedata");
    let mut bytes = fs::read(&data).unwrap();
    bytes.pop();
    // Replace the inode so the original attached Graph retains its mapped data.
    let replacement = dir.join("replacement");
    fs::write(&replacement, bytes).unwrap();
    fs::rename(replacement, &data).unwrap();
    assert!(Graph::load(&dir).is_err());
    let broken = root.path().join("broken.graphite");
    pack(&dir, &broken).unwrap();
    assert!(Graph::load(&broken).is_err());
    assert!(!offset_path.exists());
}

#[test]
fn controlled_base_hash_and_record_identity_pass_stop_before_rows_and_retry_cleanly() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    fs::write(dir.join("graph.resources"), vec![1; 300_000]).unwrap();
    text(&dir, "one");
    let source = src(&dir);
    let bytes = std::cell::Cell::new(0u64);
    let abort = |_: u64, n: u64| {
        bytes.set(bytes.get() + n);
        if bytes.get() >= 131072 {
            Err(FactError::Interrupted)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        FactStore::open_controlled(&source, &abort),
        Err(FactError::Interrupted)
    ));
    // I/O checkpoints split large entries into 64KiB pieces.
    assert!(bytes.get() < 131072 + 65536);
    let store = FactStore::open(&source).unwrap().unwrap();
    let mut emitted = 0;
    let stop_at_key = |_: u64, n: u64| {
        if n == 8 {
            Err(FactError::Interrupted)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        store.scan_controlled(&id("text"), &stop_at_key, &mut |_| {
            emitted += 1;
            Ok(())
        }),
        Err(FactError::Interrupted)
    ));
    assert_eq!(emitted, 0);
    let seen = std::cell::Cell::new(false);
    let stop_after_visit = |_, _| {
        if seen.get() {
            Err(FactError::Interrupted)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        store.scan_controlled(&id("text"), &stop_after_visit, &mut |_| {
            seen.set(true);
            Ok(())
        }),
        Err(FactError::Interrupted)
    ));
    assert!(seen.get());
    assert_eq!(text_values(&store), [Value::String("one".into())]);
}

#[test]
fn controlled_legacy_scans_poll_for_uncounted_rows_and_unselected_metadata() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    let methods=(0..128).map(|i|serde_json::json!({"declaringClass":"C","name":format!("m{i}"),"parameterTypes":[],"returnType":"V"})).collect::<Vec<_>>();
    let nodes = (0..128)
        .map(|id| serde_json::json!({"id":id,"kind":"NullConstant"}))
        .collect::<Vec<_>>();
    let graph = serde_json::json!({"version":1,"methods":methods,"nodes":nodes,"edges":[]});
    crate::interchange::import_json(&serde_json::to_vec(&graph).unwrap()[..], &dir).unwrap();
    let store = LegacyFactStore::open(&src(&dir)).unwrap();
    for name in ["ClassConstant", "CallEdge", "BranchScope"] {
        let family = store
            .spec()
            .families
            .iter()
            .find(|f| f.definition.id.name == name)
            .unwrap();
        assert_eq!(family.count, 0);
        let work = std::cell::Cell::new(0u64);
        let limited = |n, _| {
            work.set(work.get() + n);
            if work.get() >= 12 {
                Err(FactError::Interrupted)
            } else {
                Ok(())
            }
        };
        assert!(
            matches!(
                store.scan_controlled(&family.definition.id, &limited, &mut |_| panic!(
                    "zero-count family emitted a row"
                )),
                Err(FactError::Interrupted)
            ),
            "{name}"
        );
        assert_eq!(
            store
                .scan(&family.definition.id, &mut |_| panic!("empty"))
                .unwrap(),
            0
        );
    }
}

#[test]
fn archive_manifest_scan_returns_the_control_error_and_can_retry() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    base(&dir);
    text(&dir, "persisted");
    let archive = root.path().join("g.graphite");
    crate::container::pack(&dir, &archive).unwrap();
    let archive = crate::container::Container::open(&archive).unwrap();
    let reading = std::cell::Cell::new(false);
    let rows = std::cell::Cell::new(0);
    let stop = |work, bytes| {
        if bytes > 0 {
            reading.set(true);
        }
        if reading.get() && bytes == 0 && work == 1 {
            rows.set(rows.get() + 1);
            if rows.get() == 3 {
                return Err(FactError::Interrupted);
            }
        }
        Ok(())
    };
    assert!(matches!(
        archive.fact_manifest(&stop),
        Err(FactError::Interrupted)
    ));
    assert_eq!(rows.get(), 3);
    assert_eq!(
        archive.fact_manifest(&()).unwrap(),
        archive.manifest().unwrap()
    );
}

fn assert_stored_rows(stored: &FactStore, rows: &[FactRecord]) {
    for f in &stored.spec().families {
        let mut expected = rows
            .iter()
            .filter(|r| r.reference.definition == f.definition.id);
        assert_eq!(
            stored
                .scan(&f.definition.id, &mut |actual| {
                    assert_eq!(Some(actual), expected.next());
                    Ok(())
                })
                .unwrap(),
            f.count
        );
        assert!(expected.next().is_none());
    }
}

fn side_rows(store: &LegacyFactStore, name: &str) -> Vec<FactRecord> {
    let mut rows = Vec::new();
    store
        .scan(
            &super::sidecars::definition_id("graphite.legacy.sidecar", name),
            &mut |r| {
                rows.push(r.clone());
                Ok(())
            },
        )
        .unwrap();
    rows
}
#[test]
fn binary_resource_records_preserve_occurrences_chunks_empty_and_absence() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("g");
    base(&dir);
    let graph = src(&dir);
    let path = dir.join("graph.resources");
    if path.exists() {
        fs::remove_file(&path).unwrap();
    }
    let absent = LegacyFactStore::open(&graph).unwrap();
    let present = |s: &LegacyFactStore| {
        side_rows(s, "StoredComponent")
            .into_iter()
            .find(|r| r.reference.id == "graph.resources")
            .unwrap()
            .roles["present"]
            .clone()
    };
    assert_eq!(present(&absent), Value::Bool(false));
    let mut bytes = (crate::io::MAGIC_RESOURCES | 1).to_be_bytes().to_vec();
    bytes.extend(0i32.to_be_bytes());
    fs::write(&path, &bytes).unwrap();
    let empty = LegacyFactStore::open(&graph).unwrap();
    assert_eq!(present(&empty), Value::Bool(true));
    assert!(side_rows(&empty, "ResourceFile").is_empty());
    bytes[4..8].copy_from_slice(&2i32.to_be_bytes());
    let mut payload = vec![0xff; 65536];
    payload.extend([0, 0x80, 0xff]);
    for (source, value) in [("first", payload.as_slice()), ("second", &[])] {
        for field in [b"same.path".as_slice(), source.as_bytes(), value] {
            bytes.extend((field.len() as i32).to_be_bytes());
            bytes.extend(field);
        }
    }
    fs::write(&path, &bytes).unwrap();
    let store = LegacyFactStore::open(&graph).unwrap();
    let files = side_rows(&store, "ResourceFile");
    assert_eq!(files.len(), 2);
    assert_eq!(files[1].roles["byte_length"], Value::U64(0));
    assert_eq!(files[1].roles["source"], Value::String("second".into()));
    let chunks = side_rows(&store, "ResourceContentChunk");
    assert_eq!(chunks.len(), 2);
    for (i, row) in chunks.iter().enumerate() {
        assert_eq!(
            row.roles["file"],
            Value::RecordRef(files[0].reference.clone())
        );
        let Value::Opaque(encoded) = &row.roles["bytes"] else {
            panic!()
        };
        assert_eq!(encoded.grammar, "lowercase-hex");
        assert_eq!(
            encoded.text,
            super::hex(payload.chunks(65536).nth(i).unwrap())
        );
    }
    bytes[12] = 0xff;
    fs::write(&path, &bytes).unwrap();
    assert!(LegacyFactStore::open(&graph).is_err());
    assert_eq!(side_rows(&store, "ResourceFile"), files);
}

#[test]
fn branch_side_and_local_write_inventories_validate_cross_references_and_ordinals() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("g");
    let dir = dir.as_path();
    let method =
        serde_json::json!({"declaringClass":"C","name":"m","returnType":"V","parameterTypes":[]});
    let input = serde_json::json!({"version":1,"methods":[method],"nodes":[{"id":0,"kind":"IntConstant","value":4},{"id":1,"kind":"LocalVariable","name":"x","varType":"I","method":method}],"edges":[]});
    crate::interchange::import_json(&serde_json::to_vec(&input).unwrap()[..], dir).unwrap();
    let graph = src(dir);
    let meta = dir.join("graph.metadata");
    let mut base = fs::read(&meta).unwrap();
    let descriptor = base[8..24].to_owned();
    base.truncate(base.len() - 4);
    base.extend(1i32.to_be_bytes()); // branch scope count, condition, method
    base.extend(0i32.to_be_bytes());
    base.extend(descriptor);
    for i in [0i32, 0, 0, 0] {
        base.extend(i.to_be_bytes());
    } // operator, comparand, empty true/false node lists
    base.extend((crate::metadata::MAGIC_METADATA_TRAILER | 1).to_be_bytes());
    let path = dir.join("graph.branchdefs");
    let save = |ints: &[i32]| {
        let payload = ints
            .iter()
            .flat_map(|n| n.to_be_bytes())
            .collect::<Vec<_>>();
        let hash = Sha256::digest(&payload);
        let mut side = 0x47524401i32.to_be_bytes().to_vec();
        side.extend((payload.len() as i32).to_be_bytes());
        side.extend(hash.as_slice());
        side.extend(payload);
        fs::write(&path, side).unwrap();
        let mut metadata = base.clone();
        metadata.extend(hash.as_slice());
        fs::write(&meta, metadata).unwrap();
    };
    let valid = [
        1, 2, 3, 1, 0, 5, 1, -1, 0, 1, 1, 3, 3, 1, 0, 5, 1, -1, 7, 1, 0,
    ];
    save(&valid);
    let store = LegacyFactStore::open(&graph).unwrap();
    assert_eq!(side_rows(&store, "BranchSide").len(), 2);
    let writes = side_rows(&store, "BranchSideWrite");
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[1].roles["constant"], Value::Null);
    assert_eq!(side_rows(&store, "LocalWrite").len(), 3);
    let mut rows = Vec::new();
    for f in &store.spec().families {
        store
            .scan(&f.definition.id, &mut |r| {
                rows.push(r.clone());
                Ok(())
            })
            .unwrap();
    }
    FactWriter::write(dir, store.spec().clone(), rows.iter().cloned().map(Ok)).unwrap();
    assert_stored_rows(&FactStore::open(&graph).unwrap().unwrap(), &rows);
    for (index, bad) in [(0, 2), (6, 0), (10, 0), (14, 1), (15, 2), (17, 0)] {
        let mut corrupt = valid;
        corrupt[index] = bad;
        save(&corrupt);
        assert!(LegacyFactStore::open(&graph).is_err(), "field {index}");
    }
}

/// Exercise independent GTY fixture writers through actual bound graph files, generic
/// selection/export, and both native and portable saved record references.
pub(crate) fn verify_type_fixture(bytes: &[u8], strings: Option<&[u8]>) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("g");
    crate::interchange::import_json(
        &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
        &dir,
    )
    .unwrap();
    if let Some(dict) = strings {
        fs::write(dir.join("graph.strings"), dict).unwrap();
    }
    let mut bytes = bytes.to_vec();
    bytes[4..36].copy_from_slice(&Sha256::digest(
        fs::read(dir.join("graph.metadata")).unwrap(),
    ));
    fs::write(dir.join("graph.types"), &bytes).unwrap();
    let graph = src(&dir);
    let orphan = LegacyFactStore::open(&graph).unwrap();
    assert!(side_rows(&orphan, "DeclaredType").is_empty());
    let properties = dir.join("forward.properties");
    let mut text = fs::read_to_string(&properties).unwrap();
    text.push_str(&format!(
        "\ngraphite.declaredTypes.sha256={}\n",
        super::hex(&Sha256::digest(&bytes))
    ));
    fs::write(&properties, text).unwrap();
    let store = LegacyFactStore::open(&graph).unwrap();
    let table = crate::types::DeclaredTypes::load(&graph).unwrap().unwrap();
    let exprs = side_rows(&store, "DeclaredType");
    assert_eq!(exprs.len(), table.type_count());
    for (i, row) in exprs.iter().enumerate() {
        let value = table.type_expr(i);
        assert_eq!(row.roles["kind"], Value::String(value.kind.into()));
        let Value::Record(scope) = &row.roles["scope"] else {
            panic!()
        };
        assert_eq!(scope["text"], Value::String(value.scope.into_owned()));
        assert_eq!(matches!(scope["tag"], Value::Null), bytes[3] < 4);
        assert_eq!(
            row.roles["arguments"],
            Value::List(
                value
                    .arguments
                    .iter()
                    .map(|&id| Value::RecordRef(exprs[id].reference.clone()))
                    .collect()
            )
        );
    }
    let methods = side_rows(&store, "DeclaredMethod");
    for (row, ([owner, name, descriptor], method)) in methods.iter().zip(table.method_entries()) {
        assert_eq!(row.roles["owner"], Value::String(owner.into_owned()));
        assert_eq!(row.roles["name"], Value::String(name.into_owned()));
        assert_eq!(
            row.roles["descriptor"],
            Value::String(descriptor.into_owned())
        );
        assert_eq!(
            row.roles["returns"],
            Value::RecordRef(exprs[method.returns].reference.clone())
        );
        assert_eq!(
            matches!(row.roles["erased_signature"], Value::Null),
            bytes[3] < 5
        );
    }
    crate::manifest::GraphManifest::write_dir(&dir).unwrap();
    let packed = tmp.path().join("fixture.graphite");
    crate::container::pack(&dir, &packed).unwrap();
    let archived = LegacyFactStore::open(&GraphSource::open(&packed).unwrap()).unwrap();
    assert_eq!(side_rows(&archived, "DeclaredMethod"), methods);
    let mut rows = Vec::new();
    for f in &store.spec().families {
        store
            .scan(&f.definition.id, &mut |row| {
                rows.push(row.clone());
                Ok(())
            })
            .unwrap();
    }
    FactWriter::write(&dir, store.spec().clone(), rows.iter().cloned().map(Ok)).unwrap();
    assert_stored_rows(&FactStore::open(&graph).unwrap().unwrap(), &rows);
    bytes[0] ^= 1;
    fs::write(dir.join("graph.types"), bytes).unwrap();
    assert!(LegacyFactStore::open(&graph).is_err());
}

#[test]
fn bound_completeness_preserves_scope_codes_java_text_and_gaps_and_rejects_a_forged_body() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("g");
    let method =
        serde_json::json!({"declaringClass":"C","name":"m","returnType":"V","parameterTypes":[]});
    let input = serde_json::json!({"version":1,"methods":[method],"nodes":[{"id":0,"kind":"CallSite","caller":method,"callee":method,"line":2,"receiver":null,"arguments":[]}],"edges":[]});
    crate::interchange::import_json(&serde_json::to_vec(&input).unwrap()[..], &dir).unwrap();
    let raw = |b: &mut Vec<u8>, s: &[u8]| {
        b.extend((s.len() as u16).to_be_bytes());
        b.extend(s);
    };
    let count = |b: &mut Vec<u8>, n: i32| b.extend(n.to_be_bytes());
    let list = |b: &mut Vec<u8>, v: &[&[u8]]| {
        count(b, v.len() as i32);
        for val in v {
            raw(b, val);
        }
    };
    let mut body = vec![];
    list(&mut body, &[b"app", b"app"]);
    list(&mut body, &[]);
    body.push(1);
    list(&mut body, &[]);
    body.push(0);
    list(&mut body, &[]);
    list(&mut body, &[]);
    count(&mut body, -1);
    list(&mut body, &[]);
    list(&mut body, &[b"NEW_STATUS"]);
    list(&mut body, &[b"APPLICATION"]);
    list(&mut body, &[b"UNRESOLVED"]);
    count(&mut body, 1);
    raw(&mut body, b"input.jar");
    body.extend([0, 1]);
    count(&mut body, 1);
    raw(&mut body, b"C");
    body.extend([0, 0]);
    count(&mut body, 1);
    raw(&mut body, b"C#m()V");
    body.extend([0, 1]);
    raw(&mut body, &[0xc0, 0x80, 0xed, 0xa0, 0x80]); // NUL, unpaired high surrogate
    count(&mut body, 1);
    raw(&mut body, b"C");
    list(&mut body, &[b"one", b"one"]);
    count(&mut body, 1);
    count(&mut body, 0);
    body.push(0);
    let layout = Sha256::digest(fs::read(dir.join("graph.nodedata")).unwrap());
    let path = dir.join("graph.completeness");
    let props = dir.join("forward.properties");
    let original = fs::read_to_string(&props).unwrap();
    let save = |payload: &[u8]| {
        let mut gzip = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        gzip.write_all(payload).unwrap();
        let mut stored = 0x47435001i32.to_be_bytes().to_vec();
        stored.extend(layout.as_slice());
        stored.extend(gzip.finish().unwrap());
        let digest = Sha256::digest(&stored);
        stored.extend(digest.as_slice());
        fs::write(&path, stored).unwrap();
        fs::write(
            &props,
            format!(
                "{original}\ngraphite.nodeLayout.sha256={}\ngraphite.completeness.sha256={}\n",
                super::hex(&layout),
                super::hex(&digest)
            ),
        )
        .unwrap();
    };
    save(&body);
    let source = src(&dir);
    let store = LegacyFactStore::open(&source).unwrap();
    assert!(store.spec().coverage.is_empty());
    let names = side_rows(&store, "AnalysisEvidenceCode");
    assert_eq!(names.len(), 3);
    let status = side_rows(&store, "MethodEvidence");
    assert_eq!(
        status[0].roles["status"],
        Value::RecordRef(names[0].reference.clone())
    );
    let Value::Record(message) = &status[0].roles["message"] else {
        panic!()
    };
    assert_eq!(message["text"], Value::Null);
    let Value::Opaque(raw) = &message["encoded"] else {
        panic!()
    };
    assert_eq!(raw.text, "c080eda080");
    let options = side_rows(&store, "AnalysisScopeOption");
    assert_eq!(options.len(), 2);
    assert_eq!(options[1].roles["position"], Value::U32(1));
    assert_eq!(side_rows(&store, "DuplicateClassSource").len(), 2);
    assert_eq!(
        side_rows(&store, "CallSiteGap")[0].roles["reason"],
        Value::RecordRef(names[2].reference.clone())
    );
    let mut rows = Vec::new();
    for f in &store.spec().families {
        store
            .scan(&f.definition.id, &mut |r| {
                rows.push(r.clone());
                Ok(())
            })
            .unwrap();
    }
    FactWriter::write(&dir, store.spec().clone(), rows.iter().cloned().map(Ok)).unwrap();
    assert_stored_rows(&FactStore::open(&source).unwrap().unwrap(), &rows);
    for corrupt in [
        {
            let mut b = body.clone();
            *b.last_mut().unwrap() = 1;
            b
        },
        {
            let mut b = body.clone();
            b.push(0);
            b
        },
        body[..body.len() - 1].to_vec(),
    ] {
        save(&corrupt);
        assert!(LegacyFactStore::open(&source).is_err());
    }
    save(&body);
    let mut physical = fs::read(&path).unwrap();
    physical[40] ^= 1;
    fs::write(&path, physical).unwrap();
    assert!(LegacyFactStore::open(&source).is_err());
}

#[test]
fn point_lookup_opens_only_required_semantics_and_rejects_invalid_references() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("graph");
    base(&dir);
    // A corrupt but physically bound resource sidecar cannot affect an integer or string occurrence.
    fs::write(dir.join("graph.resources"), b"invalid GRR1").unwrap();
    let path = dir.join("graph.nodedata");
    let mut bytes = fs::read(&path).unwrap();
    bytes[12] = crate::node::TAG_STRING_CONSTANT;
    bytes[13..17].copy_from_slice(&u32::MAX.to_be_bytes());
    fs::write(&path, bytes).unwrap();
    let source = GraphSource::capture(&dir).unwrap();
    let binding = FactStore::base_binding(&source).unwrap();
    assert!(LegacyFactStore::open(&source).is_err());
    assert!(node_projection(&source, "other-generation", &()).is_err());
    let lookup = node_projection(&source, &binding, &()).unwrap();
    let node = |id| NodeRef {
        scope: binding.clone(),
        id,
    };
    assert_eq!(
        lookup
            .lookup(&node(1), &())
            .unwrap()
            .reference
            .definition
            .name,
        "NullConstant"
    );
    assert!(matches!(
        lookup.lookup(&node(0), &()),
        Err(FactError::Integrity(_))
    ));
    assert!(matches!(
        lookup.lookup(&node(55), &()),
        Err(FactError::Integrity(_))
    ));
    assert!(matches!(
        lookup.lookup(
            &NodeRef {
                scope: "other".into(),
                id: 1
            },
            &()
        ),
        Err(FactError::Invalid(_))
    ));
}

#[test]
fn reopened_typed_family_with_nested_repeated_call_sites_resolves_against_captured_generation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("graph");
    let method =
        serde_json::json!({"declaringClass":"C","name":"m","returnType":"V","parameterTypes":[]});
    let nodes = serde_json::json!([{ "id":0,"kind":"CallSite","caller":method,"callee":method,"line":21,"receiver":null,"arguments":[] }]);
    let graph = serde_json::json!({"version":1,"methods":[method],"nodes":nodes,"edges":[]});
    crate::interchange::import_json(&serde_json::to_vec(&graph).unwrap()[..], &dir).unwrap();
    let nested = ValueType::List {
        element: Box::new(ValueType::List {
            element: Box::new(ValueType::NodeRef),
            ordered: true,
            allow_duplicates: true,
        }),
        ordered: true,
        allow_duplicates: true,
    };
    let dataset = spec(&dir, vec![family("Request", 1, [("sites", nested)])]);
    let target = NodeRef {
        scope: dataset.base_binding.clone(),
        id: 0,
    };
    let occurrences = Value::List(vec![Value::List(vec![
        Value::NodeRef(target.clone()),
        Value::NodeRef(target.clone()),
    ])]);
    let row = fact("Request", "req", [("sites", occurrences)]);
    FactWriter::write(&dir, dataset, [Ok(row)]).unwrap();
    let source = GraphSource::capture(&dir).unwrap();
    let store = FactStore::open(&source).unwrap().unwrap();
    fs::rename(&dir, tmp.path().join("original-generation")).unwrap();
    base(&dir);
    let lookup = node_projection(&source, &store.spec().base_binding, &()).unwrap();
    let mut sites = Vec::new();
    store
        .scan(&id("Request"), &mut |r| {
            let Value::List(outer) = &r.roles["sites"] else {
                panic!("list")
            };
            let Value::List(inner) = &outer[0] else {
                panic!("nested list")
            };
            for occurrence in inner {
                let Value::NodeRef(reference) = occurrence else {
                    panic!("node")
                };
                sites.push(lookup.lookup(reference, &())?);
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(sites.len(), 2);
    assert_eq!(sites[0], sites[1]);
    assert_eq!(sites[0].reference.definition.name, "CallSiteNode");
    assert_eq!(sites[0].roles["line_number"], Value::I32(21));
    assert_eq!(sites[0].roles["source_node"], Value::NodeRef(target));
}

#[test]
fn specialized_sidecar_definitions_preserve_the_published_revisions() {
    use sha2::{Digest, Sha256};
    // Directory inventory from the pre-generator reader, including role types and dependency closure.
    let defs = super::sidecars::definitions();
    assert_eq!(defs.len(), 23);
    let mut value = serde_json::to_value(defs).unwrap();
    value.sort_all_objects();
    assert_eq!(
        super::hex(&Sha256::digest(serde_json::to_vec(&value).unwrap())),
        "217dcb992b35c47ff30d1d17ee1a632df997a1afa184dbc89968e660934996ff"
    );
}

#[test]
fn interrupted_preparation_preserves_flat_unknowns_and_commit_selects_the_new_fact_inventory() {
    use crate::container::{fingerprint_of, pack, Container};
    let temp = tempfile::tempdir().unwrap();
    let logical = temp.path().join("graph");
    base(&logical);
    text(&logical, "flat");
    let token = [0xab; 16];
    let name = format!(".graphite-gen-{}", "ab".repeat(16));
    let generation = logical.join(&name);
    base(&generation);
    text(&generation, "new");
    let foreign = ".graphite-gen-00000000000000000000000000000000";
    fs::create_dir(logical.join(foreign)).unwrap();
    fs::write(logical.join(foreign).join("foreign"), b"retain").unwrap();
    let raw = src(&logical);
    let old = FactStore::open(&raw).unwrap().unwrap();
    assert_eq!(text_values(&old), [Value::String("flat".into())]);
    let before = temp.path().join("interrupted.graphite");
    assert_eq!(
        pack(&logical, &before).unwrap().fingerprint,
        fingerprint_of(&logical).unwrap()
    );
    let archive = Container::open(&before).unwrap();
    assert_eq!(
        &*archive.bytes(&format!("{foreign}/foreign")).unwrap(),
        b"retain"
    );
    assert!(archive.entry(&format!("{name}/graph.nodedata")).is_some());
    assert!(archive.verify().unwrap().ok());

    let staged = temp.path().join("next");
    fs::write(&staged, [b"GRN\xffGDIR\x01".as_slice(), &token].concat()).unwrap();
    // The publisher's atomic replacement primitive is tested independently.
    drop(archive);
    fs::remove_file(logical.join("graph.nodedata")).unwrap();
    fs::rename(staged, logical.join("graph.nodedata")).unwrap();
    let current = FactStore::open(&raw).unwrap().unwrap();
    assert_eq!(text_values(&current), [Value::String("new".into())]);
    assert_eq!(text_values(&old), [Value::String("flat".into())]);
    assert_eq!(
        FactStore::base_binding(&raw).unwrap(),
        FactStore::base_binding(&src(&generation)).unwrap()
    );
    let final_pack = temp.path().join("new.graphite");
    pack(&logical, &final_pack).unwrap();
    let packed = GraphSource::open(&final_pack).unwrap();
    assert_eq!(
        text_values(&FactStore::open(&packed).unwrap().unwrap()),
        [Value::String("new".into())]
    );
    assert!(packed
        .bytes(&format!("{foreign}/foreign"))
        .unwrap()
        .is_none());
}

#[test]
fn publication_at_a_failing_control_checkpoint_keeps_the_interruption() {
    let temp = tempfile::tempdir().unwrap();
    let logical = temp.path().join("graph");
    base(&logical);
    let token = [0x12; 16];
    let selected = logical.join(format!(".graphite-gen-{}", "12".repeat(16)));
    base(&selected);
    let polls = std::cell::Cell::new(0);
    let control = |_, _| {
        polls.set(polls.get() + 1);
        if polls.get() == 1 {
            fs::write(
                logical.join("graph.nodedata"),
                [b"GRN\xffGDIR\x01".as_slice(), &token].concat(),
            )
            .unwrap();
            Err(FactError::Interrupted)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        FactStore::open_controlled(&src(&logical), &control),
        Err(FactError::Interrupted)
    ));
    assert_eq!(polls.get(), 1);
    assert!(FactStore::open(&src(&logical)).unwrap().is_none());
}

#[test]
fn recursive_archive_requires_unpack_for_semantic_access_and_preserves_the_selected_facts() {
    use crate::container::{pack_files, Container};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("graph");
    base(&root);
    let name = format!(".graphite-gen-{}", "34".repeat(16));
    let generation = root.join(&name);
    base(&generation);
    text(&generation, "nested");
    fs::write(
        root.join("graph.nodedata"),
        [b"GRN\xffGDIR\x01".as_slice(), &[0x34; 16]].concat(),
    )
    .unwrap();
    crate::manifest::GraphManifest::write_dir(&root).unwrap();
    let mut files = Vec::new();
    for dir in [&root, &generation] {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let name = path
                    .strip_prefix(&root)
                    .unwrap()
                    .components()
                    .map(|c| c.as_os_str().to_str().unwrap())
                    .collect::<Vec<_>>()
                    .join("/");
                files.push((name, path));
            }
        }
    }
    let archive = tmp.path().join("recursive.graphite");
    pack_files(&files, &archive).unwrap();
    let physical = Container::open(&archive).unwrap();
    assert!(physical.verify().unwrap().ok());
    let restored = tmp.path().join("restored");
    physical.unpack(&restored).unwrap();
    let src = GraphSource::Container(physical);
    assert!(matches!(
        FactStore::open_controlled(&src, &|_, _| Err(FactError::Interrupted)),
        Err(FactError::Interrupted)
    ));
    assert!(
        matches!(FactStore::open(&src), Err(FactError::Unsupported(reason)) if reason.contains("unpack"))
    );
    assert!(GraphSource::capture(&archive)
        .err()
        .unwrap()
        .to_string()
        .contains("unpack"));
    let store = FactStore::open(&GraphSource::capture(&restored).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(text_values(&store), [Value::String("nested".into())]);
}

#[test]
#[ignore = "requires the two real64 JVM output manifests"]
fn real64_production_compact_payloads_preserve_every_fact() {
    let legacy = std::env::var_os("GRAPHITE_LEGACY_64_MANIFEST").expect("legacy corpus manifest");
    let compact =
        std::env::var_os("GRAPHITE_COMPACT_64_MANIFEST").expect("compact corpus manifest");
    let load = |path| {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| {
                let fields: Vec<_> = line.split('\t').collect();
                assert_eq!(fields.len(), 6);
                (
                    fields[0].to_owned(),
                    fields[1].to_owned(),
                    fields[5].to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };
    let legacy = load(legacy);
    let compact = load(compact);
    assert_eq!(legacy.len(), 64);
    assert_eq!(compact.len(), 64);
    let mut rows = 0u64;
    let mut qualified = 0u64;
    let mut ids = BTreeSet::new();
    for ((legacy_id, legacy_path, legacy_input), (compact_id, compact_path, compact_input)) in
        legacy.into_iter().zip(compact)
    {
        assert_eq!(legacy_id, compact_id);
        assert!(ids.insert(legacy_id.clone()));
        assert_eq!(legacy_input, compact_input);
        let legacy = FactStore::open(&src(Path::new(&legacy_path)))
            .unwrap()
            .unwrap();
        let compact_source = src(Path::new(&compact_path));
        let compact = FactStore::open(&compact_source).unwrap().unwrap();
        assert!((1..COMPACT_CATALOG_VERSION).contains(&legacy.catalog.version));
        assert_eq!(compact.catalog.version, COMPACT_CATALOG_VERSION);
        assert_eq!(legacy.spec(), compact.spec(), "{legacy_id}");
        compact.validate_all().unwrap();
        assert!(crate::manifest::verify(&compact_source).unwrap().is_empty());
        for (i, family) in legacy.spec().families.iter().enumerate() {
            let checksum = |store: &FactStore| {
                let mut digest = Sha256::new();
                store
                    .walk(i, &(), &mut |record| {
                        let frame = graphite_schema::encode_record(record)?;
                        digest.update((frame.len() as u64).to_be_bytes());
                        digest.update(frame);
                        Ok(())
                    })
                    .unwrap();
                digest.finalize()
            };
            assert_eq!(
                checksum(&legacy),
                checksum(&compact),
                "{legacy_id} {:?}",
                family.definition.id
            );
            rows += family.count;
        }
        let checksum_qualifications = |store: &FactStore| {
            let mut digest = Sha256::new();
            let count = store
                .scan_qualification_controlled(&(), &mut |item| {
                    let frame = graphite_schema::qualification::encode_item(item)?;
                    digest.update((frame.len() as u64).to_be_bytes());
                    digest.update(frame);
                    Ok(())
                })
                .unwrap()
                .unwrap();
            (count, digest.finalize())
        };
        let (count, digest) = checksum_qualifications(&legacy);
        assert_eq!(
            (count, digest),
            checksum_qualifications(&compact),
            "{legacy_id}"
        );
        qualified += count;
        eprintln!("validated fresh compact JVM output for {legacy_id}");
    }
    assert_eq!(rows, 1_596_342);
    assert!(qualified > 0);
    eprintln!(
        "verified {rows} complete typed facts and {qualified} qualifications across 64 graphs"
    );
}
