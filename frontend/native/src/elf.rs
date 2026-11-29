//! DT_NEEDED is a loader fact. Section headers are optional in an executable,
//! so prefer PT_DYNAMIC and map its virtual string-table address through PT_LOAD.
use anyhow::{bail, ensure, Context, Result};
use object::elf;
use object::read::elf::{Dyn, ElfFile, FileHeader, ProgramHeader};

pub(crate) fn needed<'a, H: FileHeader>(
    file: &ElfFile<'a, H>,
    bytes: &'a [u8],
) -> Result<Option<Vec<&'a [u8]>>> {
    let e = file.endian();
    let segments = file.elf_program_headers();
    let mut dynamics = segments.iter().filter(|s| s.p_type(e) == elf::PT_DYNAMIC);
    let Some(segment) = dynamics.next() else {
        return Ok(None);
    };
    ensure!(dynamics.next().is_none(), "multiple ELF dynamic segments");
    let entries = segment
        .dynamic(e, bytes)?
        .context("missing dynamic entries")?;
    let end = entries
        .iter()
        .position(|d| d.d_tag(e) == elf::DT_NULL)
        .context("unterminated ELF dynamic table")?;
    let mut offsets = Vec::new();
    let mut base = None;
    let mut size = None;
    for d in &entries[..end] {
        let value = d.d_val(e).into();
        match d.d_tag(e) {
            elf::DT_NEEDED => offsets.push(value),
            elf::DT_STRTAB => ensure!(base.replace(value).is_none(), "duplicate DT_STRTAB"),
            elf::DT_STRSZ => ensure!(size.replace(value).is_none(), "duplicate DT_STRSZ"),
            _ => (),
        }
    }
    if offsets.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let address = base.context("DT_NEEDED lacks DT_STRTAB")?;
    let length = size.context("DT_NEEDED lacks DT_STRSZ")?;
    let mut table = None;
    for seg in segments.iter().filter(|s| s.p_type(e) == elf::PT_LOAD) {
        let Some(data) = seg
            .data_range(e, bytes, address, length)
            .map_err(|_| anyhow::anyhow!("invalid ELF load segment"))?
        else {
            continue;
        };
        if let Some(previous) = table {
            if previous != data {
                bail!("ambiguous ELF string table address");
            }
        }
        table = Some(data);
    }
    let strings = table.context("DT_STRTAB has no file-backed mapping")?;
    let names = offsets
        .into_iter()
        .map(|offset| {
            let tail = strings
                .get(usize::try_from(offset)?..)
                .context("DT_NEEDED string offset outside table")?;
            let end = tail
                .iter()
                .position(|b| *b == 0)
                .context("unterminated DT_NEEDED string")?;
            Ok(&tail[..end])
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(names))
}

/// The object reader's relocation iterators can skip malformed arrays. Validate
/// the underlying fixed-width records before any complete table is advertised.
pub(crate) fn validate_tables<H: FileHeader>(file: &ElfFile<'_, H>, length: u64) -> Result<()> {
    use object::read::elf::SectionHeader;
    let endian = file.endian();
    for header in file.elf_section_table().iter() {
        let entry_width = match header.sh_type(endian) {
            elf::SHT_REL => std::mem::size_of::<H::Rel>(),
            elf::SHT_RELA => std::mem::size_of::<H::Rela>(),
            elf::SHT_SYMTAB | elf::SHT_DYNSYM => std::mem::size_of::<H::Sym>(),
            elf::SHT_DYNAMIC => std::mem::size_of::<H::Dyn>(),
            _ => continue,
        } as u64;
        ensure!(
            header.sh_entsize(endian).into() == entry_width
                && header.sh_size(endian).into() % entry_width == 0,
            "inconsistent fixed-width ELF table"
        );
    }
    for header in file.elf_program_headers() {
        let size = header.p_filesz(endian).into();
        ensure!(
            size == 0
                || header
                    .p_offset(endian)
                    .into()
                    .checked_add(size)
                    .is_some_and(|end| end <= length),
            "ELF segment exceeds image size"
        );
        if header.p_type(endian) == elf::PT_LOAD {
            ensure!(
                size <= header.p_memsz(endian).into(),
                "ELF segment file size exceeds memory size"
            );
        }
        if header.p_type(endian) == elf::PT_DYNAMIC {
            ensure!(
                size % std::mem::size_of::<H::Dyn>() as u64 == 0,
                "incomplete ELF dynamic entry"
            );
        }
    }
    Ok(())
}
