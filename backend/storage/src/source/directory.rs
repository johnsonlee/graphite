//! Captured file objects survive removal and replacement of their directory generation.
use super::{map_file, Bytes};
use crate::component_digest::ComponentDigest;
use crate::container::{Manifest, ManifestEntry, MANIFEST_NAME};
use same_file::Handle;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

// Match the existing directory fingerprint reader's bounded streaming batch.
const COPY_BUFFER_BYTES: usize = 1 << 20;

mod query;
#[cfg(windows)]
mod windows;
use query::QueryCapture;

pub struct DirectorySnapshot {
    query: Option<QueryCapture>,
    fact_inventory_error: Option<io::Error>,
    pub(super) path: PathBuf,
    entries: BTreeMap<String, Entry>,
    oversized_fact_seal: bool,
    directories: Vec<String>,
    has_special_entries: bool,
}
struct Entry {
    backing: Backing,
    fingerprinted: bool,
}
pub(crate) enum Backing {
    Mapped(Bytes),
    MappedFile {
        bytes: Bytes,
        path: PathBuf,
        identity: Option<(u64, u64)>,
    },
    File(Arc<File>),
}
impl Backing {
    fn size(&self) -> io::Result<u64> {
        match self {
            Self::Mapped(bytes) | Self::MappedFile { bytes, .. } => Ok(bytes.len() as u64),
            Self::File(file) => Ok(file.metadata()?.len()),
        }
    }
    fn bytes(&self) -> io::Result<Bytes> {
        match self {
            Self::Mapped(b) => Ok(b.clone()),
            Self::MappedFile {
                bytes,
                path,
                identity,
            } => {
                if let Some(file) = matching_file(path, *identity)? {
                    if file.metadata()?.len() != bytes.len() as u64 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "captured component length changed",
                        ));
                    }
                    // Keep the anchor cold: callers own this mapping, so a decoder
                    // can release its raw input while the snapshot still pins the
                    // original inode for later reads after directory replacement.
                    let mapped = map_file(&file)?;
                    if mapped.len() != bytes.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "captured component length changed while mapping",
                        ));
                    }
                    return Ok(mapped);
                }
                Ok(bytes.clone())
            }
            Self::File(f) => map_file(f),
        }
    }
    // A scan is an optional fresh mapping, not a prerequisite for access to the
    // retained generation. Resource exhaustion must not turn valid data into an
    // integrity failure. Length and identity checks remain authoritative.
    fn scan_bytes_with(&self, map: impl FnOnce(&File) -> io::Result<Bytes>) -> io::Result<Bytes> {
        let Self::MappedFile {
            bytes,
            path,
            identity,
        } = self
        else {
            return self.bytes();
        };
        let Some(file) = matching_file(path, *identity)? else {
            return Ok(bytes.clone());
        };
        let check_length = || {
            if file.metadata()?.len() != bytes.len() as u64 {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "captured component length changed during scan mapping",
                ))
            } else {
                Ok(())
            }
        };
        check_length()?;
        let mapped = map(&file);
        check_length()?;
        match mapped {
            Ok(mapped) if mapped.len() == bytes.len() => Ok(mapped),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "captured component mapping length changed",
            )),
            Err(error) if scan_mapping_resource_error(&error) => Ok(bytes.clone()),
            Err(error) => Err(error),
        }
    }

    fn copy_to(&self, mut output: impl Write) -> io::Result<u64> {
        match self {
            Self::Mapped(b) => {
                output.write_all(b)?;
                Ok(b.len() as u64)
            }
            Self::MappedFile {
                bytes,
                path,
                identity,
            } => {
                // The mapping pins the old inode. Reopen only as an optimization:
                // verify the opened handle itself before reading, so replacement
                // cannot substitute another publication or require a retained FD.
                if let Some(file) = matching_file(path, *identity)? {
                    let length = bytes.len() as u64;
                    if file.metadata()?.len() != length {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "captured component length changed",
                        ));
                    }
                    let copied = io::copy(
                        &mut BufReader::with_capacity(
                            COPY_BUFFER_BYTES,
                            Positioned {
                                file: &file,
                                pos: 0,
                            }
                            .take(length),
                        ),
                        &mut output,
                    )?;
                    if copied != length || file.metadata()?.len() != length {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "captured component changed while copying",
                        ));
                    }
                    return Ok(copied);
                }
                output.write_all(bytes)?;
                Ok(bytes.len() as u64)
            }
            Self::File(file) => io::copy(
                &mut BufReader::with_capacity(COPY_BUFFER_BYTES, Positioned { file, pos: 0 }),
                &mut output,
            ),
        }
    }
}
fn scan_mapping_resource_error(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::OutOfMemory | io::ErrorKind::WouldBlock
    ) {
        return true;
    }
    #[cfg(unix)]
    if [
        rustix::io::Errno::NOMEM,
        rustix::io::Errno::AGAIN,
        rustix::io::Errno::MFILE,
        rustix::io::Errno::NFILE,
    ]
    .iter()
    .any(|code| error.raw_os_error() == Some(code.raw_os_error()))
    {
        return true;
    }
    false
}

#[cfg(unix)]
fn file_identity(file: &File) -> io::Result<Option<(u64, u64)>> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok(Some((metadata.dev(), metadata.ino())))
}
#[cfg(not(unix))]
fn file_identity(_file: &File) -> io::Result<Option<(u64, u64)>> {
    Ok(None)
}

#[cfg(unix)]
fn matching_file(path: &Path, identity: Option<(u64, u64)>) -> io::Result<Option<File>> {
    use rustix::fs::{open, Mode, OFlags};
    let Some(identity) = identity else {
        return Ok(None);
    };
    // A replacement FIFO must not block this optimization before identity checking.
    let file = match open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(_) => return Ok(None),
    };
    Ok((file_identity(&file)? == Some(identity)).then_some(file))
}
#[cfg(not(unix))]
fn matching_file(_path: &Path, _identity: Option<(u64, u64)>) -> io::Result<Option<File>> {
    Ok(None)
}

struct Positioned<'a> {
    file: &'a File,
    pos: u64,
}
impl Read for Positioned<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = super::file_read_at(self.file, buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}
impl DirectorySnapshot {
    pub(super) fn capture(path: &Path) -> io::Result<Self> {
        Self::capture_selected(path, false)
    }
    pub(super) fn capture_selected(path: &Path, for_query: bool) -> io::Result<Self> {
        super::carrier::with_selected(path, |selected, anchor| {
            let strict = match anchor {
                Some(root) => Self::capture_tree(selected, root),
                None => Self::capture_tree(selected, &Handle::from_path(selected)?),
            };
            #[cfg(unix)]
            let strict = match strict {
                Err(e) if for_query && Self::query_fallback_allowed(&e) => {
                    Self::capture_for_query(selected, e)
                }
                result => result,
            };
            #[cfg(not(unix))]
            let _ = for_query;
            let mut snapshot = strict?;
            snapshot.path = path.to_owned();
            Ok(snapshot)
        })
    }
    fn capture_tree(path: &Path, root: &Handle) -> io::Result<Self> {
        let mut snapshot = Self {
            query: None,
            fact_inventory_error: None,
            path: path.to_owned(),
            entries: BTreeMap::new(),
            oversized_fact_seal: false,
            directories: Vec::new(),
            has_special_entries: false,
        };
        let mut handles = 0;
        #[cfg(unix)]
        snapshot.walk(root.as_file(), "", &mut handles)?;
        #[cfg(windows)]
        snapshot.walk(path, "", &mut handles, &windows::Capture::new(path)?)?;
        #[cfg(not(any(unix, windows)))]
        snapshot.walk(path, "", &mut handles)?;
        if *root != Handle::from_path(path)? {
            return Err(changed());
        }
        Ok(snapshot)
    }
    #[cfg(unix)]
    fn walk(&mut self, dir: &File, prefix: &str, handles: &mut usize) -> io::Result<()> {
        use rustix::fs::{openat, statat, AtFlags, Dir, FileType, Mode, OFlags};
        let before = dir.metadata()?.modified()?;
        for entry in Dir::read_from(dir)? {
            let entry = entry?;
            let raw = entry.file_name();
            if matches!(raw.to_bytes(), b"." | b"..") {
                continue;
            }
            let s = raw
                .to_str()
                .map_err(|_| query::invalid_name("non-UTF-8 graph entry name"))?;
            let name = format!("{prefix}{s}");
            let kind =
                FileType::from_raw_mode(statat(dir, raw, AtFlags::SYMLINK_NOFOLLOW)?.st_mode);
            self.check_fact_kind(&name, kind == FileType::RegularFile);
            if !matches!(kind, FileType::RegularFile | FileType::Directory) {
                self.has_special_entries = true;
            }
            if !matches!(
                kind,
                FileType::Directory | FileType::RegularFile | FileType::Symlink
            ) {
                continue;
            }
            let common = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
            // A file symlink readable by previous graph loaders remains readable,
            // and stays excluded from the physical manifest like the pack walker.
            let flags = if kind == FileType::Symlink {
                common
            } else {
                common | OFlags::NOFOLLOW
            };
            let fd = match openat(dir, raw, flags, Mode::empty()) {
                Ok(fd) => File::from(fd),
                Err(rustix::io::Errno::NOENT) if kind == FileType::Symlink => continue,
                Err(e) => return Err(e.into()),
            };
            let meta = fd.metadata()?;
            if kind == FileType::Directory && meta.is_dir() {
                self.directory(&name)?;
                self.walk(&fd, &format!("{name}/"), handles)?;
            } else if meta.is_file() {
                self.add(name, fd, kind != FileType::Symlink, handles)?;
            } else if kind != FileType::Symlink {
                return Err(changed());
            }
        }
        if before != dir.metadata()?.modified()? {
            return Err(changed());
        }
        Ok(())
    }
    #[cfg(not(unix))]
    fn walk(
        &mut self,
        dir: &Path,
        prefix: &str,
        handles: &mut usize,
        #[cfg(windows)] capture: &windows::Capture,
    ) -> io::Result<()> {
        let anchor = Handle::from_path(dir)?;
        let before = anchor.as_file().metadata()?.modified()?;
        for ent in std::fs::read_dir(dir)? {
            let ent = ent?;
            let name = format!(
                "{prefix}{}",
                ent.file_name()
                    .into_string()
                    .map_err(|_| query::invalid_name("non-UTF-8 graph entry name"))?
            );
            let kind = ent.file_type()?;
            self.check_fact_kind(&name, kind.is_file());
            if !kind.is_dir() && !kind.is_file() {
                self.has_special_entries = true;
            }
            if kind.is_dir() {
                self.directory(&name)?;
                self.walk(
                    &ent.path(),
                    &format!("{name}/"),
                    handles,
                    #[cfg(windows)]
                    capture,
                )?;
            } else if kind.is_file() || (kind.is_symlink() && ent.path().is_file()) {
                #[cfg(windows)]
                let file = capture.open(&ent.path())?;
                #[cfg(not(windows))]
                let file = File::open(ent.path())?;
                self.add(name, file, !kind.is_symlink(), handles)?;
            }
        }
        if anchor != Handle::from_path(dir)? || before != anchor.as_file().metadata()?.modified()? {
            return Err(changed());
        }
        Ok(())
    }
    fn check_fact_kind(&mut self, name: &str, regular: bool) {
        if !regular && name.starts_with("graph.facts.") && self.fact_inventory_error.is_none() {
            self.fact_inventory_error = Some(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("fact input is not a regular file: {name}"),
            ));
        }
    }
    fn directory(&mut self, name: &str) -> io::Result<()> {
        if !crate::container::valid_name(name) {
            return Err(query::invalid_name("invalid directory entry name"));
        }
        self.directories.push(name.to_owned());
        Ok(())
    }
    fn add(
        &mut self,
        name: String,
        file: File,
        fingerprinted: bool,
        handles: &mut usize,
    ) -> io::Result<()> {
        if !crate::container::valid_name(&name) {
            return Err(query::invalid_name("invalid graph entry name"));
        }
        let backing = if name.starts_with("graph.facts.") {
            // Reads using an offset detect short/truncated payloads instead of faulting a mapping.
            *handles += 1;
            if *handles > graphite_schema::MAX_ELEMENTS + 2 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many fact entries to pin",
                ));
            }
            if name == crate::facts::SEAL_NAME {
                // Pin the small immutable anchor. Rewriting a catalogue, its payload
                // and its seal in place cannot replace what this graph generation trusts.
                let mut anchor = Vec::new();
                (&file).take(66).read_to_end(&mut anchor)?;
                if anchor.len() <= 65 {
                    Backing::Mapped(Bytes::owned(anchor))
                } else {
                    self.oversized_fact_seal = true;
                    Backing::File(Arc::new(file))
                }
            } else {
                Backing::File(Arc::new(file))
            }
        } else {
            Backing::MappedFile {
                bytes: map_file(&file)?,
                path: self.path.join(&name),
                identity: file_identity(&file)?,
            }
        };
        if self
            .entries
            .insert(
                name,
                Entry {
                    backing,
                    fingerprinted,
                },
            )
            .is_some()
        {
            return Err(changed());
        }
        Ok(())
    }
    pub(crate) fn fact_entry(&self, name: &str) -> io::Result<Option<&Backing>> {
        if let Some(query) = &self.query {
            query.check_name(name)?;
        }
        if self.entries.get(name).is_some_and(|e| !e.fingerprinted) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("fact input is not a regular file: {name}"),
            ));
        }
        if name == crate::facts::SEAL_NAME && self.oversized_fact_seal {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "captured catalogue seal exceeds its length limit",
            ));
        }
        Ok(self.entry(name))
    }
    fn entry(&self, name: &str) -> Option<&Backing> {
        self.entries.get(name).map(|e| &e.backing)
    }
    pub(super) fn size(&self, name: &str) -> io::Result<Option<u64>> {
        if let Some(query) = &self.query {
            query.check_name(name)?;
        }
        self.entry(name).map(Backing::size).transpose()
    }
    pub(super) fn bytes(&self, name: &str) -> io::Result<Option<Bytes>> {
        if let Some(query) = &self.query {
            query.check_name(name)?;
        }
        self.entry(name).map(Backing::bytes).transpose()
    }
    pub(super) fn scan_bytes(&self, name: &str) -> io::Result<Option<Bytes>> {
        if let Some(query) = &self.query {
            query.check_name(name)?;
        }
        self.entry(name)
            .map(|entry| entry.scan_bytes_with(map_file))
            .transpose()
    }
    pub(crate) fn names(&self) -> io::Result<impl Iterator<Item = &str>> {
        if let Some(error) = &self.fact_inventory_error {
            return Err(query::retained_error(error));
        }
        Ok(self.entries.keys().map(String::as_str))
    }
    pub fn copy_to(&self, output: &Path) -> io::Result<()> {
        if let Some(query) = &self.query {
            return Err(query.physical_error());
        }
        if self.has_special_entries {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "graph copy refuses symlinks and special files",
            ));
        }
        std::fs::create_dir(output)?;
        for dir in &self.directories {
            std::fs::create_dir_all(output.join(dir))?;
        }
        for (name, entry) in &self.entries {
            let path = output.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            entry.backing.copy_to(File::create_new(path)?)?;
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    pub(super) fn advise_fact_reads(&self) {
        use std::os::fd::AsRawFd;

        const F_RDADVISE: i32 = 44;
        const MIN_FILE_BYTES: u64 = 64 * 1024;
        const MAX_ADVISE_BYTES: u64 = 8 * 1024 * 1024;

        #[repr(C)]
        struct ReadAdvice {
            offset: i64,
            count: i32,
        }

        extern "C" {
            fn fcntl(fd: i32, command: i32, ...) -> i32;
        }

        if self.query.is_some() {
            return;
        }
        let mut remaining = MAX_ADVISE_BYTES;
        for entry in self.entries.values() {
            let Backing::File(file) = &entry.backing else {
                continue;
            };
            if !entry.fingerprinted || remaining == 0 {
                continue;
            }
            let Ok(metadata) = file.metadata() else {
                continue;
            };
            if metadata.len() < MIN_FILE_BYTES {
                continue;
            }
            let count = remaining.min(metadata.len());
            let advice = ReadAdvice {
                offset: 0,
                count: count as i32,
            };
            // SAFETY: this Darwin fcntl command takes a pointer to a read
            // advice structure. The fd and structure are valid for this call.
            if unsafe { fcntl(file.as_raw_fd(), F_RDADVISE, &advice as *const ReadAdvice) } == 0 {
                remaining -= count;
            }
        }
    }

    pub(super) fn fingerprint(&self, parallel: bool) -> io::Result<String> {
        if let Some(query) = &self.query {
            return Err(query.physical_error());
        }
        let selected = self
            .entries
            .iter()
            .filter(|(name, entry)| entry.fingerprinted && name.as_str() != MANIFEST_NAME);
        let manifest = if parallel && rayon::current_num_threads() > 1 {
            let weighted: Vec<_> = selected
                .map(|(name, entry)| (name, entry, entry.backing.size().unwrap_or(0)))
                .collect();
            let total = weighted
                .iter()
                .fold(0u64, |total, (_, _, size)| total.saturating_add(*size));
            let split = if total >= 4 * COPY_BUFFER_BYTES as u64 {
                let mut bytes_left = 0u64;
                weighted
                    .iter()
                    .take(weighted.len().saturating_sub(1))
                    .enumerate()
                    .map(|(index, (_, _, size))| {
                        bytes_left = bytes_left.saturating_add(*size);
                        (index + 1, total.abs_diff(bytes_left.saturating_mul(2)))
                    })
                    .min_by_key(|&(_, imbalance)| imbalance)
                    .map(|(index, _)| index)
            } else {
                None
            };
            if let Some(split) = split {
                let (left, right) = weighted.split_at(split);
                let (left, right) = rayon::join(
                    || digest_components(left.iter().map(|&(name, entry, _)| (name, entry))),
                    || digest_components(right.iter().map(|&(name, entry, _)| (name, entry))),
                );
                // A contiguous split preserves the first error in component order.
                let mut left = left?;
                left.entries.extend(right?.entries);
                left
            } else {
                digest_components(weighted.into_iter().map(|(name, entry, _)| (name, entry)))?
            }
        } else {
            digest_components(selected)?
        };
        Ok(crate::container::hex(&Sha256::digest(
            manifest.render().as_bytes(),
        )))
    }
}

fn digest_components<'a>(
    entries: impl Iterator<Item = (&'a String, &'a Entry)>,
) -> io::Result<Manifest> {
    let mut manifest = Manifest::default();
    for (name, entry) in entries {
        let mut sha = ComponentDigest::new()?;
        let size = entry.backing.copy_to(&mut sha)?;
        manifest.entries.insert(
            name.clone(),
            ManifestEntry {
                size,
                sha256: crate::container::hex(&sha.finish()?),
            },
        );
    }
    Ok(manifest)
}

fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::Interrupted,
        "graph directory changed during capture",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn fingerprints_and_copies_preserve_large_components_and_unknown_facts_across_refills() {
        let root = tempfile::tempdir().unwrap();
        let graph = root.path().join("graph");
        std::fs::create_dir(&graph).unwrap();
        // Multiple full buffers plus a short final refill; distinct byte patterns
        // expose skipped, repeated or mixed fragments without timing assertions.
        let component: Vec<u8> = (0..2 * COPY_BUFFER_BYTES + 37)
            .map(|i| ((i * 17 + i / 251) % 256) as u8)
            .collect();
        let unknown: Vec<u8> = component.iter().rev().map(|b| b ^ 0xa5).collect();
        std::fs::write(graph.join("graph.metadata"), &component).unwrap();
        std::fs::write(graph.join("graph.facts.future-extension"), &unknown).unwrap();
        let expected = crate::container::fingerprint_of(&graph).unwrap();
        let snapshot = DirectorySnapshot::capture(&graph).unwrap();
        let Some(Backing::File(file)) = snapshot.entry("graph.facts.future-extension") else {
            panic!("unknown fact component must retain its captured descriptor");
        };
        use std::io::{Seek, SeekFrom};
        let mut shared = &**file;
        shared.seek(SeekFrom::Start(19)).unwrap();
        assert_eq!(snapshot.fingerprint(false).unwrap(), expected);
        assert_eq!(snapshot.fingerprint(false).unwrap(), expected);
        assert_eq!(shared.stream_position().unwrap(), 19);
        let workers = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        assert_eq!(
            workers.install(|| snapshot.fingerprint(true)).unwrap(),
            expected,
        );
        assert_eq!(shared.stream_position().unwrap(), 19);
        let copied = root.path().join("copied");
        snapshot.copy_to(&copied).unwrap();
        assert_eq!(
            std::fs::read(copied.join("graph.metadata")).unwrap(),
            component
        );
        assert_eq!(
            std::fs::read(copied.join("graph.facts.future-extension")).unwrap(),
            unknown
        );
        assert_eq!(crate::container::fingerprint_of(&copied).unwrap(), expected);
        // Both backing kinds retain the original publication after replacement.
        std::fs::rename(&graph, root.path().join("retired")).unwrap();
        std::fs::create_dir(&graph).unwrap();
        std::fs::write(graph.join("graph.metadata"), b"replacement").unwrap();
        std::fs::write(graph.join("graph.facts.future-extension"), b"replacement").unwrap();
        assert_eq!(snapshot.fingerprint(false).unwrap(), expected);
        assert_eq!(
            workers.install(|| snapshot.fingerprint(true)).unwrap(),
            expected
        );
        assert_eq!(shared.stream_position().unwrap(), 19);
    }

    #[cfg(unix)]
    #[test]
    fn parallel_fingerprint_reports_the_first_component_error() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("graph.a");
        let second = root.path().join("graph.facts.z");
        let first_handle = File::create(&first).unwrap();
        first_handle.set_len(3 * COPY_BUFFER_BYTES as u64).unwrap();
        let second_handle = File::create(&second).unwrap();
        second_handle.set_len(3 * COPY_BUFFER_BYTES as u64).unwrap();
        let mut snapshot = DirectorySnapshot::capture(root.path()).unwrap();

        first_handle.set_len(1).unwrap();
        snapshot.entries.get_mut("graph.facts.z").unwrap().backing =
            Backing::File(Arc::new(second_handle));
        let workers = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let serial = snapshot.fingerprint(false).unwrap_err();
        let parallel = workers.install(|| snapshot.fingerprint(true)).unwrap_err();
        assert_eq!(serial.kind(), io::ErrorKind::InvalidData);
        assert_eq!(parallel.kind(), serial.kind());
        assert_eq!(parallel.to_string(), serial.to_string());
    }

    #[cfg(unix)]
    #[test]
    fn scan_mapping_resource_failure_retains_bytes_but_never_hides_corruption() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("component");
        let original = b"original captured bytes";
        std::fs::write(&path, original).unwrap();
        let file = File::open(&path).unwrap();
        // Owned retained bytes permit deterministic length mutation without ever
        // truncating a live mmap. The production remap branch is otherwise exact.
        let retained = Bytes::owned(original.to_vec());
        let backing = Backing::MappedFile {
            bytes: retained.clone(),
            path: path.clone(),
            identity: file_identity(&file).unwrap(),
        };
        let fallback = backing
            .scan_bytes_with(|_| Err(io::Error::from(io::ErrorKind::OutOfMemory)))
            .unwrap();
        assert_eq!(&*fallback, original);
        let (Bytes::Owned(actual), Bytes::Owned(expected)) = (&fallback, &retained) else {
            panic!("resource fallback must retain the original allocation");
        };
        assert!(Arc::ptr_eq(actual, expected));
        assert_eq!(
            backing
                .scan_bytes_with(|_| { Err(io::Error::from(io::ErrorKind::InvalidData)) })
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            backing
                .scan_bytes_with(|_| Ok(Bytes::owned(vec![0])))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );

        let invoked = std::cell::Cell::new(false);
        std::fs::write(&path, b"x").unwrap();
        assert_eq!(
            backing
                .scan_bytes_with(|_| {
                    invoked.set(true);
                    Err(io::Error::from(io::ErrorKind::OutOfMemory))
                })
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert!(
            !invoked.get(),
            "observed short component fails before remapping"
        );
        std::fs::write(&path, original).unwrap();
        assert_eq!(
            backing
                .scan_bytes_with(|_| {
                    std::fs::write(&path, b"short").unwrap();
                    Err(io::Error::from(io::ErrorKind::OutOfMemory))
                })
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData,
            "length change during failed remap must not fall back"
        );
    }

    #[cfg(unix)]
    #[test]
    fn mapped_copy_streams_only_a_matching_opened_file_without_reading_query_bytes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("component");
        std::fs::write(&path, b"original pinned file").unwrap();
        // Deliberately different query bytes make the chosen read path observable
        // without using timing, page-cache state or RSS as a test assertion.
        let file = File::open(&path).unwrap();
        let backing = Backing::MappedFile {
            bytes: Bytes::owned(b"different query data".to_vec()),
            path: path.clone(),
            identity: file_identity(&file).unwrap(),
        };
        let mut copied = Vec::new();
        assert_eq!(backing.copy_to(&mut copied).unwrap(), 20);
        assert_eq!(copied, b"original pinned file");
        assert_eq!(&*backing.bytes().unwrap(), b"original pinned file");
        std::fs::rename(&path, root.path().join("old-component")).unwrap();
        std::fs::write(&path, b"replacement generation").unwrap();
        copied.clear();
        backing.copy_to(&mut copied).unwrap();
        assert_eq!(
            copied, b"different query data",
            "a different inode must use captured bytes"
        );
        std::fs::remove_file(&path).unwrap();
        copied.clear();
        backing.copy_to(&mut copied).unwrap();
        assert_eq!(
            copied, b"different query data",
            "a missing path must use captured bytes"
        );
    }

    #[test]
    fn captured_fingerprint_and_copy_keep_the_original_directory_generation() {
        let root = tempfile::tempdir().unwrap();
        let graph = root.path().join("graph");
        std::fs::create_dir(&graph).unwrap();
        std::fs::write(graph.join("graph.nodeoffsets"), b"original offsets").unwrap();
        std::fs::write(graph.join("graph.metadata"), b"original metadata").unwrap();
        let expected = crate::container::fingerprint_of(&graph).unwrap();
        let snapshot = DirectorySnapshot::capture(&graph).unwrap();
        std::fs::rename(&graph, root.path().join("retired")).unwrap();
        std::fs::create_dir(&graph).unwrap();
        std::fs::write(graph.join("graph.nodeoffsets"), b"new offsets").unwrap();
        std::fs::write(graph.join("graph.metadata"), b"new metadata").unwrap();
        std::fs::remove_dir_all(root.path().join("retired")).unwrap();
        assert_eq!(snapshot.fingerprint(false).unwrap(), expected);
        assert_ne!(crate::container::fingerprint_of(&graph).unwrap(), expected);
        assert_eq!(
            &*snapshot.bytes("graph.nodeoffsets").unwrap().unwrap(),
            b"original offsets"
        );
        let copied = root.path().join("copied");
        snapshot.copy_to(&copied).unwrap();
        assert_eq!(crate::container::fingerprint_of(&copied).unwrap(), expected);
        // Repeated reads use positioned I/O, not an advancing shared file cursor.
        assert_eq!(snapshot.fingerprint(false).unwrap(), expected);
    }

    #[cfg(windows)]
    #[test]
    fn snapshot_opened_through_sibling_hard_links_survives_target_rename_on_windows() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        let view = root.path().join("view");
        let staged = root.path().join("staged");
        let retired = root.path().join("retired");
        let copied = root.path().join("copied");
        for dir in [&target, &view, &staged] {
            std::fs::create_dir(dir).unwrap();
        }
        let components = [
            (
                "graph.metadata",
                b"metadata A".as_slice(),
                b"metadata B".as_slice(),
            ),
            (
                "graph.facts.future-extension",
                b"future A".as_slice(),
                b"future B".as_slice(),
            ),
        ];
        for (name, a, b) in components {
            std::fs::write(target.join(name), a).unwrap();
            std::fs::hard_link(target.join(name), view.join(name)).unwrap();
            std::fs::write(staged.join(name), b).unwrap();
        }
        let original = crate::container::fingerprint_of(&target).unwrap();
        let replacement = crate::container::fingerprint_of(&staged).unwrap();
        assert_ne!(original, replacement);
        let snapshot = DirectorySnapshot::capture(&view).unwrap();
        assert!(matches!(
            snapshot.entry("graph.metadata"),
            Some(Backing::MappedFile { .. })
        ));
        assert!(matches!(
            snapshot.entry("graph.facts.future-extension"),
            Some(Backing::File(_))
        ));
        std::fs::rename(&target, &retired).unwrap();
        std::fs::rename(&staged, &target).unwrap();
        assert_eq!(
            crate::container::fingerprint_of(&target).unwrap(),
            replacement
        );
        assert_eq!(snapshot.fingerprint(false).unwrap(), original);
        snapshot.copy_to(&copied).unwrap();
        for (name, a, b) in components {
            assert_eq!(&*snapshot.bytes(name).unwrap().unwrap(), a);
            assert_eq!(std::fs::read(copied.join(name)).unwrap(), a);
            assert_eq!(std::fs::read(target.join(name)).unwrap(), b);
        }
        assert_eq!(crate::container::fingerprint_of(&copied).unwrap(), original);
        drop(snapshot);
        std::fs::remove_dir_all(view).unwrap();
        std::fs::remove_dir_all(retired).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn retained_mapped_and_file_components_survive_directory_rename_on_windows() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("graph");
        let retired = root.path().join("retired");
        let copied = root.path().join("copied");
        let legacy = "graph.metadata";
        let future = "graph.facts.future-extension";
        let write = |legacy_bytes: &[u8], fact_bytes: &[u8]| {
            std::fs::create_dir(&target).unwrap();
            std::fs::write(target.join(legacy), legacy_bytes).unwrap();
            std::fs::write(target.join(future), fact_bytes).unwrap();
        };
        write(b"metadata A", b"future A");
        let expected = crate::container::fingerprint_of(&target).unwrap();
        let snapshot = DirectorySnapshot::capture(&target).unwrap();
        assert!(matches!(
            snapshot.entry(legacy),
            Some(Backing::MappedFile { .. })
        ));
        assert!(matches!(snapshot.entry(future), Some(Backing::File(_))));
        std::fs::rename(&target, &retired).unwrap();
        write(b"metadata B", b"future B");
        assert_ne!(crate::container::fingerprint_of(&target).unwrap(), expected);
        assert_eq!(snapshot.fingerprint(false).unwrap(), expected);
        snapshot.copy_to(&copied).unwrap();
        for (name, bytes) in [(legacy, &b"metadata A"[..]), (future, &b"future A"[..])] {
            assert_eq!(&*snapshot.bytes(name).unwrap().unwrap(), bytes);
            assert_eq!(std::fs::read(copied.join(name)).unwrap(), bytes);
        }
        assert_eq!(crate::container::fingerprint_of(&copied).unwrap(), expected);
        drop(snapshot);
        std::fs::remove_dir_all(retired).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn repeated_fingerprints_observe_in_place_bytes_and_reject_truncation() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("graph.metadata");
        std::fs::write(&path, b"original").unwrap();
        let snapshot = DirectorySnapshot::capture(root.path()).unwrap();
        let original = snapshot.fingerprint(false).unwrap();
        std::fs::write(&path, b"modified").unwrap();
        let modified = snapshot.fingerprint(false).unwrap();
        assert_ne!(
            modified, original,
            "fingerprints cannot cache stale contents"
        );
        assert_eq!(
            modified,
            crate::container::fingerprint_of(root.path()).unwrap()
        );
        std::fs::write(&path, b"short").unwrap();
        assert_eq!(
            snapshot.fingerprint(false).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            snapshot.bytes("graph.metadata").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[cfg(unix)]
    #[test]
    fn replacing_the_path_after_identity_check_cannot_replace_the_opened_input() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("component");
        std::fs::write(&path, b"original").unwrap();
        let captured = File::open(&path).unwrap();
        let opened = matching_file(&path, file_identity(&captured).unwrap())
            .unwrap()
            .unwrap();
        std::fs::rename(&path, root.path().join("retired")).unwrap();
        std::fs::write(&path, b"replaced").unwrap();
        let mut actual = Vec::new();
        io::copy(
            &mut Positioned {
                file: &opened,
                pos: 0,
            },
            &mut actual,
        )
        .unwrap();
        assert_eq!(actual, b"original");
    }

    #[cfg(unix)]
    #[test]
    fn replacement_fifo_cannot_block_fingerprint_open() {
        const CHILD: &str = "GRAPHITE_FIFO_FINGERPRINT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "source::directory::tests::replacement_fifo_cannot_block_fingerprint_open",
                ])
                .env(CHILD, "1")
                .spawn()
                .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    assert!(status.success());
                    return;
                }
                if std::time::Instant::now() >= deadline {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("replacement FIFO blocked the fingerprint reader");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("graph.metadata");
        std::fs::write(&path, b"original").unwrap();
        let snapshot = DirectorySnapshot::capture(root.path()).unwrap();
        let expected = snapshot.fingerprint(false).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success());
        assert_eq!(snapshot.fingerprint(false).unwrap(), expected);
        assert_eq!(
            &*snapshot.bytes("graph.metadata").unwrap().unwrap(),
            b"original"
        );
    }

    #[cfg(unix)]
    #[test]
    fn decoder_mapping_is_released_independently_of_the_snapshot_anchor() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("graph.metadata");
        std::fs::write(&path, b"original metadata").unwrap();
        let snapshot = DirectorySnapshot::capture(root.path()).unwrap();
        let Some(Backing::MappedFile {
            bytes: Bytes::Mapped { map: anchor, .. },
            ..
        }) = snapshot.entry("graph.metadata")
        else {
            panic!("expected the captured inode anchor");
        };
        let decoded = snapshot.bytes("graph.metadata").unwrap().unwrap();
        assert_eq!(&*decoded, b"original metadata");
        let Bytes::Mapped { map, .. } = &decoded else {
            panic!("expected caller-owned mapping");
        };
        assert!(!Arc::ptr_eq(anchor, map));
        let decoder_lifetime = Arc::downgrade(map);
        drop(decoded);
        assert!(
            decoder_lifetime.upgrade().is_none(),
            "snapshot must not retain decoder input"
        );
        assert_eq!(Arc::strong_count(anchor), 1);

        let live_reader = snapshot.bytes("graph.metadata").unwrap().unwrap();
        std::fs::rename(&path, root.path().join("retired")).unwrap();
        std::fs::write(&path, b"replacement bytes").unwrap();
        std::fs::remove_file(root.path().join("retired")).unwrap();
        assert_eq!(&*live_reader, b"original metadata");
        let fallback = snapshot.bytes("graph.metadata").unwrap().unwrap();
        let Bytes::Mapped {
            map: fallback_map, ..
        } = &fallback
        else {
            panic!("expected captured fallback");
        };
        assert!(Arc::ptr_eq(anchor, fallback_map));
        assert_eq!(&*fallback, b"original metadata");
    }
}
