use super::{
    fact_names, payload_name, Catalog, DatasetSpec, FactControl, FactError, FactFederation,
    FactInventory, FactStore, Seal, CATALOG_NAME, SEAL_NAME,
};
use crate::GraphSource;
use graphite_schema::{CompactFactRecord, FactRecord, MAX_WIRE_BYTES};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::Path;

pub struct FactWriter;
impl FactWriter {
    /// Write only into a caller-owned staging graph without an existing fact
    /// inventory. Validate declared counts, values, scoped references and
    /// semantic keys before returning; the caller publishes the entire stage.
    pub fn write(
        stage: &Path,
        spec: DatasetSpec,
        rows: impl IntoIterator<Item = Result<FactRecord, FactError>>,
    ) -> Result<(), FactError> {
        Self::write_with_dependencies(stage, spec, rows, &[])
    }

    pub fn write_with_dependencies(
        stage: &Path,
        spec: DatasetSpec,
        rows: impl IntoIterator<Item = Result<FactRecord, FactError>>,
        dependencies: &[&FactStore],
    ) -> Result<(), FactError> {
        Self::write_with_dependencies_controlled(stage, spec, rows, dependencies, &())
    }

    /// The same staged write with cancellation and accounting through final
    /// reopening and reference validation. Failure removes every created fact file.
    pub fn write_with_dependencies_controlled(
        stage: &Path,
        spec: DatasetSpec,
        rows: impl IntoIterator<Item = Result<FactRecord, FactError>>,
        dependencies: &[&FactStore],
        control: &dyn FactControl,
    ) -> Result<(), FactError> {
        if spec.qualification.is_some() {
            return Err(FactError::Unsupported(
                "declared qualifications require an explicit item stream".into(),
            ));
        }
        Self::write_qualified_controlled(
            stage,
            spec,
            rows,
            std::iter::empty(),
            dependencies,
            control,
        )
    }

    /// Preserve the submitted, separately inventoried qualification stream. The entry is
    /// physically sealed and all semantic lookups must complete before successful publication.
    pub fn write_qualified_controlled(
        stage: &Path,
        spec: DatasetSpec,
        rows: impl IntoIterator<Item = Result<FactRecord, FactError>>,
        items: impl IntoIterator<Item = Result<graphite_schema::qualification::Item, FactError>>,
        dependencies: &[&FactStore],
        control: &dyn FactControl,
    ) -> Result<(), FactError> {
        control.checkpoint(0, 0)?;
        let src = GraphSource::Dir(stage.to_path_buf());
        if !fact_names(&src, control)?.is_empty() {
            return Err(FactError::Invalid(
                "staging graph already contains fact entries; refusing to discard them".into(),
            ));
        }
        let registry = spec.validate()?;
        // Reopening below verifies the complete staged base against this
        // binding. Avoid hashing the same inputs again before writing records.
        let mut outputs = Outputs {
            created: vec![],
            committed: false,
        };
        let mut writers = Vec::new();
        let mut families = BTreeMap::new();
        for (i, f) in spec.families.iter().enumerate() {
            control.checkpoint(1, 0)?;
            families.insert(f.definition.id.clone(), i);
            let file = outputs.create(stage.join(payload_name(i)))?;
            writers.push(FrameWriter::new(file));
        }
        let codecs = spec
            .families
            .iter()
            .map(|family| CompactFactRecord::new(&spec.scope, &family.definition))
            .collect::<Result<Vec<_>, _>>()?;
        for result in rows {
            control.checkpoint(1, 0)?;
            let row = result?;
            let i = *families
                .get(&row.reference.definition)
                .ok_or_else(|| FactError::Invalid("record has undeclared definition".into()))?;
            if row.reference.scope != spec.scope || writers[i].count >= spec.families[i].count {
                return Err(FactError::Invalid(
                    "record outside scope or declared count".into(),
                ));
            }
            registry.validate_structure(&row)?;
            let encoded = codecs[i].encode(row)?;
            writers[i].append(&encoded, control)?;
        }
        let mut payloads = Vec::new();
        for (w, f) in writers.into_iter().zip(&spec.families) {
            control.checkpoint(1, 0)?;
            if w.count != f.count {
                return Err(FactError::Invalid(format!(
                    "missing submitted records for {:?}",
                    f.definition.id
                )));
            }
            payloads.push(w.finish()?);
        }
        let mut items = items.into_iter();
        let qualification_payload = if let Some(q) = &spec.qualification {
            let mut remaining = q.counts.clone();
            let mut writer =
                FrameWriter::new(outputs.create(stage.join(super::QUALIFICATION_NAME))?);
            for item in items {
                control.checkpoint(1, 0)?;
                let item = item?;
                remaining.consume(&item)?;
                writer.append(
                    &graphite_schema::qualification::encode_item(&item)?,
                    control,
                )?;
            }
            if remaining.total()? != 0 {
                return Err(FactError::Invalid(
                    "missing declared qualification items".into(),
                ));
            }
            Some(writer.finish()?)
        } else {
            if items.next().transpose()?.is_some() {
                return Err(FactError::Invalid(
                    "qualification items without a declaration".into(),
                ));
            }
            None
        };
        // Serialize directly into the privately created entry. Avoid collecting
        // a potentially oversized spec assembled by an in-process producer.
        let catalog_file = outputs.create(stage.join(CATALOG_NAME))?;
        let mut bounded = CatalogOutput {
            writer: BufWriter::new(catalog_file),
            size: 0,
            hash: Sha256::new(),
        };
        serde_json::to_writer(
            &mut bounded,
            &Catalog {
                version: super::COMPACT_CATALOG_VERSION,
                qualification_payload,
                spec,
                payloads,
            },
        )?;
        control.checkpoint(1, bounded.size as u64)?;
        bounded.flush()?;
        let seal = super::hex(&bounded.hash.finalize());
        bounded.writer.get_ref().sync_all()?;
        outputs.write(stage.join(SEAL_NAME), format!("{seal}\n").as_bytes())?;
        let store = FactStore::open_controlled(&src, control)?
            .ok_or_else(|| FactError::Integrity("staged catalogue missing".into()))?;
        let stores: Vec<_> = std::iter::once(&store)
            .chain(dependencies.iter().copied())
            .collect();
        if store.spec().dependencies.is_empty() {
            store.validate_all_controlled(control)?;
        } else {
            super::federate(&stores, control)?.validate_all(control)?;
        }
        control.checkpoint(0, 0)?;
        outputs.committed = true;
        Ok(())
    }
}
struct CatalogOutput<W> {
    writer: W,
    size: usize,
    hash: Sha256,
}
impl<W: Write> Write for CatalogOutput<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if data.len() > MAX_WIRE_BYTES - self.size {
            return Err(std::io::Error::other("fact catalogue exceeds wire limit"));
        }
        let n = self.writer.write(data)?;
        self.hash.update(&data[..n]);
        self.size += n;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}
struct FrameWriter {
    file: BufWriter<File>,
    count: u64,
    bytes: u64,
    hasher: Sha256,
}
impl FrameWriter {
    fn new(file: File) -> Self {
        Self {
            file: BufWriter::new(file),
            count: 0,
            bytes: 0,
            hasher: Sha256::new(),
        }
    }
    fn finish(mut self) -> Result<Seal, FactError> {
        self.file.flush()?;
        self.file.get_ref().sync_all()?;
        Ok(Seal {
            bytes: self.bytes,
            sha256: super::hex(&self.hasher.finalize()),
        })
    }
    fn append(&mut self, bytes: &[u8], control: &dyn FactControl) -> Result<(), FactError> {
        control.checkpoint(0, 4 + bytes.len() as u64)?;
        let prefix = (bytes.len() as u32).to_be_bytes();
        self.file.write_all(&prefix)?;
        self.file.write_all(bytes)?;
        self.hasher.update(prefix);
        self.hasher.update(bytes);
        self.count += 1;
        self.bytes = self
            .bytes
            .checked_add(4 + bytes.len() as u64)
            .ok_or_else(|| FactError::Invalid("family length overflow".into()))?;
        Ok(())
    }
}
// The input graph and its existing files are never modified by rollback.
struct Outputs {
    created: Vec<std::path::PathBuf>,
    committed: bool,
}
impl Outputs {
    fn create(&mut self, path: std::path::PathBuf) -> Result<File, FactError> {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        self.created.push(path);
        Ok(file)
    }
    fn write(&mut self, path: std::path::PathBuf, bytes: &[u8]) -> Result<(), FactError> {
        let mut file = self.create(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }
}
impl Drop for Outputs {
    fn drop(&mut self) {
        if !self.committed {
            for path in self.created.iter().rev() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}
