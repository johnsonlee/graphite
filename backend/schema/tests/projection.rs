use graphite_schema::{
    decode_item,
    projection::{
        compile_projection, discover, legacy_capabilities, resolve_projection,
        validate_declarations, ProjectedRow, ProjectionError, ProjectionEvaluator,
        PublishedProjection,
    },
    Definition, FactRecord, Registry, Role, Value, ValueType, MAX_WIRE_BYTES,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Fixture {
    source: Definition,
    projection: PublishedProjection,
    future: PublishedProjection,
    records: Vec<FactRecord>,
    expected: Vec<Option<serde_json::Value>>,
}
fn fixture() -> Fixture {
    decode_item(include_bytes!("fixtures/projection_v1.json")).unwrap()
}
fn output(row: Option<ProjectedRow>) -> Option<serde_json::Value> {
    row.map(|v| serde_json::to_value(v).unwrap())
}

#[test]
fn shared_contract_projects_exact_typed_values_and_keeps_source_identity() {
    let f = fixture();
    let registry = Registry::new([f.source]).unwrap();
    validate_declarations(&[f.projection.clone(), f.future.clone()]).unwrap();
    let cap = discover(&f.projection, &registry).unwrap();
    assert!(cap.supported && cap.bindings[0].available());
    let eval = compile_projection(&f.projection, &registry).unwrap();
    for (record, expected) in f.records.iter().zip(f.expected) {
        assert_eq!(
            output(eval.project("acme-request", record).unwrap()),
            expected
        );
    }
    let mut record = f.records[0].clone();
    record.roles.insert("attempt".into(), Value::U64(u64::MAX));
    let row = eval.project("acme-request", &record).unwrap().unwrap();
    assert_eq!(row.roles["attempt"], Value::U64(u64::MAX));
    assert_eq!(row.source, record.reference);
    assert_ne!(row.source.definition.name, row.projection.name);
    assert!(eval.project("other", &record).is_err());
    record.roles.insert("attempt".into(), Value::I64(-1));
    assert!(eval.project("acme-request", &record).is_err());
}

#[test]
fn unsupported_operations_survive_transfer_without_disabling_unrelated_revisions() {
    let f = fixture();
    let registry = Registry::new([f.source]).unwrap();
    let bytes = serde_json::to_vec(&f.future).unwrap();
    let round: PublishedProjection = decode_item(&bytes).unwrap();
    assert_eq!(round, f.future);
    assert_eq!(
        round.bindings[0].plan.parameters,
        Value::List(vec![
            Value::U64(u64::MAX),
            Value::Null,
            Value::U64(u64::MAX)
        ])
    );
    let cap = discover(&round, &registry).unwrap();
    assert!(!cap.supported);
    assert_eq!(
        cap.bindings[0].unsupported_operations,
        [round.bindings[0].plan.operation.clone()]
    );
    assert!(matches!(
        compile_projection(&round, &registry),
        Err(ProjectionError::Unsupported(_))
    ));
    assert!(compile_projection(&f.projection, &registry).is_ok());
    let mut guarded = f.projection.clone();
    guarded.bindings[0]
        .required
        .push(round.bindings[0].plan.operation.clone());
    assert!(!discover(&guarded, &registry).unwrap().supported);
    assert!(matches!(
        compile_projection(&guarded, &registry),
        Err(ProjectionError::Unsupported(_))
    ));
}

#[test]
fn selected_graphs_require_the_complete_projection_and_bound_source_definitions() {
    let f = fixture();
    let a = &f.projection;
    assert_eq!(resolve_projection(&a.id, [Some(a), Some(a)]).unwrap(), a);
    assert!(matches!(
        resolve_projection(&a.id, [Some(a), None]),
        Err(ProjectionError::Missing(_))
    ));
    let mut b = a.clone();
    let mut extra = b.bindings[0].clone();
    extra.id = "second".into();
    b.bindings.push(extra);
    assert!(matches!(
        resolve_projection(&a.id, [Some(a), Some(&b)]),
        Err(ProjectionError::Conflict(_))
    ));
    let registry = Registry::new([]).unwrap();
    assert_eq!(
        discover(a, &registry).unwrap().bindings[0].missing_definitions,
        [f.source.id]
    );
    assert!(compile_projection(a, &registry).is_err());
    assert!(validate_declarations(&[a.clone(), a.clone()]).is_err());
}

#[test]
fn mappings_cannot_strengthen_presence_retype_values_or_hide_invalid_fields() {
    let f = fixture();
    let registry = Registry::new([f.source]).unwrap();
    for field in [
        Role {
            required: true,
            value_type: ValueType::U64,
        },
        Role {
            required: false,
            value_type: ValueType::String,
        },
    ] {
        let mut projection = f.projection.clone();
        projection.fields.insert("attempt".into(), field);
        assert!(compile_projection(&projection, &registry).is_err());
    }
    let mut projection = f.projection;
    projection.fields.remove("attempt");
    assert!(projection.validate().is_err());
}

#[test]
fn alias_fanout_is_bounded_before_materializing_a_large_projected_row() {
    let f = fixture();
    let registry = Registry::new([f.source]).unwrap();
    let mut p = f.projection;
    p.fields.clear();
    let Value::Record(params) = &mut p.bindings[0].plan.parameters else {
        panic!()
    };
    let mut aliases = BTreeMap::new();
    for i in 0..8 {
        let name = format!("path{i}");
        p.fields.insert(
            name.clone(),
            Role {
                required: true,
                value_type: ValueType::String,
            },
        );
        aliases.insert(name, Value::String("path".into()));
    }
    params.insert("roles".into(), Value::Record(aliases));
    let mut row = f.records[0].clone();
    row.roles
        .insert("path".into(), Value::String("a".repeat(MAX_WIRE_BYTES / 4)));
    let eval = compile_projection(&p, &registry).unwrap();
    assert!(eval.project("acme-request", &row).is_err());
}

#[test]
fn existing_projection_revisions_expose_their_real_interfaces_and_engine_policies() {
    let caps = legacy_capabilities();
    assert_eq!(caps.len(), 4);
    let native = caps
        .iter()
        .find(|c| c.id.namespace == "graphite.compat.cypher.rust")
        .unwrap();
    assert_eq!(native.sources.len(), 17);
    assert_eq!(
        native.contract["nodes"]["CallSiteNode"]["aliases"],
        json!(["CallSite"])
    );
    let jvm = caps
        .iter()
        .find(|c| c.id.namespace == "graphite.compat.cypher.jvm")
        .unwrap();
    assert_ne!(
        native.contract["semantics"]["constantMatcher"],
        jvm.contract["semantics"]["constantMatcher"]
    );
    let detail = caps
        .iter()
        .find(|c| c.id.namespace == "graphite.compat.explore.native")
        .unwrap();
    assert_eq!(detail.interface, "explore.detail");
    assert_eq!(detail.sources.len(), 22);
    assert_eq!(
        detail.contract["semantics"]["number"],
        "serde-json-widen-f32-null-nonfinite"
    );
}

#[test]
fn opaque_plans_still_obey_wire_shape_and_whole_inventory_limits() {
    let f = fixture();
    let mut future = f.future;
    let mut parameter = Value::Null;
    for _ in 0..80 {
        parameter = Value::List(vec![parameter]);
    }
    future.bindings[0].plan.parameters = parameter;
    assert!(future.validate().is_err());
    future.bindings[0].plan.parameters = Value::String("x".repeat(MAX_WIRE_BYTES / 2));
    assert!(future.validate().is_ok());
    let mut second = future.clone();
    second.id.revision = "other".into();
    assert!(validate_declarations(&[future, second]).is_err());

    let mut projection = f.projection;
    let mut extra = f.source.id.clone();
    extra.name = "InterpretationContext".into();
    projection.dependencies.push(extra.clone());
    let registry = Registry::new([f.source]).unwrap();
    let discovery = discover(&projection, &registry).unwrap();
    assert!(!discovery.supported && !discovery.bindings[0].supported);
    assert_eq!(discovery.missing_dependencies, [extra]);
    assert!(compile_projection(&projection, &registry).is_err());
}

#[test]
fn heterogeneous_snapshots_execute_the_same_revision_with_attested_local_bindings() {
    use graphite_schema::projection::{
        compile_scoped, discover_scoped, validate_applicability, BindingApplicability,
        ProjectionApplicability,
    };
    let f = fixture();
    let mut declaration = f.projection;
    let mut native = f.source.clone();
    native.id.namespace = "native.http".into();
    let mut binding = declaration.bindings[0].clone();
    binding.id = "native-request".into();
    binding.source = native.id.clone();
    declaration.bindings.push(binding);
    let statements: Vec<ProjectionApplicability> =
        decode_item(include_bytes!("fixtures/projection_applicability.json")).unwrap();
    let mut rows = Vec::new();
    for (index, (definition, statement)) in
        [f.source, native].into_iter().zip(&statements).enumerate()
    {
        let local = Registry::new([definition.clone()]).unwrap();
        let declarations = std::slice::from_ref(&declaration);
        validate_applicability(
            &statement.scope,
            declarations,
            std::slice::from_ref(statement),
        )
        .unwrap();
        assert!(compile_projection(&declaration, &local).is_err());
        let cap = discover_scoped(&declaration, &local, &statement.scope, Some(statement)).unwrap();
        assert!(cap.supported);
        assert_eq!(cap.bindings.iter().filter(|b| b.supported).count(), 1);
        let eval = compile_scoped(&declaration, &local, &statement.scope, Some(statement)).unwrap();
        let mut record = f.records[0].clone();
        record.reference.definition = definition.id;
        let active = &declaration.bindings[index].id;
        let inactive = &declaration.bindings[1 - index].id;
        assert!(eval.project(active, &record).is_err());
        record.reference.scope = statement.scope.clone();
        rows.push(eval.project(active, &record).unwrap().unwrap().source);
        assert!(eval.project(inactive, &record).is_err());
        let mut unknown = statement.clone();
        unknown.bindings.insert(
            inactive.clone(),
            BindingApplicability::Unknown {
                reason: "input profile undetermined".into(),
            },
        );
        assert!(
            !discover_scoped(&declaration, &local, &statement.scope, Some(&unknown))
                .unwrap()
                .supported
        );
        assert!(compile_scoped(&declaration, &local, &statement.scope, Some(&unknown)).is_err());
        unknown.bindings.remove(inactive);
        assert!(validate_applicability(&statement.scope, declarations, &[unknown]).is_err());
        assert!(compile_scoped(&declaration, &local, "wrong", Some(statement)).is_err());
    }
    assert_eq!(rows[0].scope, "snapshot:JVM");
    assert_eq!(rows[1].scope, "snapshot:native");
}
