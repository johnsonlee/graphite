#[path = "support/system_view.rs"]
mod fixture;
use fixture::*;
use graphite_schema::{
    system::{derivation, profile},
    FactRecord, Value,
};
use graphite_storage::{
    facts::{federate, FactFederation, FactInventory, FactStore},
    system_derivation::write_system_derivation,
    system_profile::decode_system_view,
    GraphSource,
};
use std::path::Path;

fn base(dir: &Path) {
    graphite_storage::interchange::import_json(
        &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
        dir,
    )
    .unwrap();
}
fn rows(store: &FactStore, dependencies: &[&FactStore], family: &str) -> Vec<FactRecord> {
    let mut stores = vec![store];
    stores.extend(dependencies);
    let fed = federate(&stores, &()).unwrap();
    let mut rows = vec![];
    fed.scan(
        &store.spec().scope,
        &derivation::definition_id(family),
        &(),
        &mut |r| {
            rows.push(r.clone());
            Ok(())
        },
    )
    .unwrap();
    rows
}

#[test]
fn directory_and_archive_reopen_the_same_qualified_rule_results_and_input_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let (views, services, sdk) = write_view_fixture(tmp.path());
    let extra = save(
        &tmp.path().join("unrelated"),
        "unrelated",
        profile::definitions(),
        vec![],
        vec![],
        &[],
        &[],
    );
    let deps = [&views, &services, &sdk];
    let supplied = [&extra, &sdk, &views, &services];
    let mut previous = None;
    for env in ["staging", "production"] {
        let identity = id("views", "SystemView", env);
        let view = decode_system_view(&supplied, &identity, &()).unwrap();
        let path = tmp.path().join(env);
        base(&path);
        let result = write_system_derivation(&path, &view, &supplied, &()).unwrap();
        let archive = tmp.path().join(format!("{env}.graphite"));
        graphite_storage::container::pack(&path, &archive).unwrap();
        for source in [&path, &archive] {
            let store = FactStore::open(&GraphSource::capture(source).unwrap())
                .unwrap()
                .unwrap();
            let snapshots = &store.spec().dependencies;
            assert_eq!(snapshots.len(), 3);
            for src in deps {
                assert!(snapshots.contains(&src.snapshot()));
            }
            let eval = rows(&store, &deps, "Evaluation");
            assert_eq!(eval.len(), 1);
            assert_eq!(eval[0].reference, result);
            assert_eq!(eval[0].roles["view"], Value::RecordRef(identity.clone()));
            assert_eq!(eval[0].roles["environment"], text(env));
            assert_eq!(eval[0].roles["rule"], text(profile::RULE));
            let resolutions = rows(&store, &deps, "Resolution");
            assert_eq!(resolutions.len(), 3);
            let candidates = rows(&store, &deps, "Candidate");
            assert_eq!(candidates.len(), 2);
            for r in resolutions {
                let Value::RecordRef(req) = &r.roles["request"] else {
                    panic!()
                };
                assert_eq!(r.roles["evaluation"], Value::RecordRef(result.clone()));
                let supported = candidates
                    .iter()
                    .find(|c| c.roles["resolution"] == Value::RecordRef(r.reference.clone()));
                if req.id == "B2" {
                    assert_eq!(r.roles["status"], text("unresolved"));
                    assert_eq!(r.roles["candidate_domain_closed"], Value::Bool(false));
                    assert!(supported.is_none());
                } else {
                    assert!(["C7", "C8"].contains(&req.id.as_str()));
                    let complete = env == "staging";
                    assert_eq!(
                        r.roles["status"],
                        text(if complete { "bound" } else { "candidates" })
                    );
                    assert_eq!(r.roles["candidate_domain_closed"], Value::Bool(complete));
                    let candidate = supported.unwrap();
                    let target = if complete { "payments" } else { "billing" };
                    assert_eq!(
                        candidate.roles["service"],
                        refv("deployments", "ServiceRevision", target)
                    );
                    assert_eq!(candidate.roles["handler"], refv("sdk", "Handler", "H1"));
                    assert_eq!(
                        candidate.roles["routes"],
                        Value::List(vec![refv("views", "Route", env)])
                    );
                    assert_eq!(
                        candidate.roles["providers"],
                        Value::List(vec![refv("deployments", "Provider", target)])
                    );
                }
            }
            let premises = rows(&store, &deps, "InputPremise");
            assert!(premises
                .iter()
                .any(|r| r.roles.get("provider")
                    == Some(&refv("deployments", "Provider", "billing"))));
            let cover = rows(&store, &deps, "CoverageBasis");
            let missing = cover
                .iter()
                .find(|r| {
                    r.roles["family_name"] == text("Request") && r.roles["domain"] == text("legacy")
                })
                .unwrap();
            assert_eq!(missing.roles["claim_present"], Value::Bool(false));
            assert_eq!(missing.roles["coverage"], text("unknown"));
            assert_eq!(
                missing.roles["catalog_sha256"],
                text(&services.snapshot().catalog_sha256)
            );
            assert!(premises.iter().any(|r| missing.roles["anchor"]
                == Value::RecordRef(r.reference.clone())
                && r.roles.get("service_revision")
                    == Some(&refv("deployments", "ServiceRevision", "legacy"))));
        }
        assert_ne!(previous.replace(result.clone()), Some(result));
    }
    let stage = tmp.path().join("replacement");
    base(&stage);
    let verified = decode_system_view(&deps, &id("views", "SystemView", "staging"), &()).unwrap();
    let replacement = save(
        &tmp.path().join("changed"),
        "sdk",
        profile::definitions(),
        vec![],
        vec![],
        &[],
        &[],
    );
    assert_eq!(
        replacement.snapshot().base_binding,
        sdk.snapshot().base_binding
    );
    assert!(
        write_system_derivation(&stage, &verified, &[&views, &services, &replacement], &())
            .is_err()
    );
    assert!(FactStore::open(&GraphSource::capture(&stage).unwrap())
        .unwrap()
        .is_none());
}

#[test]
fn empty_view_persists_the_evaluation_and_distinguishes_missing_from_attested_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let v = id("control", "SystemView", "empty");
    let mut unknown = claim("control", "Membership", "empty", "test");
    unknown.coverage = graphite_schema::Coverage::Unknown;
    let input = save(
        &tmp.path().join("control"),
        "control",
        profile::definitions(),
        vec![row(
            "control",
            "SystemView",
            "empty",
            [("environment", text("test"))],
        )],
        vec![unknown],
        &[],
        &[],
    );
    let view = decode_system_view(&[&input], &v, &()).unwrap();
    let stage = tmp.path().join("stage");
    base(&stage);
    let cancel_after_seal = |_, _| {
        if stage.join(graphite_storage::facts::SEAL_NAME).exists() {
            Err(graphite_storage::facts::FactError::Interrupted)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        write_system_derivation(&stage, &view, &[&input], &cancel_after_seal),
        Err(graphite_storage::facts::FactError::Interrupted)
    ));
    assert!(FactStore::open(&GraphSource::capture(&stage).unwrap())
        .unwrap()
        .is_none());
    let evaluation = write_system_derivation(&stage, &view, &[&input], &()).unwrap();
    let store = FactStore::open(&GraphSource::capture(&stage).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        rows(&store, &[&input], "Evaluation")[0].reference,
        evaluation
    );
    assert!(rows(&store, &[&input], "Resolution").is_empty());
    let basis = rows(&store, &[&input], "CoverageBasis");
    assert_eq!(basis.len(), 1);
    assert_eq!(basis[0].roles["claim_present"], Value::Bool(true));
    assert_eq!(basis[0].roles["coverage"], text("unknown"));
    assert!(write_system_derivation(&stage, &view, &[&input], &()).is_err());
}

#[test]
fn equal_priority_alternatives_and_a_closed_empty_domain_survive_as_distinct_outcomes() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, services, sdk) = write_view_fixture(tmp.path());
    let src = "test-views";
    let mut observations = vec![];
    let mut claims = vec![];
    for view in ["ambiguous", "empty"] {
        observations.push(row(
            src,
            "SystemView",
            view,
            [("environment", text("staging"))],
        ));
        for m in ["orders", "payments", "billing"] {
            observations.push(row(
                src,
                "Membership",
                &format!("{view}/{m}"),
                [
                    ("view", refv(src, "SystemView", view)),
                    ("service", refv("deployments", "ServiceRevision", m)),
                ],
            ));
        }
        observations.push(row(
            src,
            "RouteDomain",
            view,
            [
                ("view", refv(src, "SystemView", view)),
                ("caller", refv("deployments", "ServiceRevision", "orders")),
                ("alias", text("pay")),
            ],
        ));
        claims.push(claim(src, "Route", view, "staging"));
        claims.push(claim(src, "Membership", view, "staging"));
    }
    for (route, dest, priority) in [
        ("high-a", "payments", 5),
        ("high-b", "billing", 5),
        ("lower", "orders", 4),
    ] {
        observations.push(row(
            src,
            "Route",
            route,
            [
                ("view", refv(src, "SystemView", "ambiguous")),
                ("caller", refv("deployments", "ServiceRevision", "orders")),
                ("alias", text("pay")),
                ("destination", refv("deployments", "ServiceRevision", dest)),
                ("priority", Value::I32(priority)),
            ],
        ));
    }
    let views = save(
        &tmp.path().join(src),
        src,
        profile::definitions(),
        observations,
        claims,
        &[&services],
        &[&services, &sdk],
    );
    let deps = [&views, &services, &sdk];
    for key in ["ambiguous", "empty"] {
        let v = decode_system_view(&deps, &id(src, "SystemView", key), &()).unwrap();
        let stage = tmp.path().join(key);
        base(&stage);
        write_system_derivation(&stage, &v, &deps, &()).unwrap();
        let store = FactStore::open(&GraphSource::capture(&stage).unwrap())
            .unwrap()
            .unwrap();
        let resolutions = rows(&store, &deps, "Resolution");
        let candidates = rows(&store, &deps, "Candidate");
        let c7 = resolutions
            .iter()
            .find(|r| r.roles["request"] == refv("deployments", "Request", "C7"))
            .unwrap();
        assert_eq!(c7.roles["candidate_domain_closed"], Value::Bool(true));
        let viable: Vec<_> = candidates
            .iter()
            .filter(|c| c.roles["resolution"] == Value::RecordRef(c7.reference.clone()))
            .collect();
        if key == "ambiguous" {
            assert_eq!(c7.roles["status"], text("candidates"));
            assert_eq!(viable.len(), 2);
            assert_ne!(viable[0].roles["service"], viable[1].roles["service"]);
            assert_eq!(viable[0].roles["handler"], viable[1].roles["handler"]);
            assert!(rows(&store, &deps, "InputPremise")
                .iter()
                .any(|r| r.roles.get("route") == Some(&refv(src, "Route", "lower"))));
        } else {
            assert_eq!(c7.roles["status"], text("excluded"));
            assert!(viable.is_empty());
        }
    }
}
