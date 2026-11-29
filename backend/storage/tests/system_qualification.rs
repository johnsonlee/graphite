#[path = "support/system_view.rs"]
mod fixture;
use fixture::*;
use graphite_schema::{
    qualification::{Basis, DomainKey, Item, Key, Mode, Premise, RunSource, Support, Target},
    system::{derivation, exact_route_resolver, profile, BindingStatus, SystemResolver},
    Coverage, RecordRef, RunProvenance, Value,
};
use graphite_storage::{
    facts::{
        federate,
        qualification::{qualified_view, QualifiedView},
        FactFederation, FactInventory, FactStore, FactWriter, QualificationCounts,
        QualificationInventory,
    },
    system_derivation::write_system_derivation,
    system_profile::{decode_system_view, VerifiedSystemView},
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
fn key(id: &str) -> Key {
    Key {
        scope: "views".into(),
        id: id.into(),
    }
}
fn qualified(path: &Path, stores: &[&FactStore], variant: &str) -> FactStore {
    base(path);
    let source = stores[0];
    let mut spec = source.spec().clone();
    let fed = federate(stores, &()).unwrap();
    let mut rows = vec![];
    for f in &spec.families {
        fed.scan("views", &f.definition.id, &(), &mut |r| {
            rows.push(r.clone());
            Ok(())
        })
        .unwrap();
    }
    let mut items = vec![];
    for name in ["run-a", "run-b"] {
        items.push(Item::Run {
            id: name.into(),
            source: RunSource::Inline {
                provenance: RunProvenance {
                    run_id: None,
                    producer: Some(name.into()),
                    version: None,
                    inputs: None,
                    options: None,
                },
            },
        });
        items.push(Item::Basis {
            id: name.into(),
            source: Basis::Direct {
                run: key(name),
                locator: None,
            },
        });
    }
    items.push(Item::Assignment {
        target: Target::Scope,
        mode: Mode::Append,
        bases: vec![key("run-a"), key("run-b")],
    });
    items.push(Item::Domain {
        id: "all".into(),
        key: DomainKey::Scope,
        parent: None,
        split: None,
    });
    let anchor = if variant == "missing" {
        "production"
    } else {
        "staging"
    };
    items.push(Item::Domain {
        id: "routes".into(),
        key: DomainKey::Record {
            reference: id("views", "RouteDomain", anchor),
        },
        parent: Some("all".into()),
        split: None,
    });
    items.push(Item::Domain {
        id: "subset".into(),
        key: DomainKey::Record {
            reference: id("views", "Route", "staging"),
        },
        parent: Some("routes".into()),
        split: None,
    });
    let conditions = profile::coverage_conditions("staging");
    for (id, domain, coverage) in [
        ("declared", "routes", Coverage::Complete),
        (
            "gap",
            if variant == "conflict" {
                "routes"
            } else {
                "subset"
            },
            Coverage::Partial {
                gaps: vec!["route shard missing".into()],
            },
        ),
    ] {
        items.push(Item::Claim {
            id: id.into(),
            definition: profile::definition_id("Route"),
            domain: domain.into(),
            conditions: conditions.clone(),
            coverage,
            bases: vec![key("run-a"), key("run-b")],
            legacy_index: None,
            legacy_domain: None,
        });
    }
    spec.qualification = Some(QualificationInventory {
        version: 1,
        counts: QualificationCounts {
            runs: 2,
            bases: 2,
            assignments: 1,
            domains: 3,
            claims: 2,
            ..Default::default()
        },
    });
    FactWriter::write_qualified_controlled(
        path,
        spec,
        rows.into_iter().map(Ok),
        items.into_iter().map(Ok),
        &stores[1..],
        &(),
    )
    .unwrap();
    FactStore::open(&GraphSource::capture(path).unwrap())
        .unwrap()
        .unwrap()
}
fn resolve(stores: &[&FactStore], variant: &str) -> impl VerifiedSystemView {
    let view = decode_system_view(stores, &id("views", "SystemView", "staging"), &()).unwrap();
    let c = view
        .coverage_bases()
        .iter()
        .find(|b| b.family == profile::definition_id("Route"))
        .unwrap();
    assert_eq!(c.claim.as_ref().unwrap().coverage, Coverage::Complete);
    let evaluation = c.qualified.as_ref().unwrap().evaluation.as_ref();
    match variant {
        "missing" => {
            assert!(evaluation.is_none());
            assert_eq!(c.effective, Coverage::Unknown);
        }
        "conflict" => {
            assert_eq!(evaluation.unwrap().conflicts, [key("declared"), key("gap")]);
            assert_eq!(c.effective, Coverage::Unknown);
        }
        _ => {
            assert_eq!(evaluation.unwrap().exceptions, [key("gap")]);
            assert!(matches!(c.effective, Coverage::Partial { .. }));
        }
    }
    let result = exact_route_resolver()
        .resolve(view.view(), view.references(), &|| Ok(()))
        .unwrap();
    for row in result
        .iter()
        .filter(|o| o.request.id == "C7" || o.request.id == "C8")
    {
        assert_eq!(row.status, BindingStatus::Candidates);
        assert!(!row.candidate_domain_closed);
    }
    view
}
#[test]
fn typed_exceptions_conflicts_and_unmapped_anchors_prevent_false_bindings() {
    let temp = tempfile::tempdir().unwrap();
    let (views, services, sdk) = write_view_fixture(temp.path());
    for variant in ["exception", "conflict", "missing"] {
        let v = qualified(
            &temp.path().join(variant),
            &[&views, &services, &sdk],
            variant,
        );
        resolve(&[&v, &services, &sdk], variant);
    }
}
#[test]
fn archived_rule_output_preserves_coverage_claim_keys_and_independent_observation_bases() {
    let temp = tempfile::tempdir().unwrap();
    let (views, services, sdk) = write_view_fixture(temp.path());
    let v = qualified(
        &temp.path().join("with-evidence"),
        &[&views, &services, &sdk],
        "exception",
    );
    let stores = [&v, &services, &sdk];
    let verified = resolve(&stores, "exception");
    let dir = temp.path().join("out");
    base(&dir);
    let evaluation = write_system_derivation(&dir, &verified, &stores, &()).unwrap();
    let archive = temp.path().join("result.graphite");
    graphite_storage::container::pack(&dir, &archive).unwrap();
    let out = FactStore::open(&GraphSource::capture(&archive).unwrap())
        .unwrap()
        .unwrap();
    let all = [&out, &v, &services, &sdk];
    let fed = federate(&all, &()).unwrap();
    let mut proofs = vec![];
    fed.scan(
        &evaluation.scope,
        &derivation::definition_id("CoverageDecision"),
        &(),
        &mut |r| {
            proofs.push(r.clone());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(proofs.len(), 1);
    assert_eq!(proofs[0].roles["anchor_mapped"], Value::Bool(true));
    let keys = |ids: &[&str]| {
        Value::List(
            ids.iter()
                .map(|id| {
                    Value::Record([("scope".into(), text("views")), ("id".into(), text(id))].into())
                })
                .collect(),
        )
    };
    assert_eq!(proofs[0].roles["applicable"], keys(&["declared"]));
    assert_eq!(proofs[0].roles["exceptions"], keys(&["gap"]));
    let mut inputs = vec![];
    fed.scan(
        &evaluation.scope,
        &derivation::definition_id("SourceEvidence"),
        &(),
        &mut |r| {
            inputs.push(r.clone());
            Ok(())
        },
    )
    .unwrap();
    assert!(!inputs.is_empty());
    assert!(inputs
        .iter()
        .all(|p| p.roles["alternatives"] == keys(&["run-a", "run-b"])
            && p.roles["support"] == text("grounded")));
    let q = qualified_view(&all, &evaluation.scope, &()).unwrap();
    let evidence = q.qualify_record(&inputs[0].reference).unwrap();
    assert_eq!(evidence.support, Support::Grounded);
    let effective = q.qualify_record(&evaluation).unwrap();
    assert_eq!(effective.support, Support::Unknown); // Older service inputs carry no fact-specific evidence.
    let mut checked = false;
    out.scan_qualification_controlled(&(), &mut |i| {
        if let Item::Basis {
            id,
            source:
                Basis::Derived {
                    premises,
                    run,
                    context,
                    ..
                },
        } = i
        {
            if id == "rule" {
                assert!(
                    premises.contains(&Premise::Coverage {
                        reference: key("gap")
                    }) && premises.contains(&Premise::Coverage {
                        reference: key("declared")
                    })
                );
                assert!(premises.contains(&Premise::Record {
                    reference: RecordRef {
                        scope: "views".into(),
                        definition: profile::definition_id("RouteDomain"),
                        id: "staging".into()
                    }
                }));
                assert_eq!(run.as_ref().unwrap().scope, evaluation.scope);
                assert_eq!(context.roles["environment"], text("staging"));
                checked = true;
            }
        }
        Ok(())
    })
    .unwrap();
    assert!(checked);
}
