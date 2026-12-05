use crate::facts::{hex, named, text, Fields, Inventory};
use crate::package_resolution::{self, LoaderImage, NamedRef};
use anyhow::{bail, ensure, Result};
use graphite_schema::{Coverage, RecordRef, Value};
use object::read::macho::{FatArch, MachHeader, MachOFatFile32, MachOFatFile64};
use object::{
    BinaryFormat, ExportTarget, File, FileKind, ImportLibraryFlags, NameOrOrdinal, Object,
    ObjectKind, ObjectSection, ObjectSymbol, Relocation, RelocationFlags, RelocationTarget,
    SectionFlags,
};

pub(crate) fn analyze(
    inv: &mut Inventory,
    bytes: &[u8],
    artifact: &RecordRef,
    entry: Option<&RecordRef>,
) -> Result<Vec<LoaderImage>> {
    let slices = slices(bytes)?;
    inv.expect("Image", slices.len());
    let mut images = Vec::new();
    for (i, slice) in slices.into_iter().enumerate() {
        images.extend(thin(
            inv,
            slice.bytes,
            artifact,
            entry,
            i,
            slice.offset,
            slice.cpu,
        )?);
    }
    Ok(images)
}

pub(crate) struct Slice<'a> {
    pub offset: u64,
    pub bytes: &'a [u8],
    pub cpu: Option<(u32, u32)>,
}
pub(crate) fn slices(bytes: &[u8]) -> Result<Vec<Slice<'_>>> {
    match FileKind::parse(bytes)? {
        FileKind::MachOFat32 => fat(bytes, MachOFatFile32::parse(bytes)?.arches()),
        FileKind::MachOFat64 => fat(bytes, MachOFatFile64::parse(bytes)?.arches()),
        _ => Ok(vec![Slice {
            offset: 0,
            bytes,
            cpu: None,
        }]),
    }
}
fn fat<'a, A: FatArch>(bytes: &'a [u8], arches: &[A]) -> Result<Vec<Slice<'a>>> {
    ensure!(
        !arches.is_empty() && arches.len() <= 4096,
        "invalid or unsupported Mach-O slice count"
    );
    let table_end = 8 + std::mem::size_of_val(arches) as u64;
    let mut ranges = Vec::new();
    let mut images = Vec::new();
    for arch in arches {
        let (offset, len) = arch.file_range();
        let end = offset
            .checked_add(len)
            .filter(|end| *end <= bytes.len() as u64)
            .ok_or_else(|| anyhow::anyhow!("invalid Mach-O slice range"))?;
        ensure!(
            offset >= table_end && len > 0,
            "Mach-O slice overlaps its header or is empty"
        );
        ranges.push((offset, end));
        images.push(Slice {
            offset,
            bytes: arch.data(bytes)?,
            cpu: Some((arch.cputype().0, arch.cpusubtype().0)),
        });
    }
    ranges.sort_unstable();
    ensure!(
        ranges.windows(2).all(|w| w[0].1 <= w[1].0),
        "overlapping Mach-O architecture slices"
    );
    Ok(images)
}
fn image_fields(image: &RecordRef) -> Fields {
    Fields::from([("image".into(), Value::RecordRef(image.clone()))])
}
fn thin(
    inv: &mut Inventory,
    bytes: &[u8],
    artifact: &RecordRef,
    entry: Option<&RecordRef>,
    idx: usize,
    start: u64,
    arch: Option<(u32, u32)>,
) -> Result<Option<LoaderImage>> {
    let file = File::parse(bytes)?;
    match &file {
        File::Elf32(f) => crate::elf::validate_tables(f, bytes.len() as u64)?,
        File::Elf64(f) => crate::elf::validate_tables(f, bytes.len() as u64)?,
        File::MachO32(f) => validate_macho(f)?,
        File::MachO64(f) => validate_macho(f)?,
        _ => bail!("unsupported native image format"),
    }
    let cpu = match &file {
        File::MachO32(m) => Some((
            m.macho_header().cputype(m.endian()).0,
            m.macho_header().cpusubtype(m.endian()).0,
        )),
        File::MachO64(m) => Some((
            m.macho_header().cputype(m.endian()).0,
            m.macho_header().cpusubtype(m.endian()).0,
        )),
        _ => None,
    };
    if let Some(expected) = arch {
        ensure!(
            cpu == Some(expected),
            "Mach-O slice disagrees with its fat header"
        );
    }
    let key = format!("{}/{}", entry.map_or("standalone", |r| r.id.as_str()), idx);
    let mut roles = Fields::from([
        ("artifact".into(), Value::RecordRef(artifact.clone())),
        ("slice_index".into(), Value::U64(idx as u64)),
        ("slice_offset".into(), Value::U64(start)),
        ("slice_size".into(), Value::U64(bytes.len() as u64)),
        (
            "architecture".into(),
            text(format!("{:?}", file.architecture())),
        ),
        ("kind".into(), text(format!("{:?}", file.kind()))),
        (
            "format".into(),
            text(if file.format() == BinaryFormat::Elf {
                "elf"
            } else {
                "macho"
            }),
        ),
    ]);
    if let Some((kind, subtype)) = cpu {
        roles.insert("cpu_type".into(), Value::U32(kind));
        roles.insert("cpu_subtype".into(), Value::U32(subtype));
    }
    if let Some(entry) = entry {
        roles.insert("entry".into(), Value::RecordRef(entry.clone()));
    }
    if let Some(uuid) = file.mach_uuid()? {
        roles.insert("uuid".into(), text(hex(&uuid)));
    }
    if let Some(build_id) = file.build_id()? {
        roles.insert("build_id".into(), text(hex(build_id)));
    }
    let image = inv.row("Image", key, roles)?;
    sections(inv, &image, &file, bytes.len() as u64)?;
    symbols(inv, &image, &file)?;
    let requests = linker(inv, &image, &file, bytes)?;
    Ok(match file {
        File::MachO32(m) => Some(package_resolution::macho(inv, &image, &m, requests)?),
        File::MachO64(m) => Some(package_resolution::macho(inv, &image, &m, requests)?),
        _ => None,
    })
}
fn allocated(section: &object::Section<'_, '_>, linked: bool) -> bool {
    linked
        && match section.flags() {
            SectionFlags::Elf { sh_flags, .. } => sh_flags.0 & object::elf::SHF_ALLOC.0 != 0,
            SectionFlags::MachO { .. } => section.segment_name().ok() != Some(Some("__DWARF")),
            _ => false,
        }
}
fn sections(inv: &mut Inventory, image: &RecordRef, file: &File<'_>, len: u64) -> Result<()> {
    let linked = matches!(file.kind(), ObjectKind::Executable | ObjectKind::Dynamic);
    inv.expect("Section", file.sections().count());
    for section in file.sections() {
        let index = section.index().0;
        let mut roles = image_fields(image);
        named(&mut roles, section.name_bytes()?);
        roles.insert("index".into(), Value::U64(index as u64));
        roles.insert("kind".into(), text(format!("{:?}", section.kind())));
        roles.insert("size".into(), Value::U64(section.size()));
        if let Some((pos, size)) = section.file_range() {
            ensure!(
                pos.checked_add(size).is_some_and(|end| end <= len),
                "section extends beyond image"
            );
            roles.insert("file_offset".into(), Value::U64(pos));
            roles.insert("file_size".into(), Value::U64(size));
        }
        let address = allocated(&section, linked).then(|| section.address());
        if let Some(base) = address {
            roles.insert("image_address".into(), Value::U64(base));
        }
        let owner = inv.row("Section", format!("{}/s{index}", image.id), roles)?;
        inv.expect("Relocation", section.relocations().count());
        for (seq, (raw, rel)) in section.relocations().enumerate() {
            let offset = if linked && file.format() == BinaryFormat::Elf {
                raw.checked_sub(section.address())
                    .ok_or_else(|| anyhow::anyhow!("relocation precedes target section"))?
            } else {
                raw
            };
            let mut fields = image_fields(image);
            ensure!(offset < section.size(), "relocation outside section");
            fields.insert("section".into(), Value::RecordRef(owner.clone()));
            fields.insert("section_offset".into(), Value::U64(offset));
            if let Some((base, _)) = section.file_range().filter(|(_, size)| offset < *size) {
                fields.insert("file_offset".into(), Value::U64(base + offset));
            }
            if let Some(va) = address {
                fields.insert(
                    "image_address".into(),
                    Value::U64(
                        va.checked_add(offset)
                            .ok_or_else(|| anyhow::anyhow!("relocation address overflow"))?,
                    ),
                );
            }
            relocation(
                inv,
                image,
                format!("{}/r{seq}", owner.id),
                fields,
                &rel,
                "static",
            )?;
        }
    }
    if let Some(dynamic) = file.dynamic_relocations() {
        for (seq, (va, rel)) in dynamic.enumerate() {
            inv.expect("Relocation", 1);
            let mut fields = image_fields(image);
            fields.insert("image_address".into(), Value::U64(va));
            relocation(
                inv,
                image,
                format!("{}/dyn{seq}", image.id),
                fields,
                &rel,
                "dynamic",
            )?;
        }
    }
    inv.claim(
        "Section",
        &format!("section headers in {}", image.id),
        Coverage::Complete,
    );
    inv.claim("Relocation",&format!("relocations in {}",image.id),Coverage::Partial{gaps:vec!["Only section relocations and ELF dynamic relocations exposed by the object reader are enumerated. Packed fixups and instruction references are outside this extraction.".into()]});
    Ok(())
}
fn relocation(
    inv: &mut Inventory,
    image: &RecordRef,
    key: String,
    mut fields: Fields,
    r: &Relocation,
    table: &str,
) -> Result<()> {
    let number = match r.flags() {
        RelocationFlags::Elf { r_type } => r_type.0,
        RelocationFlags::MachO { r_type, .. } => u32::from(r_type.0),
        _ => bail!("unsupported relocation flags"),
    };
    fields.insert("native_type".into(), Value::U32(number));
    fields.insert("addend".into(), Value::I64(r.addend()));
    fields.insert(
        "implicit_addend".into(),
        Value::Bool(r.has_implicit_addend()),
    );
    if let Some(symbol) = r.subtractor() {
        fields.insert(
            "subtractor".into(),
            Value::RecordRef(inv.reference("Symbol", format!("{}/{table}{}", image.id, symbol.0))),
        );
    }
    match r.target() {
        RelocationTarget::Symbol(idx) => {
            fields.insert("target_kind".into(), text("symbol"));
            fields.insert(
                "target_symbol".into(),
                Value::RecordRef(inv.reference("Symbol", format!("{}/{table}{}", image.id, idx.0))),
            );
        }
        RelocationTarget::Section(idx) => {
            fields.insert("target_kind".into(), text("section"));
            fields.insert(
                "target_section".into(),
                Value::RecordRef(inv.reference("Section", format!("{}/s{}", image.id, idx.0))),
            );
        }
        RelocationTarget::Absolute => {
            fields.insert("target_kind".into(), text("absolute"));
        }
        _ => bail!("unknown relocation target"),
    }
    inv.row("Relocation", key, fields)?;
    Ok(())
}
fn symbols(inv: &mut Inventory, image: &RecordRef, file: &File<'_>) -> Result<()> {
    inv.expect(
        "Symbol",
        file.symbols().count() + file.dynamic_symbols().count(),
    );
    let mut observed_static = false;
    for (table, items) in [
        ("static", file.symbols()),
        ("dynamic", file.dynamic_symbols()),
    ] {
        for symbol in items {
            let mut fields = image_fields(image);
            let i = symbol.index().0;
            named(&mut fields, symbol.name_bytes()?);
            fields.insert("index".into(), Value::U64(i as u64));
            fields.insert("table".into(), text(table));
            fields.insert("kind".into(), text(format!("{:?}", symbol.kind())));
            fields.insert("scope".into(), text(format!("{:?}", symbol.scope())));
            fields.insert("weak".into(), Value::Bool(symbol.is_weak()));
            match symbol.flags() {
                object::SymbolFlags::Elf { st_info, st_other } => {
                    fields.insert("elf_info".into(), Value::U32(st_info.0.into()));
                    fields.insert("elf_other".into(), Value::U32(st_other.0.into()));
                }
                object::SymbolFlags::MachO { n_type, n_desc } => {
                    fields.insert("macho_type".into(), Value::U32(n_type.0.into()));
                    fields.insert("macho_desc".into(), Value::U32(n_desc.0.into()));
                }
                _ => bail!("unsupported native symbol flags"),
            }
            fields.insert("undefined".into(), Value::Bool(symbol.is_undefined()));
            if let Some(idx) = symbol.section_index() {
                fields.insert(
                    "section".into(),
                    Value::RecordRef(inv.reference("Section", format!("{}/s{}", image.id, idx.0))),
                );
            }
            inv.row("Symbol", format!("{}/{table}{i}", image.id), fields)?;
            observed_static |= table == "static";
        }
    }
    let coverage = if observed_static {
        Coverage::Partial{gaps:vec!["Only symbols retained in the input tables are visible; stripped local names are unavailable.".into()]}
    } else {
        Coverage::Unknown
    };
    inv.claim(
        "Symbol",
        &format!("original symbol names in {}", image.id),
        coverage,
    );
    Ok(())
}
fn linker(
    inv: &mut Inventory,
    image: &RecordRef,
    file: &File<'_>,
    bytes: &[u8],
) -> Result<Vec<NamedRef>> {
    let mut requests = Vec::new();
    let needed = match file {
        File::Elf32(elf) => crate::elf::needed(elf, bytes)?,
        File::Elf64(elf) => crate::elf::needed(elf, bytes)?,
        _ => None,
    };
    if let Some(names) = needed {
        inv.expect("LibraryRequest", names.len());
        for (i, name) in names.iter().enumerate() {
            let mut fields = image_fields(image);
            named(&mut fields, name);
            fields.insert("command".into(), text("DT_NEEDED"));
            inv.row("LibraryRequest", format!("{}/needed{i}", image.id), fields)?;
        }
    } else {
        for (index, item) in file.import_libraries()?.enumerate() {
            inv.expect("LibraryRequest", 1);
            let item = item?;
            let mut fields = image_fields(image);
            named(&mut fields, item.name());
            let cmd = match item.flags() {
                ImportLibraryFlags::MachO { cmd, .. } => format!("LC:0x{:x}", cmd.0),
                ImportLibraryFlags::None => "DT_NEEDED".into(),
                _ => bail!("unsupported import library flags"),
            };
            fields.insert("command".into(), text(cmd));
            let request = inv.row(
                "LibraryRequest",
                format!("{}/needed{index}", image.id),
                fields,
            )?;
            requests.push((item.name().to_vec(), request));
        }
    }
    inv.claim(
        "LibraryRequest",
        &format!("declared load dependencies in {}", image.id),
        Coverage::Complete,
    );
    for (index, item) in file.imports()?.enumerate() {
        inv.expect("Import", 1);
        let item = item?;
        let mut fields = image_fields(image);
        match item.name() {
            NameOrOrdinal::Name(s) => named(&mut fields, s),
            _ => bail!("unsupported import ordinal"),
        }
        if !item.library().is_empty() {
            fields.insert("library_hex".into(), text(hex(item.library())));
        }
        fields.insert("weak".into(), Value::Bool(item.is_weak()));
        inv.row("Import", format!("{}/import{index}", image.id), fields)?;
    }
    for (index, item) in file.exports()?.enumerate() {
        inv.expect("Export", 1);
        let item = item?;
        let mut fields = image_fields(image);
        match item.name() {
            NameOrOrdinal::Name(s) => named(&mut fields, s),
            _ => bail!("unsupported export ordinal"),
        }
        fields.insert("weak".into(), Value::Bool(item.is_weak()));
        let (kind, numeric) = match item.target() {
            ExportTarget::Address { address } => ("address", Some(("image_address", address))),
            ExportTarget::Absolute { value } => ("absolute", Some(("value", value))),
            ExportTarget::Tls { offset } => ("tls_offset", Some(("value", offset))),
            ExportTarget::TlvDescriptor { address } => {
                ("tlv_descriptor", Some(("image_address", address)))
            }
            ExportTarget::Resolver { resolver, .. } => {
                ("resolver", Some(("image_address", resolver)))
            }
            ExportTarget::Reexport { library, name } => {
                fields.insert("library_hex".into(), text(hex(library)));
                if let NameOrOrdinal::Name(name) = name {
                    fields.insert("target_name_hex".into(), text(hex(name)));
                }
                ("reexport", None)
            }
            _ => bail!("unsupported export target"),
        };
        if let Some((role, value)) = numeric {
            fields.insert(role.into(), Value::U64(value));
        }
        fields.insert("target_kind".into(), text(kind));
        inv.row("Export", format!("{}/export{index}", image.id), fields)?;
    }
    let available = file.format() == BinaryFormat::MachO || file.sections().next().is_some();
    for family in ["Import", "Export"] {
        inv.claim(
            family,
            &format!(
                "linker metadata exposed by the object reader in {}",
                image.id
            ),
            if available {
                Coverage::Complete
            } else {
                Coverage::Unknown
            },
        );
    }
    Ok(requests)
}

pub(crate) fn validate_macho<H: MachHeader>(
    file: &object::read::macho::MachOFile<'_, H>,
) -> Result<()> {
    use object::read::macho::Section;
    // The unified iterator treats malformed relocation arrays as empty.
    // A malformed load-command tail may also be skipped by the unified parser.
    for command in file.macho_load_commands()? {
        command?.variant()?;
    }
    for section in file.sections() {
        section
            .macho_section()
            .relocations(file.endian(), file.data())?;
    }
    Ok(())
}
