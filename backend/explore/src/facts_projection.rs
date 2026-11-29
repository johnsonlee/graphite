//! Published projections retain source identities and use the same pinned request budget as facts.
use super::*;
use graphite_schema::projection::{
    compile_scoped, discover_scoped, resolve_projection, ProjectionError, ProjectionEvaluator,
    ProjectionId,
};

fn projection_error(error: ProjectionError) -> Error {
    match error {
        ProjectionError::Schema(error) => error.into(),
        ProjectionError::Unsupported(operation) => {
            FactError::Unsupported(format!("projection operation {operation:?}")).into()
        }
        other => FactError::Invalid(other.to_string()).into(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute(
    request: &Request,
    leases: &[GraphLease],
    inventories: &[Option<Inventory>],
    id: &ProjectionId,
    limit: Option<u64>,
    after: Option<&Cursor>,
    control: &dyn FactControl,
    epoch: &str,
) -> Result<Vec<u8>, Error> {
    if request.legacy {
        return Err(FactError::Unsupported(
            "published projection execution requires explicit fact inventories".into(),
        )
        .into());
    }
    let stores = inventories
        .iter()
        .zip(leases)
        .map(|(inventory, lease)| {
            inventory
                .as_ref()
                .and_then(Inventory::stored)
                .ok_or_else(|| Error::UnknownInventory(lease.id.clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let federation = federate(&stores, control)?;
    let roots = &stores[..request.graphs.len()];
    let declaration = resolve_projection(
        id,
        roots.iter().map(|store| {
            store
                .spec()
                .projections
                .iter()
                .find(|projection| &projection.id == id)
        }),
    )
    .map_err(projection_error)?;
    for store in roots {
        federation.validate_projection(&store.spec().scope, id, control)?;
    }
    let registries = roots
        .iter()
        .map(|store| {
            Registry::new(
                store
                    .spec()
                    .families
                    .iter()
                    .map(|family| family.definition.clone()),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let capabilities = roots
        .iter()
        .zip(&registries)
        .map(|(store, registry)| {
            discover_scoped(
                declaration,
                registry,
                &store.spec().scope,
                store
                    .spec()
                    .projection_applicability
                    .iter()
                    .find(|s| s.projection == *id),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let definitions: Vec<_> = declaration
        .dependencies
        .iter()
        .cloned()
        .chain(
            capabilities
                .iter()
                .flat_map(|capability| &capability.bindings)
                .filter(|binding| binding.available())
                .map(|binding| binding.source.clone()),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Registry::compose_controlled(&registries.iter().collect::<Vec<_>>(), &definitions, || {
        control.checkpoint(1, 0)
    })?;
    let mut evaluators = Vec::new();
    for (store, local) in roots.iter().zip(&registries) {
        control.checkpoint(1, 0)?;
        evaluators.push(
            compile_scoped(
                declaration,
                local,
                &store.spec().scope,
                store
                    .spec()
                    .projection_applicability
                    .iter()
                    .find(|s| s.projection == *id),
            )
            .map_err(projection_error)?,
        );
    }
    let snapshots: Vec<_> = stores
        .iter()
        .zip(leases)
        .map(|(store, lease)| Snapshot {
            graph: lease.id.clone(),
            generation: lease.generation.to_string(),
            scope: store.spec().scope.clone(),
            base_binding: store.spec().base_binding.clone(),
        })
        .collect();
    let identity = serde_json::to_vec(&(
        "graphite.published-projection.v1",
        epoch,
        &request.graphs,
        &request.dependencies,
        id,
    ))
    .map_err(|error| Error::Facts(error.into()))?;
    let query: String = Sha256::digest(identity)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let offset = match after {
        Some(cursor) => {
            if cursor.version != 1 || cursor.query != query || cursor.snapshots != snapshots {
                return Err(Error::StaleCursor);
            }
            let offset = cursor
                .matched_offset
                .parse::<u64>()
                .map_err(|_| Error::StaleCursor)?;
            if offset.to_string() != cursor.matched_offset {
                return Err(Error::StaleCursor);
            }
            offset
        }
        None => 0,
    };
    let limit = limit.unwrap_or(1000).min(5000);
    let (mut matched, mut emitted) = (0u64, 0u64);
    let mut output = Output(Vec::new());
    output.raw(b"{\"records\":[")?;
    for (((store, lease), evaluator), capability) in
        roots.iter().zip(leases).zip(&evaluators).zip(&capabilities)
    {
        for binding in capability
            .bindings
            .iter()
            .filter(|binding| binding.available())
        {
            let mut output_failed = false;
            let result = federation.scan(
                &store.spec().scope,
                &binding.source,
                control,
                &mut |record| {
                    control.checkpoint(1, 0)?;
                    if let Some(row) = evaluator.project(&binding.binding, record)? {
                        matched = matched.checked_add(1).ok_or_else(|| {
                            FactError::Invalid("projection count overflow".into())
                        })?;
                        if matched > offset && emitted < limit {
                            #[derive(Serialize)]
                            struct Row<'a> {
                                graph: &'a str,
                                generation: String,
                                base_binding: &'a str,
                                record: graphite_schema::projection::ProjectedRow,
                            }
                            let result = (|| {
                                if emitted > 0 {
                                    output.raw(b",")?;
                                }
                                output.json(&Row {
                                    graph: &lease.id,
                                    generation: lease.generation.to_string(),
                                    base_binding: &store.spec().base_binding,
                                    record: row,
                                })
                            })();
                            if result.is_err() {
                                output_failed = true;
                                return Err(FactError::Interrupted);
                            }
                            emitted += 1;
                        }
                    }
                    Ok(())
                },
            );
            if output_failed {
                return Err(Error::OutputLimit);
            }
            result?;
        }
    }
    if offset > matched {
        return Err(Error::StaleCursor);
    }
    let next_offset = offset.checked_add(emitted).ok_or(Error::StaleCursor)?;
    let next = (matched > next_offset).then(|| Cursor {
        version: 1,
        query,
        snapshots,
        matched_offset: next_offset.to_string(),
    });
    output.raw(b"],\"next\":")?;
    output.json(&next)?;
    output.raw(b",\"summary\":")?;
    output.json(&json!({"records_matched": matched, "records_returned": emitted}))?;
    output.raw(b",\"execution_complete\":true}")?;
    Ok(output.0)
}
