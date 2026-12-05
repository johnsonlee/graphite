//! Where a persisted graph's files come from: a directory of files, or one
//! `.graphite` container holding the same files as entries. Every loader reads
//! through this, so the two layouts are the same graph.

use crate::container::{Bytes, Container, ContainerError};
use memmap2::Mmap;
use std::fs::File;
use std::path::{Path, PathBuf};

pub(crate) mod carrier;
mod directory;
pub(crate) use directory::Backing;
pub use directory::DirectorySnapshot;
pub enum GraphSource {
    CapturedDirectory(DirectorySnapshot),
    Dir(PathBuf),
    Container(Container),
}

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("io error on {0}: {1}")]
    Io(String, std::io::Error),
    #[error(transparent)]
    Container(#[from] ContainerError),
}

/// An I/O failure on one named file: the path shown to the user, and the error.
pub type IoAt = (String, std::io::Error);

impl GraphSource {
    /// A directory is read as files; anything else must be a container.
    pub fn open(path: &Path) -> Result<GraphSource, SourceError> {
        let meta =
            std::fs::metadata(path).map_err(|e| SourceError::Io(path.display().to_string(), e))?;
        if meta.is_dir() {
            let source = GraphSource::Dir(path.to_path_buf());
            if carrier::is_carrier(path)
                .map_err(|e| SourceError::Io(path.display().to_string(), e))?
            {
                source.into_query_source()
            } else {
                Ok(source)
            }
        } else {
            Ok(GraphSource::Container(Container::open(path)?))
        }
    }

    /// Capture the immutable publication's file objects before loading or leasing it.
    pub fn capture(path: &Path) -> Result<Self, SourceError> {
        if path.is_dir() {
            Self::Dir(path.to_owned()).into_captured()
        } else {
            Self::open(path)?.into_captured()
        }
    }
    pub(crate) fn into_captured(self) -> Result<Self, SourceError> {
        match self {
            Self::Dir(path) => {
                let take = || DirectorySnapshot::capture(&path);
                let snapshot = match take() {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => take(),
                    result => result,
                }
                .map_err(|e| SourceError::Io(path.display().to_string(), e))?;
                Ok(Self::CapturedDirectory(snapshot))
            }
            Self::Container(mut c) => {
                c.pin_fact_seal()?;
                Ok(Self::Container(c))
            }
            captured => Ok(captured),
        }
    }
    /// A query can use a stable subset even if an unrelated directory entry is
    /// unreadable. Physical copies and fingerprints still require a full capture.
    pub(crate) fn into_query_source(self) -> Result<Self, SourceError> {
        if let Self::Dir(path) = self {
            let take = || DirectorySnapshot::capture_selected(&path, true);
            let result = match take() {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => take(),
                result => result,
            };
            return result
                .map(Self::CapturedDirectory)
                .map_err(|e| SourceError::Io(path.display().to_string(), e));
        }
        self.into_captured()
    }

    /// Keep raw-directory callers on one selected physical graph while their
    /// operation acquires its own backing files. A captured source already owns them.
    pub(crate) fn with_flat_source<T>(
        &self,
        mut read: impl FnMut(&Self) -> Result<T, crate::facts::FactError>,
    ) -> Result<T, crate::facts::FactError> {
        if let Self::Dir(logical) = self {
            return carrier::with_retry(
                logical,
                |error| matches!(error, crate::facts::FactError::Io(e) if e.kind() == std::io::ErrorKind::NotFound),
                |selected, _| read(&Self::Dir(selected.to_owned())),
            );
        }
        read(self)
    }

    pub(crate) fn advise_fact_reads(&self) {
        #[cfg(target_os = "macos")]
        if let Self::CapturedDirectory(directory) = self {
            directory.advise_fact_reads();
        }
    }

    pub fn fingerprint(&self) -> Result<String, ContainerError> {
        self.fingerprint_with_parallel(false)
    }

    /// Fingerprint a startup directory using bounded parallel component reads.
    pub fn fingerprint_for_startup(&self) -> Result<String, ContainerError> {
        self.fingerprint_with_parallel(true)
    }

    fn fingerprint_with_parallel(&self, parallel: bool) -> Result<String, ContainerError> {
        match self {
            Self::CapturedDirectory(d) => d
                .fingerprint(parallel)
                .map_err(|e| ContainerError::Io(d.path.display().to_string(), e)),
            Self::Container(c) => Ok(c.fingerprint().unwrap_or_else(|| c.file_sha256())),
            Self::Dir(p) => crate::container::fingerprint_of(p),
        }
    }
    pub fn location(&self) -> &Path {
        match self {
            GraphSource::Dir(d) => d,
            GraphSource::CapturedDirectory(d) => &d.path,
            GraphSource::Container(c) => c.path(),
        }
    }

    pub fn is_container(&self) -> bool {
        matches!(self, GraphSource::Container(_))
    }

    /// Where a file lives, for messages: `<dir>/<name>` or `<file>!/<name>`.
    pub fn describe(&self, name: &str) -> String {
        match self {
            GraphSource::Dir(d) => d.join(name).display().to_string(),
            GraphSource::CapturedDirectory(d) => d.path.join(name).display().to_string(),
            GraphSource::Container(c) => format!("{}!/{name}", c.path().display()),
        }
    }

    /// The file's bytes, `None` when it is absent. A directory file is mapped; a
    /// container entry is a slice of the container's one map.
    pub fn bytes(&self, name: &str) -> Result<Option<Bytes>, IoAt> {
        match self {
            GraphSource::Container(c) => Ok(c.bytes(name)),
            GraphSource::CapturedDirectory(d) => {
                d.bytes(name).map_err(|e| (self.describe(name), e))
            }
            GraphSource::Dir(d) => {
                let shown = d.join(name).display().to_string();
                carrier::with_selected(d, |selected, _| {
                    let path = selected.join(name);
                    let file = match File::open(&path) {
                        Ok(f) => f,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                        Err(e) => return Err(e),
                    };
                    map_file(&file).map(Some)
                })
                .map_err(|e| (shown, e))
            }
        }
    }

    /// Temporary scan access may fall back to the captured mapping on resource
    /// exhaustion. Ordinary byte access and container backing are unchanged.
    pub(crate) fn scan_bytes(&self, name: &str) -> Result<Option<Bytes>, IoAt> {
        match self {
            Self::CapturedDirectory(directory) => directory
                .scan_bytes(name)
                .map_err(|error| (self.describe(name), error)),
            _ => self.bytes(name),
        }
    }

    /// The file's size without reading it, `None` when it is absent.
    pub fn size(&self, name: &str) -> Result<Option<u64>, IoAt> {
        match self {
            GraphSource::Container(c) => Ok(c.bytes(name).map(|b| b.len() as u64)),
            GraphSource::CapturedDirectory(d) => d.size(name).map_err(|e| (self.describe(name), e)),
            GraphSource::Dir(d) => {
                carrier::with_selected(d, |selected, _| {
                    match std::fs::metadata(selected.join(name)) {
                        Ok(meta) if meta.is_file() => Ok(Some(meta.len())),
                        Ok(_) => Ok(None),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                        Err(e) => Err(e),
                    }
                })
                .map_err(|e| (self.describe(name), e))
            }
        }
    }

    /// The file's bytes; an absent file is a not-found error naming it.
    pub fn require(&self, name: &str) -> Result<Bytes, IoAt> {
        self.bytes(name)?.ok_or_else(|| {
            (
                self.describe(name),
                std::io::Error::new(std::io::ErrorKind::NotFound, "no such file"),
            )
        })
    }
}

fn map_file(file: &File) -> std::io::Result<Bytes> {
    if file.metadata()?.len() == 0 {
        return Ok(Bytes::owned(Vec::new()));
    }
    // SAFETY: saved graph generations use replace-only publication. The map keeps its file object alive.
    Ok(Bytes::whole(unsafe { Mmap::map(file)? }))
}
pub(crate) fn file_read_at(file: &File, buf: &mut [u8], pos: u64) -> std::io::Result<usize> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_at(file, buf, pos)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::FileExt::seek_read(file, buf, pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With a real graph directory at hand, its container answers exactly as it does.
    #[test]
    fn a_packed_graph_is_the_same_graph_as_its_directory() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let root = std::env::temp_dir().join(format!("graphite-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("fixture.graphite");
        let report = crate::container::pack(&dir, &file).unwrap();
        let c = Container::open(&file).unwrap();
        assert!(c.verify().unwrap().ok());
        assert_eq!(c.fingerprint().unwrap(), report.fingerprint);

        let a = crate::graph::Graph::load(&dir).unwrap();
        let b = crate::graph::Graph::load(&file).unwrap();
        assert_eq!(a.node_count(), b.node_count());
        assert_eq!(a.node_capacity(), b.node_capacity());
        assert_eq!(a.edge_count(), b.edge_count());
        assert_eq!(a.strings().len(), b.strings().len());
        match (a.declared_types(), b.declared_types()) {
            (Some(left), Some(right)) => {
                assert_eq!(
                    left.field_entries().collect::<Vec<_>>(),
                    right.field_entries().collect::<Vec<_>>()
                );
                assert_eq!(left.method_count(), right.method_count());
                assert_eq!(left.type_count(), right.type_count());
                for id in 0..left.type_count() {
                    assert_eq!(left.render(id), right.render(id));
                }
            }
            (None, None) => {}
            _ => panic!("packed graph lost its declared types"),
        }
        assert_eq!(a.call_site_index().is_some(), b.call_site_index().is_some());
        let mut expected_mapped = std::fs::metadata(dir.join("graph.nodedata")).unwrap().len()
            + std::fs::metadata(dir.join("graph.nodeoffsets"))
                .unwrap()
                .len();
        if dir.join("graph.callsite-string-index").is_file() {
            expected_mapped += std::fs::metadata(dir.join("graph.callsite-string-index"))
                .unwrap()
                .len();
        }
        if dir.join("graph.callsite-ordinals").is_file() {
            let bytes = std::fs::read(dir.join("graph.callsite-ordinals")).unwrap();
            if crate::node::CallSiteOrdinals::parse(
                &bytes,
                a.metadata.call_site_ordinal_digest.as_ref(),
            )
            .is_some()
            {
                expected_mapped += bytes.len() as u64;
            }
        }
        assert_eq!(a.mapped_bytes(), expected_mapped);
        assert_eq!(b.mapped_bytes(), expected_mapped);
        assert!(expected_mapped < std::fs::metadata(&file).unwrap().len());
        for tag in 0..crate::node::TAG_COUNT as u8 {
            assert_eq!(a.count_by_tag(tag), b.count_by_tag(tag), "tag {tag}");
        }
        for id in a.all_ids().step_by(97) {
            assert_eq!(
                a.node(id).map(|n| n.kind.clone()),
                b.node(id).map(|n| n.kind.clone())
            );
            let x: Vec<_> = a.outgoing(id).map(|e| (e.to, e.label)).collect();
            let y: Vec<_> = b.outgoing(id).map(|e| (e.to, e.label)).collect();
            assert_eq!(x, y, "outgoing of {id}");
            let x: Vec<_> = a.incoming(id).map(|e| (e.from, e.label)).collect();
            let y: Vec<_> = b.incoming(id).map(|e| (e.from, e.label)).collect();
            assert_eq!(x, y, "incoming of {id}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_directory_source_reads_files_and_reports_absent_ones() {
        let root = std::env::temp_dir().join(format!("graphite-source-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("graph.metadata"), b"abc").unwrap();
        std::fs::write(root.join("empty"), b"").unwrap();
        let src = GraphSource::open(&root).unwrap();
        assert!(!src.is_container());
        assert_eq!(src.location(), root);
        assert_eq!(&src.require("graph.metadata").unwrap()[..], b"abc");
        assert_eq!(src.bytes("empty").unwrap().unwrap().len(), 0);
        assert!(src.bytes("missing").unwrap().is_none());
        let (shown, e) = src.require("missing").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
        assert!(shown.ends_with("missing"));
        assert!(src.describe("x").ends_with("/x"));
        assert!(matches!(
            GraphSource::open(&root.join("nowhere")),
            Err(SourceError::Io(..))
        ));
        assert!(matches!(
            GraphSource::open(&root.join("graph.metadata")),
            Err(SourceError::Container(_))
        ));
        std::fs::remove_dir_all(root).unwrap();
    }
}
