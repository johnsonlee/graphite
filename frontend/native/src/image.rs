//! Read Go linker metadata without running the program or interpreting its symbols as types.
use object::{
    Architecture, BinaryFormat, File, Object, ObjectKind, ObjectSection, ReadRef, SectionKind,
};
use std::cell::Cell;
use std::ops::Range;

const BUILD_MAGIC: &[u8] = b"\xff Go buildinf:";
// cmd/go/internal/modload frames runtime.modinfo with these two 16-byte sentinels.
const MOD_START: &[u8] = b"\x30\x77\xaf\x0c\x92\x74\x08\x02\x41\xe1\xc1\x07\xe6\xd6\x18\xe6";
const MOD_END: &[u8] = b"\xf9\x32\x43\x31\x86\x18\x20\x72\x00\x82\x42\x10\x41\x16\xd8\xf2";

pub(crate) struct Module<'a> {
    pub(crate) path: &'a str,
    pub(crate) version: Option<&'a str>,
    pub(crate) main: bool,
    pub(crate) replacement: Option<&'a str>,
    pub(crate) replacement_version: Option<&'a str>,
}

pub(crate) struct Image<'a> {
    pub(crate) format: &'static str,
    pub(crate) arch: &'static str,
    pub(crate) text_start: u64,
    pub(crate) text: &'a [u8],
    pub(crate) module_data: Option<&'a [u8]>,
    pub(crate) no_swiss_map: Option<bool>,
    pub(crate) pcln: &'a [u8],
    pub(crate) version: &'a str,
    pub(crate) path: Option<&'a str>,
    pub(crate) modules: Vec<Module<'a>>,
    pub(crate) typelinks: Option<&'a [u8]>,
    pub(crate) types_start: Option<u64>,
    pub(crate) itablinks: Option<&'a [u8]>,
    regions: Vec<Region<'a>>,
}

struct Region<'a> {
    address: u64,
    bytes: &'a [u8],
    writable: bool,
}

impl<'a> Image<'a> {
    /// Only file-backed bytes within one mapped section. Addresses include the PE image base.
    pub(crate) fn read(&self, address: u64, length: usize) -> Option<&'a [u8]> {
        let i = self.regions.partition_point(|r| r.address <= address);
        let region = self.regions.get(i.checked_sub(1)?)?;
        let offset = usize::try_from(address - region.address).ok()?;
        region.bytes.get(offset..)?.get(..length)
    }
}

fn regions<'a>(file: &File<'a>) -> Result<Vec<Region<'a>>, String> {
    let mut result = Vec::new();
    for section in file.sections() {
        let kind = section.kind();
        if !matches!(
            kind,
            SectionKind::Text
                | SectionKind::Data
                | SectionKind::ReadOnlyData
                | SectionKind::ReadOnlyString
        ) {
            continue;
        }
        let bytes = section.data().map_err(|err| err.to_string())?;
        if !bytes.is_empty() {
            result.push(Region {
                address: section.address(),
                bytes,
                writable: kind == SectionKind::Data,
            });
        }
    }
    result.sort_unstable_by_key(|region| region.address);
    let mut end = 0;
    for region in &result {
        if region.address < end {
            return Err("overlapping native sections".into());
        }
        end = region
            .address
            .checked_add(region.bytes.len() as u64)
            .ok_or("native section address overflow")?;
    }
    Ok(result)
}

/// Go 1.18+ stores two uvarint-prefixed strings inline after the linker header.
/// A declared length never causes an allocation.
fn take_string<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], &'static str> {
    let mut len = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, tail) = input
            .split_first()
            .ok_or("truncated Go build info length")?;
        *input = tail;
        if shift == 63 && byte > 1 {
            return Err("Go build info length overflow");
        }
        len |= u64::from(byte & 0x7f) << shift;
        if byte < 128 {
            let len = usize::try_from(len).map_err(|_| "Go build info length overflow")?;
            let (value, rest) = input
                .split_at_checked(len)
                .ok_or("truncated Go build info string")?;
            *input = rest;
            return Ok(value);
        }
    }
    Err("invalid Go build info length")
}

struct Build<'a> {
    no_swiss_map: Option<bool>,
    version: &'a str,
    path: Option<&'a str>,
    modules: Vec<Module<'a>>,
}

fn build_info(header: &[u8]) -> Result<Build<'_>, &'static str> {
    if !header.starts_with(BUILD_MAGIC) || header.get(14..16) != Some(&[8, 2]) {
        return Err("expected Go 1.18+ little-endian 64-bit build info");
    }
    let mut data = header.get(32..).ok_or("truncated Go build info header")?;
    let version = std::str::from_utf8(take_string(&mut data)?)
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or("invalid Go toolchain version")?;
    let mut build = Build {
        no_swiss_map: Some(false),
        version,
        path: None,
        modules: Vec::new(),
    };
    let payload = take_string(&mut data)?;
    if payload.is_empty() {
        return Ok(build);
    }
    let payload = payload
        .strip_prefix(MOD_START)
        .and_then(|s| s.strip_suffix(MOD_END))
        .ok_or("invalid Go module framing")?;
    let lines = std::str::from_utf8(payload).map_err(|_| "invalid UTF-8 in Go module info")?;
    if !lines.is_empty() && !lines.ends_with('\n') {
        return Err("truncated Go module info");
    }

    // runtime/debug.BuildInfo.String writes a replacement on the following line.
    let mut previous = None;
    let mut has_main = false;
    for line in lines.lines() {
        let last: Option<&mut Module<'_>> = previous.take();
        if let Some(flags) = line.strip_prefix("build\tGOEXPERIMENT=") {
            // internal/buildcfg applies flags in order. A quoted or otherwise
            // non-standard value cannot justify choosing a map layout.
            for flag in flags.split(',') {
                build.no_swiss_map = match (build.no_swiss_map, flag) {
                    (None, _) => None,
                    (_, "none" | "noswissmap") => Some(true),
                    (_, "swissmap") => Some(false),
                    (setting, _) if flag.bytes().all(|b| b.is_ascii_alphanumeric()) => setting,
                    _ => None,
                };
            }
            continue;
        }
        let mut fields = line.split('\t');
        let kind = fields.next().unwrap_or_default();
        if !matches!(kind, "path" | "mod" | "dep" | "=>") {
            continue;
        }
        let path = fields
            .next()
            .filter(|s| !s.is_empty())
            .ok_or("missing Go module path")?;
        if kind == "path" {
            if build.path.replace(path).is_some() || fields.next().is_some() {
                return Err("invalid Go command package path");
            }
            continue;
        }
        let version = fields.next().ok_or("missing Go module version")?;
        let version = (!version.is_empty()).then_some(version);
        let sum = fields.next();
        if fields.next().is_some() || (kind == "=>" && sum.is_none()) {
            return Err("invalid Go module columns");
        }
        if kind == "=>" {
            let module = last.ok_or("Go replacement without a preceding module")?;
            module.replacement = Some(path);
            module.replacement_version = version;
        } else {
            let main = kind == "mod";
            if main && has_main {
                return Err("duplicate main Go module");
            }
            has_main |= main;
            build.modules.push(Module {
                main,
                path,
                version,
                replacement: None,
                replacement_version: None,
            });
            previous = build.modules.last_mut();
        }
    }
    Ok(build)
}

// The Go linker emits a dedicated section on ELF and Mach-O. PE keeps the
// 16-byte-aligned blob near the beginning of initialized writable data.
const HEADER_PROBE: u64 = 64 * 1024;

fn build_header<'a, R: ReadRef<'a>>(file: &File<'a, R>, data: R, limit: u64) -> Option<&'a [u8]> {
    let name = match file.format() {
        BinaryFormat::Elf => ".go.buildinfo",
        BinaryFormat::MachO => "__go_buildinfo",
        BinaryFormat::Pe => ".data",
        _ => return None,
    };
    let (start, size) = file.section_by_name(name)?.file_range()?;
    let bytes = data.read_bytes_at(start, size.min(limit)).ok()?;
    let offset = (0..bytes.len().min(HEADER_PROBE as usize))
        .step_by(16)
        .find(|i| bytes[*i..].starts_with(BUILD_MAGIC))?;
    Some(&bytes[offset..])
}

// ReadCache retains every block it reads. Bound metadata requests as well as
// the build-info probe: even symbol table sizes come from untrusted input.
// This limit applies to automatic selection only, never to --lang go.
#[derive(Clone, Copy)]
struct Probe<'a, R> {
    data: R,
    remaining: &'a Cell<u64>,
}

impl<'a, R: ReadRef<'a>> ReadRef<'a> for Probe<'_, R> {
    fn len(self) -> Result<u64, ()> {
        self.data.len()
    }

    fn read_bytes_at(self, offset: u64, size: u64) -> Result<&'a [u8], ()> {
        self.remaining
            .set(self.remaining.get().checked_sub(size).ok_or(())?);
        self.data.read_bytes_at(offset, size)
    }

    fn read_bytes_at_until(self, range: Range<u64>, delimiter: u8) -> Result<&'a [u8], ()> {
        // Only section names are needed. ReadCache itself limits strings to 4 KiB.
        let len = range.end.checked_sub(range.start).ok_or(())?.min(4096);
        let bytes = self.read_bytes_at(range.start, len)?;
        let end = bytes.iter().position(|&b| b == delimiter).ok_or(())?;
        Ok(&bytes[..end])
    }
}

pub(crate) fn recognizes<'a>(data: impl ReadRef<'a>) -> bool {
    let remaining = Cell::new(64 * 1024 * 1024);
    let probe = Probe {
        data,
        remaining: &remaining,
    };
    File::parse(probe).is_ok_and(|file| build_header(&file, probe, HEADER_PROBE).is_some())
}

fn pc_table<'a>(file: &File<'a>, text: Range<u64>) -> Result<(u64, &'a [u8]), String> {
    // PE and externally linked PIEs can combine the PC table with other data.
    // Match pcHeader, including its runtime.text relocation, on word boundaries.
    const HEADER_SIZE: usize = 8 + 8 * 8;
    let quantum = if file.architecture() == Architecture::Aarch64 {
        4
    } else {
        1
    };
    for name in [
        ".gopclntab",
        ".data.rel.ro.gopclntab",
        ".rdata",
        ".data.rel.ro",
        ".rodata",
    ] {
        let Some(section) = file.section_by_name(name) else {
            continue;
        };
        let bytes = section.data().map_err(|err| err.to_string())?;
        let Some(last) = bytes.len().checked_sub(HEADER_SIZE) else {
            continue;
        };
        for offset in (0..=last).step_by(8) {
            let pc = &bytes[offset..];
            if !matches!(pc[0], 0xf0 | 0xf1) || pc[1..8] != [255, 255, 255, 0, 0, quantum, 8] {
                continue;
            }
            let start = u64::from_le_bytes(pc[24..32].try_into().unwrap());
            // Newer linkers leave the runtime.text relocation word zero.
            // Mach-O chained fixups can also leave a relative offset here.
            if start == 0 || text.contains(&start) || name == ".gopclntab" {
                let address = section
                    .address()
                    .checked_add(offset as u64)
                    .ok_or("Go PC table address overflow")?;
                return Ok((address, pc));
            }
        }
    }
    Err("missing or invalid Go 1.18+ PC table".into())
}

// The first words of runtime.moduledata identify the PC header and the
// function name table. Require both addresses before using the text anchor.
// Chained pointers and unsupported layouts leave type metadata unavailable.
fn module_data<'a>(
    regions: &[Region<'a>],
    pc_address: u64,
    pc: &[u8],
    text: Range<u64>,
) -> Option<(&'a [u8], u64)> {
    let marker = pc_address.to_le_bytes();
    let names = pc_address.checked_add(u64::from_le_bytes(pc[32..40].try_into().ok()?))?;
    for region in regions.iter().filter(|r| r.writable) {
        for (i, word) in region.bytes.as_chunks::<8>().0.iter().enumerate() {
            if *word != marker {
                continue;
            }
            let Some(m) = region.bytes[i * 8..].get(..51 * 8) else {
                break;
            };
            let entry = u64::from_le_bytes(m[22 * 8..23 * 8].try_into().ok()?);
            if m[8..16] == names.to_le_bytes() && text.contains(&entry) {
                return Some((m, entry));
            }
        }
    }
    None
}

pub(crate) fn parse(data: &[u8]) -> Result<Image<'_>, String> {
    let file = File::parse(data).map_err(|err| format!("invalid native image: {err}"))?;
    if !file.is_64()
        || !file.is_little_endian()
        || !matches!(file.kind(), ObjectKind::Executable | ObjectKind::Dynamic)
    {
        return Err("expected a 64-bit little-endian executable image".into());
    }
    let format = match file.format() {
        BinaryFormat::Elf => "elf",
        BinaryFormat::MachO => "macho",
        BinaryFormat::Pe => "pe",
        _ => return Err("expected ELF, Mach-O or PE".into()),
    };
    let arch = match file.architecture() {
        Architecture::X86_64 => "amd64",
        Architecture::Aarch64 => "arm64",
        _ => return Err("expected Go amd64 or arm64".into()),
    };
    let header = build_header(&file, data, u64::MAX).ok_or("missing Go build info")?;
    let build = build_info(header)?;
    let regions = regions(&file)?;
    let code = file
        .section_by_name(".text")
        .filter(|section| section.kind() == SectionKind::Text)
        .ok_or("missing executable text section")?;
    let bytes = code.data().map_err(|err| err.to_string())?;
    let end = code
        .address()
        .checked_add(bytes.len() as u64)
        .ok_or("native text address overflow")?;
    let range = code.address()..end;
    let (pcln_start, pcln) = pc_table(&file, range.clone())?;
    // External linkers may place other code before runtime.text. Like
    // debug/gosym, fall back to the section if the header is unrelocated.
    let module = module_data(&regions, pcln_start, pcln, range.clone());
    let header_text = u64::from_le_bytes(pcln[24..32].try_into().unwrap());
    let text_start = match module {
        Some((_, address)) => address,
        None if range.contains(&header_text) => header_text,
        None => code.address(),
    };
    let text = &bytes[(text_start - code.address()) as usize..];

    let links = |name, relro| {
        file.section_by_name(name)
            .or_else(|| file.section_by_name(relro))
    };
    let types = links(".typelink", ".data.rel.ro.typelink");
    // In a Go-linked image runtime.types starts the read-only data section
    // immediately before typelink. Mach-O can contain *two* __rodata sections.
    let types_start = types.as_ref().and_then(|links| {
        file.sections()
            .filter(|s| matches!(s.name(), Ok(".rodata" | "__rodata" | ".data.rel.ro")))
            .filter(|s| s.address() < links.address())
            .max_by_key(|s| s.address())
            .map(|s| s.address())
    });
    let typelinks = types.and_then(|s| s.data().ok());
    let itablinks = links(".itablink", ".data.rel.ro.itablink").and_then(|s| s.data().ok());
    Ok(Image {
        format,
        arch,
        text_start,
        text,
        module_data: module.map(|m| m.0),
        no_swiss_map: build.no_swiss_map,
        pcln,
        path: build.path,
        modules: build.modules,
        version: build.version,
        types_start,
        typelinks,
        itablinks,
        regions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(lines: &str) -> Vec<u8> {
        let mut bytes = BUILD_MAGIC.to_vec();
        bytes.extend([8, 2]);
        bytes.resize(32, 0);
        bytes.extend(b"\x08go1.22.0");
        let len = lines.len() + 32;
        assert!(len < 16384);
        if len >= 128 {
            bytes.push(len as u8 | 0x80);
            bytes.push((len >> 7) as u8);
        } else {
            bytes.push(len as u8);
        }
        bytes.extend(MOD_START);
        bytes.extend(lines.as_bytes());
        bytes.extend(MOD_END);
        bytes
    }

    #[test]
    fn build_info_preserves_main_dependency_and_local_replacement() {
        let bytes = header(concat!(
            "path\texample.org/shop/cmd/server\n",
            "mod\texample.org/shop\t(devel)\t\n",
            "dep\texample.org/pay\tv1.2.3\n",
            "=>\t../pay\t(devel)\t\n\n",
            "dep\texample.org/orders\tv2.0.0\th1:abc\n",
            "build\tGOOS=linux\n",
        ));
        let build = build_info(&bytes).unwrap();
        assert_eq!(build.version, "go1.22.0");
        assert_eq!(build.path, Some("example.org/shop/cmd/server"));
        assert_eq!(build.modules.len(), 3);
        let main = &build.modules[0];
        assert!(main.main);
        assert_eq!(main.path, "example.org/shop");
        assert_eq!(main.version, Some("(devel)"));
        assert_eq!(main.replacement, None);
        let dep = &build.modules[1];
        assert!(!dep.main);
        assert_eq!(dep.path, "example.org/pay");
        assert_eq!(dep.version, Some("v1.2.3"));
        assert_eq!(dep.replacement, Some("../pay"));
        assert_eq!(dep.replacement_version, Some("(devel)"));
        assert_eq!(build.modules[2].replacement, None);
    }

    #[test]
    fn no_module_does_not_create_a_declaration() {
        let bytes = header("path\tcmd/gofmt\n");
        let build = build_info(&bytes).unwrap();
        assert_eq!(build.path, Some("cmd/gofmt"));
        assert!(build.modules.is_empty());
        assert!(!recognizes(&bytes[..]));
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn go_experiment_overrides_are_ordered_and_layout_uncertainty_is_preserved() {
        let layout = |lines: &str| build_info(&header(lines)).unwrap().no_swiss_map;
        assert_eq!(layout("path\tcmd/go\n"), Some(false));
        assert_eq!(layout("build\tGOEXPERIMENT=noswissmap\n"), Some(true));
        assert_eq!(layout("build\tGOEXPERIMENT=none,swissmap\n"), Some(false));
        assert_eq!(layout("build\tGOEXPERIMENT=swissmap,none\n"), Some(true));
        assert_eq!(layout("build\tGOEXPERIMENT=\"noswissmap\"\n"), None);
    }

    #[test]
    fn probe_bounds_cumulative_metadata_reads() {
        let remaining = Cell::new(5);
        let probe = Probe {
            data: &b"foo\0bar"[..],
            remaining: &remaining,
        };
        assert_eq!(probe.read_bytes_at_until(0..4, 0), Ok(&b"foo"[..]));
        assert_eq!(probe.read_bytes_at(4, u64::MAX), Err(()));
        assert_eq!(probe.read_bytes_at(4, 1), Ok(&b"b"[..]));
        assert_eq!(probe.read_bytes_at(5, 1), Err(()));
    }

    #[test]
    fn malformed_and_truncated_build_info_is_rejected() {
        let mut bytes = header("path\tcmd/example\n");
        for end in 0..bytes.len() {
            assert!(build_info(&bytes[..end]).is_err());
        }
        *bytes.last_mut().unwrap() ^= 1;
        assert!(build_info(&bytes).is_err());
        assert!(build_info(&header("=>\t./client\t(devel)\t\n")).is_err());
        assert!(build_info(&header("dep\tmissing-version\n")).is_err());
        assert!(build_info(&header("mod\ta\tv1\nmod\tb\tv1\n")).is_err());
        assert!(take_string(&mut &[0xff; 10][..]).is_err());
        assert!(take_string(&mut &[0xff, 0xff, 0x01][..]).is_err());
    }
}
