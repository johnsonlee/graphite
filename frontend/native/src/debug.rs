//! A dSYM image is a separate observation. The candidate key is the exact CPU
//! type, subtype and LC_UUID of a supplied Mach-O slice, never its filename.
use crate::facts::{hex, text, Fields, Inventory};
use crate::package_resolution::LoaderImage;
use anyhow::{ensure, Result};
use graphite_schema::{Coverage, RecordRef, Value};
use object::read::macho::MachHeader;
use object::{File, Object};

pub(crate) fn supplement(
    inv: &mut Inventory,
    data: &[u8],
    artifact: &RecordRef,
    images: &[LoaderImage],
) -> Result<()> {
    let slices = crate::image::slices(data)?;
    inv.expect("DebugImage", slices.len());
    inv.expect("DebugSliceObservation", slices.len());
    inv.expect("DebugComparisonInput", 1);
    let input = inv.row(
        "DebugComparisonInput",
        "supplied-main-images",
        Fields::from([(
            "images".into(),
            Value::List(
                images
                    .iter()
                    .map(|image| Value::RecordRef(image.reference.clone()))
                    .collect(),
            ),
        )]),
    )?;
    for (i, slice) in slices.into_iter().enumerate() {
        let file = File::parse(slice.bytes)?;
        let (cpu, kind) = match &file {
            File::MachO32(f) => {
                crate::image::validate_macho(f)?;
                let h = f.macho_header();
                (
                    (h.cputype(f.endian()).0, h.cpusubtype(f.endian()).0),
                    h.filetype(f.endian()),
                )
            }
            File::MachO64(f) => {
                crate::image::validate_macho(f)?;
                let h = f.macho_header();
                (
                    (h.cputype(f.endian()).0, h.cpusubtype(f.endian()).0),
                    h.filetype(f.endian()),
                )
            }
            _ => anyhow::bail!("debug-image must contain Mach-O dSYM slices"),
        };
        ensure!(
            kind == object::macho::MH_DSYM && slice.cpu.is_none_or(|c| c == cpu),
            "expected a matching MH_DSYM architecture header"
        );
        let mut fields = Fields::from([
            ("artifact".into(), Value::RecordRef(artifact.clone())),
            ("slice_offset".into(), Value::U64(slice.offset)),
            ("slice_size".into(), Value::U64(slice.bytes.len() as u64)),
            ("cpu_type".into(), Value::U32(cpu.0)),
            ("cpu_subtype".into(), Value::U32(cpu.1)),
        ]);
        let uuid = file.mach_uuid()?;
        if let Some(uuid) = uuid {
            fields.insert("uuid".into(), text(hex(&uuid)));
        }
        let observation = inv.row("DebugSliceObservation", i.to_string(), fields.clone())?;
        let matches = images.iter().filter(|image| {
            image.file_type != object::macho::MH_DSYM
                && uuid.is_some()
                && uuid == image.uuid
                && image.cpu == cpu
        });
        let status = if uuid.is_none() {
            "uuid_unavailable"
        } else if matches.clone().next().is_some() {
            "matched"
        } else {
            "no_exact_match"
        };
        fields.insert("match_status".into(), text(status));
        inv.expect("DebugCorrespondence", matches.clone().count());
        let debug = inv.derived_row(
            "DebugImage",
            i.to_string(),
            fields,
            "DebugMatchStatus",
            vec![observation, input.clone()],
        )?;
        for image in matches {
            inv.derived_row(
                "DebugCorrespondence",
                format!("{i}/{}", image.reference.id),
                Fields::from([
                    ("debug_image".into(), Value::RecordRef(debug.clone())),
                    ("image".into(), Value::RecordRef(image.reference.clone())),
                ]),
                "DebugUuidArchitecture",
                vec![debug.clone(), image.reference.clone()],
            )?;
        }
    }
    inv.claim(
        "DebugCorrespondence",
        "exact UUID and architecture matches among supplied Mach-O and dSYM slices",
        Coverage::Complete,
    );
    Ok(())
}
