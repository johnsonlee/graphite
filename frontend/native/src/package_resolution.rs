//! Evidence for exact package-local loader-path candidates. External search, inherited
//! run paths and loader precedence remain outside the evidence this adapter collects.
use crate::facts::{hex, text, Fields, Inventory};
use anyhow::Result;
use graphite_schema::{Coverage, RecordRef, Value};
use object::read::macho::{LoadCommandVariant, MachHeader, MachOFile};
use std::collections::BTreeMap;

pub(crate) type NamedRef = (Vec<u8>, RecordRef);
pub(crate) struct LoaderImage {
    pub reference: RecordRef,
    pub cpu: (u32, u32),
    pub uuid: Option<[u8; 16]>,
    pub file_type: object::macho::FileType,
    pub paths: Vec<NamedRef>,
    pub requests: Vec<NamedRef>,
}
pub(crate) fn macho<H: MachHeader>(
    inv: &mut Inventory,
    image: &RecordRef,
    file: &MachOFile<'_, H>,
    requests: Vec<NamedRef>,
) -> Result<LoaderImage> {
    let endian = file.endian();
    let mut paths = Vec::new();
    for (idx, command) in file.macho_load_commands()?.enumerate() {
        let command = command?;
        if let LoadCommandVariant::Rpath(path) = command.variant()? {
            inv.expect("RunPath", 1);
            let raw = command.string(endian, path.path)?;
            let mut fields = Fields::from([("image".into(), Value::RecordRef(image.clone()))]);
            crate::facts::named(&mut fields, raw);
            let reference = inv.row("RunPath", format!("{}/path{idx}", image.id), fields)?;
            paths.push((raw.to_vec(), reference));
        }
    }
    let header = file.macho_header();
    Ok(LoaderImage {
        reference: image.clone(),
        uuid: object::Object::mach_uuid(file)?,
        file_type: header.filetype(endian),
        cpu: (header.cputype(endian).0, header.cpusubtype(endian).0),
        paths,
        requests,
    })
}
// Never traverse the host filesystem or infer symlink destinations.
fn normalized<'a>(base: &[&'a [u8]], relative: &'a [u8]) -> Option<Vec<u8>> {
    let mut parts = base.to_vec();
    for part in relative.split(|b| *b == b'/') {
        match part {
            b"" | b"." => (),
            b".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join(&b'/'))
}
pub(crate) fn candidates(inv: &mut Inventory, images: &[(Vec<u8>, LoaderImage)]) -> Result<()> {
    let mut available = BTreeMap::new();
    for (path, image) in images {
        if image.file_type != object::macho::MH_DYLIB {
            continue;
        }
        available
            .entry((path.as_slice(), image.cpu))
            .or_insert_with(Vec::new)
            .push(&image.reference);
    }
    for (path, image) in images {
        let mut dir: Vec<&[u8]> = path.split(|b| *b == b'/').collect();
        dir.pop();
        for (name, request) in &image.requests {
            let mut matches = Vec::new();
            if let Some(relative) = name.strip_prefix(b"@loader_path/") {
                if let Some(target) = normalized(&dir, relative) {
                    matches.push((target, None));
                }
            } else if let Some(suffix) = name.strip_prefix(b"@rpath/") {
                for (prefix, evidence) in &image.paths {
                    let prefix = if prefix == b"@loader_path" {
                        Some(&b""[..])
                    } else {
                        prefix.strip_prefix(b"@loader_path/")
                    };
                    if let Some(prefix) = prefix {
                        let relative = [prefix, suffix].join(&b'/');
                        if let Some(target) = normalized(&dir, &relative) {
                            matches.push((target, Some(evidence)));
                        }
                    }
                }
            }
            let mut ordinal = 0;
            for (target, search) in matches {
                if let Some(found) = available.get(&(target.as_slice(), image.cpu)) {
                    inv.expect("PackagedCandidate", found.len());
                    for provider in found {
                        let mut fields = Fields::from([
                            ("request".into(), Value::RecordRef(request.clone())),
                            ("image".into(), Value::RecordRef((*provider).clone())),
                            ("matched_path_hex".into(), text(hex(&target))),
                        ]);
                        if let Some(search) = search {
                            fields.insert("run_path".into(), Value::RecordRef(search.clone()));
                        }
                        let mut premises = vec![
                            request.clone(),
                            image.reference.clone(),
                            (*provider).clone(),
                        ];
                        if let Some(search) = search {
                            premises.push(search.clone());
                        }
                        inv.derived_row(
                            "PackagedCandidate",
                            format!("{}/candidate{ordinal}", request.id),
                            fields,
                            "PackageLoaderPath",
                            premises,
                        )?;
                        ordinal += 1;
                    }
                }
            }
        }
    }
    inv.claim("PackagedCandidate","package-local paths in this IPA",Coverage::Partial{gaps:vec!["Only literal @loader_path requests and image-local @rpath entries rooted at @loader_path are expanded. Exact CPU type and subtype are required; symlinks, inherited paths, external images, ABI fallbacks and runtime binding are unknown.".into()]});
    Ok(())
}
