use super::*;
use crate::container::{pack, Container};
use crate::field_ids::{
    EDGE, METADATA, NODE_CALL_SITE, NODE_CALL_SITE_COLUMN, NODE_CALL_SITE_END_COLUMN,
    NODE_CLASS_CONSTANT, OPAQUE, TYPE,
};
use crate::interchange::{import_json, import_json_with_fields};
use crate::{manifest, Graph, GraphSource};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const INPUT: &[u8] = include_bytes!("../../fixtures/importer-graph.json");
const COLUMN: FieldKey = FieldKey::new(NODE, NODE_CALL_SITE, NODE_CALL_SITE_COLUMN);
const END_COLUMN: FieldKey = FieldKey::new(NODE, NODE_CALL_SITE, NODE_CALL_SITE_END_COLUMN);
const META: FieldKey = FieldKey::new(METADATA, 0, FIRST_EXTENSION);
const FUTURE: FieldKey = FieldKey::new(INDEX, 0, FIRST_EXTENSION);

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("graphite-fields-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn columns() -> [FieldColumn; 3] {
    [
        FieldColumn::raw(FUTURE, 99, vec![0, 255, 3]).unwrap(),
        FieldColumn::sparse_i32(COLUMN, &[(3, 0), (10, 5)]).unwrap(),
        FieldColumn::sparse_i32(END_COLUMN, &[(10, 17)]).unwrap(),
    ]
}

fn verify(dir: &Path) -> Vec<String> {
    manifest::verify(&GraphSource::open(dir).unwrap()).unwrap()
}

#[test]
fn extensions_keep_core_offsets_and_bindings_across_directory_and_archive() {
    let Temp(ref root) = Temp::new("bindings");
    let plain = root.join("plain");
    let dir = root.join("extended");
    let archive = root.join("augmented.graphite");
    let extracted = root.join("extracted");
    import_json(INPUT, &plain).unwrap();
    let baseline = Graph::load(&plain).unwrap();
    assert!(baseline.field_keys().next().is_none());
    assert!(baseline.field(COLUMN).unwrap().is_none());
    assert!(!baseline.manifest().unwrap().has_fields());

    let edge = FieldKey::new(EDGE, 0, FIRST_EXTENSION);
    let ty = FieldKey::new(TYPE, 0, FIRST_EXTENSION);
    let mut fields = Vec::from(columns());
    fields.push(FieldColumn::raw(META, OPAQUE, b"graph".to_vec()).unwrap());
    fields.push(FieldColumn::raw(ty, OPAQUE, vec![]).unwrap());
    fields.push(
        FieldColumn::sparse_i32(edge, &[(3, i32::MIN), (i64::MAX as u64, i32::MAX)]).unwrap(),
    );
    import_json_with_fields(INPUT, &dir, &fields).unwrap();
    let sealed = GraphManifest::parse(&fs::read(dir.join(manifest::FILE_NAME)).unwrap()).unwrap();
    assert_eq!(sealed.attributes["storage-format"], "3");
    assert_eq!(sealed.attributes["section.graph.nodedata"], "required 2");
    assert_eq!(sealed.attributes[DIRECTORY].len(), 64);
    assert!(sealed
        .entries
        .keys()
        .eq(baseline.manifest().unwrap().entries.keys()));
    assert_eq!(
        fs::read(dir.join("graph.nodeoffsets")).unwrap(),
        fs::read(plain.join("graph.nodeoffsets")).unwrap()
    );
    pack(&dir, &archive).unwrap();
    let c = Container::open(&archive).unwrap();
    assert!(c.has_supported_node_header());
    assert!(c.verify().unwrap().ok());
    c.unpack(&extracted).unwrap();
    for path in [&dir, &archive, &extracted] {
        let g = Graph::load(path).unwrap();
        assert!(verify(path).is_empty());
        assert_eq!(g.node_version(), baseline.node_version());
        assert_eq!(&g.nodedata()[4..], &baseline.nodedata()[4..]);
        assert_eq!(g.node_count(), baseline.node_count());
        assert_eq!(g.edge_count(), baseline.edge_count());
        assert_eq!(g.dispatch_gap(10).unwrap(), Some("DISPATCH_UNRESOLVED"));
        for id in baseline.all_ids() {
            assert_eq!(g.node_offset(id), baseline.node_offset(id));
            assert_eq!(g.node_tag(id), baseline.node_tag(id));
            assert!(g.node(id).is_some());
        }
        assert!(g
            .field_keys()
            .eq([COLUMN, END_COLUMN, edge, META, ty, FUTURE]));
        let column = g.field(COLUMN).unwrap().unwrap();
        // The first field is the adjacent range of the very same mmap.
        assert_eq!(column.bytes().as_ptr(), g.nodedata().as_ptr_range().end);
        assert_eq!(column.get_i32(3).unwrap(), Some(0));
        assert_eq!(column.get_i32(4).unwrap(), None);
        assert_eq!(column.get_i32(10).unwrap(), Some(5));
        assert!(std::ptr::eq(
            column.bytes(),
            g.field(COLUMN).unwrap().unwrap().bytes()
        ));
        assert_eq!(
            g.field(END_COLUMN).unwrap().unwrap().get_i32(3).unwrap(),
            None
        );
        let values = g.field(edge).unwrap().unwrap();
        assert_eq!(values.get_i32(3).unwrap(), Some(i32::MIN));
        assert_eq!(values.get_i32(i64::MAX as u64).unwrap(), Some(i32::MAX));
        assert_eq!(g.field(META).unwrap().unwrap().bytes(), b"graph");
        assert!(g.field(ty).unwrap().unwrap().bytes().is_empty());
        let unknown = g.field(FUTURE).unwrap().unwrap();
        assert_eq!(unknown.wire_type(), 99);
        assert_eq!(unknown.bytes(), [0, 255, 3]);
        assert!(unknown.get_i32(0).is_err());
    }
}

#[test]
fn embedded_fields_coexist_with_class_constants_and_existing_optional_sections() {
    let Temp(ref root) = Temp::new("coexist");
    let dir = root.join("extended");
    let archive = root.join("extended.graphite");
    let json = br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"ClassConstant","value":"[I"}],"edges":[]}"#;
    let key = FieldKey::new(NODE, NODE_CLASS_CONSTANT, FIRST_EXTENSION);
    import_json_with_fields(
        &json[..],
        &dir,
        &[FieldColumn::sparse_i32(key, &[(0, -7)]).unwrap()],
    )
    .unwrap();
    fs::write(dir.join("graph.ext.one"), b"legacy").unwrap();
    let seal = GraphManifest::write_dir_with_extensions(
        &dir,
        &BTreeMap::from([("graph.ext.one".into(), 2)]),
    )
    .unwrap();
    assert!(seal.has_fields());
    pack(&dir, &archive).unwrap();
    assert_eq!(
        &Container::open(&archive)
            .unwrap()
            .bytes("graph.ext.one")
            .unwrap()[..],
        b"legacy"
    );
    let g = Graph::load(&archive).unwrap();
    assert_eq!(g.node_version(), 4);
    assert_eq!(g.node_tag(0), Some(NODE_CLASS_CONSTANT as u8));
    assert_eq!(g.field(key).unwrap().unwrap().get_i32(0).unwrap(), Some(-7));
}

#[test]
fn malformed_writes_never_create_an_output() {
    let Temp(ref root) = Temp::new("invalid");
    let dir = root.join("graph");
    assert!(FieldColumn::raw(COLUMN, OPAQUE, vec![]).is_err());
    assert!(FieldColumn::raw(COLUMN, SPARSE_I32, vec![0]).is_err());
    for rows in [&[(3, 1), (3, 2)][..], &[(10, 1), (3, 2)], &[(u64::MAX, 4)]] {
        assert!(FieldColumn::sparse_i32(COLUMN, rows).is_err());
    }
    for columns in [
        vec![FieldColumn::sparse_i32(COLUMN, &[(0, 5)]).unwrap()],
        vec![FieldColumn::sparse_i32(COLUMN, &[(11, 5)]).unwrap()],
        vec![
            FieldColumn::sparse_i32(COLUMN, &[]).unwrap(),
            FieldColumn::sparse_i32(COLUMN, &[]).unwrap(),
        ],
    ] {
        assert!(import_json_with_fields(INPUT, &dir, &columns).is_err());
        assert!(!dir.exists());
    }
}

#[test]
fn payload_integrity_is_lazy_and_preservation_always_verifies() {
    let Temp(ref root) = Temp::new("lazy");
    let dir = root.join("extended");
    let path = dir.join("graph.nodedata");
    let archive = root.join("archive.graphite");
    import_json_with_fields(INPUT, &dir, &columns()).unwrap();
    let original = fs::read(dir.join(manifest::FILE_NAME)).unwrap();
    let mut data = fs::read(&path).unwrap();
    let payload = long(&data[data.len() - 16..]) as usize;
    data[payload + 11] ^= 1;
    fs::write(&path, data).unwrap();
    if manifest::verify_on_load() {
        assert!(Graph::load(&dir).is_err());
    } else {
        let g = Graph::load(&dir).unwrap();
        assert_eq!(
            g.field(END_COLUMN).unwrap().unwrap().get_i32(10).unwrap(),
            Some(17)
        );
        for _ in 0..2 {
            let Err(error) = g.field(COLUMN) else {
                panic!("corrupt payload was exposed")
            };
            assert!(error.contains("digest mismatch"));
        }
    }
    assert!(verify(&dir)
        .iter()
        .any(|message| message.contains("digest mismatch")));
    assert!(GraphManifest::write_dir(&dir).is_err());
    assert_eq!(fs::read(dir.join(manifest::FILE_NAME)).unwrap(), original);
    assert!(pack(&dir, &archive).is_err());
    assert!(!archive.exists());
}

#[test]
fn sealed_directory_is_not_a_heuristic_and_cannot_be_downgraded() {
    let Temp(ref root) = Temp::new("negotiation");
    let dir = root.join("extended");
    let path = dir.join("graph.nodedata");
    let seal = dir.join(manifest::FILE_NAME);
    let archive = root.join("archive.graphite");
    import_json_with_fields(INPUT, &dir, &columns()).unwrap();
    let original = fs::read(&seal).unwrap();
    let inventory = GraphManifest::parse(&original).unwrap();
    let mut data = fs::read(&path).unwrap();

    // Even a freshly sealed manifest must negotiate the complete tuple.
    for (key, value) in [
        ("storage-format", Some("1")),
        (DIRECTORY, None),
        (DIRECTORY, Some("not-a-digest")),
        ("section.graph.nodedata", None),
        ("section.graph.nodedata", Some("required 1")),
    ] {
        let mut attributes = inventory.attributes.clone();
        match value {
            Some(v) => attributes.insert(key.into(), v.into()),
            None => attributes.remove(key),
        };
        let tampered = GraphManifest::render(&attributes, &inventory.entries);
        assert!(GraphManifest::parse(tampered.as_bytes()).is_err());
    }
    fs::remove_file(&seal).unwrap();
    assert!(Graph::load(&dir).is_err());
    assert!(pack(&dir, &archive).is_err());
    fs::write(&seal, original).unwrap();
    data[3] &= !MARKER;
    fs::write(&path, &data).unwrap();
    assert!(Graph::load(&dir).is_err());
    assert!(pack(&dir, &archive).is_err());
    data[3] |= MARKER;
    let directory = long(&data[data.len() - 8..]) as usize;
    data[directory + 32] ^= 1;
    fs::write(&path, &data).unwrap();
    assert!(Graph::load(&dir).is_err());
    data[directory + 32] ^= 1;
    fs::write(&path, &data).unwrap();

    // An unreferenced node in the sparse column still cannot point into its payload.
    let offsets_path = dir.join("graph.nodeoffsets");
    let mut offsets = fs::read(&offsets_path).unwrap();
    let core = long(&data[data.len() - 16..]);
    offsets[8..16].copy_from_slice(&(core + 1).to_be_bytes());
    fs::write(offsets_path, offsets).unwrap();
    assert!(Graph::load(&dir).is_err());
    assert!(GraphManifest::write_dir(&dir).is_err());
    assert!(!archive.exists());
}

#[test]
fn invalid_directory_entries_and_footer_are_rejected_before_activation() {
    let offsets = *b"GRL\x03\0\0\0\0";
    let mut data = b"GRN\x03\0\0\0\0".to_vec();
    append(
        &mut data,
        &offsets,
        &[
            FieldColumn::raw(META, OPAQUE, vec![1]).unwrap(),
            FieldColumn::raw(FUTURE, 99, vec![2]).unwrap(),
        ],
    )
    .unwrap();
    let verify = |v| validate_all(&Bytes::owned(v), &offsets, None);
    assert!(verify(data.clone()).is_ok());
    for malformed in [
        &b"GRL\x00\0\0\0\0"[..],
        b"GRL\x04\0\0\0\0",
        b"GRL\x03\0\0\0\0\0",
        b"GRL\x03\0\0\0\x01",
    ] {
        assert!(validate_all(&Bytes::owned(data.clone()), malformed, None).is_err());
    }
    let footer = data.len() - FOOTER;
    let dir = long(&data[footer + 16..]) as usize;
    let second = dir + ENTRY;
    for (at, byte) in [
        (3, MARKER),
        (3, MARKER | 127),
        (dir, 0),
        (dir, INDEX + 1),
        (dir + 1, 0),
        (dir + 2, 1),
        (dir + 2, 2),
        (dir + 3, 1),
        (dir + 4, 128),
        (dir + 8, 128),
        (dir + 9, 0),
        (dir + 15, 1),
        (dir + 16, 128),
        (dir + 23, 7),
        (dir + 24, 128),
        (dir + 31, 3),
        (second, METADATA),
        (second, EDGE),
        (second + 23, 8),
        (second + 31, 0),
        (footer, 0),
        (footer + 5, 1),
        (footer + 7, 0),
        (footer + 8, 128),
        (footer + 15, 7),
        (footer + 15, 11),
        (footer + 16, 128),
        (footer + 23, 9),
    ] {
        let mut changed = data.clone();
        changed[at] = byte;
        assert!(verify(changed).is_err(), "accepted byte {byte} at {at}");
    }
    for len in 0..data.len() {
        assert!(
            verify(data[..len].to_vec()).is_err(),
            "accepted {len} bytes"
        );
    }
}

#[test]
fn preservation_refuses_loss_of_unknown_columns_in_either_destination() {
    let Temp(ref root) = Temp::new("preserve");
    let dir = root.join("extended");
    let plain = root.join("plain");
    let archive = root.join("extended.graphite");
    let other = root.join("plain.graphite");
    import_json_with_fields(INPUT, &dir, &columns()).unwrap();
    import_json(INPUT, &plain).unwrap();
    let before = fs::read(dir.join("graph.nodedata")).unwrap();
    let sealed = pack(&dir, &archive).unwrap();
    assert_eq!(
        pack(&dir, &archive).unwrap().file_sha256,
        sealed.file_sha256
    );
    assert!(pack(&plain, &archive).is_err());
    assert!(pack(&plain, &dir.join("graph.nodedata")).is_err());
    assert_eq!(
        Container::open(&archive).unwrap().file_sha256(),
        sealed.file_sha256
    );
    pack(&plain, &other).unwrap();
    assert!(Container::open(&other).unwrap().unpack(&dir).is_err());
    assert_eq!(fs::read(dir.join("graph.nodedata")).unwrap(), before);
    assert!(verify(&dir).is_empty());
}

#[test]
fn damaged_existing_seals_do_not_authorize_overwrite_or_rebinding() {
    let Temp(ref root) = Temp::new("generation");
    let dir = root.join("extended");
    let plain = root.join("plain");
    let archive = root.join("extended.graphite");
    let other = root.join("plain.graphite");
    import_json_with_fields(INPUT, &dir, &columns()).unwrap();
    import_json(INPUT, &plain).unwrap();
    pack(&dir, &archive).unwrap();
    pack(&plain, &other).unwrap();
    let manifest_path = dir.join(manifest::FILE_NAME);
    let seal = fs::read(&manifest_path).unwrap();
    let path = dir.join("graph.strings");
    let mut bytes = fs::read(&path).unwrap();
    let original = bytes[8];
    bytes[8] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(GraphManifest::write_dir(&dir).is_err());
    assert_eq!(fs::read(&manifest_path).unwrap(), seal);
    bytes[8] = original;
    fs::write(&path, bytes).unwrap();
    assert_eq!(
        GraphManifest::write_dir(&dir).unwrap().digest,
        GraphManifest::parse(&seal).unwrap().digest
    );

    let before = fs::read(dir.join("graph.nodedata")).unwrap();
    fs::write(&manifest_path, b"bad seal").unwrap();
    assert!(import_json(INPUT, &dir).is_err());
    assert!(import_json_with_fields(INPUT, &dir, &columns()).is_err());
    assert!(GraphManifest::write_dir(&dir).is_err());
    assert!(Container::open(&other).unwrap().unpack(&dir).is_err());
    assert_eq!(fs::read(&manifest_path).unwrap(), b"bad seal");
    assert_eq!(fs::read(dir.join("graph.nodedata")).unwrap(), before);

    let at = Container::open(&archive)
        .unwrap()
        .entry(manifest::FILE_NAME)
        .unwrap()
        .offset as usize;
    let mut broken = fs::read(&archive).unwrap();
    broken[at] ^= 1;
    fs::write(&archive, &broken).unwrap();
    assert!(pack(&plain, &archive).is_err());
    assert_eq!(fs::read(&archive).unwrap(), broken);
}

#[test]
fn known_encodings_reject_wire_drift_and_bad_rows_even_with_a_valid_digest() {
    let Temp(ref root) = Temp::new("wire");
    let dir = root.join("extended");
    import_json_with_fields(INPUT, &dir, &columns()).unwrap();
    let offsets = fs::read(dir.join("graph.nodeoffsets")).unwrap();
    let data = fs::read(dir.join("graph.nodedata")).unwrap();
    let payload = long(&data[data.len() - 16..]) as usize;
    let directory = long(&data[data.len() - 8..]) as usize;
    for (index, key) in [COLUMN, END_COLUMN].into_iter().enumerate() {
        assert!(FieldColumn::raw(key, 99, vec![]).is_err());
        let mut changed = data.clone();
        changed[directory + index * ENTRY + 1] = OPAQUE;
        assert!(validate_all(&Bytes::owned(changed), &offsets, None).is_err());
    }
    // 0 has a different tag, 10 duplicates the second row, 11 is out of range.
    for bad in [0u64, 10, 11] {
        let mut changed = data.clone();
        changed[payload..payload + 8].copy_from_slice(&bad.to_be_bytes());
        let digest = Sha256::digest(&changed[payload..payload + 2 * PAIR]);
        changed[directory + 32..directory + ENTRY].copy_from_slice(&digest);
        let data = Bytes::owned(changed);
        let (core, fields, _) = parse(&data, None).unwrap();
        assert!(fields.get(COLUMN, &core, &offsets).is_err());
        assert!(validate_all(&data, &offsets, None).is_err());
    }
}
