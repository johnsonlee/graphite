//! Linked runtime descriptors, not a source-level inventory. Go's type strings
//! are display names; only an address within this image identifies a descriptor.
use crate::image::Image;
use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct Types {
    pub(crate) types: Vec<RuntimeType>,
    pub(crate) fields: Vec<Field>,
    pub(crate) implementations: Vec<Implementation>,
    pub(crate) methods: Vec<Method>,
}

pub(crate) struct RuntimeType {
    pub(crate) address: u64,
    pub(crate) name: String,
    pub(crate) kind: String,
}

pub(crate) struct Field {
    pub(crate) owner: u64,
    pub(crate) name: String,
    pub(crate) ty: String,
    pub(crate) tag: Option<String>,
}

pub(crate) struct Implementation {
    pub(crate) interface: String,
    pub(crate) concrete: String,
    pub(crate) address: u64,
    pub(crate) interface_address: u64,
    pub(crate) concrete_address: u64,
}

pub(crate) struct Method {
    pub(crate) owner: String,
    pub(crate) owner_address: u64,
    pub(crate) name: String,
    pub(crate) entry: Option<u64>,
}

// internal/abi.Type.Kind_ & KindMask. Index zero is invalid.
const KINDS: &[&str] = &[
    "",
    "bool",
    "int",
    "int8",
    "int16",
    "int32",
    "int64",
    "uint",
    "uint8",
    "uint16",
    "uint32",
    "uint64",
    "uintptr",
    "float32",
    "float64",
    "complex64",
    "complex128",
    "array",
    "chan",
    "func",
    "interface",
    "map",
    "ptr",
    "slice",
    "string",
    "struct",
    "unsafe.Pointer",
];
const INTERFACE: u8 = 20;
const STRUCT: u8 = 25;

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw = bytes.get(offset..)?.get(..4)?;
    Some(u32::from_le_bytes(raw.try_into().ok()?))
}

fn pointer(bytes: &[u8], offset: usize) -> Option<u64> {
    let raw = bytes.get(offset..)?.get(..8)?;
    Some(u64::from_le_bytes(raw.try_into().ok()?))
}

fn slice(bytes: &[u8], offset: usize, width: usize) -> Option<(u64, usize)> {
    let address = pointer(bytes, offset)?;
    let count = pointer(bytes, offset + 8)?;
    if count > pointer(bytes, offset + 16)? {
        return None;
    }
    Some((address, usize::try_from(count).ok()?.checked_mul(width)?))
}

// runtime.moduledata holds the actual type bounds and both link slices,
// including on PE where metadata has no individually named sections.
struct Metadata<'a> {
    base: u64,
    data: &'a [u8],
    typelinks: &'a [u8],
    itablinks: &'a [u8],
    map_size: usize,
}

// The link-slice index in runtime.moduledata (words) and the size of
// internal/abi.MapType (bytes) depend on the compiler's internal ABI.
fn layout(version: &str, no_swiss_map: Option<bool>) -> Option<(usize, usize)> {
    match version.strip_prefix("go1.")?.split('.').next()? {
        "22" | "23" => Some((44, 88)),
        "24" | "25" => Some((44, if no_swiss_map? { 88 } else { 112 })),
        // Go 1.26 inserted epclntab before textsectmap and dropped OldMapType.
        "26" => Some((45, 112)),
        _ => None,
    }
}

impl<'a> Metadata<'a> {
    fn find(image: &Image<'a>) -> Option<Self> {
        let (type_links_word, map_size) = layout(image.version, image.no_swiss_map)?;
        let module = image.module_data?;
        let base = pointer(module, 37 * 8)?;
        let end = pointer(module, 38 * 8)?;
        let data = image.read(base, usize::try_from(end.checked_sub(base)?).ok()?)?;
        let links = |offset, width| {
            let (start, len) = slice(module, offset, width)?;
            if len == 0 {
                Some(&[][..])
            } else {
                image.read(start, len)
            }
        };
        let typelinks = links(type_links_word * 8, 4)?;
        let itablinks = links((type_links_word + 3) * 8, 8)?;
        if image.types_start.is_some_and(|a| a != base)
            || image.typelinks.is_some_and(|b| b != typelinks)
            || image.itablinks.is_some_and(|b| b != itablinks)
            || typelinks.is_empty()
        {
            return None;
        }
        Some(Self {
            base,
            data,
            typelinks,
            itablinks,
            map_size,
        })
    }

    fn at(&self, address: u64) -> Option<&'a [u8]> {
        let offset = usize::try_from(address.checked_sub(self.base)?).ok()?;
        self.data.get(offset..)
    }

    fn named(&self, relative: u32) -> Option<&'a str> {
        let (name, _) = name(self.data.get(relative as usize..)?)?;
        Some(name)
    }

    fn members(&self, record: &[u8], width: usize) -> Option<&'a [u8]> {
        let (entries, length) = slice(record, 56, width)?;
        if length == 0 {
            return Some(&[]);
        }
        self.at(entries)?.get(..length)
    }

    // internal/abi.Type.Uncommon is appended to the kind-specific record.
    fn methods(&self, record: &'a [u8], kind: u8) -> Option<&'a [u8]> {
        if record.get(20)? & 1 == 0 {
            return Some(&[]);
        }
        let offset = match kind {
            17 => 72,           // array
            18 => 64,           // channel
            19 | 22 | 23 => 56, // function, pointer, slice
            INTERFACE | STRUCT => 80,
            21 => self.map_size,
            _ => 48,
        };
        let uncommon = record.get(offset..)?;
        let count = u16::from_le_bytes(uncommon.get(4..6)?.try_into().ok()?);
        let exported = u16::from_le_bytes(uncommon.get(6..8)?.try_into().ok()?);
        let start = u32_at(uncommon, 8)? as usize;
        if exported > count || (count > 0 && start < 16) {
            return None;
        }
        uncommon.get(start..)?.get(..usize::from(count) * 16)
    }

    fn descriptor(&self, address: u64) -> Option<(&'a [u8], u8, &'a str)> {
        let record = self.at(address)?;
        let header = record.get(..48)?;
        let kind = header[23] & 31;
        if kind == 0 || kind as usize >= KINDS.len() || !matches!(header[21], 1 | 2 | 4 | 8) {
            return None;
        }
        let mut text = self.named(u32_at(header, 40)?)?;
        if header[20] & 2 != 0 {
            text = text.strip_prefix('*')?; // TFlagExtraStar
        }
        Some((record, kind, text))
    }
}

// internal/abi.Name consists of flags, a varint-sized name, an optional
// varint-sized raw tag and (for some declarations) a package reference.
fn name(data: &[u8]) -> Option<(&str, Option<&str>)> {
    fn take<'a>(data: &mut &'a [u8]) -> Option<&'a str> {
        let mut len = 0usize;
        for shift in (0..=28).step_by(7) {
            let (&b, tail) = data.split_first()?;
            if shift == 28 && b > 0x0f {
                return None;
            }
            len |= usize::from(b & 127) << shift;
            *data = tail;
            if b < 128 {
                let (s, tail) = data.split_at_checked(len)?;
                *data = tail;
                return std::str::from_utf8(s).ok();
            }
        }
        None
    }
    let (&flags, mut data) = data.split_first()?;
    let text = take(&mut data)?;
    if text.is_empty() || flags & !15 != 0 {
        return None;
    }
    let tag = if flags & 2 != 0 {
        Some(take(&mut data)?)
    } else {
        None
    };
    Some((text, tag))
}

pub(crate) fn inspect(image: &Image<'_>) -> Option<Types> {
    let meta = Metadata::find(image)?;
    let mut result = Types::default();
    // Bound decoded references and string copies even for overlapping,
    // cyclic or corrupt metadata. Only publish a fully decoded result.
    let mut budget = meta.data.len().checked_mul(8)?;
    let mut pending = Vec::new();
    for link in meta.typelinks.as_chunks::<4>().0 {
        budget = budget.checked_sub(8)?;
        pending.push(meta.base.checked_add(u64::from(u32_at(link, 0)?))?);
    }
    for link in meta.itablinks.as_chunks::<8>().0 {
        let address = pointer(link, 0)?;
        let itab = image.read(address, 32)?;
        let interface_address = pointer(itab, 0)?;
        let concrete_address = pointer(itab, 8)?;
        let (_, kind, interface) = meta.descriptor(interface_address)?;
        let (ty, concrete_kind, concrete) = meta.descriptor(concrete_address)?;
        if kind != INTERFACE
            || concrete_kind == INTERFACE
            || pointer(itab, 24)? == 0
            || u32_at(itab, 16)? != u32_at(ty, 16)?
        {
            return None;
        }
        budget = budget.checked_sub(80 + interface.len() + concrete.len())?;
        pending.extend([interface_address, concrete_address]);
        result.implementations.push(Implementation {
            interface: interface.into(),
            concrete: concrete.into(),
            address,
            interface_address,
            concrete_address,
        });
    }
    let mut seen = HashSet::new();
    while let Some(owner) = pending.pop() {
        if !seen.insert(owner) {
            continue;
        }
        let (record, kind, label) = meta.descriptor(owner)?;
        budget = budget.checked_sub(80 + label.len())?;
        result.types.push(RuntimeType {
            address: owner,
            name: label.into(),
            kind: KINDS[kind as usize].into(),
        });
        // Follow the element of pointer, slice, channel and array types.
        // Typelinks often contains only *T for a struct T.
        match kind {
            17 | 18 | 22 | 23 => pending.push(pointer(record, 48)?),
            21 => pending.extend([pointer(record, 48)?, pointer(record, 56)?]),
            STRUCT => {
                for field in meta.members(record, 24)?.as_chunks::<24>().0 {
                    let (field_name, tag) = name(meta.at(pointer(field, 0)?)?)?;
                    let target = pointer(field, 8)?;
                    let (_, _, ty) = meta.descriptor(target)?;
                    let bytes = field_name.len() + ty.len() + tag.unwrap_or("").len();
                    budget = budget.checked_sub(88 + bytes + label.len())?;
                    pending.push(target);
                    result.fields.push(Field {
                        owner,
                        name: field_name.into(),
                        ty: ty.into(),
                        tag: tag.map(String::from),
                    });
                }
            }
            INTERFACE => {
                for method in meta.members(record, 8)?.as_chunks::<8>().0 {
                    let name = meta.named(u32_at(method, 0)?)?;
                    budget = budget.checked_sub(72 + label.len() + name.len())?;
                    result.methods.push(Method {
                        owner: label.into(),
                        owner_address: owner,
                        name: name.into(),
                        entry: None,
                    });
                }
            }
            _ => {}
        }
        for method in meta.methods(record, kind)?.as_chunks::<16>().0 {
            let name = meta.named(u32_at(method, 0)?)?;
            // Tfn is the ordinary method entry. Ifn is a distinct
            // interface wrapper; -1 denotes a link-eliminated method.
            let entry = match u32_at(method, 12)? {
                u32::MAX => None,
                r if (r as usize) < image.text.len() => {
                    Some(image.text_start.checked_add(u64::from(r))?)
                }
                _ => return None,
            };
            budget = budget.checked_sub(72 + label.len() + name.len())?;
            result.methods.push(Method {
                owner: label.into(),
                owner_address: owner,
                name: name.into(),
                entry,
            });
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_only_known_runtime_and_experiment_layouts() {
        assert_eq!(layout("go1.22.0", None), Some((44, 88)));
        assert_eq!(layout("go1.24.1", Some(false)), Some((44, 112)));
        assert_eq!(layout("go1.25.0", Some(true)), Some((44, 88)));
        assert_eq!(layout("go1.25.0", None), None);
        assert_eq!(layout("go1.26.1", None), Some((45, 112)));
        assert_eq!(layout("go1.27.0", None), None);
    }

    #[test]
    fn decodes_the_raw_tag_and_rejects_truncated_or_oversized_lengths() {
        let raw = b"\x03\x02ID\x09json:\"id\"";
        assert_eq!(name(raw), Some(("ID", Some("json:\"id\""))));
        for end in 0..raw.len() {
            assert_eq!(name(&raw[..end]), None);
        }
        assert_eq!(name(&[0, 0xff, 0xff, 0xff, 0xff, 0x10]), None);
        let mut long = vec![1, 0x82, 1];
        long.extend([b'x'; 130]);
        assert_eq!(name(&long), Some(("x".repeat(130).as_str(), None)));
    }

    #[test]
    fn resolves_descriptor_names_and_bounds_embedded_method_arrays() {
        let mut bytes = [0u8; 144];
        bytes[20] = 3; // TFlagUncommon | TFlagExtraStar
        bytes[21] = 8;
        bytes[23] = STRUCT;
        bytes[40] = 120;
        bytes[84] = 1;
        bytes[88] = 16;
        bytes[96] = 31;
        bytes[120..130].copy_from_slice(b"\x01\x08*shop.ID");
        let meta = Metadata {
            base: 0x1000,
            data: &bytes,
            typelinks: &[],
            itablinks: &[],
            map_size: 88,
        };
        let (record, kind, label) = meta.descriptor(0x1000).unwrap();
        assert_eq!((kind, label), (STRUCT, "shop.ID"));
        assert_eq!(meta.methods(record, kind).unwrap(), &bytes[96..112]);
        assert_eq!(meta.methods(&record[..111], kind), None);
        assert!(meta.descriptor(0xfff).is_none());
        assert!(meta.descriptor(u64::MAX).is_none());
        let mut invalid = [0xff; 24];
        assert_eq!(slice(&invalid, 0, 8), None);
        invalid[16..].fill(0);
        assert_eq!(slice(&invalid, 0, 8), None);
    }
}
