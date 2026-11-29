//! Explicit generic-fact operations. Legacy queries do not open these inventories.
use crate::build_output::{Publication, Stage};
use clap::Subcommand;
use graphite_schema::{
    compile_selection, decode_item, decode_record, DefinitionId, FactRecord, FactSelection,
    Predicate, Selection, MAX_WIRE_BYTES,
};
use graphite_storage::facts::{
    federate, DatasetSpec, FactError, FactFederation, FactInventory, FactStore, FactWriter,
    LegacyFactStore,
};
use graphite_storage::GraphSource;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Evaluate an explicit static-route view and preserve its evidence in a new graph
    DeriveSystem {
        /// Snapshot containing the SystemView record
        graph: PathBuf,
        /// Local record ID of the graphite.system.static-route/1 SystemView
        #[arg(long)]
        view: String,
        /// Exact snapshots required by the view and its services
        #[arg(long = "dependency")]
        dependencies: Vec<PathBuf>,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Print the immutable legacy-node domain to use in an import specification
    Binding { graph: PathBuf },
    /// Import a dataset specification and typed NDJSON records into a fresh graph output
    Import {
        graph: PathBuf,
        #[arg(long)]
        spec: PathBuf,
        #[arg(long)]
        records: PathBuf,
        /// Qualification items, required exactly when the specification declares their inventory
        #[arg(long)]
        qualification: Option<PathBuf>,
        #[arg(long = "dependency")]
        dependencies: Vec<PathBuf>,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Print declared families (including empty ones), provenance and coverage
    Inventory {
        graph: PathBuf,
        /// Project stored legacy nodes through the shared semantic definitions
        #[arg(long)]
        legacy: bool,
    },
    /// Stream one definition's records, retaining snapshot attribution
    Select {
        graph: PathBuf,
        /// Project stored legacy nodes through the shared semantic definitions
        #[arg(long)]
        legacy: bool,
        /// Additional graphs participating in the same definition-checked selection
        #[arg(long = "graph")]
        additional: Vec<PathBuf>,
        /// Reference snapshots, not additional selected row sources
        #[arg(long = "dependency", conflicts_with = "legacy")]
        dependencies: Vec<PathBuf>,
        #[arg(long)]
        namespace: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        version: String,
        /// Named roles to project; omitted means all roles
        #[arg(long)]
        role: Vec<String>,
        /// Typed JSON predicate (equals/present/absent); repeated predicates are ANDed
        #[arg(long)]
        predicate: Vec<String>,
        /// Maximum emitted records; integrity validation still consumes the family
        #[arg(long)]
        limit: Option<u64>,
    },
    /// Export the complete declared dataset as spec.json and records.ndjson
    Export {
        graph: PathBuf,
        #[arg(long = "dependency", conflicts_with = "legacy")]
        dependencies: Vec<PathBuf>,
        /// Project stored legacy nodes through the shared semantic definitions
        #[arg(long)]
        legacy: bool,
        #[arg(short, long)]
        output: PathBuf,
    },
}

pub(crate) fn run(command: Command) -> Result<(), String> {
    execute(command).map_err(|error| error.to_string())
}

fn execute(command: Command) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        Command::DeriveSystem {
            graph,
            view,
            dependencies,
            output,
        } => {
            if output.symlink_metadata().is_ok() {
                return Err("system derivation requires a fresh output path".into());
            }
            let source = GraphSource::capture(&graph)?;
            let root =
                FactStore::open(&source)?.ok_or("system view requires a declared fact snapshot")?;
            let identity = graphite_schema::RecordRef {
                scope: root.spec().scope.clone(),
                definition: graphite_schema::system::profile::definition_id("SystemView"),
                id: view,
            };
            identity.validate()?;
            let dependencies = load_dependencies(&dependencies)?;
            let stores: Vec<_> = std::iter::once(&root).chain(&dependencies).collect();
            let verified =
                graphite_storage::system_profile::decode_system_view(&stores, &identity, &())?;
            let stage = Stage::new(&output)?;
            // A derivation has its own base. Source observations remain in their
            // immutable snapshots and are referenced by exact dependencies.
            graphite_storage::interchange::import_json(
                &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
                &stage.graph(),
            )?;
            let evaluation = graphite_storage::system_derivation::write_system_derivation(
                &stage.graph(),
                &verified,
                &stores,
                &(),
            )?;
            if output
                .extension()
                .is_some_and(|extension| extension == "graphite")
            {
                stage.pack_quiet(&output, Publication::CreateNew)?;
            } else {
                stage.publish_directory(&output)?;
            }
            serde_json::to_writer(std::io::stdout().lock(), &evaluation)?;
            println!();
        }
        Command::Binding { graph } => {
            println!(
                "{}",
                FactStore::base_binding(&GraphSource::capture(&graph)?)?
            );
        }
        Command::Import {
            graph,
            spec,
            records,
            qualification,
            dependencies,
            output,
        } => {
            // Publication is exclusive even if the source and output name coincide.
            if output.symlink_metadata().is_ok() {
                return Err("fact import requires a fresh output path".into());
            }
            let specification: DatasetSpec = decode_item(&read_bounded(&spec)?)?;
            let source = GraphSource::capture(&graph)?;
            let binding = FactStore::base_binding(&source)?;
            if specification.base_binding != binding {
                return Err("dataset specification does not bind this source graph".into());
            }
            let stage = Stage::new(&output)?;
            copy_graph(&source, &stage.graph())?;
            let staged = GraphSource::open(&stage.graph())?;
            if FactStore::base_binding(&staged)? != binding {
                return Err("source changed while copying the graph".into());
            }
            let dependencies = load_dependencies(&dependencies)?;
            if qualification.is_some() != specification.qualification.is_some() {
                return Err(
                    "--qualification must be supplied exactly when the specification declares it"
                        .into(),
                );
            }
            let items = qualification.map(File::open).transpose()?.map(|f| {
                Records::with_decoder(
                    BufReader::new(f),
                    decode_item::<graphite_schema::qualification::Item>,
                )
            });
            FactWriter::write_qualified_controlled(
                &stage.graph(),
                specification,
                Records::new(BufReader::new(File::open(records)?)),
                items.into_iter().flatten(),
                &dependencies.iter().collect::<Vec<_>>(),
                &(),
            )?;
            drop(staged);
            if output
                .extension()
                .is_some_and(|extension| extension == "graphite")
            {
                stage.pack(&output, Publication::CreateNew)?;
            } else {
                stage.publish_directory(&output)?;
            }
        }
        Command::Inventory { graph, legacy } => {
            let source = GraphSource::capture(&graph)?;
            let store = open_inventory(&source, legacy)?;
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            // null inventory means historical/unknown, never an empty complete inventory.
            serde_json::to_writer(
                &mut out,
                &serde_json::json!({
                    "inventory": store.as_ref().map(|store| store.spec()),
                    "snapshot": store.as_ref().and_then(|store| store.snapshot()),
                    "payloads_validated": false
                }),
            )?;
            writeln!(out)?;
        }
        Command::Select {
            graph,
            legacy,
            additional,
            dependencies,
            namespace,
            name,
            version,
            role,
            predicate,
            limit,
        } => {
            let graphs: Vec<_> = std::iter::once(graph).chain(additional).collect();
            let mut stores = Vec::new();
            let mut scopes = std::collections::BTreeSet::new();
            for graph in &graphs {
                let source = GraphSource::capture(graph)?;
                let store = open_inventory(&source, legacy)?.ok_or_else(|| {
                    format!(
                        "{}: no fact inventory; coverage is unknown",
                        graph.display()
                    )
                })?;
                if !scopes.insert(store.spec().scope.clone()) {
                    return Err(format!(
                        "repeated snapshot scope: {}; select each snapshot once",
                        store.spec().scope
                    )
                    .into());
                }
                stores.push(store);
            }
            let dependencies = load_dependencies(&dependencies)?;
            let sources: Vec<_> = stores
                .iter()
                .filter_map(Inventory::stored)
                .chain(&dependencies)
                .collect();
            let federation = if !legacy {
                Some(federate(&sources, &())?)
            } else {
                None
            };
            let definition = DefinitionId {
                namespace,
                name,
                version,
            };
            // Preflight meaning across every source before emitting any record.
            // Conflicts in unrelated families do not prevent this selection.
            let registries = stores
                .iter()
                .map(|store| {
                    graphite_schema::Registry::new(
                        store
                            .spec()
                            .families
                            .iter()
                            .map(|family| family.definition.clone()),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            let composed = graphite_schema::Registry::compose(
                &registries.iter().collect::<Vec<_>>(),
                std::slice::from_ref(&definition),
            )?;
            for store in &stores {
                if store.registry().definition(&definition).is_none() {
                    return Err(format!("snapshot {} has no inventory for the requested definition; coverage is unknown", store.spec().scope).into());
                }
            }
            let selection = compile_selection(
                &composed,
                Selection {
                    definition: definition.clone(),
                    roles: role,
                    predicates: predicate
                        .iter()
                        .map(|raw| decode_item::<Predicate>(raw.as_bytes()))
                        .collect::<Result<Vec<_>, _>>()?,
                },
            )?;
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            let mut emitted = 0_u64;
            let mut scanned = 0_u64;
            let mut matched = 0_u64;
            for (graph, store) in graphs.iter().zip(&stores) {
                let mut visit = |record: &FactRecord| {
                    if let Some(record) = selection.select(record)? {
                        matched = matched
                            .checked_add(1)
                            .ok_or_else(|| FactError::Invalid("matched count overflow".into()))?;
                        if limit.is_none_or(|limit| emitted < limit) {
                            write_json(
                                &mut out,
                                &serde_json::json!({
                                    "source": {"graph": graph, "base_binding": store.spec().base_binding},
                                    "record": record
                                }),
                            )?;
                            emitted += 1;
                        }
                    }
                    Ok(())
                };
                let count = if let Some(federation) = &federation {
                    federation.scan(&store.spec().scope, &definition, &(), &mut visit)?
                } else {
                    store.scan(&definition, &mut visit)?
                };
                scanned = scanned.checked_add(count).ok_or("record count overflow")?;
            }
            write_json(
                &mut out,
                &serde_json::json!({
                    "execution_complete": true, "records_scanned": scanned,
                    "records_matched": matched,
                    "records_emitted": emitted, "truncated": matched > emitted,
                    "scopes": scopes,
                    "coverage": stores.iter().flat_map(|store| &store.spec().coverage)
                        .filter(|claim| claim.definition == definition).collect::<Vec<_>>()
                }),
            )?;
        }
        Command::Export {
            dependencies,
            graph,
            output,
            legacy,
        } => {
            let source = GraphSource::capture(&graph)?;
            let store =
                open_inventory(&source, legacy)?.ok_or("no fact inventory; coverage is unknown")?;
            let dependencies = load_dependencies(&dependencies)?;
            let sources: Vec<_> = store.stored().into_iter().chain(&dependencies).collect();
            let federation = if !legacy {
                Some(federate(&sources, &())?)
            } else {
                None
            };
            // Reuse exclusive directory publication. Failed scans never publish a partial export.
            let stage = Stage::new(&output)?;
            std::fs::create_dir(stage.graph())?;
            let mut specification = File::create(stage.graph().join("spec.json"))?;
            serde_json::to_writer(&mut specification, store.spec())?;
            specification.sync_all()?;
            let mut records =
                std::io::BufWriter::new(File::create(stage.graph().join("records.ndjson"))?);
            for family in &store.spec().families {
                let mut visit = |record: &FactRecord| {
                    let bytes = graphite_schema::encode_record(record)?;
                    records
                        .write_all(&bytes)
                        .and_then(|()| records.write_all(b"\n"))
                        .map_err(|error| FactError::Invalid(error.to_string()))
                };
                if let Some(federation) = &federation {
                    federation.scan(&store.spec().scope, &family.definition.id, &(), &mut visit)?;
                } else {
                    store.scan(&family.definition.id, &mut visit)?;
                }
            }
            records.flush()?;
            records.get_ref().sync_all()?;
            if store.spec().qualification.is_some() {
                // Check scoped premises and counts before publishing any part of this export.
                graphite_storage::facts::qualification::qualified_view(
                    &sources,
                    &store.spec().scope,
                    &(),
                )?;
                let mut output = std::io::BufWriter::new(File::create(
                    stage.graph().join("qualification.ndjson"),
                )?);
                store.scan_qualification_controlled(&(), &mut |item| {
                    output.write_all(&graphite_schema::qualification::encode_item(item)?)?;
                    output.write_all(b"\n")?;
                    Ok(())
                })?;
                output.flush()?;
                output.get_ref().sync_all()?;
            }
            stage.publish_directory(&output)?;
        }
    }
    Ok(())
}

fn write_json(out: &mut impl Write, value: &serde_json::Value) -> Result<(), FactError> {
    serde_json::to_writer(&mut *out, value)
        .map_err(|error| FactError::Invalid(error.to_string()))?;
    out.write_all(b"\n")
        .map_err(|error| FactError::Invalid(error.to_string()))
}

enum Inventory {
    Stored(Box<FactStore>),
    Legacy(Box<LegacyFactStore>),
}
impl Inventory {
    fn stored(&self) -> Option<&FactStore> {
        match self {
            Self::Stored(store) => Some(store),
            _ => None,
        }
    }
}
impl std::ops::Deref for Inventory {
    type Target = dyn FactInventory;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Stored(store) => store.as_ref(),
            Self::Legacy(store) => store.as_ref(),
        }
    }
}
fn open_inventory(source: &GraphSource, legacy: bool) -> Result<Option<Inventory>, FactError> {
    if legacy {
        Ok(Some(Inventory::Legacy(Box::new(LegacyFactStore::open(
            source,
        )?))))
    } else {
        Ok(FactStore::open(source)?
            .map(Box::new)
            .map(Inventory::Stored))
    }
}
fn load_dependencies(paths: &[PathBuf]) -> Result<Vec<FactStore>, FactError> {
    paths
        .iter()
        .map(|path| {
            let source = GraphSource::capture(path)
                .map_err(|error| FactError::Integrity(error.to_string()))?;
            FactStore::open(&source)?.ok_or_else(|| {
                FactError::Invalid(format!("{}: no declared fact snapshot", path.display()))
            })
        })
        .collect()
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    use std::io::Read;
    let mut data = Vec::new();
    File::open(path)?
        .take(MAX_WIRE_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > MAX_WIRE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "specification exceeds wire limit",
        ));
    }
    Ok(data)
}

/// A malformed or oversized line terminates import. `lines()` would allocate an
/// unbounded record before schema validation had an opportunity to reject it.
type Decoder<T> = fn(&[u8]) -> Result<T, graphite_schema::SchemaError>;
struct Records<R, T = FactRecord> {
    decode: Decoder<T>,
    reader: R,
    done: bool,
}
impl<R: BufRead> Records<R> {
    fn new(reader: R) -> Self {
        Self::with_decoder(reader, decode_record)
    }
}
impl<R: BufRead, T> Records<R, T> {
    fn with_decoder(reader: R, decode: Decoder<T>) -> Self {
        Self {
            reader,
            decode,
            done: false,
        }
    }
}
impl<R: BufRead, T> Iterator for Records<R, T> {
    type Item = Result<T, FactError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let mut line = Vec::new();
        loop {
            let chunk = match self.reader.fill_buf() {
                Ok(chunk) => chunk,
                Err(error) => {
                    self.done = true;
                    return Some(Err(FactError::Invalid(error.to_string())));
                }
            };
            if chunk.is_empty() {
                self.done = true;
                if line.is_empty() {
                    return None;
                }
                break;
            }
            let end = chunk
                .iter()
                .position(|&byte| byte == b'\n')
                .map(|pos| pos + 1);
            let take = end.unwrap_or(chunk.len());
            if line.len() + take > MAX_WIRE_BYTES + 1 {
                self.done = true;
                return Some(Err(FactError::Invalid("record exceeds wire limit".into())));
            }
            line.extend_from_slice(&chunk[..take]);
            self.reader.consume(take);
            if end.is_some() {
                break;
            }
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        let parsed = (self.decode)(&line).map_err(FactError::from);
        if parsed.is_err() {
            self.done = true;
        }
        Some(parsed)
    }
}

fn copy_graph(source: &GraphSource, output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    match source {
        GraphSource::Container(container) => {
            let report = container.verify()?;
            if !report.ok() {
                return Err(format!(
                    "source archive failed integrity validation: {:?}",
                    report.failures
                )
                .into());
            }
            container.unpack(output)?;
        }
        GraphSource::Dir(directory) => copy_directory(directory, output)?,
        GraphSource::CapturedDirectory(snapshot) => snapshot.copy_to(output)?,
    }
    Ok(())
}

fn copy_directory(source: &Path, output: &Path) -> std::io::Result<()> {
    std::fs::create_dir(output)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let destination = output.join(entry.file_name());
        if kind.is_dir() {
            copy_directory(&entry.path(), &destination)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), destination)?;
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "graph copy refuses symlinks and special files",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_schema::{RecordRef, Value};
    use std::collections::BTreeMap;

    fn record() -> FactRecord {
        FactRecord {
            reference: RecordRef {
                scope: "snapshot-a".into(),
                definition: DefinitionId {
                    namespace: "example".into(),
                    name: "declaration".into(),
                    version: "1".into(),
                },
                id: "unused-declaration".into(),
            },
            roles: BTreeMap::from([("value".into(), Value::U64(u64::MAX))]),
        }
    }

    #[test]
    fn ndjson_retains_exact_values_and_accepts_final_line_without_newline() {
        let expected = record();
        let bytes = graphite_schema::encode_record(&expected).unwrap();
        let mut input = bytes.clone();
        input.push(b'\n');
        input.extend_from_slice(&bytes);
        let records: Vec<_> = Records::new(BufReader::with_capacity(7, input.as_slice()))
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(records, vec![expected.clone(), expected]);
    }

    #[test]
    fn malformed_and_oversized_records_terminate_without_skipping_to_valid_rows() {
        let valid = graphite_schema::encode_record(&record()).unwrap();
        for invalid in [b"{}".to_vec(), vec![b' '; MAX_WIRE_BYTES + 1]] {
            let mut input = invalid;
            input.push(b'\n');
            input.extend_from_slice(&valid);
            let mut rows = Records::new(BufReader::with_capacity(17, input.as_slice()));
            assert!(rows.next().unwrap().is_err());
            assert!(rows.next().is_none());
        }
    }

    #[test]
    fn copying_preserves_unfamiliar_files_without_touching_source() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        std::fs::create_dir_all(source.join("extension")).unwrap();
        std::fs::write(source.join("extension/unknown"), b"opaque\0payload").unwrap();
        let output = root.path().join("output");
        copy_directory(&source, &output).unwrap();
        assert_eq!(
            std::fs::read(output.join("extension/unknown")).unwrap(),
            b"opaque\0payload"
        );
        assert_eq!(
            std::fs::read(source.join("extension/unknown")).unwrap(),
            b"opaque\0payload"
        );
    }
}
