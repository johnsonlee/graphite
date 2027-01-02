//! The two writers may choose different string IDs. Each must read the other's
//! actual bytes, preserve its native records and expose the same optional data.
use graphite_storage::fields::{FieldColumn, FieldKey, GraphFields};
use graphite_storage::{container, interchange, manifest, Container, Graph, GraphSource, NodeKind};
use std::fs;
use std::path::{Path, PathBuf};

const COLUMN: FieldKey = FieldKey::new(1, 12, 65536);
const END_COLUMN: FieldKey = FieldKey::new(1, 12, 65537);
const FLOW: FieldKey = FieldKey::new(2, 0, 65536);
const METADATA: FieldKey = FieldKey::new(3, 0, 65536);
const TYPE: FieldKey = FieldKey::new(4, 0, 65536);
const INDEX: FieldKey = FieldKey::new(5, 0, 65536);

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../backend/storage/fixtures")
}

fn write_fields(path: &Path) {
    // Intentionally unordered, including an empty field and a future wire encoding.
    let fields = [
        FieldColumn::raw(INDEX, 99, vec![0, 255, 3]).unwrap(),
        FieldColumn::sparse_i32(FLOW, &[(3, 42)]).unwrap(),
        FieldColumn::sparse_i32(END_COLUMN, &[(10, 17)]).unwrap(),
        FieldColumn::raw(TYPE, 2, Vec::new()).unwrap(),
        FieldColumn::sparse_i32(COLUMN, &[(3, 0), (10, 5)]).unwrap(),
        FieldColumn::raw(METADATA, 2, b"graph".to_vec()).unwrap(),
    ];
    let input = fs::File::open(fixtures().join("importer-graph.json")).unwrap();
    interchange::import_json_with_fields(input, path, &fields).unwrap();
}

fn assert_fields(path: &Path) {
    let src = GraphSource::open(path).unwrap();
    assert!(manifest::verify(&src).unwrap().is_empty());
    let graph = Graph::load(path).unwrap();
    assert_eq!((graph.node_count(), graph.edge_count()), (11, 5));
    assert_eq!(
        graph.field_keys().collect::<Vec<_>>(),
        [COLUMN, END_COLUMN, FLOW, METADATA, TYPE, INDEX]
    );
    let field = |key| graph.field(key).unwrap().unwrap();
    let column = field(COLUMN);
    assert_eq!(column.get_i32(3).unwrap(), Some(0));
    assert_eq!(column.get_i32(10).unwrap(), Some(5));
    assert_eq!(field(END_COLUMN).get_i32(3).unwrap(), None);
    assert_eq!(field(END_COLUMN).get_i32(10).unwrap(), Some(17));
    assert_eq!(field(FLOW).get_i32(3).unwrap(), Some(42));
    assert_eq!(field(METADATA).bytes(), b"graph");
    assert!(field(TYPE).bytes().is_empty());
    assert_eq!(field(INDEX).wire_type(), 99);
    assert_eq!(field(INDEX).bytes(), [0, 255, 3]);
    assert!(field(INDEX).get_i32(0).is_err());
    assert!(graph.field(FieldKey::new(3, 0, 65537)).unwrap().is_none());
    let mut lines: Vec<_> = (0..graph.node_capacity())
        .filter_map(|i| match graph.node(i as u32)?.kind {
            NodeKind::CallSite { line, .. } => line,
            _ => None,
        })
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [17, 18]);
}

#[test]
#[ignore = "requires npm ci and npm run build in frontend/web; run by the Web workflow"]
fn web_call_columns_round_trip() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.js");
    let output = temp.path().join("calls.graphite");
    fs::write(&input, "function f() {}\r\n/*😀*/ f(); f();\r\n").unwrap();
    let frontend = Path::new(env!("CARGO_MANIFEST_DIR")).join("../frontend/web/dist/cli.js");
    let build = |path: &Path, flags: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_graphite"))
            .env("GRAPHITE_FRONTEND_JS", &frontend)
            .args(["build", "--lang", "js"])
            .args(flags)
            .arg(&input)
            .arg("-o")
            .arg(path)
            .output()
            .unwrap()
    };
    let enabled = &["--call-site-columns"];
    let plain = temp.path().join("plain.graphite");
    let default = build(&plain, &[]);
    assert!(
        default.status.success(),
        "{}",
        String::from_utf8_lossy(&default.stderr)
    );
    assert_eq!(Graph::load(&plain).unwrap().field_keys().count(), 0);
    let result = build(&output, enabled);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    {
        let graph = Graph::load(&output).unwrap();
        assert_eq!(graph.field_keys().collect::<Vec<_>>(), [COLUMN]);
        let column = graph.field(COLUMN).unwrap().unwrap();
        for (id, start) in [(1, 8), (2, 13)] {
            assert!(matches!(
                graph.node(id).unwrap().kind,
                NodeKind::CallSite { line: Some(2), .. }
            ));
            assert_eq!(column.get_i32(id.into()).unwrap(), Some(start));
        }
    }
    let original = fs::read(&output).unwrap();
    for flags in [&[][..], enabled] {
        let result = build(&output, flags);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("would discard graph fields"));
        assert_eq!(fs::read(&output).unwrap(), original);
    }
}

#[test]
fn both_writers_negotiate_the_same_fields_in_directories_and_archives() {
    for writer in ["rust", "jvm"] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("original");
        fs::create_dir(&dir).unwrap();
        for file in fs::read_dir(fixtures().join(format!("fields-{writer}"))).unwrap() {
            let file = file.unwrap();
            fs::copy(file.path(), dir.join(file.file_name())).unwrap();
        }
        let manifest = manifest::read(&GraphSource::open(&dir).unwrap())
            .unwrap()
            .unwrap();
        assert!(manifest
            .producer()
            .unwrap()
            .starts_with(&format!("graphite-{writer} ")));
        assert!(manifest.has_fields());
        assert!(manifest
            .entries
            .keys()
            .all(|f| !f.starts_with("graph.ext.")));
        assert_fields(&dir);
        let archive = root.path().join("test.graphite");
        container::pack(&dir, &archive).unwrap();
        let c = Container::open(&archive).unwrap();
        assert!(c.verify().unwrap().ok());
        assert_fields(&archive);
        let unpacked = root.path().join("unpacked");
        c.unpack(&unpacked).unwrap();
        assert_fields(&unpacked);
        for name in ["graph.manifest", "graph.nodedata", "graph.nodeoffsets"] {
            assert_eq!(
                fs::read(dir.join(name)).unwrap(),
                fs::read(unpacked.join(name)).unwrap()
            );
        }
    }
}

#[test]
fn rust_writer_keeps_the_golden_layout_and_all_core_record_positions() {
    let root = tempfile::tempdir().unwrap();
    let new = root.path().join("written");
    write_fields(&new);
    assert_fields(&new);
    let data = fs::read(new.join("graph.nodedata")).unwrap();
    assert_eq!(
        data,
        fs::read(fixtures().join("fields-rust/graph.nodedata")).unwrap()
    );
    let legacy = fixtures().join("importer-graph");
    let original = fs::read(legacy.join("graph.nodedata")).unwrap();
    assert_eq!(&data[4..original.len()], &original[4..]);
    assert_eq!(
        fs::read(new.join("graph.nodeoffsets")).unwrap(),
        fs::read(legacy.join("graph.nodeoffsets")).unwrap()
    );
    let original = manifest::read(&GraphSource::open(&legacy).unwrap())
        .unwrap()
        .unwrap();
    let updated = manifest::read(&GraphSource::open(&new).unwrap())
        .unwrap()
        .unwrap();
    assert!(original.entries.keys().eq(updated.entries.keys()));
}

#[test]
fn even_a_fresh_seal_cannot_make_a_truncated_offset_header_safe() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("new");
    let input = fs::File::open(fixtures().join("importer-graph.json")).unwrap();
    interchange::import_json(input, &dir).unwrap();
    fs::write(dir.join("graph.nodeoffsets"), b"GRL\x03").unwrap();
    manifest::GraphManifest::write_dir(&dir).unwrap();
    let Err(error) = Graph::load(&dir) else {
        panic!("truncated node offset header accepted")
    };
    assert!(error.to_string().contains("graph.nodeoffsets"));
}

#[test]
fn rebuilding_a_missing_index_stops_at_the_end_of_the_native_records() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("new");
    write_fields(&dir);
    let data = fs::read(dir.join("graph.nodedata")).unwrap();
    let end = data.len() - 16;
    let core = u64::from_be_bytes(data[end..end + 8].try_into().unwrap());
    let path = dir.join("graph.nodeoffsets");
    let mut offsets = fs::read(&path).unwrap();
    // The record header still fits, but the method data would cross into a column.
    offsets[32..40].copy_from_slice(&(core - 4).to_be_bytes());
    fs::write(path, offsets).unwrap();
    let Err(error) = Graph::load(&dir) else {
        panic!("built a partial index")
    };
    let reason = error.to_string();
    if manifest::verify_on_load() {
        assert!(reason.contains("graph.nodeoffsets"), "{reason}");
    } else {
        assert!(reason.contains("invalid CallSite 3"), "{reason}");
    }
}

#[test]
fn serving_identifies_the_loaded_graph_before_it_is_published() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("new");
    let archive = root.path().join("packed.graphite");
    write_fields(&dir);
    container::pack(&dir, &archive).unwrap();
    let original = container::fingerprint_of(&dir).unwrap();
    for source in [&dir, &archive] {
        let (graph, digest) = Graph::load_with_fingerprint(source).unwrap();
        assert_eq!(digest.as_ref(), Some(&original));
        assert_eq!(graph.node_count(), 11);
        assert_eq!(
            graph.field(COLUMN).unwrap().unwrap().get_i32(3).unwrap(),
            Some(0)
        );
    }

    // Files outside the graph inventory still count for the container fingerprint.
    // Mutating a file in place without changing its length must change the digest.
    let note = dir.join("note.txt");
    fs::write(&note, b"one").unwrap();
    let first = Graph::load_with_fingerprint(&dir).unwrap().1.unwrap();
    assert_ne!(first, original);
    fs::write(&note, b"two").unwrap();
    let second = Graph::load_with_fingerprint(&dir).unwrap().1.unwrap();
    assert_ne!(first, second);
    assert_eq!(second, container::fingerprint_of(&dir).unwrap());

    fs::write(dir.join("graph.nodedata"), b"bad").unwrap();
    let Err(error) = Graph::load_with_fingerprint(&dir) else {
        panic!("reported a corrupt graph as ready");
    };
    assert!(error.to_string().contains("graph.nodedata"));
}
