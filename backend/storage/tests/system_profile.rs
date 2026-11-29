#[path = "support/system_view.rs"]
mod fixture;
use fixture::*;
use graphite_schema::{
    system::{exact_route_resolver, profile, BindingStatus, SystemResolver},
    Coverage, Value,
};
use graphite_storage::{
    facts::{FactError, FactStore},
    system_profile::{decode_system_view, VerifiedSystemView},
    GraphSource,
};
#[test]
fn real_federated_profile_resolves_only_exact_attested_domains_and_preserves_occurrences() {
    let tmp = tempfile::tempdir().unwrap();
    let (views, deployments, shared) = write_view_fixture(tmp.path());
    let (s, v) = ("deployments", "views");
    let handler = id("sdk", "Handler", "H1");
    let views_path = tmp.path().join("views");
    let stores = [&views, &deployments, &shared];
    let stage = id(v, "SystemView", "staging");
    let evidence = decode_system_view(&stores, &stage, &()).unwrap();
    assert_eq!(evidence.memberships().len(), 4);
    assert_eq!(evidence.contributions().len(), 5);
    let origin = evidence
        .attributions()
        .iter()
        .find(|a| a.observation == id(s, "Request", "C7"))
        .unwrap();
    assert_eq!(origin.contribution, id(s, "Contribution", "orders"));
    assert_eq!(
        evidence
            .contributions()
            .iter()
            .find(|c| c.evidence == origin.contribution)
            .unwrap()
            .snapshot,
        shared.snapshot()
    );
    assert!(evidence
        .view()
        .services
        .iter()
        .all(|s| s.revision.is_none()));
    assert_eq!(evidence.view().requests.len(), 3);
    assert!(evidence.references().has_record(&handler));
    assert!(!evidence
        .references()
        .has_record(&id("sdk", "Handler", "invented")));
    assert!(evidence.coverage_bases().iter().any(|b| b.claim.is_none()
        && b.anchor == id(s, "ServiceRevision", "legacy")
        && b.family == profile::definition_id("Request")));
    let rule = exact_route_resolver();
    let resolved = rule
        .resolve(evidence.view(), evidence.references(), &|| Ok(()))
        .unwrap();
    for key in ["C7", "C8"] {
        let row = resolved.iter().find(|r| r.request.id == key).unwrap();
        assert_eq!(row.status, BindingStatus::Bound);
        assert_eq!(row.candidates[0].handler, handler);
        assert_eq!(
            row.candidates[0].service,
            id(s, "ServiceRevision", "payments")
        );
    }
    assert_eq!(
        resolved
            .iter()
            .find(|r| r.request.id == "B2")
            .unwrap()
            .status,
        BindingStatus::Unresolved
    );
    let impact = rule
        .impact(
            evidence.view(),
            evidence.references(),
            &id(s, "ServiceRevision", "payments"),
            &handler,
            &|| Ok(()),
        )
        .unwrap();
    assert_eq!(impact.confirmed_sites.len(), 2);
    assert!(impact.exact_site_count.is_none());
    assert_eq!(
        impact.unexamined_services,
        [id(s, "ServiceRevision", "legacy")]
    );
    let prod = decode_system_view(&stores, &id(v, "SystemView", "production"), &()).unwrap();
    let outcome = rule
        .resolve(prod.view(), prod.references(), &|| Ok(()))
        .unwrap();
    let c7 = outcome.iter().find(|r| r.request.id == "C7").unwrap();
    assert_eq!(c7.status, BindingStatus::Candidates);
    assert_eq!(
        c7.candidates[0].service,
        id(s, "ServiceRevision", "billing")
    );
    assert_eq!(c7.candidates[0].handler, handler);
    assert!(matches!(
        decode_system_view(&stores, &stage, &|_, _| Err(FactError::Interrupted)),
        Err(FactError::Interrupted)
    ));
    assert!(decode_system_view(&[&views, &deployments], &stage, &()).is_err());
    let archive = tmp.path().join("views.graphite");
    graphite_storage::container::pack(&views_path, &archive).unwrap();
    let packed = FactStore::open(&GraphSource::capture(&archive).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        decode_system_view(&[&packed, &deployments, &shared], &stage, &())
            .unwrap()
            .view()
            .requests
            .len(),
        3
    );
}

#[test]
fn source_claims_cannot_cover_corrupt_rows_or_admit_an_undeclared_contribution() {
    let tmp = tempfile::tempdir().unwrap();
    let defs = profile::definitions();
    let vi = id("root", "SystemView", "v");
    let rows = |contribution: &str| {
        vec![
            row(
                "root",
                "SystemView",
                "v",
                [("environment", text("staging"))],
            ),
            row("root", "ServiceRevision", "s", [("service_key", text("S"))]),
            row(
                "root",
                "Membership",
                "m",
                [
                    ("view", Value::RecordRef(vi.clone())),
                    ("service", refv("root", "ServiceRevision", "s")),
                ],
            ),
            row(
                "root",
                "Contribution",
                "g",
                [
                    ("service", refv("root", "ServiceRevision", "s")),
                    ("source_scope", text(contribution)),
                ],
            ),
            row(
                "root",
                "Request",
                "r",
                [
                    ("service", refv("root", "ServiceRevision", "s")),
                    ("contribution", refv("root", "Contribution", "g")),
                    ("operation", text("POST")),
                    ("protocol", text("HTTP")),
                    ("path", text("/x")),
                ],
            ),
        ]
    };
    let claims = vec![claim("root", "Request", "s", "staging")];
    let foreign = save(
        &tmp.path().join("foreign"),
        "another",
        defs,
        vec![],
        vec![],
        &[],
        &[],
    );
    let forged = save(
        &tmp.path().join("forged"),
        "root",
        defs,
        rows("another"),
        claims.clone(),
        &[],
        &[],
    );
    assert!(decode_system_view(&[&forged, &foreign], &vi, &()).is_err());
    let path = tmp.path().join("valid");
    let valid = save(&path, "root", defs, rows("root"), claims, &[], &[]);
    let verified = decode_system_view(&[&valid], &vi, &()).unwrap();
    assert_eq!(
        verified.view().services[0].request_coverage,
        Coverage::Complete
    );
    let i = defs.iter().position(|d| d.id.name == "Request").unwrap();
    std::fs::write(path.join(format!("graph.facts.{i:08x}")), b"broken").unwrap();
    assert!(decode_system_view(&[&valid], &vi, &()).is_err());
}

#[test]
fn a_display_alias_or_conflicting_meaning_cannot_select_the_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let mut defs = profile::definitions().to_vec();
    defs.iter_mut()
        .find(|d| d.id.name == "SystemView")
        .unwrap()
        .meaning = "unrelated".into();
    let store = save(
        &tmp.path().join("bad"),
        "example",
        &defs,
        vec![row(
            "example",
            "SystemView",
            "v",
            [("environment", text("staging"))],
        )],
        vec![],
        &[],
        &[],
    );
    let identity = id("example", "SystemView", "v");
    assert!(matches!(
        decode_system_view(&[&store], &identity, &()),
        Err(FactError::Schema(_))
    ));
    let mut alias = identity;
    alias.definition.namespace = "lookalike".into();
    assert!(decode_system_view(&[&store], &alias, &()).is_err());
}
