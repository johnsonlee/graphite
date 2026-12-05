//! Opt-in portable fact families. Existing WebGraph readers never open these entries.
mod base;
mod edges;
mod federation;
pub use federation::{federate, FactFederation};
mod keys;
mod legacy;
pub use legacy::{
    method_body_rule, node_projection, BodyCoverage, LegacyFactStore, MethodBodyRule,
    NodeProjection,
};
mod pinned;
pub mod qualification;
mod qualification_frames;
pub use qualification_frames::{QualificationCounts, QualificationInventory, QUALIFICATION_NAME};
mod scan;
mod sidecars;
mod writer;
pub use writer::FactWriter;

use crate::GraphSource;
use base::BoundBase;
use graphite_schema::{
    decode_item, CoverageClaim, Definition, DefinitionId, FactRecord, Registry, RunProvenance,
    SchemaError, MAX_WIRE_BYTES,
};
use pinned::Pinned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const CATALOG_NAME: &str = "graph.facts.catalog.json";
pub const SEAL_NAME: &str = "graph.facts.catalog.sha256";
const COMPACT_CATALOG_VERSION: u32 = 4;
pub(super) fn payload_name(i: usize) -> String {
    format!("graph.facts.{i:08x}")
}

#[derive(Debug, thiserror::Error)]
pub enum FactError {
    #[error("fact operation interrupted")]
    Interrupted,
    #[error("invalid fact input: {0}")]
    Invalid(String),
    #[error("fact integrity error: {0}")]
    Integrity(String),
    #[error("unsupported fact format: {0}")]
    Unsupported(String),
    #[error(transparent)]
    Schema(#[from] SchemaError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FamilySpec {
    pub definition: Definition,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualification: Option<QualificationInventory>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projections: Vec<graphite_schema::projection::PublishedProjection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projection_applicability: Vec<graphite_schema::projection::ProjectionApplicability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<SnapshotDependency>,
    pub scope: String,
    pub base_binding: String,
    pub families: Vec<FamilySpec>,
    pub runs: Vec<RunProvenance>,
    pub coverage: Vec<CoverageClaim>,
}

/// Immutable external reference domain; paths and registry aliases are not identities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotDependency {
    pub scope: String,
    pub base_binding: String,
    pub catalog_sha256: String,
}

impl DatasetSpec {
    fn catalog_version(&self) -> u32 {
        if self.qualification.is_some()
            || !self.projections.is_empty()
            || !self.projection_applicability.is_empty()
        {
            3
        } else if !self.dependencies.is_empty() {
            2
        } else {
            1
        }
    }
    fn validate(&self) -> Result<Registry, FactError> {
        if let Some(q) = &self.qualification {
            q.validate()?;
        }
        graphite_schema::projection::validate_declarations(&self.projections)?;
        graphite_schema::projection::validate_applicability(
            &self.scope,
            &self.projections,
            &self.projection_applicability,
        )?;
        if self.scope.trim().is_empty()
            || self.scope.len() > 4096
            || self.scope.chars().any(char::is_control)
        {
            return Err(FactError::Invalid("invalid dataset scope".into()));
        }
        if self.dependencies.len() > graphite_schema::MAX_ELEMENTS {
            return Err(FactError::Invalid("too many snapshot dependencies".into()));
        }
        let mut scopes = BTreeSet::new();
        for dependency in &self.dependencies {
            if dependency.scope == self.scope
                || dependency.scope.trim().is_empty()
                || dependency.scope.len() > 4096
                || dependency.scope.chars().any(char::is_control)
                || !scopes.insert(&dependency.scope)
                || dependency.catalog_sha256.len() != 64
                || !dependency
                    .catalog_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || !dependency.base_binding.starts_with("sha256:")
                || dependency.base_binding.len() != 71
                || !dependency.base_binding.as_bytes()[7..]
                    .iter()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            {
                return Err(FactError::Invalid(
                    "invalid or repeated snapshot dependency".into(),
                ));
            }
        }
        let registry = Registry::new(self.families.iter().map(|f| f.definition.clone()))?;
        if registry.definitions().len() != self.families.len() {
            return Err(FactError::Invalid("duplicate inventory family".into()));
        }
        let mut claims = BTreeSet::new();
        for claim in &self.coverage {
            if claim.scope != self.scope {
                return Err(FactError::Invalid("coverage outside dataset scope".into()));
            }
            claim.validate(&registry)?;
            if !claims.insert((&claim.definition, &claim.domain, &claim.conditions)) {
                return Err(FactError::Invalid(
                    "duplicate coverage claim for the same domain and conditions".into(),
                ));
            }
        }
        Ok(registry)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u32,
    spec: DatasetSpec,
    payloads: Vec<Seal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    qualification_payload: Option<Seal>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Seal {
    bytes: u64,
    sha256: String,
}

/// Deltas since the preceding checkpoint. A zero delta polls for interruption.
pub trait FactControl {
    fn checkpoint(&self, work: u64, bytes: u64) -> Result<(), FactError>;
}
impl FactControl for () {
    fn checkpoint(&self, _: u64, _: u64) -> Result<(), FactError> {
        Ok(())
    }
}
impl<F: Fn(u64, u64) -> Result<(), FactError>> FactControl for F {
    fn checkpoint(&self, work: u64, bytes: u64) -> Result<(), FactError> {
        self(work, bytes)
    }
}
fn lock_controlled<'a, T>(
    m: &'a parking_lot::Mutex<T>,
    control: &dyn FactControl,
) -> Result<parking_lot::MutexGuard<'a, T>, FactError> {
    loop {
        control.checkpoint(0, 0)?;
        if let Some(guard) = m.try_lock_for(std::time::Duration::from_millis(10)) {
            return Ok(guard);
        }
    }
}

pub trait FactInventory {
    /// None denotes an absent capability. Only Ok(Some(n)) after the final seal check
    /// confirms that all declared qualification kinds were consumed.
    fn scan_qualification_controlled(
        &self,
        control: &dyn FactControl,
        _visit: &mut dyn FnMut(&graphite_schema::qualification::Item) -> Result<(), FactError>,
    ) -> Result<Option<u64>, FactError> {
        control.checkpoint(0, 0)?;
        if self.spec().qualification.is_some() {
            return Err(FactError::Unsupported(
                "inventory cannot read its declared qualifications".into(),
            ));
        }
        Ok(None)
    }
    fn snapshot(&self) -> Option<SnapshotDependency> {
        None
    }
    fn spec(&self) -> &DatasetSpec;
    fn registry(&self) -> &dyn graphite_schema::SchemaRegistry;
    /// Visits records as they are verified. A failed visit or scan has no
    /// completion count. The final digest covers the actual bytes consumed.
    fn scan(
        &self,
        family: &DefinitionId,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        self.scan_controlled(family, &(), visit)
    }
    fn scan_controlled(
        &self,
        family: &DefinitionId,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError>;
    fn validate_all(&self) -> Result<(), FactError> {
        self.validate_all_controlled(&())
    }
    fn validate_all_controlled(&self, control: &dyn FactControl) -> Result<(), FactError>;
}

pub struct FactStore {
    catalog_digest: String,
    catalog: Catalog,
    registry: Registry,
    base: BoundBase,
    files: Vec<Pinned>,
    qualification_file: Option<Pinned>,
    families: BTreeMap<DefinitionId, usize>,
}

impl FactStore {
    pub fn snapshot(&self) -> SnapshotDependency {
        SnapshotDependency {
            scope: self.catalog.spec.scope.clone(),
            base_binding: self.catalog.spec.base_binding.clone(),
            catalog_sha256: self.catalog_digest.clone(),
        }
    }
    pub fn base_binding(src: &GraphSource) -> Result<String, FactError> {
        src.with_flat_source(|flat| Ok(BoundBase::open(flat)?.binding))
    }
    pub fn base_binding_controlled(
        src: &GraphSource,
        control: &dyn FactControl,
    ) -> Result<String, FactError> {
        src.with_flat_source(|flat| Ok(BoundBase::open_mode(flat, false, control)?.binding))
    }
    pub fn open(src: &GraphSource) -> Result<Option<Self>, FactError> {
        Self::open_controlled(src, &())
    }
    pub fn open_controlled(
        src: &GraphSource,
        control: &dyn FactControl,
    ) -> Result<Option<Self>, FactError> {
        src.with_flat_source(|flat| Self::open_flat(flat, control))
    }
    fn open_flat(src: &GraphSource, control: &dyn FactControl) -> Result<Option<Self>, FactError> {
        control.checkpoint(0, 0)?;
        let names = fact_names(src, control)?;
        let physical = match src {
            GraphSource::Container(c) => c.fact_manifest(control)?,
            GraphSource::Dir(_) | GraphSource::CapturedDirectory(_) => None,
        };
        if let Some(manifest) = &physical {
            let mut actual = names.iter();
            for name in manifest.entries.keys() {
                control.checkpoint(1, 0)?;
                if name.starts_with("graph.facts.") && Some(name) != actual.next() {
                    return Err(FactError::Integrity(
                        "physical manifest disagrees with fact entry inventory".into(),
                    ));
                }
            }
            if actual.next().is_some() {
                return Err(FactError::Integrity(
                    "physical manifest omits fact entry".into(),
                ));
            }
        }
        if names.is_empty() {
            control.checkpoint(0, 0)?;
            return Ok(None);
        }
        let check_physical = |name: &str, length: u64, digest: &str| {
            if let Some(manifest) = &physical {
                if !manifest
                    .entries
                    .get(name)
                    .is_some_and(|entry| entry.size == length && entry.sha256 == digest)
                {
                    return Err(FactError::Integrity(format!(
                        "physical manifest binding mismatch for {name}"
                    )));
                }
            }
            Ok(())
        };
        let require = |name: &str| {
            Pinned::open(src, name)?.ok_or_else(|| FactError::Integrity(format!("missing {name}")))
        };
        let bytes = require(CATALOG_NAME)?.small(MAX_WIRE_BYTES, control)?;
        let raw_seal = require(SEAL_NAME)?.small(65, control)?;
        let digest = hex(&Sha256::digest(&bytes));
        check_physical(CATALOG_NAME, bytes.len() as u64, &digest)?;
        check_physical(
            SEAL_NAME,
            raw_seal.len() as u64,
            &hex(&Sha256::digest(&raw_seal)),
        )?;
        if raw_seal != format!("{digest}\n").as_bytes() {
            return Err(FactError::Integrity("catalogue digest mismatch".into()));
        }
        let catalog: Catalog = decode_item(&bytes)?;
        if !(1..=COMPACT_CATALOG_VERSION).contains(&catalog.version)
            || catalog.version < catalog.spec.catalog_version()
        {
            return Err(FactError::Unsupported(format!(
                "catalogue version {}",
                catalog.version
            )));
        }
        let registry = catalog.spec.validate()?;
        if catalog.payloads.len() != catalog.spec.families.len() {
            return Err(FactError::Integrity(
                "family seal count differs from inventory".into(),
            ));
        }
        let base = BoundBase::open_mode(src, false, control)?;
        if catalog.spec.base_binding != base.binding {
            return Err(FactError::Integrity(
                "catalogue belongs to a different base".into(),
            ));
        }
        let sealed_file = |name: &str, count: u64, seal: &Seal| -> Result<Pinned, FactError> {
            check_physical(name, seal.bytes, &seal.sha256)?;
            let file = require(name)?;
            if seal.sha256.len() != 64
                || !seal
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || file.len()? != seal.bytes
                || count > seal.bytes / 5
            {
                return Err(FactError::Integrity(format!(
                    "invalid entry length, count or digest for {name}"
                )));
            }
            Ok(file)
        };
        let qualification_file = match (&catalog.spec.qualification, &catalog.qualification_payload)
        {
            (None, None) => None,
            (Some(q), Some(seal)) => {
                Some(sealed_file(QUALIFICATION_NAME, q.counts.total()?, seal)?)
            }
            _ => {
                return Err(FactError::Integrity(
                    "qualification declaration and payload seal disagree".into(),
                ))
            }
        };
        let mut files = Vec::new();
        let mut families = BTreeMap::new();
        for (i, (family, seal)) in catalog
            .spec
            .families
            .iter()
            .zip(&catalog.payloads)
            .enumerate()
        {
            control.checkpoint(1, 0)?;
            let name = payload_name(i);
            let file = sealed_file(&name, family.count, seal)?;
            families.insert(family.definition.id.clone(), i);
            files.push(file);
        }
        if names.len() != files.len() + 2 + usize::from(qualification_file.is_some()) {
            return Err(FactError::Integrity(
                "undeclared entries in fact inventory".into(),
            ));
        }
        control.checkpoint(0, 0)?;
        Ok(Some(Self {
            catalog_digest: digest,
            catalog,
            registry,
            base,
            files,
            qualification_file,
            families,
        }))
    }
}

fn fact_names(src: &GraphSource, control: &dyn FactControl) -> Result<BTreeSet<String>, FactError> {
    let mut names = BTreeSet::new();
    match src {
        GraphSource::Dir(dir) => {
            for entry in std::fs::read_dir(dir)? {
                control.checkpoint(1, 0)?;
                let entry = entry?;
                let name = entry.file_name();
                if !name.as_encoded_bytes().starts_with(b"graph.facts.") {
                    continue;
                }
                let name = name
                    .to_str()
                    .ok_or_else(|| FactError::Integrity("non-UTF-8 fact entry name".into()))?;
                if !entry.file_type()?.is_file() {
                    return Err(FactError::Integrity(format!(
                        "fact input is not a regular file: {name}"
                    )));
                }
                names.insert(name.to_owned());
            }
        }
        GraphSource::CapturedDirectory(d) => {
            for name in d.names()? {
                control.checkpoint(1, 0)?;
                if name.starts_with("graph.facts.") {
                    names.insert(name.to_owned());
                }
            }
        }
        GraphSource::Container(c) => {
            for entry in c.entries() {
                control.checkpoint(1, 0)?;
                if entry.name.starts_with("graph.facts.") {
                    names.insert(entry.name.clone());
                }
            }
        }
    }
    Ok(names)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        text.push(DIGITS[usize::from(b >> 4)] as char);
        text.push(DIGITS[usize::from(b & 15)] as char);
    }
    text
}

#[cfg(test)]
pub(crate) mod tests;
