//! Section negotiation is separate from the graph container and record versions.
//! The sealed entry supplies the length and digest. Its bytes start at file offset
//! zero in a directory, or at the central directory offset in a packed graph.

use super::{hex, Entry, GraphManifest, GraphSource, FILE_NAME, PRODUCER, STORAGE_FORMAT};
use crate::Bytes;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

const SECTION: &str = "section.";
pub const EXTENSION_PREFIX: &str = "graph.ext.";
const CORE: [&str; 3] = ["graph.nodedata", "graph.metadata", "graph.parallel"];

/// Only the reserved flat namespace may carry opaque user-defined sections.
/// A syntactically valid name alone does not imply ownership of the file.
pub fn is_extension_file(name: &str) -> bool {
    name.strip_prefix(EXTENSION_PREFIX).is_some_and(|id| {
        (1..=63).contains(&id.len())
            && id.as_bytes()[0].is_ascii_lowercase()
            && id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    })
}

fn version(s: &str) -> Option<u32> {
    s.parse::<u32>().ok().filter(|v| {
        (1..=i32::MAX as u32).contains(v) && s.as_bytes()[0].is_ascii_digit() && !s.starts_with('0')
    })
}

// Reserve aliases too: a directory created on a case-sensitive filesystem
// must remain unambiguous after it is copied to a case-insensitive one.
pub(crate) fn extension_namespace(name: &str) -> bool {
    name.as_bytes()
        .get(..EXTENSION_PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(EXTENSION_PREFIX.as_bytes()))
}

pub(super) fn attributes(
    entries: &BTreeMap<String, Entry>,
    extensions: &BTreeMap<String, u32>,
    fields: Option<String>,
) -> Result<BTreeMap<String, String>, String> {
    let storage = if fields.is_some() || !extensions.is_empty() {
        "3"
    } else if entries.contains_key("graph.parallel") {
        "2"
    } else {
        "1"
    };
    let mut result = BTreeMap::from([
        (PRODUCER.into(), super::producer()),
        (STORAGE_FORMAT.into(), storage.into()),
    ]);
    for name in CORE {
        if entries.contains_key(name) {
            result.insert(format!("{SECTION}{name}"), "required 1".into());
        }
    }
    if let Some(digest) = fields {
        result.insert(crate::fields::DIRECTORY.into(), digest);
        result.insert(format!("{SECTION}graph.nodedata"), "required 2".into());
    }
    for (name, v) in extensions {
        if !is_extension_file(name) {
            return Err(format!("invalid extension name {name:?}"));
        }
        result.insert(format!("{SECTION}{name}"), format!("optional {v}"));
    }
    Ok(result)
}

/// Legacy directories have no section declarations. A declaration upgrades the
/// checks for the entire directory, never just the entries a reader recognizes.
/// Return a decoder refusal separately from errors in the sealed inventory.
pub(super) fn validate(
    format: u32,
    attributes: &BTreeMap<String, String>,
    entries: &BTreeMap<String, Entry>,
) -> Result<Option<String>, String> {
    let parallel = entries.contains_key("graph.parallel");
    if format < 3 && (format == 2) != parallel {
        return Err("graph.parallel and storage format disagree".into());
    }
    let fields = attributes.get(crate::fields::DIRECTORY);
    if let Some(digest) = fields {
        if digest.len() != 64
            || !digest
                .as_bytes()
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            || !attributes.contains_key("section.graph.nodedata")
        {
            return Err("invalid or undeclared field directory".into());
        }
    }
    let mut declared = false;
    let mut unsupported = None;
    for (key, spec) in attributes {
        let Some(name) = key.strip_prefix(SECTION) else {
            continue;
        };
        declared = true;
        if !entries.contains_key(name) {
            return Err(format!("section {name} has no sealed entry"));
        }
        if CORE.contains(&name) {
            // Codec 1 delegates to the existing per-file record header. It does
            // not reinterpret an old node tag or change any record offsets.
            let nodes = name == "graph.nodedata";
            let expected = if nodes && fields.is_some() {
                "required 2"
            } else {
                "required 1"
            };
            if spec != expected {
                let reason = format!("unsupported core section {name}: {spec}");
                // Known node codecs must still agree with the field marker.
                // Only a canonical, newer codec can be treated as opaque.
                let newest = if nodes { 2 } else { 1 };
                let codec = spec.strip_prefix("required ").and_then(version);
                if codec.is_none_or(|v| v <= newest) {
                    return Err(reason);
                }
                unsupported.get_or_insert(reason);
            }
            continue;
        }
        if !is_extension_file(name) {
            return Err(format!("invalid extension name {name:?}"));
        }
        if spec.starts_with("required ") {
            return Err(format!("unsupported required section {name}: {spec}"));
        }
        if spec.strip_prefix("optional ").and_then(version).is_none() {
            return Err(format!("invalid extension declaration {name}: {spec}"));
        }
    }
    let mut extended = false;
    for name in entries.keys().filter(|k| extension_namespace(k)) {
        extended = true;
        if !attributes.contains_key(&format!("{SECTION}{name}")) {
            return Err(format!("undeclared extension {name}"));
        }
    }
    if (extended || fields.is_some()) != (format == 3) {
        return Err("extension sections and storage format disagree".into());
    }
    if declared {
        for name in CORE {
            if entries.contains_key(name) && !attributes.contains_key(&format!("{SECTION}{name}")) {
                return Err(format!("missing required declaration for {name}"));
            }
        }
    }
    // A known envelope with reserved extension files requires successful
    // negotiation of all required sections before granting ownership.
    match unsupported {
        Some(reason) if extended => Err(reason),
        reason => Ok(reason),
    }
}

/// Missing seals must never make a required section look like a legacy graph.
/// Container::open already does this check against the packed directory.
pub(super) fn check_directory(dir: &Path, manifest: Option<&GraphManifest>) -> Result<(), String> {
    let items = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for item in items {
        let item = item.map_err(|e| e.to_string())?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        if !extension_namespace(&name) {
            continue;
        }
        if !manifest.is_some_and(|m| m.entries.contains_key(name.as_ref())) {
            return Err(format!("{name} is not sealed by {FILE_NAME}"));
        }
        if !item.file_type().map_err(|e| e.to_string())?.is_file() {
            return Err(format!("{name} is not a regular extension file"));
        }
    }
    Ok(())
}

pub(super) fn checked_bytes(src: &GraphSource, name: &str, entry: &Entry) -> Result<Bytes, String> {
    let bytes = src
        .require(name)
        .map_err(|(path, e)| format!("{path}: {e}"))?;
    if bytes.len() as u64 != entry.size || hex(&Sha256::digest(&bytes[..])) != entry.sha256 {
        return Err(format!("{name} section size or digest mismatch"));
    }
    Ok(bytes)
}

/// Access optional, versioned data without teaching the graph decoder its schema.
/// The caller must check the returned section version before interpreting the bytes.
pub trait GraphSections {
    /// Look up a short section id (without the reserved file prefix). A missing
    /// optional section is distinct from an empty section or a damaged one.
    fn optional_section(&self, id: &str) -> Result<Option<(u32, Bytes)>, String>;
}

impl GraphSections for GraphSource {
    fn optional_section(&self, id: &str) -> Result<Option<(u32, Bytes)>, String> {
        let name = format!("{EXTENSION_PREFIX}{id}");
        if !is_extension_file(&name) {
            return Err(format!("invalid extension id {id:?}"));
        }
        let Some(m) = super::read(self)? else {
            return Ok(None);
        };
        let Some(entry) = m.entries.get(&name) else {
            return Ok(None);
        };
        let version = m.attributes[&format!("{SECTION}{name}")]
            .strip_prefix("optional ")
            .and_then(version)
            .ok_or_else(|| format!("{name} is not an optional section"))?;
        Ok(Some((version, checked_bytes(self, &name, entry)?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        manifest::{self, GraphSections},
        Graph,
    };
    use std::fs;

    const FILE: &str = "graph.ext.library-index";

    fn copy_graph(label: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("graph-sections-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/importer-graph");
        for item in fs::read_dir(fixture).unwrap() {
            let item = item.unwrap();
            fs::copy(item.path(), dir.join(item.file_name())).unwrap();
        }
        dir
    }

    #[test]
    fn multiple_independent_codecs_preserve_v3_records_and_use_one_storage_format() {
        let dir = copy_graph("codecs");
        let src = GraphSource::open(&dir).unwrap();
        let original = manifest::check_sizes(&src).unwrap().unwrap();
        assert_eq!(original.attributes[STORAGE_FORMAT], "1");
        assert!(!original.attributes.keys().any(|k| k.starts_with(SECTION)));
        assert!(src.optional_section("library-index").unwrap().is_none());
        assert!(src.optional_section("../invalid").is_err());
        fs::write(dir.join(FILE), b"index").unwrap();
        let mut versions = BTreeMap::from([(FILE.into(), 4)]);
        let first = GraphManifest::write_dir_with_extensions(&dir, &versions).unwrap();
        fs::write(dir.join("graph.ext.lines"), b"").unwrap();
        versions.insert(FILE.into(), 17);
        versions.insert("graph.ext.lines".into(), 2);
        let second = GraphManifest::write_dir_with_extensions(&dir, &versions).unwrap();
        assert_ne!(first.digest, second.digest);
        for m in [first, second] {
            assert_eq!(m.attributes[STORAGE_FORMAT], "3");
            assert_eq!(m.attributes["section.graph.nodedata"], "required 1");
            for (name, entry) in &original.entries {
                assert_eq!(&m.entries[name], entry);
            }
        }
        assert_eq!(Graph::load(&dir).unwrap().node_version(), 3);
        assert!(manifest::verify(&src).unwrap().is_empty());
        let (v, bytes) = src.optional_section("library-index").unwrap().unwrap();
        assert_eq!(v, 17);
        assert_eq!(&bytes[..], b"index");
        let (v, empty) = src.optional_section("lines").unwrap().unwrap();
        assert_eq!(v, 2);
        assert!(empty.is_empty());
        drop(bytes);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn extension_corruption_never_falls_back_to_a_legacy_graph() {
        let dir = copy_graph("tamper");
        let src = GraphSource::open(&dir).unwrap();
        let path = dir.join(FILE);
        fs::write(&path, b"first").unwrap();
        assert!(manifest::read(&src).unwrap_err().contains("not sealed"));
        GraphManifest::write_dir_with_extensions(&dir, &BTreeMap::from([(FILE.into(), 1)]))
            .unwrap();
        let seal = fs::read(dir.join(FILE_NAME)).unwrap();
        for invalid in [
            BTreeMap::new(),
            BTreeMap::from([(FILE.into(), 0)]),
            BTreeMap::from([("graph.ext.other".into(), 1)]),
        ] {
            assert!(GraphManifest::write_dir_with_extensions(&dir, &invalid).is_err());
            assert_eq!(fs::read(dir.join(FILE_NAME)).unwrap(), seal);
        }
        fs::write(&path, b"other").unwrap();
        assert!(src
            .optional_section("library-index")
            .err()
            .unwrap()
            .contains("digest mismatch"));
        assert_eq!(manifest::verify(&src).unwrap().len(), 1);
        assert!(manifest::verify(&src).unwrap()[0].contains(FILE));
        assert!(manifest::check_sizes(&src).unwrap().is_some());
        if manifest::verify_on_load() {
            assert!(Graph::load(&dir).is_err());
        } else {
            assert_eq!(Graph::load(&dir).unwrap().node_version(), 3);
        }
        fs::remove_file(&path).unwrap();
        assert!(Graph::load(&dir).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("graph.nodedata", &path).unwrap();
            assert!(manifest::read(&src)
                .unwrap_err()
                .contains("regular extension"));
            fs::remove_file(&path).unwrap();
        }
        fs::write(&path, b"first").unwrap();
        fs::remove_file(dir.join(FILE_NAME)).unwrap();
        assert!(Graph::load(&dir).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_cannot_redirect_manifest_reads_or_writes() {
        let dir = copy_graph("seal-link");
        let seal = dir.join(FILE_NAME);
        let original = fs::read(&seal).unwrap();
        let target = dir.join("target");
        fs::rename(&seal, &target).unwrap();
        std::os::unix::fs::symlink(&target, &seal).unwrap();
        assert!(Graph::load(&dir).is_err());
        assert!(GraphManifest::write_dir(&dir).is_err());
        assert_eq!(fs::read(target).unwrap(), original);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_case_alias_is_never_an_untracked_extension() {
        let dir = copy_graph("case-alias");
        let path = dir.join("GRAPH.EXT.Extra");
        fs::write(&path, b"untracked").unwrap();
        assert!(Graph::load(&dir).is_err());
        assert!(GraphManifest::write_dir(&dir).is_err());
        assert_eq!(fs::read(path).unwrap(), b"untracked");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn even_resealed_inconsistent_or_unknown_required_sections_are_refused() {
        let dir = copy_graph("spec");
        let src = GraphSource::open(&dir).unwrap();
        let legacy = manifest::read(&src).unwrap().unwrap();
        let mut attributes = legacy.attributes.clone();
        attributes.insert(STORAGE_FORMAT.into(), "3".into());
        let parse = |attrs: &BTreeMap<String, String>, entries: &BTreeMap<String, Entry>| {
            GraphManifest::parse(GraphManifest::render(attrs, entries).as_bytes())
        };
        assert!(parse(&attributes, &legacy.entries)
            .unwrap_err()
            .contains("disagree"));
        fs::write(dir.join(FILE), b"first").unwrap();
        let m = GraphManifest::write_dir_with_extensions(&dir, &BTreeMap::from([(FILE.into(), 1)]))
            .unwrap();
        let key = format!("{SECTION}{FILE}");
        for (field, value) in [
            (key.as_str(), "required 1"),
            (&key, "optional 0"),
            (&key, "optional 01"),
            (&key, "optional 2147483648"),
            (&key, "optional +1"),
            (&key, "unknown 1"),
            ("section.graph.metadata", "optional 1"),
            ("section.graph.nodedata", "required 2"),
            ("section.graph.ext.absent", "optional 1"),
            (STORAGE_FORMAT, "1"),
            (STORAGE_FORMAT, "2"),
        ] {
            let mut attrs = m.attributes.clone();
            attrs.insert(field.into(), value.into());
            assert!(parse(&attrs, &m.entries).is_err(), "{field} {value}");
        }
        for missing in [
            key.as_str(),
            "section.graph.nodedata",
            "section.graph.metadata",
        ] {
            let mut attrs = m.attributes.clone();
            attrs.remove(missing);
            assert!(parse(&attrs, &m.entries).is_err(), "{missing}");
        }
        for name in [
            "graph.ext.",
            "graph.ext.1",
            "graph.ext.A",
            "graph.ext.a.b",
            "graph.ext.a/b",
            "graph.ext.名称",
        ] {
            assert!(!is_extension_file(name), "{name}");
        }
        assert!(is_extension_file(&format!("graph.ext.{}", "a".repeat(63))));
        assert!(!is_extension_file(&format!("graph.ext.{}", "a".repeat(64))));
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod interoperability {
    use super::*;
    use crate::{manifest, Graph, NodeKind};
    use std::fs;

    #[test]
    fn read_both_real_writers_and_reject_the_shared_invalid_declarations() {
        for writer in ["jvm", "rust"] {
            let root =
                Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("fixtures/sections-{writer}"));
            let dir = std::env::temp_dir()
                .join(format!("sections-interop-{writer}-{}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            for item in fs::read_dir(&root).unwrap() {
                let file = item.unwrap();
                fs::copy(file.path(), dir.join(file.file_name())).unwrap();
            }
            let src = GraphSource::open(&dir).unwrap();
            let m = manifest::check_sizes(&src).unwrap().unwrap();
            assert!(m
                .producer()
                .unwrap()
                .starts_with(&format!("graphite-{writer} ")));
            assert_eq!(m.attributes[STORAGE_FORMAT], "3");
            assert!(manifest::verify(&src).unwrap().is_empty());
            let (version, bytes) = src.optional_section("vendor-index").unwrap().unwrap();
            assert_eq!(version, 17);
            assert_eq!(&bytes[..], b"abc");
            drop(bytes);
            let graph = Graph::load(&dir).unwrap();
            assert_eq!((graph.node_count(), graph.edge_count()), (11, 5));
            let literals: Vec<_> = (0..graph.node_count())
                .filter_map(|i| match graph.node(i as u32).unwrap().kind {
                    NodeKind::StringConstant(id) => Some(graph.str(id)),
                    _ => None,
                })
                .collect();
            assert_eq!(literals, ["hello 🌍"]);
            drop(graph);
            let mut native = m.entries.clone();
            let entry = native.remove("graph.ext.vendor-index").unwrap();
            let legacy = GraphManifest::render(&BTreeMap::new(), &native);
            assert_eq!(
                GraphManifest::parse(legacy.as_bytes()).unwrap().entries,
                native
            );
            for name in ["GRAPH.EXT.vendor-index", "grAPh.Ext.vendor-index"] {
                for (attrs, mut entries) in [
                    (BTreeMap::new(), native.clone()),
                    (m.attributes.clone(), m.entries.clone()),
                ] {
                    entries.insert(name.into(), entry.clone());
                    let ambiguous = GraphManifest::render(&attrs, &entries);
                    assert!(
                        GraphManifest::parse(ambiguous.as_bytes()).is_err(),
                        "{writer}: {name}"
                    );
                }
            }
            for line in include_str!("../../schema/invalid-sections.tsv").lines() {
                let (name, value) = line.split_once('\t').unwrap();
                let mut attrs = m.attributes.clone();
                attrs.insert(name.to_string(), value.to_string());
                let bad = GraphManifest::render(&attrs, &m.entries);
                assert!(
                    GraphManifest::parse(bad.as_bytes()).is_err(),
                    "{writer}: {line}"
                );
            }
            fs::write(dir.join("graph.ext.vendor-index"), b"abd").unwrap();
            assert!(src.optional_section("vendor-index").is_err());
            assert_eq!(manifest::verify(&src).unwrap().len(), 1);
            fs::remove_dir_all(dir).unwrap();
        }
    }
}
