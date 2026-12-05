//! Restricted capture after a full directory inventory failed. A name error
//! stays attached to the name; a partial physical inventory cannot be exported.
use super::*;
use std::fmt;

#[derive(Debug)]
struct InvalidName(&'static str);
impl fmt::Display for InvalidName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for InvalidName {}
pub(super) fn invalid_name(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, InvalidName(message))
}

pub(super) struct QueryCapture {
    physical: io::Error,
    errors: BTreeMap<String, io::Error>,
}
pub(super) fn retained_error(error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), error.to_string())
}
impl QueryCapture {
    pub(super) fn physical_error(&self) -> io::Error {
        retained_error(&self.physical)
    }
    pub(super) fn check_name(&self, name: &str) -> io::Result<()> {
        if name.contains('/') {
            return Err(self.physical_error());
        }
        if let Some(error) = self.errors.get(name) {
            return Err(retained_error(error));
        }
        Ok(())
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use rustix::fs::{openat, statat, AtFlags, Dir, FileType, Mode, OFlags};
    use std::{
        collections::BTreeSet,
        ffi::OsString,
        os::unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::MetadataExt,
        },
    };

    fn names(dir: &File) -> io::Result<BTreeSet<OsString>> {
        let mut names = BTreeSet::new();
        for entry in Dir::read_from(dir)? {
            let entry = entry?;
            let raw = entry.file_name().to_bytes();
            if !matches!(raw, b"." | b"..") {
                names.insert(OsString::from_vec(raw.to_vec()));
            }
        }
        Ok(names)
    }

    #[derive(PartialEq)]
    struct Identity {
        device: u64,
        inode: u64,
        length: u64,
        symlink: bool,
    }

    fn component(dir: &File, name: &str) -> io::Result<(File, Identity)> {
        let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        let symlink = kind == FileType::Symlink;
        if kind != FileType::RegularFile && !symlink {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("not a graph file: {name}"),
            ));
        }
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let file = File::from(openat(
            dir,
            name,
            if symlink {
                flags
            } else {
                flags | OFlags::NOFOLLOW
            },
            Mode::empty(),
        )?);
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("not a regular graph file: {name}"),
            ));
        }
        Ok((
            file,
            Identity {
                device: meta.dev(),
                inode: meta.ino(),
                length: meta.len(),
                symlink,
            },
        ))
    }

    impl DirectorySnapshot {
        pub(in crate::source) fn query_fallback_allowed(error: &io::Error) -> bool {
            matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied
                    | io::ErrorKind::Interrupted
                    | io::ErrorKind::NotFound
            ) || error
                .get_ref()
                .is_some_and(|cause| cause.is::<InvalidName>())
        }

        pub(in crate::source) fn capture_for_query(
            path: &Path,
            physical: io::Error,
        ) -> io::Result<Self> {
            Self::capture_flat(path, physical, component, || {})
        }

        fn capture_flat(
            path: &Path,
            physical: io::Error,
            open: impl Fn(&File, &str) -> io::Result<(File, Identity)>,
            after_pin: impl FnOnce(),
        ) -> io::Result<Self> {
            let root = Handle::from_path(path)?;
            let dir = root.as_file();
            let first = names(dir)?;
            let mut query = QueryCapture {
                physical,
                errors: BTreeMap::new(),
            };
            let mut snapshot = Self {
                path: path.to_owned(),
                query: None,
                fact_inventory_error: None,
                entries: BTreeMap::new(),
                oversized_fact_seal: false,
                directories: Vec::new(),
                has_special_entries: false,
            };
            let mut evidence = BTreeMap::new();
            let mut handles = 0;
            for raw in &first {
                let Some(name) = raw.to_str() else {
                    if raw.as_bytes().starts_with(b"graph.facts.") {
                        snapshot.fact_inventory_error =
                            Some(invalid_name("non-UTF-8 fact entry name"));
                    }
                    continue;
                };
                match open(dir, name).and_then(|(file, identity)| {
                    snapshot.check_fact_kind(name, !identity.symlink);
                    snapshot.add(name.to_owned(), file, !identity.symlink, &mut handles)?;
                    Ok(identity)
                }) {
                    Ok(identity) => {
                        evidence.insert(name.to_owned(), identity);
                    }
                    Err(error) => {
                        query.errors.insert(name.to_owned(), error);
                    }
                }
            }
            after_pin();
            let last = names(dir)?;
            for raw in first.symmetric_difference(&last) {
                if let Some(name) = raw.to_str() {
                    query.errors.insert(name.to_owned(), changed());
                } else if raw.as_bytes().starts_with(b"graph.facts.") {
                    snapshot.fact_inventory_error = Some(changed());
                }
            }
            for (name, initial) in evidence {
                match open(dir, &name) {
                    Ok((_, current)) if current == initial => {}
                    Ok(_) => {
                        query.errors.insert(name, changed());
                    }
                    Err(error) => {
                        query.errors.insert(name, error);
                    }
                }
            }
            if root != Handle::from_path(path)? {
                return Err(changed());
            }
            if let Some((name, error)) = query
                .errors
                .iter()
                .find(|(n, _)| n.starts_with("graph.facts."))
            {
                snapshot.fact_inventory_error =
                    Some(io::Error::new(error.kind(), format!("{name}: {error}")));
            }
            snapshot.query = Some(query);
            Ok(snapshot)
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::{
            facts::FactStore, graph::Graph, interchange::import_json, node::NodeKind,
            source::GraphSource,
        };
        use std::fs;

        fn graph(path: &Path, value: i32) {
            let input = format!(
                r#"{{"version":1,"methods":[],"nodes":[{{"id":0,"kind":"IntConstant","value":{value}}}],"edges":[]}}"#
            );
            import_json(input.as_bytes(), path).unwrap();
        }

        #[test]
        fn unrelated_invalid_name_allows_queries_but_not_partial_copy_or_fingerprint() {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("graph");
            graph(&path, 17);
            // Linux permits raw byte names; macOS volumes may reject them before
            // Graphite can read the directory. Both names violate our inventory.
            #[cfg(target_os = "linux")]
            let stray = OsString::from_vec(vec![0xff]);
            #[cfg(not(target_os = "linux"))]
            let stray = OsString::from(r"stray\entry");
            fs::write(path.join(stray), b"stray").unwrap();
            fs::write(path.join("empty"), []).unwrap();
            assert!(GraphSource::capture(&path).is_err());
            let loaded = Graph::load(&path).unwrap();
            assert_eq!(loaded.node(0).unwrap().kind, NodeKind::IntConstant(17));
            assert!(FactStore::open(loaded.source()).unwrap().is_none());
            let GraphSource::CapturedDirectory(snapshot) = loaded.source() else {
                panic!("expected captured directory");
            };
            assert_eq!(snapshot.bytes("empty").unwrap().unwrap().len(), 0);
            assert!(snapshot.bytes("never-written").unwrap().is_none());
            assert!(snapshot.bytes("nested/payload").is_err());
            let output = root.path().join("copy");
            assert!(snapshot.copy_to(&output).is_err());
            assert!(!output.exists());
            assert!(snapshot.fingerprint(false).is_err());
            fs::rename(&path, root.path().join("retired")).unwrap();
            graph(&path, 99);
            assert_eq!(
                Graph::load(&path).unwrap().node(0).unwrap().kind,
                NodeKind::IntConstant(99)
            );
            assert_eq!(loaded.node(0).unwrap().kind, NodeKind::IntConstant(17));
        }

        #[test]
        fn unreadable_components_keep_the_original_error_for_their_consumers() {
            let root = tempfile::tempdir().unwrap();
            for denied in [
                "other",
                "graph.metadata",
                "graph.callsite-string-content.identity",
                "graph.facts.future",
            ] {
                let path = root.path().join(denied);
                graph(&path, 17);
                if !path.join(denied).exists() {
                    fs::write(path.join(denied), b"unknown").unwrap();
                }
                let source = DirectorySnapshot::capture_flat(
                    &path,
                    changed(),
                    |dir, name| {
                        if name == denied {
                            Err(io::Error::from(io::ErrorKind::PermissionDenied))
                        } else {
                            component(dir, name)
                        }
                    },
                    || {},
                )
                .unwrap();
                assert_eq!(
                    source.bytes(denied).unwrap_err().kind(),
                    io::ErrorKind::PermissionDenied
                );
                let source = GraphSource::CapturedDirectory(source);
                if matches!(
                    denied,
                    "graph.metadata" | "graph.callsite-string-content.identity"
                ) {
                    assert!(
                        matches!(Graph::load_source(source), Err(crate::graph::GraphError::Io(name,e)) if name.ends_with(denied) && e.kind()==io::ErrorKind::PermissionDenied)
                    );
                } else {
                    let loaded = Graph::load_source(source).unwrap();
                    assert_eq!(loaded.node(0).unwrap().kind, NodeKind::IntConstant(17));
                    let facts = FactStore::open(loaded.source());
                    if denied.starts_with("graph.facts.") {
                        assert!(facts.is_err());
                    } else {
                        assert!(facts.unwrap().is_none());
                    }
                }
            }
        }

        #[test]
        fn query_capture_rechecks_root_population_and_opened_file_identity() {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("graph");
            graph(&path, 17);
            fs::write(path.join("graph.facts.future"), b"opaque").unwrap();
            let snap = DirectorySnapshot::capture_flat(&path, changed(), component, || {
                fs::write(path.join("backward.graph"), b"derived").unwrap();
            })
            .unwrap();
            assert_eq!(
                &*snap.bytes("graph.facts.future").unwrap().unwrap(),
                b"opaque"
            );
            assert!(snap
                .names()
                .unwrap()
                .any(|name| name == "graph.facts.future"));
            assert!(snap.bytes("backward.graph").is_err());
            assert_eq!(
                Graph::load_source(GraphSource::CapturedDirectory(snap))
                    .unwrap()
                    .node(0)
                    .unwrap()
                    .kind,
                NodeKind::IntConstant(17)
            );

            let snap = DirectorySnapshot::capture_flat(&path, changed(), component, || {
                fs::rename(path.join("graph.metadata"), path.join("old")).unwrap();
                fs::write(path.join("graph.metadata"), b"replacement").unwrap();
                fs::write(path.join("graph.facts.new"), b"new").unwrap();
            })
            .unwrap();
            assert!(snap.names().is_err());
            assert!(snap.bytes("graph.metadata").is_err());
            assert!(Graph::load_source(GraphSource::CapturedDirectory(snap)).is_err());

            let replaced = DirectorySnapshot::capture_flat(&path, changed(), component, || {
                fs::rename(&path, root.path().join("retired")).unwrap();
                graph(&path, 99);
            });
            assert!(matches!(replaced, Err(e) if e.kind() == io::ErrorKind::Interrupted));
        }

        #[test]
        fn non_regular_fact_marker_is_an_error_in_raw_strict_and_query_snapshots() {
            use std::os::unix::fs::symlink;
            let root = tempfile::tempdir().unwrap();
            for shape in ["symlink", "fifo", "directory"] {
                let path = root.path().join(shape);
                graph(&path, 17);
                let marker = path.join(crate::facts::CATALOG_NAME);
                match shape {
                    "symlink" => symlink("absent-target", &marker).unwrap(),
                    "fifo" => assert!(std::process::Command::new("mkfifo")
                        .arg(&marker)
                        .status()
                        .unwrap()
                        .success()),
                    _ => fs::create_dir(&marker).unwrap(),
                }
                let strict = GraphSource::capture(&path).unwrap();
                // The manifest still follows the existing physical tree rules.
                assert_eq!(
                    strict.fingerprint().unwrap(),
                    crate::container::fingerprint_of(&path).unwrap()
                );
                for fallback in [false, true] {
                    if fallback {
                        fs::write(path.join(r"stray\entry"), []).unwrap();
                        assert!(GraphSource::capture(&path).is_err());
                    }
                    let loaded = Graph::load(&path).unwrap();
                    assert_eq!(loaded.node(0).unwrap().kind, NodeKind::IntConstant(17));
                    for source in [&strict, loaded.source(), &GraphSource::open(&path).unwrap()] {
                        let error = FactStore::open(source)
                            .err()
                            .expect("invalid marker must not mean no facts");
                        assert!(
                            error.to_string().contains(crate::facts::CATALOG_NAME),
                            "{error}"
                        );
                    }
                }
            }
        }

        #[test]
        #[cfg(target_os = "linux")]
        fn invalid_fact_namespace_cannot_become_a_known_empty_inventory() {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("graph");
            graph(&path, 17);
            let mut name = b"graph.facts.".to_vec();
            name.push(0xff);
            fs::write(path.join(OsString::from_vec(name)), b"unknown").unwrap();
            let loaded = Graph::load(&path).unwrap();
            assert_eq!(loaded.node(0).unwrap().kind, NodeKind::IntConstant(17));
            for source in [loaded.source(), &GraphSource::open(&path).unwrap()] {
                let error = FactStore::open(source)
                    .err()
                    .expect("invalid name must not mean no facts");
                assert!(
                    error.to_string().contains("non-UTF-8 fact entry name"),
                    "{error}"
                );
            }
            drop(loaded);
            fs::write(path.join("graph.nodedata"), []).unwrap();
            let error = Graph::load(&path)
                .err()
                .expect("sealed truncation must fail");
            assert!(
                matches!(&error, crate::graph::GraphError::Integrity(message)
                    if message.contains("graph.nodedata: 0 bytes")
                        && message.contains("graph.manifest lists")),
                "{error}"
            );
            // Keep the original parser-precedence check for historical, unsealed
            // inputs, independently of the new writer's sealed-size admission.
            fs::remove_file(path.join(crate::manifest::FILE_NAME)).unwrap();
            assert!(matches!(
                Graph::load(&path),
                Err(crate::graph::GraphError::BadHeader("graph.nodedata"))
            ));
        }

        #[test]
        fn invalid_text_fact_namespace_cannot_become_a_known_empty_inventory() {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("graph");
            graph(&path, 17);
            fs::write(path.join(r"graph.facts.bad\key"), b"unknown").unwrap();
            assert!(GraphSource::capture(&path).is_err());
            let loaded = Graph::load(&path).unwrap();
            assert_eq!(loaded.node(0).unwrap().kind, NodeKind::IntConstant(17));
            let error = FactStore::open(loaded.source()).err().unwrap();
            assert!(
                error.to_string().contains("invalid graph entry name"),
                "{error}"
            );
            let raw = GraphSource::open(&path).unwrap();
            let error = FactStore::open(&raw).err().unwrap();
            assert!(
                error.to_string().contains(crate::facts::CATALOG_NAME),
                "{error}"
            );
        }
    }
}
