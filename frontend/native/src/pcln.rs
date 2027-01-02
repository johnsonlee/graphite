//! Go 1.18+ 64-bit little-endian PC/line tables. The layout follows
//! runtime.pcHeader, runtime._func and debug/gosym/pclntab.go.
const GO118: u32 = 0xffff_fff0;
const GO120: u32 = 0xffff_fff1;
const HEADER_SIZE: usize = 8 + 8 * 8;

#[derive(Debug)]
pub(crate) struct Function<'a> {
    pub(crate) entry: u64,
    pub(crate) end: u64,
    pub(crate) name: &'a str,
    pc_file: u32,
    pc_line: u32,
    cu_offset: u32,
}

#[derive(Debug)]
pub(crate) struct Table<'a> {
    functions: Vec<Function<'a>>,
    quantum: u32,
    cu: &'a [u8],
    files: &'a [u8],
    pc_data: &'a [u8],
}

impl<'a> Table<'a> {
    pub(crate) fn parse(data: &'a [u8], text_start: u64, text_end: u64) -> Result<Self, String> {
        let header = data
            .get(..HEADER_SIZE)
            .ok_or("truncated Go pclntab header")?;
        let fixed_size = match word(header, 0) {
            GO118 => 40,
            GO120 => 44,
            _ => return Err("unsupported Go pclntab magic".into()),
        };
        let quantum = u32::from(header[6]);
        if header[4..6] != [0, 0] || !matches!(quantum, 1 | 2 | 4) || header[7] != 8 {
            return Err("invalid Go pclntab header or unsupported pointer size".into());
        }
        let field = |i: usize| {
            let start = 8 + 8 * i;
            let bytes = header[start..start + 8].try_into().unwrap();
            usize::try_from(u64::from_le_bytes(bytes))
                .map_err(|_| "Go pclntab field exceeds address space")
        };
        let count = field(0)?;
        // As in debug/gosym, use the image's text base. Header word 2 can
        // contain an address to which relocations have not yet been applied.
        let offsets = [
            HEADER_SIZE,
            field(3)?,
            field(4)?,
            field(5)?,
            field(6)?,
            field(7)?,
            data.len(),
        ];
        if !offsets.is_sorted() {
            return Err("invalid Go pclntab section offsets".into());
        }
        let [_, names, cu, files, pc_data, records, _] = offsets;
        let names = &data[names..cu];
        let cu = &data[cu..files];
        let files = &data[files..pc_data];
        let pc_data = &data[pc_data..records];
        let records = &data[records..];

        // Each function needs an 8-byte index pair and its own _func record.
        // A final 4-byte sentinel supplies the last function's exclusive end.
        if count == 0
            || count > records.len().saturating_sub(4) / (8 + fixed_size)
            || field(1)? > files.len()
            || text_start >= text_end
        {
            return Err("invalid Go pclntab counts or text range".into());
        }
        let mut functions = Vec::new();
        functions
            .try_reserve_exact(count)
            .map_err(|_| "cannot allocate Go function index")?;
        let mut next_record = count * 8 + 4;
        let mut name_budget = names.len();
        for i in 0..count {
            let entry = word(records, i * 8);
            let end = word(records, i * 8 + 8);
            // External linkers may leave several aliases at the same PC.
            // Keep zero-length records; partition_point selects the final alias.
            if entry > end || u64::from(end) > text_end - text_start {
                return Err(format!("invalid Go function range at index {i}"));
            }
            let offset = word(records, i * 8 + 4) as usize;
            if offset < next_record || offset > records.len() - fixed_size {
                return Err(format!("invalid Go function record at index {i}"));
            }
            let record = &records[offset..];
            // The linker appends npcdata and nfuncdata 32-bit offsets.
            let trailing = u64::from(word(record, 28)) + u64::from(record[fixed_size - 1]);
            if word(record, 0) != entry || trailing > ((record.len() - fixed_size) / 4) as u64 {
                return Err(format!("inconsistent Go function record at index {i}"));
            }
            next_record = offset + fixed_size + trailing as usize * 4;
            let name = string_at(names, word(record, 4)).ok_or("invalid Go function name")?;
            // The linker emits a name per symbol. Bound repeated scans of
            // long strings if corrupted offsets alias the same name.
            name_budget = name_budget
                .checked_sub(name.len() + 1)
                .ok_or("invalid Go name table")?;
            let pc_file = word(record, 20);
            let pc_line = word(record, 24);
            if pc_file.max(pc_line) as usize >= pc_data.len() {
                return Err(format!("invalid Go PC data offset at index {i}"));
            }
            functions.push(Function {
                entry: text_start + u64::from(entry),
                end: text_start + u64::from(end),
                name,
                pc_file,
                pc_line,
                cu_offset: word(record, 32),
            });
        }
        Ok(Self {
            functions,
            quantum,
            cu,
            files,
            pc_data,
        })
    }

    pub(crate) fn functions(&self) -> &[Function<'a>] {
        &self.functions
    }

    pub(crate) fn locations(&self, f: &Function<'_>) -> Locations<'a> {
        let stream = |offset| {
            let bytes = if offset == 0 {
                &[][..]
            } else {
                self.pc_data.get(offset as usize..).unwrap_or_default()
            };
            PcValues::new(bytes)
        };
        Locations {
            entry: f.entry,
            end: f.end,
            quantum: self.quantum,
            cu_offset: f.cu_offset,
            cu: self.cu,
            files: self.files,
            file: stream(f.pc_file),
            line: stream(f.pc_line),
            path: None,
        }
    }

    #[cfg(test)]
    fn location(&self, pc: u64) -> Option<(&'a str, u32)> {
        let i = self.functions.partition_point(|f| f.entry <= pc);
        self.locations(&self.functions[i.checked_sub(1)?])
            .location(pc)
    }
}

/// Reuse both independent PC streams and the last filename as the decoder
/// advances through a function. No storage is proportional to the number of PCs.
pub(crate) struct Locations<'a> {
    entry: u64,
    end: u64,
    quantum: u32,
    cu_offset: u32,
    cu: &'a [u8],
    files: &'a [u8],
    file: PcValues<'a>,
    line: PcValues<'a>,
    path: Option<(u32, Option<&'a str>)>,
}

impl<'a> Locations<'a> {
    pub(crate) fn location(&mut self, pc: u64) -> Option<(&'a str, u32)> {
        if pc >= self.end {
            return None;
        }
        let delta = u32::try_from(pc.checked_sub(self.entry)?).ok()?;
        let line = self.line.at(delta, self.quantum)?;
        if line == 0 {
            return None;
        }
        let file = self.file.at(delta, self.quantum)?;
        let index = (self.cu_offset.checked_add(file)? as usize).checked_mul(4)?;
        let offset = word(self.cu.get(index..)?.get(..4)?, 0);
        if self.path.is_none_or(|(last, _)| last != offset) {
            self.path = Some((offset, string_at(self.files, offset)));
        }
        Some((self.path?.1?, line))
    }
}

struct PcValues<'a> {
    program: &'a [u8],
    remaining: &'a [u8],
    start: u32,
    end: u32,
    value: i32,
}

impl<'a> PcValues<'a> {
    fn new(program: &'a [u8]) -> Self {
        Self {
            program,
            remaining: program,
            start: 0,
            end: 0,
            value: -1,
        }
    }

    // runtime.step encodes (signed value delta, unsigned PC delta) pairs.
    // Each value covers the half-open range up to the new PC. A zero value
    // delta terminates the stream except at the very first pair.
    fn at(&mut self, target: u32, quantum: u32) -> Option<u32> {
        if target < self.start {
            *self = Self::new(self.program);
        }
        while target >= self.end {
            self.start = self.end;
            // Consume only complete pairs. A malformed pair or a terminator
            // exhausts this stream; later lookups cannot enter adjacent data.
            let mut bytes = std::mem::take(&mut self.remaining);
            let encoded = varint(&mut bytes)?;
            if encoded == 0 && self.start != 0 {
                return None;
            }
            let delta = (encoded >> 1) as i32 ^ -((encoded & 1) as i32);
            let span = varint(&mut bytes)?.checked_mul(quantum)?;
            if span == 0 {
                return None;
            }
            self.value = self.value.checked_add(delta)?;
            self.end = self.start.checked_add(span)?;
            self.remaining = bytes;
        }
        u32::try_from(self.value).ok()
    }
}

// Callers validate the complete fixed-size record before accessing fields.
fn word(record: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(record[offset..offset + 4].try_into().unwrap())
}

fn string_at(table: &[u8], offset: u32) -> Option<&str> {
    let offset = offset as usize;
    let bytes = table.get(offset..)?;
    if offset > 0 && table[offset - 1] != 0 {
        return None;
    }
    let len = bytes.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&bytes[..len])
        .ok()
        .filter(|s| !s.is_empty())
}

fn varint(bytes: &mut &[u8]) -> Option<u32> {
    let mut value = 0;
    for shift in (0..=28).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        if shift == 28 && byte > 0x0f {
            return None;
        }
        value |= u32::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x1_0000_1000;
    const NAME: &str = "example.org/v2/pkg.(*T).Handle";

    fn set(data: &mut [u8], offset: usize, value: u32) {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn sample(magic: u32) -> Vec<u8> {
        let mut data = vec![0u8; 288];
        set(&mut data, 0, magic);
        data[6..8].copy_from_slice(&[4, 8]);
        for (i, value) in [2, 2, 0, 72, 112, 124, 136, 152].into_iter().enumerate() {
            set(&mut data, 8 + 8 * i, value);
        }
        data[72..72 + NAME.len()].copy_from_slice(NAME.as_bytes());
        data[104..110].copy_from_slice(b"main.g");
        // CU 1 has two files. The file changes at +8 and the line changes
        // independently at +4 and +12, with one negative line delta.
        set(&mut data, 112, u32::MAX);
        set(&mut data, 120, 5);
        data[124..134].copy_from_slice(b"a.go\0b.go\0");
        data[137..142].copy_from_slice(&[2, 2, 2, 2, 0]);
        data[142..150].copy_from_slice(&[130, 1, 1, 1, 2, 24, 1, 0]);
        for (i, value) in [4, 24, 20, 72, 36].into_iter().enumerate() {
            set(&mut data, 152 + i * 4, value);
        }
        set(&mut data, 176, 4);
        set(&mut data, 176 + 20, 1);
        set(&mut data, 176 + 24, 6);
        set(&mut data, 176 + 32, 1);
        set(&mut data, 224, 20);
        set(&mut data, 224 + 4, 32);
        data.truncate(224 + if magic == GO118 { 40 } else { 44 });
        data
    }

    #[test]
    fn indexes_relocated_functions_and_independent_file_line_ranges() {
        for magic in [GO118, GO120] {
            let bytes = sample(magic);
            let table = Table::parse(&bytes, BASE, BASE + 36).unwrap();
            let functions = table.functions();
            assert_eq!(functions.len(), 2);
            assert_eq!(functions[0].name, NAME);
            assert_eq!(functions[0].entry, BASE + 4);
            assert_eq!(functions[0].end, BASE + 20);
            assert_eq!(functions[1].name, "main.g");
            assert_eq!(functions[1].end, BASE + 36);
            assert_eq!(table.location(BASE + 3), None);
            assert_eq!(table.location(BASE + 4), Some(("a.go", 64)));
            assert_eq!(table.location(BASE + 8), Some(("a.go", 63)));
            assert_eq!(table.location(BASE + 12), Some(("b.go", 63)));
            assert_eq!(table.location(BASE + 19), Some(("b.go", 75)));
            assert_eq!(table.location(BASE + 20), None);
            assert_eq!(table.location(BASE + 36), None);
        }
    }

    #[test]
    fn repeated_queries_consume_only_new_file_and_line_ranges() {
        let bytes = sample(GO120);
        let table = Table::parse(&bytes, BASE, BASE + 36).unwrap();
        let mut locations = table.locations(&table.functions()[0]);
        assert_eq!(locations.location(BASE + 3), None);
        assert_eq!(locations.location(BASE + 4), Some(("a.go", 64)));
        let file_tail = locations.file.remaining;
        let line_tail = locations.line.remaining;
        assert_eq!(locations.location(BASE + 7), Some(("a.go", 64)));
        assert_eq!(locations.line.remaining, line_tail);
        assert_eq!(locations.location(BASE + 8), Some(("a.go", 63)));
        assert_eq!(locations.line.remaining, &line_tail[2..]);
        assert_eq!(locations.file.remaining, file_tail);
        assert_eq!(locations.location(BASE + 12), Some(("b.go", 63)));
        assert_eq!(locations.file.remaining, &file_tail[2..]);
        assert_eq!(locations.location(BASE + 19), Some(("b.go", 75)));
        assert_eq!(locations.location(BASE + 20), None);
        assert_eq!(locations.location(BASE + 4), Some(("a.go", 64)));
    }

    #[test]
    fn terminated_and_invalid_streams_stay_exhausted() {
        for program in [&[2, 1, 0, 2, 1][..], &[2, 1, 4, 0, 2, 1]] {
            let mut stream = PcValues::new(program);
            assert_eq!(stream.at(0, 1), Some(0));
            assert_eq!(stream.at(1, 1), None);
            assert_eq!(stream.at(2, 1), None);
            assert_eq!(stream.at(0, 1), Some(0));
        }
    }

    #[test]
    fn retains_external_linker_aliases_and_uses_the_final_owner_of_the_pc() {
        let mut bytes = sample(GO120);
        set(&mut bytes, 160, 4);
        set(&mut bytes, 224, 4);
        let table = Table::parse(&bytes, BASE, BASE + 36).unwrap();
        assert_eq!(table.functions()[0].entry, table.functions()[0].end);
        assert_eq!(table.functions()[1].entry, BASE + 4);
        assert_eq!(table.location(BASE + 4), None);
    }

    #[test]
    fn rejects_truncation_corrupt_offsets_overlaps_and_out_of_image_entries() {
        let bytes = sample(GO120);
        for end in 0..bytes.len() {
            assert!(Table::parse(&bytes[..end], BASE, BASE + 36).is_err());
        }
        assert!(Table::parse(&bytes, u64::MAX - 35, u64::MAX).is_err());
        for (offset, value) in [
            (0, 0xffff_fffa),
            (4, 0),
            (12, u32::MAX),
            (32, 0),
            (40, 200),
            (64, u32::MAX),
            (156, 0),
            (160, 3),
            (164, 64),
            (176, 8),
            (180, 1),
            (196, 16),
            (204, u32::MAX),
            (264, u32::MAX),
        ] {
            let mut bad = bytes.clone();
            set(&mut bad, offset, value);
            assert!(
                Table::parse(&bad, BASE, BASE + 36).is_err(),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn malformed_line_programs_and_missing_file_offsets_do_not_invent_locations() {
        for (offset, bad) in [(116, u32::MAX), (137, 2), (142, u32::MAX), (208, u32::MAX)] {
            let mut bytes = sample(GO120);
            set(&mut bytes, offset, bad);
            let table = Table::parse(&bytes, BASE, BASE + 36).unwrap();
            assert_eq!(table.location(BASE + 4), None);
        }
        let mut bytes = sample(GO120);
        bytes[137] = 0;
        let table = Table::parse(&bytes, BASE, BASE + 36).unwrap();
        assert_eq!(table.location(BASE + 4), None);
        assert_eq!(table.location(BASE + 12), Some(("a.go", 63)));
        assert_eq!(varint(&mut &[0x80][..]), None);
        assert_eq!(varint(&mut &[0x80, 0x80, 0x80, 0x80, 0x10][..]), None);
    }
}
