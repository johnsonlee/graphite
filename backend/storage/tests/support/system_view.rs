//! Real sealed system profile inputs for storage, HTTP and MCP correctness tests.
use graphite_schema::{
    system::profile, Coverage, CoverageClaim, Definition, FactRecord, RecordRef, Value,
};
use graphite_storage::{
    facts::{DatasetSpec, FactStore, FactWriter, FamilySpec},
    GraphSource,
};
use std::path::Path;

pub(super) fn id(scope: &str, f: &str, k: &str) -> RecordRef {
    RecordRef {
        scope: scope.into(),
        definition: profile::definition_id(f),
        id: k.into(),
    }
}
pub(super) fn refv(scope: &str, f: &str, k: &str) -> Value {
    Value::RecordRef(id(scope, f, k))
}
pub(super) fn text(v: &str) -> Value {
    Value::String(v.into())
}
pub(super) fn row<const N: usize>(
    s: &str,
    f: &str,
    k: &str,
    fields: [(&str, Value); N],
) -> FactRecord {
    FactRecord {
        reference: id(s, f, k),
        roles: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
    }
}
pub(super) fn claim(scope: &str, family: &str, domain: &str, environment: &str) -> CoverageClaim {
    CoverageClaim {
        scope: scope.into(),
        definition: profile::definition_id(family),
        domain: domain.into(),
        conditions: profile::coverage_conditions(environment),
        coverage: Coverage::Complete,
    }
}
pub(super) fn save(
    dir: &Path,
    scope: &str,
    defs: &[Definition],
    rows: Vec<FactRecord>,
    claims: Vec<CoverageClaim>,
    direct: &[&FactStore],
    supplied: &[&FactStore],
) -> FactStore {
    graphite_storage::interchange::import_json(
        &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
        dir,
    )
    .unwrap();
    let source = GraphSource::open(dir).unwrap();
    let spec = DatasetSpec {
        qualification: None,
        projections: Vec::new(),
        projection_applicability: Vec::new(),
        scope: scope.into(),
        base_binding: FactStore::base_binding(&source).unwrap(),
        families: defs
            .iter()
            .map(|d| FamilySpec {
                definition: d.clone(),
                count: rows
                    .iter()
                    .filter(|r| r.reference.definition == d.id)
                    .count() as u64,
            })
            .collect(),
        runs: vec![],
        coverage: claims,
        dependencies: direct.iter().map(|s| s.snapshot()).collect(),
    };
    FactWriter::write_with_dependencies(dir, spec, rows.into_iter().map(Ok), supplied).unwrap();
    FactStore::open(&GraphSource::capture(dir).unwrap())
        .unwrap()
        .unwrap()
}

pub(super) fn write_view_fixture(root: &Path) -> (FactStore, FactStore, FactStore) {
    let defs = profile::definitions();
    let handler = id("sdk", "Handler", "H1");
    let shared = save(
        &root.join("sdk"),
        "sdk",
        defs,
        vec![row("sdk", "Handler", "H1", [("symbol", text("refund"))])],
        vec![],
        &[],
        &[],
    );
    let s = "deployments";
    let members = ["orders", "billing", "payments", "legacy"];
    let mut rows = vec![];
    for m in members {
        rows.push(row(s, "ServiceRevision", m, [("service_key", text(m))]));
        rows.push(row(
            s,
            "Contribution",
            m,
            [
                ("service", refv(s, "ServiceRevision", m)),
                ("source_scope", text("sdk")),
            ],
        ));
    }
    // The same service is also attributed to its local immutable snapshot.
    rows.push(row(
        s,
        "Contribution",
        "orders-local",
        [
            ("service", refv(s, "ServiceRevision", "orders")),
            ("source_scope", text(s)),
        ],
    ));
    for k in ["C7", "C8"] {
        rows.push(row(
            s,
            "Request",
            k,
            [
                ("service", refv(s, "ServiceRevision", "orders")),
                ("contribution", refv(s, "Contribution", "orders")),
                ("protocol", text("HTTP")),
                ("operation", text("POST")),
                ("path", text("/refunds")),
                ("destination_alias", text("pay")),
            ],
        ));
    }
    rows.push(row(
        s,
        "Request",
        "B2",
        [
            ("service", refv(s, "ServiceRevision", "billing")),
            ("contribution", refv(s, "Contribution", "billing")),
            ("protocol", text("HTTP")),
            ("operation", text("POST")),
            ("path", text("/refunds")),
        ],
    ));
    for service in ["payments", "billing"] {
        rows.push(row(
            s,
            "Provider",
            service,
            [
                ("service", refv(s, "ServiceRevision", service)),
                ("contribution", refv(s, "Contribution", service)),
                ("protocol", text("HTTP")),
                ("operation", text("POST")),
                ("path", text("/refunds")),
                ("handler", Value::RecordRef(handler.clone())),
            ],
        ));
    }
    let mut claims = vec![];
    for m in ["orders", "billing", "payments"] {
        claims.push(claim(s, "Request", m, "staging"));
        claims.push(claim(s, "Provider", m, "staging"));
    }
    claims.push(claim(s, "Request", "legacy", "other-environment"));
    let deployments = save(
        &root.join("deployments"),
        s,
        defs,
        rows,
        claims,
        &[&shared],
        &[&shared],
    );
    let v = "views";
    let mut rows = vec![];
    let mut claims = vec![];
    for env in ["staging", "production"] {
        rows.push(row(v, "SystemView", env, [("environment", text(env))]));
        for m in members {
            rows.push(row(
                v,
                "Membership",
                &format!("{env}/{m}"),
                [
                    ("view", refv(v, "SystemView", env)),
                    ("service", refv(s, "ServiceRevision", m)),
                ],
            ));
        }
        rows.push(row(
            v,
            "RouteDomain",
            env,
            [
                ("view", refv(v, "SystemView", env)),
                ("caller", refv(s, "ServiceRevision", "orders")),
                ("alias", text("pay")),
            ],
        ));
        rows.push(row(
            v,
            "Route",
            env,
            [
                ("view", refv(v, "SystemView", env)),
                ("caller", refv(s, "ServiceRevision", "orders")),
                (
                    "destination",
                    refv(
                        s,
                        "ServiceRevision",
                        if env == "staging" {
                            "payments"
                        } else {
                            "billing"
                        },
                    ),
                ),
                ("alias", text("pay")),
                ("priority", Value::I32(5)),
            ],
        ));
        claims.push(claim(v, "Membership", env, env));
    }
    claims.push(claim(v, "Route", "staging", "staging"));
    let mut wrong = claim(v, "Route", "production", "production");
    wrong
        .conditions
        .insert("rule".into(), "different precedence".into());
    claims.push(wrong);
    let views_path = root.join("views");
    let views = save(
        &views_path,
        v,
        defs,
        rows,
        claims,
        &[&deployments],
        &[&shared, &deployments],
    );
    (views, deployments, shared)
}
