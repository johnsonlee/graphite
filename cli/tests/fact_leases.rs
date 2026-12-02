use graphite_explore::registry::{GraphLease, GraphRegistry, LoadMode};
use graphite_storage::{
    container::{fingerprint_of, pack},
    facts::{DatasetSpec, FactInventory, FactStore, FactWriter},
    GraphSource,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

fn generation(dir: &Path, declared: &str, marker: &str) {
    graphite_storage::interchange::import_json(
        &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
        dir,
    )
    .unwrap();
    // One independent GTY01 class expression, no field, method or class bindings.
    let mut table = 0x47545901_u32.to_be_bytes().to_vec();
    table.extend(Sha256::digest(
        fs::read(dir.join("graph.metadata")).unwrap(),
    ));
    table.extend(1u32.to_be_bytes());
    for s in ["class", declared, ""] {
        table.extend((s.len() as u32).to_be_bytes());
        table.extend(s.as_bytes());
    }
    for value in [-1i32, -1, 0, 0, 0, 0, 0] {
        table.extend(value.to_be_bytes());
    }
    let digest = Sha256::digest(&table)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    fs::write(dir.join("graph.types"), table).unwrap();
    writeln!(
        OpenOptions::new()
            .append(true)
            .open(dir.join("forward.properties"))
            .unwrap(),
        "graphite.declaredTypes.sha256={digest}"
    )
    .unwrap();
    let binding = FactStore::base_binding(&GraphSource::open(dir).unwrap()).unwrap();
    let id = json!({"namespace":"test.lease","name":"marker","version":"1"});
    let spec: DatasetSpec = serde_json::from_value(json!({
        "scope":"output","base_binding":binding,"families":[{"definition":{
            "id":id,"meaning":"Stored marker","identity":[],"dependencies":[],
            "roles":{"value":{"required":true,"value_type":{"kind":"string"}}}
        },"count":1}],"runs":[],"coverage":[]
    }))
    .unwrap();
    let row=serde_json::from_value(json!({"reference":{"scope":"output","definition":id,"id":"0"},"roles":{"value":{"kind":"string","value":marker}}})).unwrap();
    FactWriter::write(dir, spec, [Ok(row)]).unwrap();
    graphite_storage::manifest::GraphManifest::write_dir(dir).unwrap();
}
fn assert_view(lease: &GraphLease, declared: &str, marker: &str, fp: &str) {
    assert_eq!(lease.graph.declared_types().unwrap().render(0), declared);
    assert_eq!(lease.source().fingerprint().unwrap(), fp);
    let store = FactStore::open(lease.source()).unwrap().unwrap();
    assert_eq!(
        store
            .scan(&store.spec().families[0].definition.id, &mut |row| {
                assert_eq!(
                    serde_json::to_value(&row.roles["value"]).unwrap()["value"],
                    marker
                );
                Ok(())
            })
            .unwrap(),
        1
    );
}

#[test]
fn retired_leases_first_read_lazy_types_and_facts_after_replacement_and_unlink() {
    for archive in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let a = root.join("a");
        let b = root.join("b");
        generation(&a, "First", "old");
        generation(&b, "Second", "new");
        let live = root.join(if archive { "live.graphite" } else { "live" });
        let next = root.join(if archive { "next.graphite" } else { "next" });
        if archive {
            pack(&a, &live).unwrap();
            pack(&b, &next).unwrap();
        } else {
            fs::rename(&a, &live).unwrap();
            fs::rename(&b, &next).unwrap();
        }
        let old_fp = fingerprint_of(&live).unwrap();
        let new_fp = fingerprint_of(&next).unwrap();
        let registry = GraphRegistry::new(root.to_owned(), LoadMode::Mapped);
        let served = registry.load("g", &live, None).unwrap();
        assert_eq!(served.fingerprint.as_ref(), Some(&old_fp));
        let old = registry.acquire("g").unwrap().unwrap();
        assert!(!old.graph.declared_types_initialized());
        let retired = root.join("retired");
        fs::rename(&live, &retired).unwrap();
        fs::rename(&next, &live).unwrap();
        if archive {
            fs::remove_file(&retired).unwrap();
        } else {
            fs::remove_dir_all(&retired).unwrap();
        }
        drop(served);
        let loaded = registry.load("g", &live, None).unwrap();
        assert_eq!(loaded.fingerprint.as_ref(), Some(&new_fp));
        let new = registry.acquire("g").unwrap().unwrap();
        assert!(new.generation > old.generation);
        registry.unload("g").unwrap();
        if archive {
            fs::remove_file(&live).unwrap();
        } else {
            fs::remove_dir_all(&live).unwrap();
        }
        assert_view(&old, "First", "old", &old_fp);
        assert_view(&new, "Second", "new", &new_fp);
    }
}

#[test]
fn directory_lease_rejects_a_fully_resealed_in_place_generic_rewrite() {
    let temp = tempfile::tempdir().unwrap();
    let live = temp.path().join("live");
    let other = temp.path().join("other");
    generation(&live, "Same", "old");
    generation(&other, "Same", "new");
    let registry = GraphRegistry::new(temp.path().to_owned(), LoadMode::Mapped);
    registry.load("g", &live, None).unwrap();
    let old = registry.acquire("g").unwrap().unwrap();
    for entry in fs::read_dir(&other).unwrap() {
        let entry = entry.unwrap();
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("graph.facts.")
        {
            fs::write(
                live.join(entry.file_name()),
                fs::read(entry.path()).unwrap(),
            )
            .unwrap();
        }
    }
    assert!(FactStore::open(old.source()).is_err());
    let fresh = registry.load("g", &live, None).unwrap();
    assert_view(
        &registry.acquire("g").unwrap().unwrap(),
        "Same",
        "new",
        fresh.fingerprint.as_ref().unwrap(),
    );
}

#[test]
fn archive_fact_lease_checks_its_original_seal_and_reports_truncated_ranges() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let a = root.join("a");
    let b = root.join("b");
    generation(&a, "Same", "old");
    generation(&b, "Same", "new");
    let path = root.join("live.graphite");
    let next = root.join("next.graphite");
    pack(&a, &path).unwrap();
    pack(&b, &next).unwrap();
    let registry = GraphRegistry::new(root.to_owned(), LoadMode::Mapped);
    registry.load("g", &path, None).unwrap();
    let old = registry.acquire("g").unwrap().unwrap();
    let already_open = FactStore::open(old.source()).unwrap().unwrap();
    let family = &already_open.spec().families[0].definition.id;
    let replacement = fs::read(&next).unwrap();
    assert_eq!(replacement.len() as u64, fs::metadata(&path).unwrap().len());
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .write_all(&replacement)
        .unwrap();
    assert!(FactStore::open(old.source()).is_err());
    assert!(already_open.scan(family, &mut |_| Ok(())).is_err());
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(0)
        .unwrap();
    assert!(FactStore::open(old.source()).is_err());
    assert!(already_open.scan(family, &mut |_| Ok(())).is_err());
}
