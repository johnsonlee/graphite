use anyhow::Result;
use graphite_schema::{
    decode_record, encode_record, Coverage, CoverageClaim, Definition, DefinitionId, FactRecord,
    RecordRef, Role, RunProvenance, Value, ValueType,
};
use graphite_storage::facts::{DatasetSpec, FactError, FactStore, FactWriter, FamilySpec};
use graphite_storage::GraphSource;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;

#[path = "qualification.rs"]
mod qualification;

pub(crate) type Fields = BTreeMap<String, Value>;
pub(crate) fn text(value: impl Into<String>) -> Value {
    Value::String(value.into())
}
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut out, "{byte:02x}").expect("writing a string");
    }
    out
}
pub(crate) fn named(fields: &mut Fields, bytes: &[u8]) {
    fields.insert("name_hex".into(), text(hex(bytes)));
    if let Ok(name) = std::str::from_utf8(bytes) {
        fields.insert("name".into(), text(name));
    }
}
fn id(name: &str) -> DefinitionId {
    DefinitionId {
        namespace: "graphite.native".into(),
        name: name.into(),
        version: "1".into(),
    }
}
fn definitions() -> Vec<Definition> {
    use ValueType::*;
    let reference = |family| RecordRef {
        definition: id(family),
    };
    let schema = |name, meaning: &str, fields: &[(&str, ValueType)]| {
        let mut dependencies = BTreeSet::new();
        let roles = fields
            .iter()
            .map(|(key, value_type)| {
                if let RecordRef { definition } = value_type {
                    dependencies.insert(definition.clone());
                }
                (
                    key.trim_end_matches('?').to_owned(),
                    Role {
                        required: !key.ends_with('?'),
                        value_type: value_type.clone(),
                    },
                )
            })
            .collect();
        Definition {
            id: id(name),
            meaning: meaning.into(),
            roles,
            dependencies,
            identity: vec![],
        }
    };
    let image = || reference("Image");
    let mut debug_inputs = schema("DebugComparisonInput", "The exact ordered main-image observations supplied to this dSYM comparison, not all images in the program or runtime.",
        &[("images",List {element:Box::new(image()),ordered:true,allow_duplicates:true})]);
    debug_inputs.dependencies.insert(id("Image"));
    vec![
        debug_inputs,
        schema("DebugSliceObservation", "Mach-O metadata observed in a supplied MH_DSYM slice, independent of any candidate main image.",
            &[("artifact",reference("Artifact")),("slice_offset",U64),("slice_size",U64),("cpu_type",U32),("cpu_subtype",U32),("uuid?",String)]),
        schema("DebugImage", "A supplied MH_DSYM slice; toolchain identity is the exact CPU type, subtype and available LC_UUID.",
            &[("artifact",reference("Artifact")),("slice_offset",U64),("slice_size",U64),("cpu_type",U32),("cpu_subtype",U32),("uuid?",String),("match_status",String)]),
        schema("DebugCorrespondence", "A supplied dSYM and image have the same present LC_UUID and exact CPU type and subtype.",
            &[("debug_image",reference("DebugImage")),("image",image())]),
        schema(
            "Artifact",
            "Bytes identified by SHA-256 over their entire uncompressed content; package occurrence and load context are separate.",
            &[
                ("sha256", String),
                ("size", U64),
            ],
        ),
        schema(
            "ContainerEntry",
            "Central-directory occurrence in a package. The containing bundle is derived from the member path.",
            &[
                ("container", reference("Artifact")),
                ("ordinal", U64),
                ("name_hex", String),
                ("name?", String),
                ("bundle_path?", String),
                ("entry_kind", String),
                ("content?", reference("Artifact")),
            ],
        ),
        schema(
            "Image",
            "Interpretation of one architecture slice of an artifact in this input occurrence. File coordinates are relative to this slice.",
            &[
                ("artifact", reference("Artifact")),
                ("entry?", reference("ContainerEntry")),
                ("slice_index", U64),
                ("slice_offset", U64),
                ("slice_size", U64),
                ("cpu_type?", U32),
                ("cpu_subtype?", U32),
                ("architecture", String),
                ("format", String),
                ("kind", String),
                ("build_id?", String),
                ("uuid?", String),
            ],
        ),
        schema(
            "Section",
            "Section in one image. File range is present only for file-backed bytes; virtual address only for allocated sections of linked images.",
            &[
                ("image", image()),
                ("index", U64),
                ("name_hex", String),
                ("name?", String),
                ("kind", String),
                ("size", U64),
                ("file_offset?", U64),
                ("file_size?", U64),
                ("image_address?", U64),
            ],
        ),
        schema(
            "LibraryRequest",
            "Library requested in a dynamic table or Mach-O load command. The request is evidence in its originating image.",
            &[
                ("image", image()),
                ("name_hex", String),
                ("name?", String),
                ("command", String),
            ],
        ),
        schema(
            "RunPath",
            "Mach-O LC_RPATH request from the particular image.",
            &[
                ("image", image()),
                ("name_hex", String),
                ("name?", String),
            ],
        ),
        schema(
            "PackagedCandidate",
            "A package path and exact CPU/subtype match an image-local loader request; this observation does not decide runtime binding.",
            &[
                ("request", reference("LibraryRequest")),
                ("image", image()),
                ("run_path?", reference("RunPath")),
                ("matched_path_hex", String),
            ],
        ),
        schema(
            "Symbol",
            "An entry enumerated by the native symbol reader. Table and index identify this symbol within its image.",
            &[
                ("image", image()),
                ("table", String),
                ("index", U64),
                ("name_hex", String),
                ("name?", String),
                ("kind", String),
                ("scope", String),
                ("weak", Bool),
                ("elf_info?", U32),
                ("elf_other?", U32),
                ("macho_type?", U32),
                ("macho_desc?", U32),
                ("undefined", Bool),
                ("section?", reference("Section")),
            ],
        ),
        schema(
            "Import",
            "An import from the image's linker metadata. The optional requested library is present only when specified.",
            &[
                ("image", image()),
                ("name_hex", String),
                ("name?", String),
                ("library_hex?", String),
                ("weak", Bool),
            ],
        ),
        schema(
            "Export",
            "An export from the image's linker metadata. A re-export need not have a local address.",
            &[
                ("image", image()),
                ("name_hex", String),
                ("name?", String),
                ("weak", Bool),
                ("target_kind", String),
                ("image_address?", U64),
                ("value?", U64),
                ("library_hex?", String),
                ("target_name_hex?", String),
            ],
        ),
        schema(
            "Relocation",
            "A relocation in one image. Section offsets, link-time image addresses and file offsets are distinct coordinates.",
            &[
                ("image", image()),
                ("section?", reference("Section")),
                ("section_offset?", U64),
                ("file_offset?", U64),
                ("image_address?", U64),
                ("native_type", U32),
                ("target_kind", String),
                ("subtractor?", reference("Symbol")),
                ("target_symbol?", reference("Symbol")),
                ("target_section?", reference("Section")),
                ("addend", I64),
                ("implicit_addend", Bool),
            ],
        ),
    ]
}

pub(crate) struct Inventory {
    pub scope: String,
    counts: BTreeMap<String, u64>,
    rows: BufWriter<File>,
    records: u64,
    claims: Vec<CoverageClaim>,
    artifacts: BTreeSet<String>,
    qualifications: Vec<graphite_schema::qualification::Item>,
}
impl Inventory {
    pub fn new(scope: String) -> Result<Self> {
        Ok(Self {
            scope,
            counts: definitions().into_iter().map(|d| (d.id.name, 0)).collect(),
            rows: BufWriter::new(tempfile::tempfile()?),
            records: 0,
            claims: vec![],
            artifacts: BTreeSet::new(),
            qualifications: vec![],
        })
    }
    /// Counts come from the producer's input tables or derived candidate inventory.
    /// FactWriter verifies them against the separately spooled, validated rows.
    pub fn expect(&mut self, family: &str, count: usize) {
        *self.counts.get_mut(family).expect("declared native family") += count as u64;
    }
    pub fn reference(&self, family: &str, key: impl Into<String>) -> RecordRef {
        RecordRef {
            scope: self.scope.clone(),
            definition: id(family),
            id: key.into(),
        }
    }
    pub fn row(
        &mut self,
        family: &str,
        key: impl Into<String>,
        roles: Fields,
    ) -> Result<RecordRef> {
        let reference = self.reference(family, key);
        let data = encode_record(&FactRecord {
            reference: reference.clone(),
            roles,
        })?;
        self.rows.write_all(&(data.len() as u32).to_le_bytes())?;
        self.rows.write_all(&data)?;
        self.records += 1;
        Ok(reference)
    }
    pub fn artifact(&mut self, digest: &str, size: u64) -> Result<RecordRef> {
        if self.artifacts.insert(digest.to_owned()) {
            self.expect("Artifact", 1);
            self.row(
                "Artifact",
                digest,
                Fields::from([
                    ("sha256".into(), text(digest)),
                    ("size".into(), Value::U64(size)),
                ]),
            )
        } else {
            Ok(self.reference("Artifact", digest))
        }
    }
    pub fn derived_row(
        &mut self,
        family: &str,
        key: impl Into<String>,
        roles: Fields,
        rule: &str,
        mut premises: Vec<RecordRef>,
    ) -> Result<RecordRef> {
        premises.sort();
        premises.dedup();
        let reference = self.row(family, key, roles)?;
        qualification::derived(&mut self.qualifications, &reference, rule, premises)?;
        Ok(reference)
    }
    pub fn claim(&mut self, family: &str, domain: &str, coverage: Coverage) {
        self.claims.push(CoverageClaim {
            scope: self.scope.clone(),
            definition: id(family),
            domain: domain.into(),
            conditions: BTreeMap::new(),
            coverage,
        });
    }
    pub fn save(mut self, stage: &Path, run: RunProvenance) -> Result<()> {
        self.rows.flush()?;
        let mut file = self.rows.into_inner()?;
        file.rewind()?;
        let mut reader = BufReader::new(file);
        let rows = (0..self.records).map(|_| -> Result<FactRecord, FactError> {
            let mut length = [0; 4];
            reader.read_exact(&mut length)?;
            let mut buf = vec![0; u32::from_le_bytes(length) as usize];
            reader.read_exact(&mut buf)?;
            Ok(decode_record(&buf)?)
        });
        graphite_storage::interchange::import_json(
            br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#.as_slice(),
            stage,
        )?;
        let binding = FactStore::base_binding(&GraphSource::Dir(stage.into()))?;
        let families = definitions()
            .into_iter()
            .chain(qualification::definitions())
            .map(|definition| FamilySpec {
                count: if definition.id.namespace == "graphite.native" {
                    self.counts[&definition.id.name]
                } else {
                    0
                },
                definition,
            })
            .collect();
        let (qualification, items) =
            qualification::finish(&self.scope, &self.claims, self.qualifications)?;
        let spec = DatasetSpec {
            qualification: Some(qualification),
            projections: Vec::new(),
            projection_applicability: Vec::new(),
            dependencies: vec![],
            scope: self.scope,
            base_binding: binding,
            families,
            runs: vec![run],
            coverage: self.claims,
        };
        FactWriter::write_qualified_controlled(
            stage,
            spec,
            rows,
            items.into_iter().map(Ok),
            &[],
            &(),
        )?;
        Ok(())
    }
}
