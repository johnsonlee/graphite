//! Single-file persisted graph: a STORED (uncompressed) zip archive.
//!
//! `graphite build -o app.graphite` packs the directory the frontend wrote into one
//! file, so a graph is one thing to copy, hash and replace. The container is a plain
//! zip so `unzip -l`, `jar tf` and `python3 -m zipfile` all read it; what this module
//! adds on top is what the reader relies on:
//!
//! - every entry is STORED, so an entry is a byte range of the file and the graph is
//!   served from one memory map, sliced per entry, exactly as it is from a directory;
//! - every entry's data starts on a 4 KiB boundary (an `0xD935` padding extra field,
//!   the one `zipalign -p` writes), so a slice is page-aligned like a mapped file;
//! - `META-INF/graphite.manifest` lists every other entry with its size and SHA-256,
//!   and the manifest's own SHA-256 is the graph's fingerprint; `verify` checks each
//!   entry's CRC-32 against the central directory and its SHA-256 against the manifest;
//! - the central directory and the end record are written last, so a file cut short
//!   by a crash or a copy in progress does not open at all: completeness is not a
//!   separate check;
//! - entries are sorted by name and timestamps are fixed, so packing the same
//!   directory twice gives the same bytes, and the fingerprint identifies content;
//! - `pack` also writes `<file>.sha256` next to the file, in `sha256sum -c` format,
//!   so a copy or download is checked with standard tools; the fingerprint says what
//!   the graph is, the file digest says whether these are the bytes that were built.
//!
//! Only the subset this module writes is read: one disk, no encryption, no
//! compression. Zip64 sizes and offsets are supported, since a node data entry of a
//! large graph exceeds 4 GiB.

use crate::manifest::{extension_namespace, is_extension_file, GraphManifest, FILE_NAME};
use memmap2::Mmap;
use sha2::{Digest, Sha256};
use std::collections::{hash_map::RandomState, BTreeMap};
use std::fs::File;
use std::hash::BuildHasher;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const EXTENSION: &str = "graphite";
/// The entries every persisted graph has: what `Graph::load` opens unconditionally.
/// The backward adjacency is not among them, since the frontend does not always write
/// it and the reader derives it from `forward`. `pack` refuses a set of files lacking
/// any of these and `verify` reports them, so a container is a graph or an error.
pub use crate::schema_generated::REQUIRED_ENTRIES;

/// Every file name a graph writer or reader may leave in a graph directory beside
/// [`REQUIRED_ENTRIES`]: optional sidecars, files derived after the save (`backward.*`,
/// `graph.nodeindex`), the frontends' fold reports and the manifest itself. Tools that
/// must tell a graph directory from anything else ask [`is_known_graph_file`]; a new
/// persisted file is added here once, and a sealed directory also names its files in
/// `graph.manifest`.
pub const OPTIONAL_ENTRIES: [&str; 21] = [
    "graph.manifest",
    "graph.nodeindex",
    "graph.comparisons",
    "graph.parallel",
    "graph.classoverview",
    "graph.resources",
    "graph.branchdefs",
    "graph.labelprefix",
    "graph.strings.identity",
    "graph.types",
    "graph.declared-keys",
    "graph.declared-presence",
    "graph.completeness",
    "graph.callsite-ordinals",
    "graph.callsite-string-index",
    "graph.callsite-string-content.identity",
    "graph.folds.json",
    "graph.folds.plan.json",
    "backward.graph",
    "backward.offsets",
    "backward.properties",
];

pub fn is_known_graph_file(name: &str) -> bool {
    // An extension belongs to a graph only through a validated graph.manifest.
    // Its name alone must never authorize deleting it during a rebuild.
    REQUIRED_ENTRIES.contains(&name) || OPTIONAL_ENTRIES.contains(&name)
}

/// The required entries absent from `names`, in [`REQUIRED_ENTRIES`] order.
pub fn missing_required<'a>(names: impl Iterator<Item = &'a str>) -> Vec<&'static str> {
    let present: std::collections::HashSet<&str> = names.collect();
    REQUIRED_ENTRIES
        .iter()
        .copied()
        .filter(|name| !present.contains(name))
        .collect()
}
/// Extension of the whole-file digest written next to a packed container.
pub const DIGEST_EXTENSION: &str = "sha256";
pub const MANIFEST_NAME: &str = "META-INF/graphite.manifest";
pub const MANIFEST_HEADER: &str = "graphite-graph 1";
pub const ARCHIVE_COMMENT: &str = "graphite-graph/1";
/// Entry data alignment: a page, so a sliced entry behaves like a mapped file.
pub const ALIGNMENT: u64 = 4096;

const SIG_LOCAL: u32 = 0x0403_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_EOCD64: u32 = 0x0606_4b50;
const SIG_EOCD64_LOCATOR: u32 = 0x0706_4b50;
const EXTRA_ZIP64: u16 = 0x0001;
/// The padding extra field id `zipalign` uses; readers skip unknown ids.
const EXTRA_PADDING: u16 = 0xd935;
const VERSION_STORED: u16 = 20;
const VERSION_ZIP64: u16 = 45;
/// Version made by: zip64 spec, Unix host (external attributes carry a mode).
const VERSION_MADE_BY: u16 = 0x0300 | VERSION_ZIP64;
const FLAG_UTF8: u16 = 1 << 11;
const FLAG_ENCRYPTED: u16 = 1;
/// 1980-01-01 00:00:00, the earliest DOS time: fixed so packing is reproducible.
const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = (1 << 5) | 1;
const EOCD_LEN: usize = 22;
const MAX_COMMENT: usize = 0xffff;

#[derive(Debug, thiserror::Error)]
pub enum ContainerError {
    #[error("io error on {0}: {1}")]
    Io(String, std::io::Error),
    #[error("{0}: not a graphite container: {1}")]
    Format(String, String),
    #[error("{0}: entry {1}: {2}")]
    Entry(String, String, String),
    #[error("{0}: {1}")]
    Corrupt(String, String),
}

/// A read-only byte range: a slice of one shared memory map, or owned bytes.
#[derive(Clone)]
pub enum Bytes {
    Mapped {
        map: Arc<Mmap>,
        start: usize,
        end: usize,
    },
    Owned(Arc<Vec<u8>>),
}

impl Bytes {
    /// Checked subrange of a source's map. A packed entry may already begin
    /// at a nonzero offset. Slicing it must never reach the next ZIP member.
    pub(crate) fn range(&self, range: std::ops::Range<usize>) -> Self {
        assert!(range.start <= range.end && range.end <= self.len());
        match self {
            Bytes::Mapped { map, start, .. } => Self::Mapped {
                map: map.clone(),
                start: start + range.start,
                end: start + range.end,
            },
            Bytes::Owned(bytes) => Self::owned(bytes[range].to_vec()),
        }
    }

    pub fn whole(map: Mmap) -> Bytes {
        let end = map.len();
        Bytes::Mapped {
            map: Arc::new(map),
            start: 0,
            end,
        }
    }
    pub fn owned(v: Vec<u8>) -> Bytes {
        Bytes::Owned(Arc::new(v))
    }
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            Bytes::Mapped { map, start, end } => &map[*start..*end],
            Bytes::Owned(v) => v,
        }
    }
}

impl std::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Bytes::Mapped { start, end, .. } => write!(f, "Bytes::Mapped({start}..{end})"),
            Bytes::Owned(v) => write!(f, "Bytes::Owned({} bytes)", v.len()),
        }
    }
}

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Offset of the entry's data in the file.
    pub offset: u64,
    pub size: u64,
    pub crc32: u32,
}

/// An open container: one memory map and the central directory.
pub struct Container {
    path: PathBuf,
    map: Arc<Mmap>,
    entries: BTreeMap<String, Entry>,
    // A future graph can have a perfectly valid byte inventory. Keep its
    // incompatibility alongside that inventory, never as a missing seal.
    graph_manifest: Option<(GraphManifest, Option<String>)>,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The zip64 extra field values an entry needs, in the order the spec lists them,
/// each present only when the fixed-width field is saturated.
fn zip64_extra(extra: &[u8], want: [bool; 3]) -> Result<[Option<u64>; 3], String> {
    let mut pos = 0;
    while pos + 4 <= extra.len() {
        let id = u16_at(extra, pos);
        let len = u16_at(extra, pos + 2) as usize;
        let data = extra
            .get(pos + 4..pos + 4 + len)
            .ok_or("truncated extra field")?;
        if id == EXTRA_ZIP64 {
            let mut out = [None; 3];
            let mut at = 0;
            for (slot, wanted) in out.iter_mut().zip(want) {
                if wanted {
                    if at + 8 > data.len() {
                        return Err("truncated zip64 extra field".into());
                    }
                    *slot = Some(u64_at(data, at));
                    at += 8;
                }
            }
            return Ok(out);
        }
        pos += 4 + len;
    }
    if want.iter().any(|w| *w) {
        return Err("saturated size without a zip64 extra field".into());
    }
    Ok([None; 3])
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= u16::MAX as usize
        && !name.starts_with('/')
        && !name.contains(['\\', '\0', '\n', '\r', ':'])
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The ZIP inventory cannot grant ownership of a section. The graph writer
/// must explicitly declare and seal it, even when packing an explicit file list.
fn check_extension(name: &str, sealed: Option<&GraphManifest>) -> Result<(), String> {
    for reserved in [FILE_NAME, "graph.nodedata"] {
        if name != reserved
            && name
                .split('/')
                .next()
                .is_some_and(|part| part.eq_ignore_ascii_case(reserved))
        {
            return Err(format!("invalid {reserved} alias {name:?}"));
        }
    }
    if name.split('/').any(extension_namespace) {
        if !is_extension_file(name) {
            return Err(format!("invalid extension file {name:?}"));
        }
        if !sealed.is_some_and(|m| m.entries.contains_key(name)) {
            return Err(format!("{name} is not listed in {FILE_NAME}"));
        }
    }
    Ok(())
}

impl Container {
    pub fn open(path: &Path) -> Result<Container, ContainerError> {
        let shown = path.display().to_string();
        let file = File::open(path).map_err(|e| ContainerError::Io(shown.clone(), e))?;
        // SAFETY: read-only mapping of a file we do not modify.
        let map = unsafe { Mmap::map(&file) }.map_err(|e| ContainerError::Io(shown.clone(), e))?;
        let entries = Self::read_central_directory(&map)
            .map_err(|why| ContainerError::Format(shown.clone(), why))?;
        let mut container = Container {
            path: path.to_path_buf(),
            map: Arc::new(map),
            entries,
            graph_manifest: None,
        };
        let corrupt = |why| ContainerError::Corrupt(shown.clone(), why);
        if let Some(bytes) = container.bytes(FILE_NAME) {
            let (sealed, unsupported) =
                GraphManifest::parse_for_container(&bytes).map_err(corrupt)?;
            for (name, listed) in &sealed.entries {
                match container.entry(name) {
                    Some(actual) if actual.size == listed.size => {}
                    Some(_) => {
                        return Err(corrupt(format!("{name}: size differs from {FILE_NAME}")))
                    }
                    None => {
                        return Err(corrupt(format!(
                            "{name}: listed in {FILE_NAME} but missing"
                        )))
                    }
                }
            }
            container.graph_manifest = Some((sealed, unsupported));
        }
        for name in container.entries.keys() {
            check_extension(name, container.inventory()).map_err(corrupt)?;
        }
        Ok(container)
    }

    /// Only container operations may inspect sealed lengths and hashes without
    /// first negotiating graph capabilities.
    fn inventory(&self) -> Option<&GraphManifest> {
        self.graph_manifest.as_ref().map(|(manifest, _)| manifest)
    }

    /// The writer's graph manifest for decoding or rebuilding. Only a legacy
    /// archive with no graph.manifest returns Ok(None).
    pub fn try_graph_manifest(&self) -> Result<Option<&GraphManifest>, String> {
        match &self.graph_manifest {
            Some((_, Some(reason))) => Err(reason.clone()),
            Some((manifest, None)) => Ok(Some(manifest)),
            None => Ok(None),
        }
    }

    /// Rebuilders check the node file's own version, independently of the
    /// graph manifest version and the versions of any other sections.
    pub fn has_supported_node_header(&self) -> bool {
        use crate::io::{check_header, read_i32_at, MAGIC_NODEDATA};
        self.bytes("graph.nodedata").is_some_and(|bytes| {
            bytes.len() >= 8
                && (crate::fields::marked(&bytes)
                    == self.inventory().is_some_and(GraphManifest::has_fields))
                && check_header(read_i32_at(&bytes, 0), MAGIC_NODEDATA).is_some_and(|v| {
                    (1..=crate::node::NEWEST_NODE_FORMAT).contains(&(v & !crate::fields::MARKER))
                })
        })
    }

    fn read_central_directory(b: &[u8]) -> Result<BTreeMap<String, Entry>, String> {
        if b.len() < EOCD_LEN {
            return Err("file shorter than an end-of-central-directory record".into());
        }
        // The end record is the last thing in the file, followed only by its comment.
        let floor = b.len().saturating_sub(EOCD_LEN + MAX_COMMENT);
        let eocd = (floor..=b.len() - EOCD_LEN)
            .rev()
            .find(|&at| u32_at(b, at) == SIG_EOCD)
            .ok_or("no end-of-central-directory record (truncated or not a zip)")?;
        if u16_at(b, eocd + 4) != 0 || u16_at(b, eocd + 6) != 0 {
            return Err("multi-disk archive".into());
        }
        let mut count = u16_at(b, eocd + 10) as u64;
        let mut cd_size = u32_at(b, eocd + 12) as u64;
        let mut cd_offset = u32_at(b, eocd + 16) as u64;
        let mut directory_limit = eocd;
        if count == 0xffff || cd_size == 0xffff_ffff || cd_offset == 0xffff_ffff {
            let locator = eocd
                .checked_sub(20)
                .filter(|&at| u32_at(b, at) == SIG_EOCD64_LOCATOR)
                .ok_or("zip64 archive without an end-of-central-directory locator")?;
            let at = usize::try_from(u64_at(b, locator + 8)).map_err(|_| "bad zip64 offset")?;
            if at.checked_add(56).is_none_or(|end| end > locator) || u32_at(b, at) != SIG_EOCD64 {
                return Err("bad zip64 end-of-central-directory record".into());
            }
            directory_limit = at;
            count = u64_at(b, at + 32);
            cd_size = u64_at(b, at + 40);
            cd_offset = u64_at(b, at + 48);
        }
        let cd_end = cd_offset
            .checked_add(cd_size)
            .filter(|&end| end <= directory_limit as u64)
            .ok_or("central directory outside the file")?;
        let mut entries = BTreeMap::new();
        let mut ranges = Vec::new();
        let mut pos = cd_offset as usize;
        for _ in 0..count {
            if pos + 46 > cd_end as usize || u32_at(b, pos) != SIG_CENTRAL {
                return Err("bad central directory header".into());
            }
            let flags = u16_at(b, pos + 8);
            let method = u16_at(b, pos + 10);
            let crc32 = u32_at(b, pos + 16);
            let comp = u32_at(b, pos + 20) as u64;
            let uncomp = u32_at(b, pos + 24) as u64;
            let name_len = u16_at(b, pos + 28) as usize;
            let extra_len = u16_at(b, pos + 30) as usize;
            let comment_len = u16_at(b, pos + 32) as usize;
            let local = u32_at(b, pos + 42) as u64;
            let name_at = pos + 46;
            let extra_at = name_at + name_len;
            let next = extra_at + extra_len + comment_len;
            if next > cd_end as usize {
                return Err("central directory header outside the directory".into());
            }
            let name = std::str::from_utf8(&b[name_at..extra_at])
                .map_err(|_| "entry name is not UTF-8")?
                .to_string();
            if !valid_name(&name) {
                return Err(format!("unsafe entry name {name:?}"));
            }
            if flags & FLAG_ENCRYPTED != 0 {
                return Err(format!("entry {name} is encrypted"));
            }
            if method != 0 {
                return Err(format!("entry {name} is compressed (method {method}); only STORED entries can be mapped"));
            }
            let want = [
                uncomp == 0xffff_ffff,
                comp == 0xffff_ffff,
                local == 0xffff_ffff,
            ];
            let z = zip64_extra(&b[extra_at..extra_at + extra_len], want)
                .map_err(|why| format!("entry {name}: {why}"))?;
            let uncomp = z[0].unwrap_or(uncomp);
            let comp = z[1].unwrap_or(comp);
            let local = usize::try_from(z[2].unwrap_or(local))
                .map_err(|_| format!("entry {name}: bad local header offset"))?;
            if comp != uncomp {
                return Err(format!("entry {name}: stored sizes differ"));
            }
            if local
                .checked_add(30)
                .is_none_or(|end| end > cd_offset as usize)
                || u32_at(b, local) != SIG_LOCAL
            {
                return Err(format!("entry {name}: bad local header"));
            }
            let local_name = local + 30;
            let extra = local_name + u16_at(b, local + 26) as usize;
            if b.get(local_name..extra) != Some(name.as_bytes())
                || u16_at(b, local + 6) & FLAG_ENCRYPTED != 0
                || u16_at(b, local + 8) != method
            {
                return Err(format!("entry {name}: conflicting local header"));
            }
            let data = extra + u16_at(b, local + 28) as usize;
            let end = (data as u64)
                .checked_add(uncomp)
                .filter(|&end| end <= cd_offset)
                .ok_or_else(|| format!("entry {name}: data outside the archive payload"))?;
            ranges.push((local as u64, end));
            if entries
                .insert(
                    name.clone(),
                    Entry {
                        name: name.clone(),
                        offset: data as u64,
                        size: uncomp,
                        crc32,
                    },
                )
                .is_some()
            {
                return Err(format!("duplicate entry {name}"));
            }
            pos = next;
        }
        if pos != cd_end as usize {
            return Err("central directory entry count mismatch".into());
        }
        ranges.sort_unstable();
        if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return Err("overlapping archive entries".into());
        }
        Ok(entries)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }

    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.get(name)
    }

    /// The entry's bytes as a slice of the shared map, or `None` when absent.
    pub fn bytes(&self, name: &str) -> Option<Bytes> {
        self.entries.get(name).map(|e| Bytes::Mapped {
            map: self.map.clone(),
            start: e.offset as usize,
            end: (e.offset + e.size) as usize,
        })
    }

    /// The parsed manifest, or `None` when the archive carries none.
    pub fn manifest(&self) -> Result<Option<Manifest>, ContainerError> {
        let Some(bytes) = self.bytes(MANIFEST_NAME) else {
            return Ok(None);
        };
        Manifest::parse(&bytes)
            .map(Some)
            .map_err(|why| ContainerError::Entry(self.shown(), MANIFEST_NAME.into(), why))
    }

    /// SHA-256 of the manifest, hex: the graph's content fingerprint.
    pub fn fingerprint(&self) -> Option<String> {
        self.bytes(MANIFEST_NAME)
            .map(|b| hex(&Sha256::digest(&b[..])))
    }

    fn shown(&self) -> String {
        self.path.display().to_string()
    }

    /// Check every entry against the central directory (CRC-32) and, when the
    /// archive carries a manifest, against it (presence, size, SHA-256).
    pub fn verify(&self) -> Result<Verification, ContainerError> {
        let manifest = self.manifest()?;
        let mut checks = Vec::with_capacity(self.entries.len());
        let mut failures = Vec::new();
        for entry in self.entries.values() {
            let data = self.bytes(&entry.name).unwrap();
            let crc_ok = crc32fast::hash(&data) == entry.crc32;
            if !crc_ok {
                failures.push(format!("{}: CRC-32 mismatch", entry.name));
            }
            let sealed = self.inventory().and_then(|m| m.entries.get(&entry.name));
            // One hash serves both the outer ZIP inventory and the graph seal.
            let digest = (sealed.is_some() || (manifest.is_some() && entry.name != MANIFEST_NAME))
                .then(|| hex(&Sha256::digest(&data[..])));
            let mut sha_ok = match &manifest {
                Some(m) if entry.name != MANIFEST_NAME => match m.entries.get(&entry.name) {
                    Some(listed) => {
                        let ok =
                            listed.size == entry.size && digest.as_ref() == Some(&listed.sha256);
                        if !ok {
                            failures.push(format!("{}: differs from the manifest", entry.name));
                        }
                        Some(ok)
                    }
                    None => {
                        failures.push(format!("{}: not listed in the manifest", entry.name));
                        Some(false)
                    }
                },
                _ => None,
            };
            if let Some(listed) = sealed {
                if digest.as_ref() != Some(&listed.sha256) {
                    failures.push(format!("{}: differs from {FILE_NAME}", entry.name));
                    sha_ok = Some(false);
                } else if sha_ok.is_none() {
                    sha_ok = Some(true);
                }
            }
            if entry.name == "graph.nodedata" && self.try_graph_manifest().is_ok() {
                if let Err(reason) = crate::fields::verify(&data, self.inventory(), || {
                    self.bytes("graph.nodeoffsets")
                        .ok_or_else(|| "missing graph.nodeoffsets".into())
                }) {
                    failures.push(reason);
                }
            }
            checks.push(EntryCheck {
                name: entry.name.clone(),
                size: entry.size,
                crc_ok,
                sha_ok,
            });
        }
        if let Some(m) = &manifest {
            for name in m.entries.keys() {
                if !self.entries.contains_key(name) {
                    failures.push(format!("{name}: listed in the manifest but missing"));
                }
            }
        }
        for name in missing_required(self.entries.keys().map(String::as_str)) {
            failures.push(format!("{name}: required entry missing"));
        }
        let file_sha256 = self.file_sha256();
        let digest_file = match read_digest_file(&digest_path(&self.path))? {
            None => None,
            Some(expected) => {
                let ok = expected == file_sha256;
                if !ok {
                    failures.push(format!(
                        "{}: digest file does not match the file",
                        digest_path(&self.path).display()
                    ));
                }
                Some(ok)
            }
        };
        Ok(Verification {
            entries: checks,
            has_manifest: manifest.is_some(),
            fingerprint: self.fingerprint(),
            file_sha256,
            digest_file,
            failures,
        })
    }

    /// SHA-256 of every byte of the file: what `<file>.sha256` records.
    pub fn file_sha256(&self) -> String {
        hex(&Sha256::digest(&self.map[..]))
    }

    /// Write every entry back out as files under `dir` (created if needed).
    pub fn unpack(&self, dir: &Path) -> Result<usize, ContainerError> {
        let shown = self.shown();
        // A future format can be inspected and extracted as ordinary files.
        // Its inventory alone cannot authorize extracting reserved extensions.
        let extension = self.entries.keys().find(|name| is_extension_file(name));
        let capability = self.try_graph_manifest();
        if let (Some(name), Err(reason)) = (extension, &capability) {
            return Err(ContainerError::Entry(
                shown,
                name.clone(),
                format!("cannot authorize extension extraction: {reason}"),
            ));
        }
        // Verify both inventories before writing any future graph or extension.
        if extension.is_some()
            || capability.is_err()
            || self.inventory().is_some_and(GraphManifest::has_fields)
            || self
                .bytes("graph.nodedata")
                .is_some_and(|data| crate::fields::marked(&data))
        {
            let report = self.verify()?;
            if !report.ok() {
                return Err(ContainerError::Corrupt(shown, report.failures.join("; ")));
            }
        }
        std::fs::create_dir_all(dir)
            .map_err(|e| ContainerError::Io(dir.display().to_string(), e))?;
        if !dir
            .symlink_metadata()
            .map_err(|e| ContainerError::Io(dir.display().to_string(), e))?
            .is_dir()
        {
            return Err(ContainerError::Format(
                dir.display().to_string(),
                "not a regular directory".into(),
            ));
        }
        for item in
            std::fs::read_dir(dir).map_err(|e| ContainerError::Io(dir.display().to_string(), e))?
        {
            let item = item.map_err(|e| ContainerError::Io(dir.display().to_string(), e))?;
            if extension_namespace(&item.file_name().to_string_lossy()) {
                return Err(ContainerError::Format(
                    item.path().display().to_string(),
                    "refusing to unpack over an existing extension; choose a fresh directory"
                        .into(),
                ));
            }
        }
        // Inspect all targets before displacing any file, including aliases the
        // destination filesystem may resolve differently from the ZIP reader.
        for name in self.entries.keys() {
            check_unpack_target(dir, name)?;
        }
        // Even an archive containing just the dictionary can invalidate
        // existing field bindings. Check the destination independently of
        // the source inventory and refuse links before opening either file.
        check_unpack_target(dir, "graph.nodedata")?;
        check_unpack_target(dir, FILE_NAME)?;
        let target_nodes = dir.join("graph.nodedata");
        let target_manifest = dir.join(FILE_NAME);
        let replacing_fields =
            target_nodes.is_file() && crate::fields::marked(&file_prefix(&target_nodes)?);
        let replacing_seal = target_manifest.is_file()
            && GraphManifest::parse_for_container(
                &std::fs::read(&target_manifest)
                    .map_err(|e| ContainerError::Io(target_manifest.display().to_string(), e))?,
            )
            .is_ok_and(|(m, _)| m.has_fields());
        if replacing_fields || replacing_seal {
            return Err(ContainerError::Format(
                dir.display().to_string(),
                "refusing to unpack over embedded graph fields; choose a fresh directory".into(),
            ));
        }
        for entry in self.entries.values() {
            let target = dir.join(&entry.name);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| ContainerError::Io(parent.display().to_string(), e))?;
            }
            let data = self.bytes(&entry.name).unwrap();
            if crc32fast::hash(&data) != entry.crc32 {
                return Err(ContainerError::Entry(
                    shown,
                    entry.name.clone(),
                    "CRC-32 mismatch".into(),
                ));
            }
            write_unpacked(&target, &data, is_extension_file(&entry.name))
                .map_err(|e| ContainerError::Io(target.display().to_string(), e))?;
        }
        Ok(self.entries.len())
    }
}

fn check_unpack_target(dir: &Path, name: &str) -> Result<(), ContainerError> {
    let mut path = dir.to_path_buf();
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(ContainerError::Io(path.display().to_string(), e)),
        };
        let allowed = if parts.peek().is_some() {
            meta.is_dir()
        } else {
            meta.is_file() && !is_extension_file(name)
        };
        if !allowed {
            return Err(ContainerError::Format(
                path.display().to_string(),
                "refusing to unpack over a link, incompatible path or existing extension".into(),
            ));
        }
    }
    Ok(())
}

// Use fresh sibling names even when the process id is reused after an interrupted
// run. Only create_new grants ownership, never a prior existence check.
fn create_scratch(out: &Path) -> std::io::Result<(PathBuf, File)> {
    let seed = RandomState::new();
    claim_scratch(out, (0..128).map(|attempt| seed.hash_one(attempt)))
}

fn claim_scratch(
    out: &Path,
    suffixes: impl IntoIterator<Item = u64>,
) -> std::io::Result<(PathBuf, File)> {
    let target = out.file_name().unwrap_or_default().to_string_lossy();
    for suffix in suffixes {
        // A short fixed basename also works beside long outputs. Never stage
        // at the output itself, and the .tmp suffix cannot name its .sha256.
        let name = format!(".graphite-{suffix:016x}.tmp");
        if name.eq_ignore_ascii_case(&target) {
            continue;
        }
        let path = out.with_file_name(name);
        match File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free sibling staging name",
    ))
}

pub(crate) fn write_unpacked(path: &Path, bytes: &[u8], extension: bool) -> std::io::Result<()> {
    match File::create_new(path) {
        Ok(mut file) => return file.write_all(bytes),
        Err(e) if !extension && e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    // Preserve ordinary overwrite behavior without truncating through an
    // existing hard link or following a link swapped in after preflight.
    if !path.symlink_metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular unpack target"));
    }
    let (tmp, mut file) = create_scratch(path)?;
    let result = file.write_all(bytes);
    drop(file);
    let result = result.and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    pub entries: BTreeMap<String, ManifestEntry>,
}

impl Manifest {
    pub fn parse(text: &[u8]) -> Result<Manifest, String> {
        let text = std::str::from_utf8(text).map_err(|_| "manifest is not UTF-8")?;
        let mut lines = text.lines();
        if lines.next() != Some(MANIFEST_HEADER) {
            return Err(format!("manifest does not start with {MANIFEST_HEADER:?}"));
        }
        let mut entries = BTreeMap::new();
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let mut parts = line.splitn(3, "  ");
            let (Some(sha256), Some(size), Some(name)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err(format!("malformed manifest line {line:?}"));
            };
            if sha256.len() != 64 || !sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(format!("malformed digest in manifest line {line:?}"));
            }
            let size = size
                .parse()
                .map_err(|_| format!("malformed size in manifest line {line:?}"))?;
            if !valid_name(name)
                || entries
                    .insert(
                        name.to_string(),
                        ManifestEntry {
                            size,
                            sha256: sha256.to_string(),
                        },
                    )
                    .is_some()
            {
                return Err(format!("invalid or duplicate manifest entry {name:?}"));
            }
        }
        Ok(Manifest { entries })
    }

    pub fn render(&self) -> String {
        let mut out = String::from(MANIFEST_HEADER);
        out.push('\n');
        for (name, e) in &self.entries {
            out.push_str(&format!("{}  {}  {}\n", e.sha256, e.size, name));
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryCheck {
    pub name: String,
    pub size: u64,
    pub crc_ok: bool,
    /// `None` when the archive has no manifest, or for the manifest itself.
    pub sha_ok: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct Verification {
    pub entries: Vec<EntryCheck>,
    pub has_manifest: bool,
    pub fingerprint: Option<String>,
    /// SHA-256 of the whole file.
    pub file_sha256: String,
    /// Whether `<file>.sha256` agrees; `None` when there is no such file.
    pub digest_file: Option<bool>,
    pub failures: Vec<String>,
}

impl Verification {
    pub fn ok(&self) -> bool {
        self.failures.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct PackReport {
    pub entries: usize,
    pub bytes: u64,
    pub fingerprint: String,
    /// SHA-256 of the written file, also recorded in `digest_file`.
    pub file_sha256: String,
    pub digest_file: PathBuf,
}

/// `<file>.sha256`, next to the container.
pub fn digest_path(file: &Path) -> PathBuf {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    file.with_file_name(format!("{name}.{DIGEST_EXTENSION}"))
}

/// The digest a `sha256sum -c` style file records for its first entry, or `None`
/// when there is no such file.
fn read_digest_file(path: &Path) -> Result<Option<String>, ContainerError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ContainerError::Io(path.display().to_string(), e)),
    };
    let digest = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .and_then(|l| l.split_whitespace().next())
        .filter(|d| d.len() == 64 && d.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| {
            ContainerError::Format(
                path.display().to_string(),
                "not a sha256sum digest file".into(),
            )
        })?;
    Ok(Some(digest.to_ascii_lowercase()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The content fingerprint of a graph at `path`, whichever form it takes: for a
/// `.graphite` container the SHA-256 of its manifest; for a directory the SHA-256 of
/// the manifest [`pack`] would write for it, so a directory and the container packed
/// from it report the same fingerprint.
pub fn fingerprint_of(path: &Path) -> Result<String, ContainerError> {
    if path.is_file() {
        let container = Container::open(path)?;
        return Ok(container
            .fingerprint()
            .unwrap_or_else(|| container.file_sha256()));
    }
    let manifest = directory_manifest(walk(path)?)?;
    Ok(hex(&Sha256::digest(manifest.render().as_bytes())))
}

fn directory_manifest(mut files: Vec<(String, PathBuf)>) -> Result<Manifest, ContainerError> {
    files.retain(|(name, _)| name != MANIFEST_NAME);
    let mut manifest = Manifest::default();
    if files.len() < 2 || rayon::current_num_threads() == 1 {
        for (name, path) in files {
            manifest.entries.insert(name, digest_file(&path, None)?);
        }
        return Ok(manifest);
    }

    // Use the same pool as Graph::load, with at most two files and two
    // digest buffers active. Stop starting later files after an error, but
    // let the other lane finish earlier entries so the first error wins.
    let stop = std::sync::atomic::AtomicUsize::new(files.len());
    let (even, odd) = rayon::join(
        || digest_lane(&files, 0, &stop),
        || digest_lane(&files, 1, &stop),
    );
    // Preserve walk order even for duplicate lossy archive names.
    let mut lanes = [even, odd];
    for (index, (name, _)) in files.into_iter().enumerate() {
        let entry = lanes[index % 2]
            .next()
            .expect("both lanes include all entries through the first error")?;
        manifest.entries.insert(name, entry);
    }
    Ok(manifest)
}

fn digest_lane(
    files: &[(String, PathBuf)],
    start: usize,
    stop: &std::sync::atomic::AtomicUsize,
) -> std::vec::IntoIter<Result<ManifestEntry, ContainerError>> {
    use std::sync::atomic::Ordering;
    let mut entries = Vec::new();
    for index in (start..files.len()).step_by(2) {
        if index >= stop.load(Ordering::Relaxed) {
            break;
        }
        let entry = digest_file(&files[index].1, None);
        if entry.is_err() {
            stop.fetch_min(index, Ordering::Relaxed);
            entries.push(entry);
            break;
        }
        entries.push(entry);
    }
    entries.into_iter()
}

/// Every regular file under `dir`, as (archive name, path), sorted by name.
fn walk(dir: &Path) -> Result<Vec<(String, PathBuf)>, ContainerError> {
    fn visit(
        root: &Path,
        dir: &Path,
        out: &mut Vec<(String, PathBuf)>,
    ) -> Result<(), ContainerError> {
        let shown = dir.display().to_string();
        for entry in std::fs::read_dir(dir).map_err(|e| ContainerError::Io(shown.clone(), e))? {
            let entry = entry.map_err(|e| ContainerError::Io(shown.clone(), e))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|e| ContainerError::Io(shown.clone(), e))?;
            let filename = entry.file_name();
            let member = filename.to_string_lossy();
            let manifest = dir == root && member.eq_ignore_ascii_case(FILE_NAME);
            if !kind.is_file() && (manifest || extension_namespace(&member)) {
                return Err(ContainerError::Format(
                    shown,
                    format!("{} is not a regular file", path.display()),
                ));
            }
            if kind.is_dir() {
                visit(root, &path, out)?;
            } else if kind.is_file() {
                let rel = path.strip_prefix(root).unwrap();
                let name = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                if !valid_name(&name) {
                    return Err(ContainerError::Format(
                        shown.clone(),
                        format!("cannot archive {name:?}"),
                    ));
                }
                out.push((name, path));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    visit(dir, dir, &mut out)?;
    out.sort();
    Ok(out)
}

// Both callers hash every byte for the manifest. Only the ZIP writer also
// needs the CRC for the entry headers.
fn digest_file(
    path: &Path,
    crc: Option<&mut crc32fast::Hasher>,
) -> Result<ManifestEntry, ContainerError> {
    digest_with_prefix(path, crc).map(|(entry, _)| entry)
}

fn digest_with_prefix(
    path: &Path,
    mut crc: Option<&mut crc32fast::Hasher>,
) -> Result<(ManifestEntry, [u8; 4]), ContainerError> {
    // A directory scan has two active readers competing with the decoders.
    // Keep their working set small. Packing still streams one file at a time.
    let chunk_size = if crc.is_some() { 1 << 20 } else { 128 << 10 };
    let (element, prefix) = crate::manifest::hash_file(path, &mut vec![0; chunk_size], |chunk| {
        if let Some(crc) = &mut crc {
            crc.update(chunk);
        }
    })
    .map_err(|e| ContainerError::Io(path.display().to_string(), e))?;
    Ok((
        ManifestEntry {
            size: element.size,
            sha256: element.sha256,
        },
        prefix,
    ))
}

/// A file's data comes from disk or is already in memory (the manifest).
enum Source {
    File(PathBuf),
    Memory(Vec<u8>),
}

struct Planned {
    name: String,
    source: Source,
    crc32: u32,
    size: u64,
}

struct Written {
    name: String,
    crc32: u32,
    size: u64,
    local_offset: u64,
}

struct Writer<W: Write> {
    out: W,
    pos: u64,
    /// Digest of every byte written, for the `.sha256` file.
    sha: Sha256,
}

impl<W: Write> Writer<W> {
    fn put(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.out.write_all(bytes)?;
        self.sha.update(bytes);
        self.pos += bytes.len() as u64;
        Ok(())
    }
    fn u16(&mut self, v: u16) -> std::io::Result<()> {
        self.put(&v.to_le_bytes())
    }
    fn u32(&mut self, v: u32) -> std::io::Result<()> {
        self.put(&v.to_le_bytes())
    }
    fn u64(&mut self, v: u64) -> std::io::Result<()> {
        self.put(&v.to_le_bytes())
    }

    fn local_header(&mut self, p: &Planned) -> std::io::Result<Written> {
        let local_offset = self.pos;
        let zip64 = p.size >= 0xffff_ffff;
        let name = p.name.as_bytes();
        let mut extra = Vec::new();
        if zip64 {
            extra.extend_from_slice(&EXTRA_ZIP64.to_le_bytes());
            extra.extend_from_slice(&16u16.to_le_bytes());
            extra.extend_from_slice(&p.size.to_le_bytes());
            extra.extend_from_slice(&p.size.to_le_bytes());
        }
        // Pad the extra field so the data starts on the next page boundary. A padding
        // field is at least 4 bytes (its header), so a shortfall of 1 to 3 bytes is
        // padded through to the boundary after.
        let data_at = local_offset + 30 + name.len() as u64 + extra.len() as u64;
        let mut pad = (ALIGNMENT - data_at % ALIGNMENT) % ALIGNMENT;
        if pad > 0 && pad < 4 {
            pad += ALIGNMENT;
        }
        if pad > 0 {
            extra.extend_from_slice(&EXTRA_PADDING.to_le_bytes());
            extra.extend_from_slice(&((pad - 4) as u16).to_le_bytes());
            extra.resize(extra.len() + (pad - 4) as usize, 0);
        }
        self.u32(SIG_LOCAL)?;
        self.u16(if zip64 { VERSION_ZIP64 } else { VERSION_STORED })?;
        self.u16(FLAG_UTF8)?;
        self.u16(0)?;
        self.u16(DOS_TIME)?;
        self.u16(DOS_DATE)?;
        self.u32(p.crc32)?;
        let saturated = if zip64 { 0xffff_ffff } else { p.size as u32 };
        self.u32(saturated)?;
        self.u32(saturated)?;
        self.u16(name.len() as u16)?;
        self.u16(extra.len() as u16)?;
        self.put(name)?;
        self.put(&extra)?;
        debug_assert_eq!(self.pos % ALIGNMENT, 0);
        Ok(Written {
            name: p.name.clone(),
            crc32: p.crc32,
            size: p.size,
            local_offset,
        })
    }

    fn central_header(&mut self, w: &Written) -> std::io::Result<()> {
        let name = w.name.as_bytes();
        let size64 = w.size >= 0xffff_ffff;
        let offset64 = w.local_offset >= 0xffff_ffff;
        let mut extra = Vec::new();
        if size64 || offset64 {
            let mut data = Vec::new();
            if size64 {
                data.extend_from_slice(&w.size.to_le_bytes());
                data.extend_from_slice(&w.size.to_le_bytes());
            }
            if offset64 {
                data.extend_from_slice(&w.local_offset.to_le_bytes());
            }
            extra.extend_from_slice(&EXTRA_ZIP64.to_le_bytes());
            extra.extend_from_slice(&(data.len() as u16).to_le_bytes());
            extra.extend_from_slice(&data);
        }
        self.u32(SIG_CENTRAL)?;
        self.u16(VERSION_MADE_BY)?;
        self.u16(if size64 || offset64 {
            VERSION_ZIP64
        } else {
            VERSION_STORED
        })?;
        self.u16(FLAG_UTF8)?;
        self.u16(0)?;
        self.u16(DOS_TIME)?;
        self.u16(DOS_DATE)?;
        self.u32(w.crc32)?;
        let size = if size64 { 0xffff_ffff } else { w.size as u32 };
        self.u32(size)?;
        self.u32(size)?;
        self.u16(name.len() as u16)?;
        self.u16(extra.len() as u16)?;
        self.u16(0)?;
        self.u16(0)?;
        self.u16(0)?;
        self.u32(0o100644 << 16)?;
        self.u32(if offset64 {
            0xffff_ffff
        } else {
            w.local_offset as u32
        })?;
        self.put(name)?;
        self.put(&extra)
    }

    fn end(&mut self, count: u64, cd_offset: u64, cd_size: u64) -> std::io::Result<()> {
        let zip64 = count >= 0xffff || cd_offset >= 0xffff_ffff || cd_size >= 0xffff_ffff;
        if zip64 {
            let at = self.pos;
            self.u32(SIG_EOCD64)?;
            self.u64(44)?;
            self.u16(VERSION_MADE_BY)?;
            self.u16(VERSION_ZIP64)?;
            self.u32(0)?;
            self.u32(0)?;
            self.u64(count)?;
            self.u64(count)?;
            self.u64(cd_size)?;
            self.u64(cd_offset)?;
            self.u32(SIG_EOCD64_LOCATOR)?;
            self.u32(0)?;
            self.u64(at)?;
            self.u32(1)?;
        }
        self.u32(SIG_EOCD)?;
        self.u16(0)?;
        self.u16(0)?;
        let count16 = if zip64 { 0xffff } else { count as u16 };
        self.u16(count16)?;
        self.u16(count16)?;
        self.u32(if zip64 { 0xffff_ffff } else { cd_size as u32 })?;
        self.u32(if zip64 { 0xffff_ffff } else { cd_offset as u32 })?;
        self.u16(ARCHIVE_COMMENT.len() as u16)?;
        self.put(ARCHIVE_COMMENT.as_bytes())
    }
}

/// Pack every file under `dir` into the container `out`, written to a sibling
/// temporary file and renamed into place, so `out` is complete or absent.
pub fn pack(dir: &Path, out: &Path) -> Result<PackReport, ContainerError> {
    let files = walk(dir)?;
    if files.is_empty() {
        return Err(ContainerError::Format(
            dir.display().to_string(),
            "directory has no files to pack".into(),
        ));
    }
    pack_files(&files, out)
}

/// Pack the named files (archive name, path) into the container `out`; see [`pack`].
/// The set must carry every [`REQUIRED_ENTRIES`] name: a container is a graph.
pub fn pack_files(files: &[(String, PathBuf)], out: &Path) -> Result<PackReport, ContainerError> {
    let missing = missing_required(files.iter().map(|(name, _)| name.as_str()));
    if !missing.is_empty() {
        return Err(ContainerError::Format(
            out.display().to_string(),
            format!("not a graph: missing {}", missing.join(", ")),
        ));
    }
    pack_files_unchecked(files, out)
}

// pack_files accepts explicit paths, possibly drawn from different directories.
// Resolve the offset index from the same input list as the node data.
fn verify_packed_fields(
    files: &[(String, PathBuf)],
    seal: Option<&GraphManifest>,
    shown: &str,
) -> Result<(), ContainerError> {
    let map = |name: &str| -> Result<Bytes, String> {
        let (_, path) = files
            .iter()
            .find(|(n, _)| n == name)
            .ok_or_else(|| format!("missing {name}"))?;
        let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // SAFETY: same immutable graph file requirement as a directory source.
        unsafe { Mmap::map(&f) }
            .map(Bytes::whole)
            .map_err(|e| format!("{}: {e}", path.display()))
    };
    map("graph.nodedata")
        .and_then(|bytes| crate::fields::verify(&bytes, seal, || map("graph.nodeoffsets")))
        .map_err(|e| ContainerError::Corrupt(shown.to_string(), e))
}

fn file_prefix(path: &Path) -> Result<[u8; 4], ContainerError> {
    let mut prefix = [0; 4];
    match File::open(path).and_then(|mut file| file.read_exact(&mut prefix)) {
        Ok(()) => Ok(prefix),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok([0; 4]),
        Err(e) => Err(ContainerError::Io(path.display().to_string(), e)),
    }
}

/// Repacking the same verified generation is safe. A bad seal on an
/// existing archive cannot authorize a destructive fallback to overwrite.
fn check_pack_target(path: &Path, incoming: Option<&GraphManifest>) -> Result<(), ContainerError> {
    let prefix = file_prefix(path)?;
    if crate::fields::marked(&prefix) {
        return Err(ContainerError::Format(
            path.display().to_string(),
            "refusing to replace embedded fields".into(),
        ));
    }
    if !prefix.starts_with(b"PK") {
        return Ok(());
    }
    let old = Container::open(path)?;
    let protected = old.inventory().is_some_and(GraphManifest::has_fields)
        || old.entries.keys().any(|name| is_extension_file(name))
        || old
            .bytes("graph.nodedata")
            .is_some_and(|b| crate::fields::marked(&b));
    if protected
        && !(old
            .inventory()
            .zip(incoming)
            .is_some_and(|(a, b)| a.digest == b.digest)
            && old.verify()?.ok())
    {
        return Err(ContainerError::Format(
            path.display().to_string(),
            "refusing to replace an archive with graph extensions or fields; choose a new output"
                .into(),
        ));
    }
    Ok(())
}

/// [`pack_files`] without the required-entry check, for archives that are not graphs.
fn pack_files_unchecked(
    files: &[(String, PathBuf)],
    out: &Path,
) -> Result<PackReport, ContainerError> {
    let shown = out.display().to_string();
    if files.is_empty() {
        return Err(ContainerError::Format(shown, "nothing to pack".into()));
    }
    // A destination can be a member of a different graph. Renaming a
    // container over its seal or opaque section would destroy that graph.
    let output_name = out.file_name().unwrap_or_default().to_string_lossy();
    if extension_namespace(&output_name)
        || output_name.eq_ignore_ascii_case(FILE_NAME)
        || output_name.eq_ignore_ascii_case("graph.nodedata")
    {
        return Err(ContainerError::Format(
            shown,
            "reserved graph member name".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for (name, path) in files {
        if !valid_name(name) {
            return Err(ContainerError::Format(
                path.display().to_string(),
                format!("cannot archive {name:?}"),
            ));
        }
        if !seen.insert(name) {
            return Err(ContainerError::Format(
                shown,
                format!("duplicate entry {name}"),
            ));
        }
        if name == FILE_NAME || name == "graph.nodedata" || extension_namespace(name) {
            let metadata = path
                .symlink_metadata()
                .map_err(|e| ContainerError::Io(path.display().to_string(), e))?;
            if !metadata.is_file() {
                return Err(ContainerError::Format(
                    shown,
                    format!("{name} is not a regular file"),
                ));
            }
        }
    }
    let sealed = files
        .iter()
        .find(|(name, _)| name == FILE_NAME)
        .map(|(_, path)| {
            let bytes = std::fs::read(path)
                .map_err(|e| ContainerError::Io(path.display().to_string(), e))?;
            GraphManifest::parse(&bytes).map_err(|e| ContainerError::Corrupt(shown.clone(), e))
        })
        .transpose()?;
    for (name, _) in files {
        check_extension(name, sealed.as_ref())
            .map_err(|e| ContainerError::Corrupt(shown.clone(), e))?;
    }
    for path in [out, digest_path(out).as_path()] {
        match path.symlink_metadata() {
            Ok(m) if m.is_file() => {
                check_pack_target(path, if path == out { sealed.as_ref() } else { None })?
            }
            Ok(_) => {
                return Err(ContainerError::Format(
                    path.display().to_string(),
                    "refusing to replace non-regular output".into(),
                ))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(ContainerError::Io(path.display().to_string(), e)),
        }
    }
    let has_fields = sealed.as_ref().is_some_and(GraphManifest::has_fields);
    let out_abs = std::fs::canonicalize(out.parent().unwrap_or(Path::new(".")))
        .ok()
        .map(|p| p.join(out.file_name().unwrap_or_default()));
    let mut manifest = Manifest::default();
    let mut planned = Vec::with_capacity(files.len() + 1);
    for (name, path) in files {
        let (name, path) = (name.clone(), path.clone());
        if name == MANIFEST_NAME {
            continue;
        }
        if let (Some(a), Ok(b)) = (&out_abs, std::fs::canonicalize(&path)) {
            if *a == b {
                return Err(ContainerError::Format(
                    shown,
                    "output file lies inside the directory being packed".into(),
                ));
            }
        }
        let mut crc = crc32fast::Hasher::new();
        let (entry, prefix) = digest_with_prefix(&path, Some(&mut crc))?;
        if name == "graph.nodedata" {
            if crate::fields::marked(&prefix) != has_fields {
                return Err(ContainerError::Corrupt(
                    shown,
                    "graph.nodedata marker and sealed field directory disagree".into(),
                ));
            }
            if has_fields {
                verify_packed_fields(files, sealed.as_ref(), &shown)?;
            }
        }
        let size = entry.size;
        manifest.entries.insert(name.clone(), entry);
        planned.push(Planned {
            name,
            source: Source::File(path),
            crc32: crc.finalize(),
            size,
        });
    }
    // A directory a writer sealed packs only as the files it sealed: the digests pack has
    // just computed must be the ones the writer recorded, so a file changed or cut short
    // after the save never reaches a container that then verifies as intact.
    if let Some(sealed) = sealed {
        if manifest.entries[FILE_NAME].sha256 != sealed.digest {
            return Err(ContainerError::Corrupt(
                shown,
                format!("{FILE_NAME} changed while packing"),
            ));
        }
        for (name, listed) in &sealed.entries {
            match manifest.entries.get(name) {
                Some(found) if found.size == listed.size && found.sha256 == listed.sha256 => {}
                Some(_) => {
                    return Err(ContainerError::Corrupt(
                        shown,
                        format!("{name} differs from {}", crate::manifest::FILE_NAME),
                    ))
                }
                None => {
                    return Err(ContainerError::Corrupt(
                        shown,
                        format!(
                            "{name} is listed in {} but missing",
                            crate::manifest::FILE_NAME
                        ),
                    ))
                }
            }
        }
    }
    let text = manifest.render().into_bytes();
    let fingerprint = hex(&Sha256::digest(&text));
    planned.insert(
        0,
        Planned {
            name: MANIFEST_NAME.into(),
            crc32: crc32fast::hash(&text),
            size: text.len() as u64,
            source: Source::Memory(text),
        },
    );

    let (tmp, file) = create_scratch(out).map_err(|e| ContainerError::Io(shown.clone(), e))?;
    let result = (|| -> Result<(u64, String), ContainerError> {
        let io = |e| ContainerError::Io(tmp.display().to_string(), e);
        let mut w = Writer {
            out: BufWriter::with_capacity(1 << 20, file),
            pos: 0,
            sha: Sha256::new(),
        };
        let mut written = Vec::with_capacity(planned.len());
        let mut buf = vec![0u8; 1 << 20];
        for p in &planned {
            let entry = w.local_header(p).map_err(io)?;
            match &p.source {
                Source::Memory(bytes) => w.put(bytes).map_err(io)?,
                Source::File(path) => {
                    let mut f = File::open(path)
                        .map_err(|e| ContainerError::Io(path.display().to_string(), e))?;
                    let mut copied = 0u64;
                    let mut section_hash = (p.name == FILE_NAME
                        || is_extension_file(&p.name)
                        || (has_fields
                            && (p.name == "graph.nodedata" || p.name == "graph.nodeoffsets")))
                        .then(Sha256::new);
                    loop {
                        let n = f
                            .read(&mut buf)
                            .map_err(|e| ContainerError::Io(path.display().to_string(), e))?;
                        if n == 0 {
                            break;
                        }
                        w.put(&buf[..n]).map_err(io)?;
                        if let Some(hash) = &mut section_hash {
                            hash.update(&buf[..n]);
                        }
                        copied += n as u64;
                    }
                    if copied != p.size
                        || section_hash.is_some_and(|hash| {
                            hex(&hash.finalize()) != manifest.entries[&p.name].sha256
                        })
                    {
                        return Err(ContainerError::Format(
                            path.display().to_string(),
                            "file changed while being packed".into(),
                        ));
                    }
                }
            }
            written.push(entry);
        }
        let cd_offset = w.pos;
        for entry in &written {
            w.central_header(entry).map_err(io)?;
        }
        let cd_size = w.pos - cd_offset;
        w.end(written.len() as u64, cd_offset, cd_size)
            .map_err(io)?;
        w.out.flush().map_err(io)?;
        w.out.get_ref().sync_all().map_err(io)?;
        Ok((w.pos, hex(&w.sha.finalize())))
    })();
    let (bytes, file_sha256) = match result {
        Ok(done) => done,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    // The digest file names the container without a directory, as `sha256sum` does
    // when run beside it. Stage it before publishing either file.
    let digest_file = digest_path(out);
    let line = format!(
        "{file_sha256}  {}\n",
        out.file_name().unwrap_or_default().to_string_lossy()
    );
    let digest_error = |e| ContainerError::Io(digest_file.display().to_string(), e);
    // Claim the sidecar independently to avoid both live and abandoned names.
    let (digest_tmp, mut digest) = create_scratch(out).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        digest_error(e)
    })?;
    let staged = digest.write_all(line.as_bytes()).map_err(digest_error);
    drop(digest);
    staged
        .and_then(|()| std::fs::rename(&tmp, out).map_err(|e| ContainerError::Io(shown, e)))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
        .and_then(|()| std::fs::rename(&digest_tmp, &digest_file).map_err(digest_error))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&digest_tmp);
        })?;
    Ok(PackReport {
        entries: planned.len(),
        bytes,
        fingerprint,
        file_sha256,
        digest_file,
    })
}

#[cfg(test)]
#[path = "container_section_tests.rs"]
mod section_tests;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn tempdir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("graphite-container-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fixture(dir: &Path) {
        for name in REQUIRED_ENTRIES {
            std::fs::write(dir.join(name), name.as_bytes()).unwrap();
        }
        std::fs::write(dir.join("graph.metadata"), b"metadata bytes").unwrap();
        std::fs::write(
            dir.join("graph.nodedata"),
            (0..10_000u32)
                .flat_map(|i| i.to_be_bytes())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        std::fs::write(dir.join("forward.properties"), b"nodes=3\narcs=2\n").unwrap();
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("nested/empty"), b"").unwrap();
    }

    #[test]
    fn packs_aligned_stored_entries_that_verify_and_unpack_identically() {
        let root = tempdir("roundtrip");
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        fixture(&src);
        let out = root.join("g.graphite");
        let report = pack(&src, &out).unwrap();
        assert_eq!(report.entries, REQUIRED_ENTRIES.len() + 2);
        assert_eq!(report.bytes, std::fs::metadata(&out).unwrap().len());

        let c = Container::open(&out).unwrap();
        let names: Vec<_> = c.entries().map(|e| e.name.clone()).collect();
        let mut expected: Vec<String> = REQUIRED_ENTRIES.iter().map(|n| n.to_string()).collect();
        expected.push(MANIFEST_NAME.into());
        expected.push("nested/empty".into());
        expected.sort();
        assert_eq!(names, expected);
        for e in c.entries() {
            assert_eq!(e.offset % ALIGNMENT, 0, "{} is not page-aligned", e.name);
        }
        assert_eq!(&c.bytes("graph.metadata").unwrap()[..], b"metadata bytes");
        assert_eq!(c.bytes("nested/empty").unwrap().len(), 0);
        assert!(c.bytes("missing").is_none());
        let manifest = c.manifest().unwrap().unwrap();
        assert_eq!(manifest.entries.len(), REQUIRED_ENTRIES.len() + 1);
        assert_eq!(manifest.entries["graph.metadata"].size, 14);
        assert_eq!(c.fingerprint().unwrap(), report.fingerprint);

        let v = c.verify().unwrap();
        assert!(v.ok(), "{:?}", v.failures);
        assert!(v.has_manifest);
        // The digest file beside the container is what `sha256sum -c` reads.
        assert_eq!(report.digest_file, root.join("g.graphite.sha256"));
        let digest = std::fs::read_to_string(&report.digest_file).unwrap();
        assert_eq!(digest, format!("{}  g.graphite\n", report.file_sha256));
        assert_eq!(v.file_sha256, report.file_sha256);
        assert_eq!(
            v.file_sha256,
            hex(&Sha256::digest(std::fs::read(&out).unwrap()))
        );
        assert_eq!(v.digest_file, Some(true));
        assert!(v.entries.iter().all(|e| e.crc_ok));
        assert!(v
            .entries
            .iter()
            .filter(|e| e.name != MANIFEST_NAME)
            .all(|e| e.sha_ok == Some(true)));

        let back = root.join("back");
        assert_eq!(c.unpack(&back).unwrap(), REQUIRED_ENTRIES.len() + 2);
        for (name, _) in walk(&src).unwrap() {
            assert_eq!(
                std::fs::read(src.join(&name)).unwrap(),
                std::fs::read(back.join(&name)).unwrap(),
                "{name}"
            );
        }
        // Packing again gives the same bytes: the fingerprint identifies content.
        let again = root.join("again.graphite");
        pack(&src, &again).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&again).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_flipped_byte_fails_verification_and_a_truncated_file_does_not_open() {
        let root = tempdir("corrupt");
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        fixture(&src);
        let out = root.join("g.graphite");
        pack(&src, &out).unwrap();

        let mut bytes = std::fs::read(&out).unwrap();
        let c = Container::open(&out).unwrap();
        let at = c.entry("graph.nodedata").unwrap().offset as usize + 100;
        drop(c);
        bytes[at] ^= 0xff;
        let bad = root.join("bad.graphite");
        std::fs::write(&bad, &bytes).unwrap();
        let v = Container::open(&bad).unwrap().verify().unwrap();
        assert!(!v.ok());
        assert_eq!(
            v.failures,
            [
                "graph.nodedata: CRC-32 mismatch",
                "graph.nodedata: differs from the manifest"
            ]
        );
        assert_eq!(
            v.digest_file, None,
            "no digest file was written for the copy"
        );
        // A digest file that disagrees with the file fails verification on its own.
        let moved = root.join("moved.graphite");
        std::fs::copy(&out, &moved).unwrap();
        std::fs::write(
            digest_path(&moved),
            format!("{}  moved.graphite\n", "0".repeat(64)),
        )
        .unwrap();
        let v = Container::open(&moved).unwrap().verify().unwrap();
        assert_eq!(v.digest_file, Some(false));
        assert!(
            v.failures
                .iter()
                .any(|f| f.ends_with("digest file does not match the file")),
            "{:?}",
            v.failures
        );
        std::fs::write(digest_path(&moved), "garbage\n").unwrap();
        assert!(matches!(
            Container::open(&moved).unwrap().verify(),
            Err(ContainerError::Format(..))
        ));
        assert!(matches!(
            Container::open(&bad).unwrap().unpack(&root.join("x")),
            Err(ContainerError::Entry(..))
        ));

        let cut = root.join("cut.graphite");
        let full = std::fs::read(&out).unwrap();
        std::fs::write(&cut, &full[..full.len() - 40]).unwrap();
        assert!(matches!(
            Container::open(&cut),
            Err(ContainerError::Format(..))
        ));
        std::fs::write(&cut, &full[..full.len() / 2]).unwrap();
        assert!(matches!(
            Container::open(&cut),
            Err(ContainerError::Format(..))
        ));
        std::fs::write(&cut, b"not a zip at all").unwrap();
        assert!(matches!(
            Container::open(&cut),
            Err(ContainerError::Format(..))
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_partial_archive_cannot_replace_an_existing_field_graph_dictionary() {
        let root = tempdir("partial-over-fields");
        let dir = root.join("graph");
        std::fs::create_dir_all(&dir).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/fields-rust");
        for item in std::fs::read_dir(&source).unwrap() {
            let item = item.unwrap();
            std::fs::copy(item.path(), dir.join(item.file_name())).unwrap();
        }
        let dictionary = root.join("replacement");
        std::fs::write(&dictionary, b"replacement").unwrap();
        let archive = root.join("partial.graphite");
        pack_files_unchecked(&[("graph.strings".into(), dictionary)], &archive).unwrap();
        let partial = Container::open(&archive).unwrap();
        let original = std::fs::read(dir.join("graph.strings")).unwrap();
        for missing in [None, Some("graph.manifest"), Some("graph.nodedata")] {
            if let Some(name) = missing {
                std::fs::remove_file(dir.join(name)).unwrap();
            }
            let err = partial.unpack(&dir).unwrap_err().to_string();
            assert!(err.contains("embedded graph fields"), "{err}");
            assert_eq!(std::fs::read(dir.join("graph.strings")).unwrap(), original);
            if let Some(name) = missing {
                std::fs::copy(source.join(name), dir.join(name)).unwrap();
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_container_is_a_graph_or_an_error() {
        let root = tempdir("required");
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        fixture(&src);
        std::fs::remove_file(src.join("graph.strings")).unwrap();
        std::fs::remove_file(src.join("forward.offsets")).unwrap();
        let err = pack(&src, &root.join("g.graphite")).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "{}: not a graphite container: not a graph: missing forward.offsets, graph.strings",
                root.join("g.graphite").display()
            )
        );
        assert!(!root.join("g.graphite").exists());
        // An archive assembled without the check is opened, but verify names the gap.
        let files = walk(&src).unwrap();
        pack_files_unchecked(&files, &root.join("partial.graphite")).unwrap();
        let v = Container::open(&root.join("partial.graphite"))
            .unwrap()
            .verify()
            .unwrap();
        assert_eq!(
            v.failures,
            [
                "forward.offsets: required entry missing",
                "graph.strings: required entry missing"
            ]
        );
        assert!(missing_required(REQUIRED_ENTRIES.iter().copied()).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manifest_round_trips_and_rejects_malformed_text() {
        let mut m = Manifest::default();
        m.entries.insert(
            "b".into(),
            ManifestEntry {
                size: 2,
                sha256: "ab".repeat(32),
            },
        );
        m.entries.insert(
            "a b".into(),
            ManifestEntry {
                size: 0,
                sha256: "00".repeat(32),
            },
        );
        let text = m.render();
        assert!(text.starts_with("graphite-graph 1\n"));
        assert_eq!(Manifest::parse(text.as_bytes()).unwrap(), m);
        assert!(Manifest::parse(b"other 1\n").is_err());
        assert!(Manifest::parse(b"graphite-graph 1\nzz  1  x\n").is_err());
        assert!(Manifest::parse(
            format!("graphite-graph 1\n{}  x  name\n", "00".repeat(32)).as_bytes()
        )
        .is_err());
    }

    #[test]
    fn unsafe_names_and_empty_directories_are_refused() {
        assert!(!valid_name("../x"));
        assert!(!valid_name("/x"));
        assert!(!valid_name("a/../b"));
        assert!(!valid_name("a\\b"));
        assert!(!valid_name(""));
        assert!(valid_name("META-INF/graphite.manifest"));
        let root = tempdir("empty");
        assert!(matches!(
            pack(&root, &root.join("g.graphite")),
            Err(ContainerError::Format(..))
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_digests_preserve_walk_order_across_lanes() {
        let dir = tempdir("digest-order");
        let first = dir.join("a");
        let last = dir.join("b");
        std::fs::write(&first, vec![77; (1 << 20) + 17]).unwrap();
        std::fs::write(&last, b"abc").unwrap();
        let missing = dir.join("missing");
        let other = dir.join("other");
        // Force each failure order independently of the pool scheduler.
        let files = [
            ("a".into(), missing.clone()),
            ("b".into(), other.clone()),
            ("c".into(), last.clone()),
        ];
        let stop = std::sync::atomic::AtomicUsize::new(files.len());
        assert_eq!(digest_lane(&files, 0, &stop).len(), 1);
        assert_eq!(digest_lane(&files, 1, &stop).len(), 0);
        let stop = std::sync::atomic::AtomicUsize::new(files.len());
        assert_eq!(digest_lane(&files, 1, &stop).len(), 1);
        assert_eq!(digest_lane(&files, 0, &stop).len(), 1);
        assert_eq!(stop.into_inner(), 0);
        for workers in [1, 2] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            pool.install(|| {
                // Different filesystem names can have the same lossy archive name.
                let manifest = directory_manifest(vec![
                    ("same".into(), first.clone()),
                    (MANIFEST_NAME.into(), missing.clone()),
                    ("same".into(), last.clone()),
                ]).unwrap();
                assert_eq!(manifest.entries.len(), 1);
                assert_eq!(manifest.entries["same"].size, 3);
                assert_eq!(manifest.entries["same"].sha256, hex(&Sha256::digest(b"abc")));
                // The second lane fails on its first file. The first lane also fails,
                // but on a later entry in the walk.
                let result = directory_manifest(vec![
                    ("a".into(), first.clone()),
                    ("b".into(), missing.clone()),
                    ("c".into(), other.clone()),
                ]);
                assert!(matches!(result, Err(ContainerError::Io(name, err))
                    if name == missing.display().to_string() && err.kind() == std::io::ErrorKind::NotFound));
            });
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn directory_fingerprint_covers_sorted_names_sizes_and_every_byte() {
        let dir = tempdir("fingerprint-known");
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("nested/empty"), []).unwrap();
        std::fs::write(dir.join("a"), vec![77u8; (1 << 20) + 17]).unwrap();
        // Independent hashlib SHA-256 of the canonical manifest, including the
        // empty file and the final short block of a multi-buffer file.
        for (contents, expected) in [
            (
                "abc",
                "f400ab9b4d8f75b61457a67d098eee37782fec47ec0a2314b8546b0f5e8b3fe3",
            ),
            (
                "abd",
                "eb7a16a7f85514e83467718cacf01b83e7486ac9efbdedcc7ae90495e443ce68",
            ),
        ] {
            std::fs::write(dir.join("z"), contents).unwrap();
            assert_eq!(fingerprint_of(&dir).unwrap(), expected);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_directory_and_the_container_packed_from_it_share_a_fingerprint() {
        let dir = tempdir("fingerprint-dir");
        fixture(&dir);
        let out = tempdir("fingerprint-out").join("g.graphite");
        let report = pack(&dir, &out).unwrap();
        let from_dir = fingerprint_of(&dir).unwrap();
        assert_eq!(from_dir, report.fingerprint);
        assert_eq!(from_dir, fingerprint_of(&out).unwrap());
        assert_eq!(from_dir.len(), 64);
        // A byte changes, the fingerprint changes.
        std::fs::write(dir.join("graph.metadata"), b"other metadata").unwrap();
        assert_ne!(fingerprint_of(&dir).unwrap(), from_dir);
        std::fs::remove_dir_all(dir).ok();
        std::fs::remove_dir_all(out.parent().unwrap()).ok();
    }
}
