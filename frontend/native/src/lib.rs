//! Read-only analysis of native binary images and the packages that contain them.
mod debug;
mod elf;
mod facts;
mod image;
mod package_resolution;

use anyhow::{bail, ensure, Context, Result};
use facts::{hex, named, text, Fields, Inventory};
use graphite_schema::{Coverage, RunProvenance, Value};
use object::FileKind;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use zip::ZipArchive;

const MAX_IMAGE: u64 = 512 * 1024 * 1024;
const MAX_PACKAGE_EXPANSION: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Format {
    Elf,
    MachO,
    Ipa,
    Apk,
}
impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Self::Elf => "elf",
            Self::MachO => "macho",
            Self::Ipa => "ipa",
            Self::Apk => "apk-native",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "elf" => Ok(Self::Elf),
            "macho" => Ok(Self::MachO),
            "ipa" => Ok(Self::Ipa),
            "apk-native" => Ok(Self::Apk),
            _ => bail!("unknown input format {s}; use auto, elf, macho, ipa or apk-native"),
        }
    }
}
fn image_format(prefix: &[u8]) -> Option<Format> {
    match FileKind::parse(prefix).ok()? {
        FileKind::Elf32 | FileKind::Elf64 => Some(Format::Elf),
        FileKind::MachO32 | FileKind::MachO64 | FileKind::MachOFat32 | FileKind::MachOFat64 => {
            Some(Format::MachO)
        }
        _ => None,
    }
}
fn has_macho_slice(prefix: &[u8], mut reader: impl Read + Seek) -> bool {
    let Some(bytes) = prefix.get(..32) else {
        return false;
    };
    let arch_count = u32::from_be_bytes(bytes[4..8].try_into().unwrap());
    let wide = bytes[3] == 0xbf;
    let first = if wide {
        u64::from_be_bytes(bytes[16..24].try_into().unwrap())
    } else {
        u64::from(u32::from_be_bytes(bytes[16..20].try_into().unwrap()))
    };
    if arch_count == 0 || first < 8 + u64::from(arch_count) * if wide { 32 } else { 20 } {
        return false;
    }
    let mut magic = [0; 16];
    reader.seek(SeekFrom::Start(first)).is_ok()
        && reader.read_exact(&mut magic).is_ok()
        && matches!(
            FileKind::parse(&magic[..]),
            Ok(FileKind::MachO32 | FileKind::MachO64)
        )
}
fn embedded_java_class(name: &[u8], data: &[u8]) -> bool {
    name.ends_with(b".class")
        && data.starts_with(&[0xca, 0xfe, 0xba, 0xbe])
        && data
            .get(6..8)
            .is_some_and(|v| u16::from_be_bytes([v[0], v[1]]) >= 45)
        && !has_macho_slice(data, Cursor::new(data))
}
fn app_manifest(raw: &[u8]) -> bool {
    let parts: Vec<_> = raw.split(|c| *c == b'/').collect();
    matches!(parts.as_slice(),[b"Payload",bundle,b"Info.plist"] if bundle.ends_with(b".app") && bundle.len()>4)
}
/// Probe actual bytes. A Java class shares FAT_MAGIC with a universal binary; inspect the slice header before dispatch.
pub fn detect(path: &Path) -> Option<Format> {
    if !path.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut prefix = [0; 32];
    let n = file.read(&mut prefix).ok()?;
    if let Some(format) = image_format(&prefix[..n]) {
        if matches!(
            FileKind::parse(&prefix[..n]).ok()?,
            FileKind::MachOFat32 | FileKind::MachOFat64
        ) && !has_macho_slice(&prefix[..n], &mut file)
        {
            return None;
        }
        return Some(format);
    }
    if path.extension()?.to_str()?.eq_ignore_ascii_case("ipa") && prefix.starts_with(b"PK\x03\x04")
    {
        file.rewind().ok()?;
        let size = file.metadata().ok()?.len();
        if size > MAX_IMAGE {
            return None;
        }
        file.seek(SeekFrom::Start(size.saturating_sub(22 + 65535)))
            .ok()?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail).ok()?;
        central_count(&tail).ok()?;
        file.rewind().ok()?;
        let zip = ZipArchive::new(file).ok()?;
        if zip.file_names().any(|name| app_manifest(name.as_bytes())) {
            return Some(Format::Ipa);
        }
    }
    None
}
/// Guard against the ZIP reader's name-keyed directory silently collapsing duplicate occurrences.
/// Classic, single-disk central directories are supported. Other encodings are rejected explicitly.
fn central_count(data: &[u8]) -> Result<usize> {
    const END: usize = 22;
    ensure!(data.len() >= END, "truncated ZIP");
    for at in (data.len().saturating_sub(END + 65535)..=data.len() - END).rev() {
        let tail = &data[at..];
        if !tail.starts_with(b"PK\x05\x06")
            || usize::from(u16::from_le_bytes([tail[20], tail[21]])) + END != tail.len()
        {
            continue;
        }
        let count = u16::from_le_bytes([tail[10], tail[11]]);
        ensure!(
            tail[4..8] == [0; 4] && tail[8..10] == tail[10..12] && count != u16::MAX,
            "unsupported multi-disk or ZIP64 package directory"
        );
        return Ok(count.into());
    }
    bail!("missing ZIP central directory end")
}
fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}
fn bundle_path(name: &str) -> Option<String> {
    let parts: Vec<_> = name.trim_end_matches('/').split('/').collect();
    let i = parts.iter().rposition(|part| {
        [".app", ".appex", ".framework"]
            .iter()
            .any(|suffix| part.ends_with(suffix))
    })?;
    Some(parts[..=i].join("/"))
}
fn package(
    inv: &mut Inventory,
    format: Format,
    bytes: &[u8],
    root: &graphite_schema::RecordRef,
) -> Result<Vec<package_resolution::LoaderImage>> {
    let expected_entries = central_count(bytes)?;
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    ensure!(
        expected_entries == zip.len(),
        "ambiguous or duplicated ZIP entry names"
    );
    if format == Format::Ipa {
        ensure!(
            zip.file_names().any(|name| app_manifest(name.as_bytes())),
            "IPA requires Payload/<app>.app/Info.plist"
        );
    } else {
        ensure!(
            zip.index_for_name("AndroidManifest.xml").is_some(),
            "APK requires AndroidManifest.xml"
        );
    }
    let mut images = Vec::new();
    let mut expanded = 0u64;
    inv.expect("ContainerEntry", expected_entries);
    for i in 0..zip.len() {
        let mut member = zip.by_index(i)?;
        let name = member.name_raw().to_vec();
        let directory = member.is_dir();
        let symlink = member.is_symlink();
        let mut fields = Fields::from([
            ("container".into(), Value::RecordRef(root.clone())),
            ("ordinal".into(), Value::U64(i as u64)),
            (
                "entry_kind".into(),
                text(if directory {
                    "directory"
                } else if symlink {
                    "symlink"
                } else {
                    "file"
                }),
            ),
        ]);
        named(&mut fields, &name);
        if let Ok(path) = std::str::from_utf8(&name) {
            if let Some(bundle) = bundle_path(path) {
                fields.insert("bundle_path".into(), text(bundle));
            }
        }
        if directory {
            ensure!(member.size() == 0, "ZIP directory contains payload");
            inv.row("ContainerEntry", i.to_string(), fields)?;
            continue;
        }
        let size = member.size();
        expanded = expanded
            .checked_add(size)
            .context("package expansion overflow")?;
        ensure!(
            size <= MAX_IMAGE && expanded <= MAX_PACKAGE_EXPANSION,
            "package expansion exceeds native input limits"
        );
        let mut content = Vec::new();
        (&mut member).take(size + 1).read_to_end(&mut content)?;
        ensure!(content.len() as u64 == size, "inconsistent ZIP member size");
        let artifact = inv.artifact(&digest(&content), size)?;
        fields.insert("content".into(), Value::RecordRef(artifact.clone()));
        let entry = inv.row("ContainerEntry", i.to_string(), fields)?;
        let expected = if format == Format::Ipa {
            Format::MachO
        } else {
            Format::Elf
        };
        if !symlink
            && image_format(&content) == Some(expected)
            && !embedded_java_class(&name, &content)
        {
            let slices = image::analyze(inv, &content, &artifact, Some(&entry))
                .with_context(|| format!("invalid native image in ZIP member {i}"))?;
            images.extend(slices.into_iter().map(|image| (name.clone(), image)));
        }
    }
    if format == Format::Ipa {
        package_resolution::candidates(inv, &images)?;
    }
    inv.claim(
        "ContainerEntry",
        "central-directory occurrences in selected package",
        Coverage::Complete,
    );
    Ok(images.into_iter().map(|(_, image)| image).collect())
}
fn read_input(path: &Path) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "expected a regular native input file"
    );
    ensure!(
        file.metadata()?.len() <= MAX_IMAGE,
        "native input exceeds 512 MiB"
    );
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_IMAGE,
        "native input exceeds 512 MiB"
    );
    Ok(bytes)
}
/// Populate a fresh staging directory. The CLI publishes it only after the fact writer validates the references.
pub fn build(format: Format, input: &Path, debug_path: Option<&Path>, stage: &Path) -> Result<()> {
    let path = input.canonicalize()?;
    let bytes = read_input(&path)?;
    let debug = debug_path
        .map(|p| -> Result<_> {
            ensure!(
                matches!(format, Format::MachO | Format::Ipa),
                "debug-image requires Mach-O or IPA input"
            );
            let path = p.canonicalize()?;
            let data = read_input(&path)?;
            let digest = digest(&data);
            Ok((path, data, digest))
        })
        .transpose()?;
    let content = digest(&bytes);
    let mut hash = Sha256::new();
    hash.update(b"graphite-native/input/v1\0");
    hash.update(env!("CARGO_PKG_VERSION"));
    hash.update([0]);
    hash.update(format.name());
    hash.update([0]);
    hash.update(content.as_bytes());
    hash.update([0]);
    hash.update(path.as_os_str().as_encoded_bytes());
    if let Some((path, _, digest)) = &debug {
        hash.update([0]);
        hash.update(digest);
        hash.update([0]);
        hash.update(path.as_os_str().as_encoded_bytes());
    }
    let scope = format!("graphite-native-v1:{}", hex(&hash.finalize()));
    let mut inventory = Inventory::new(scope.clone())?;
    let root = inventory.artifact(&content, bytes.len() as u64)?;
    let images = match format {
        Format::Ipa | Format::Apk => package(&mut inventory, format, &bytes, &root)?,
        _ => {
            ensure!(
                image_format(&bytes) == Some(format),
                "input bytes do not match {}",
                format.name()
            );
            image::analyze(&mut inventory, &bytes, &root, None)?
        }
    };
    let mut inputs = vec![format!("sha256:{content}")];
    let mut options = BTreeMap::from([
        ("format".into(), format.name().into()),
        ("call_analysis".into(), "not_run".into()),
        ("source_mapping".into(), "not_run".into()),
        (
            "input_path_hex".into(),
            hex(path.as_os_str().as_encoded_bytes()),
        ),
    ]);
    if let Some((path, bytes, digest)) = debug {
        let artifact = inventory.artifact(&digest, bytes.len() as u64)?;
        debug::supplement(&mut inventory, &bytes, &artifact, &images)?;
        inputs.push(format!("sha256:{digest}"));
        options.insert(
            "debug_path_hex".into(),
            hex(path.as_os_str().as_encoded_bytes()),
        );
    }
    let run = RunProvenance {
        run_id: Some(scope),
        producer: Some("graphite-native".into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        inputs: Some(inputs),
        options: Some(options),
    };
    inventory.save(stage, run)
}
