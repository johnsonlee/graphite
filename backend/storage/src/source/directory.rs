//! Captured file objects survive removal and replacement of their directory generation.
use super::{map_file, Bytes};
use crate::container::{Manifest, ManifestEntry, MANIFEST_NAME};
use same_file::Handle;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct DirectorySnapshot {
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
    File(Arc<File>),
}
impl Backing {
    fn bytes(&self) -> io::Result<Bytes> {
        match self {
            Self::Mapped(b) => Ok(b.clone()),
            Self::File(f) => map_file(f),
        }
    }
    fn copy_to(&self, mut output: impl Write) -> io::Result<u64> {
        match self {
            Self::Mapped(b) => {
                output.write_all(b)?;
                Ok(b.len() as u64)
            }
            Self::File(file) => io::copy(&mut Positioned { file, pos: 0 }, &mut output),
        }
    }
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
        let root = Handle::from_path(path)?;
        let mut snapshot = Self {
            path: path.to_owned(),
            entries: BTreeMap::new(),
            oversized_fact_seal: false,
            directories: Vec::new(),
            has_special_entries: false,
        };
        let mut handles = 0;
        #[cfg(unix)]
        snapshot.walk(root.as_file(), "", &mut handles)?;
        #[cfg(not(unix))]
        snapshot.walk(path, "", &mut handles)?;
        if root != Handle::from_path(path)? {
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
            let s = raw.to_str().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 graph entry name")
            })?;
            let name = format!("{prefix}{s}");
            let kind =
                FileType::from_raw_mode(statat(dir, raw, AtFlags::SYMLINK_NOFOLLOW)?.st_mode);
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
    fn walk(&mut self, dir: &Path, prefix: &str, handles: &mut usize) -> io::Result<()> {
        let anchor = Handle::from_path(dir)?;
        let before = anchor.as_file().metadata()?.modified()?;
        for ent in std::fs::read_dir(dir)? {
            let ent = ent?;
            let name = format!(
                "{prefix}{}",
                ent.file_name().into_string().map_err(|_| io::Error::new(
                    io::ErrorKind::InvalidData,
                    "non-UTF-8 graph entry name"
                ))?
            );
            let kind = ent.file_type()?;
            if !kind.is_dir() && !kind.is_file() {
                self.has_special_entries = true;
            }
            if kind.is_dir() {
                self.directory(&name)?;
                self.walk(&ent.path(), &format!("{name}/"), handles)?;
            } else if kind.is_file() || (kind.is_symlink() && ent.path().is_file()) {
                self.add(name, File::open(ent.path())?, !kind.is_symlink(), handles)?;
            }
        }
        if anchor != Handle::from_path(dir)? || before != anchor.as_file().metadata()?.modified()? {
            return Err(changed());
        }
        Ok(())
    }
    fn directory(&mut self, name: &str) -> io::Result<()> {
        if !crate::container::valid_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid directory entry name",
            ));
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
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid graph entry name",
            ));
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
            Backing::Mapped(map_file(&file)?)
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
    pub(super) fn bytes(&self, name: &str) -> io::Result<Option<Bytes>> {
        self.entry(name).map(Backing::bytes).transpose()
    }
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }
    pub fn copy_to(&self, output: &Path) -> io::Result<()> {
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
    pub(super) fn fingerprint(&self) -> io::Result<String> {
        let mut manifest = Manifest::default();
        for (name, entry) in &self.entries {
            if !entry.fingerprinted || name == MANIFEST_NAME {
                continue;
            }
            let mut sha = HashWriter(Sha256::new());
            let size = entry.backing.copy_to(&mut sha)?;
            manifest.entries.insert(
                name.clone(),
                ManifestEntry {
                    size,
                    sha256: crate::container::hex(&sha.0.finalize()),
                },
            );
        }
        Ok(crate::container::hex(&Sha256::digest(
            manifest.render().as_bytes(),
        )))
    }
}
struct HashWriter(Sha256);
impl Write for HashWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::Interrupted,
        "graph directory changed during capture",
    )
}
