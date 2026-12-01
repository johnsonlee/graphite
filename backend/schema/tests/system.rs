use graphite_schema::{
    system::*, Coverage, DefinitionId, RecordRef, ReferenceResolver, SchemaError,
};
use std::collections::BTreeSet;
fn reference(name: &str) -> RecordRef {
    RecordRef {
        scope: "system-test".into(),
        definition: if matches!(name, "H1" | "H2") {
            profile::definition_id("Handler")
        } else {
            DefinitionId {
                namespace: "test.system".into(),
                name: "evidence".into(),
                version: "1".into(),
            }
        },
        id: name.into(),
    }
}
struct References(BTreeSet<RecordRef>);
impl ReferenceResolver for References {
    fn has_record(&self, reference: &RecordRef) -> bool {
        self.0.contains(reference)
    }
    fn has_node(&self, _: &str, _: u32) -> bool {
        false
    }
}
fn fixture() -> (SystemView, References) {
    let service = |id| Service {
        identity: reference(id),
        revision: None,
        request_coverage: Coverage::Complete,
        provider_coverage: Coverage::Complete,
    };
    let request = |id| Request {
        evidence: reference(id),
        service: reference("orders"),
        protocol: "http".into(),
        operation: "POST".into(),
        path: "/refunds".into(),
        destination_alias: Some("pay".into()),
    };
    let view = SystemView {
        identity: reference("staging-view"),
        environment: "staging".into(),
        service_inventory: Coverage::Complete,
        services: vec![
            service("orders"),
            service("billing"),
            service("payments"),
            service("legacy-worker"),
        ],
        requests: vec![request("C7"), request("C8")],
        routes: vec![Route {
            evidence: reference("route"),
            environment: "staging".into(),
            caller: reference("orders"),
            alias: "pay".into(),
            destination: reference("payments"),
            priority: 0,
        }],
        route_domains: vec![RouteDomain {
            caller: reference("orders"),
            alias: "pay".into(),
            environment: "staging".into(),
            coverage: Coverage::Complete,
        }],
        providers: vec![Provider {
            evidence: reference("provider"),
            service: reference("payments"),
            protocol: "http".into(),
            operation: "POST".into(),
            path: "/refunds".into(),
            handler: reference("H1"),
        }],
    };
    let refs = References(
        [
            "staging-view",
            "orders",
            "billing",
            "payments",
            "legacy-worker",
            "C7",
            "C8",
            "B2",
            "route",
            "provider",
            "provider-two",
            "H1",
            "H2",
            "priority-route",
        ]
        .into_iter()
        .map(reference)
        .collect(),
    );
    (view, refs)
}
#[test]
fn two_occurrences_bind_but_unknown_request_domains_prevent_exact_system_total() {
    let (mut view, refs) = fixture();
    let resolver = exact_route_resolver();
    let full = resolver
        .impact(
            &view,
            &refs,
            &reference("payments"),
            &reference("H1"),
            &|| Ok(()),
        )
        .unwrap();
    assert_eq!(full.confirmed_sites, vec![reference("C7"), reference("C8")]);
    assert_eq!(full.exact_site_count, Some(2));
    view.services[3].request_coverage = Coverage::Unknown;
    view.requests.push(Request {
        evidence: reference("B2"),
        service: reference("billing"),
        protocol: "http".into(),
        operation: "POST".into(),
        path: "/refunds".into(),
        destination_alias: None,
    });
    let impact = resolver
        .impact(
            &view,
            &refs,
            &reference("payments"),
            &reference("H1"),
            &|| Ok(()),
        )
        .unwrap();
    assert_eq!(impact.confirmed_sites, full.confirmed_sites);
    assert_eq!(impact.unresolved_sites, vec![reference("B2")]);
    assert_eq!(impact.unexamined_services, vec![reference("legacy-worker")]);
    assert_eq!(impact.exact_site_count, None);
}
#[test]
fn lone_candidate_is_not_a_binding_in_an_open_route_or_provider_domain() {
    let (mut view, refs) = fixture();
    for route_open in [true, false] {
        view.route_domains[0].coverage = if route_open {
            Coverage::Unknown
        } else {
            Coverage::Complete
        };
        view.services[2].provider_coverage = if route_open {
            Coverage::Complete
        } else {
            Coverage::Partial {
                gaps: vec!["unread provider artifact".into()],
            }
        };
        let resolution = exact_route_resolver()
            .resolve(&view, &refs, &|| Ok(()))
            .unwrap();
        assert_eq!(resolution[0].status, BindingStatus::Candidates);
        assert_eq!(resolution[0].candidates[0].handler, reference("H1"));
        assert!(!resolution[0].candidate_domain_closed);
        assert!(!resolution[0].gaps.is_empty());
    }
}
#[test]
fn missing_routes_differ_from_complete_empty_routes_and_environment_changes() {
    let (mut view, refs) = fixture();
    view.routes.clear();
    let closed = exact_route_resolver()
        .resolve(&view, &refs, &|| Ok(()))
        .unwrap();
    assert_eq!(closed[0].status, BindingStatus::Excluded);
    assert!(closed[0].candidate_domain_closed);
    view.route_domains.clear();
    let open = exact_route_resolver()
        .resolve(&view, &refs, &|| Ok(()))
        .unwrap();
    assert_eq!(open[0].status, BindingStatus::Unresolved);
    let (mut view, refs) = fixture();
    view.environment = "production".into();
    let other = exact_route_resolver()
        .resolve(&view, &refs, &|| Ok(()))
        .unwrap();
    assert_eq!(other[0].status, BindingStatus::Unresolved);
    assert_eq!(other[0].request, reference("C7"));
}
#[test]
fn ambiguity_and_precedence_keep_premises_and_never_merge_occurrences() {
    let (mut view, refs) = fixture();
    let mut provider = view.providers[0].clone();
    provider.evidence = reference("provider-two");
    provider.handler = reference("H2");
    view.providers.push(provider);
    let resolver = exact_route_resolver();
    let result = resolver.resolve(&view, &refs, &|| Ok(())).unwrap();
    assert_eq!(result[0].status, BindingStatus::Candidates);
    assert!(result[0].candidate_domain_closed);
    assert_eq!(
        result[0]
            .candidates
            .iter()
            .map(|c| c.handler.clone())
            .collect::<Vec<_>>(),
        vec![reference("H1"), reference("H2")]
    );
    assert_eq!(result[0].candidates[0].routes, vec![reference("route")]);
    assert_eq!(
        result[0].candidates[0].providers,
        vec![reference("provider")]
    );
    let impact = resolver
        .impact(
            &view,
            &refs,
            &reference("payments"),
            &reference("H1"),
            &|| Ok(()),
        )
        .unwrap();
    assert!(impact.confirmed_sites.is_empty());
    assert_eq!(
        impact.possible_sites,
        vec![reference("C7"), reference("C8")]
    );
    assert_eq!(impact.exact_site_count, None);
    // The higher-priority route selects billing, where complete provider enumeration
    // has no matching operation. Lower-priority payments candidates are not retained.
    let mut route = view.routes[0].clone();
    route.evidence = reference("priority-route");
    route.destination = reference("billing");
    route.priority = 1;
    view.routes.push(route);
    assert_eq!(
        resolver.resolve(&view, &refs, &|| Ok(())).unwrap()[0].status,
        BindingStatus::Excluded
    );
}
#[test]
fn missing_evidence_conflicting_domains_and_cancellation_fail_the_operation() {
    let (mut view, mut refs) = fixture();
    refs.0.remove(&reference("provider"));
    assert!(matches!(
        exact_route_resolver().resolve(&view, &refs, &|| Ok(())),
        Err(SchemaError::MissingReference(_))
    ));
    refs.0.insert(reference("provider"));
    view.route_domains.push(view.route_domains[0].clone());
    assert!(exact_route_resolver()
        .resolve(&view, &refs, &|| Ok(()))
        .is_err());
    view.route_domains.pop();
    assert!(exact_route_resolver()
        .resolve(&view, &refs, &|| Err(SchemaError::Limit("cancelled")))
        .is_err());
}

#[test]
fn shared_handler_content_does_not_merge_service_occurrences() {
    let (mut view, refs) = fixture();
    let mut route = view.routes[0].clone();
    route.evidence = reference("priority-route");
    route.destination = reference("billing");
    view.routes.push(route);
    let mut provider = view.providers[0].clone();
    provider.evidence = reference("provider-two");
    provider.service = reference("billing");
    view.providers.push(provider);
    let result = exact_route_resolver()
        .resolve(&view, &refs, &|| Ok(()))
        .unwrap();
    assert_eq!(result[0].status, BindingStatus::Candidates);
    assert_eq!(result[0].candidates.len(), 2);
    assert_eq!(
        result[0].candidates[0].handler,
        result[0].candidates[1].handler
    );
    assert_ne!(
        result[0].candidates[0].service,
        result[0].candidates[1].service
    );
    let impact = exact_route_resolver()
        .impact(
            &view,
            &refs,
            &reference("payments"),
            &reference("H1"),
            &|| Ok(()),
        )
        .unwrap();
    assert_eq!(
        impact.possible_sites,
        vec![reference("C7"), reference("C8")]
    );
    assert_eq!(impact.exact_site_count, None);
}

#[test]
fn impact_requires_handler_family_but_not_an_observed_provider() {
    let (view, mut refs) = fixture();
    let resolver = exact_route_resolver();
    let mut wrong_revision = reference("H1");
    wrong_revision.definition.version = "2".into();
    refs.0.insert(wrong_revision.clone());
    for target in [reference("C7"), reference("payments"), wrong_revision] {
        assert!(refs.has_record(&target));
        assert!(matches!(
            resolver.impact(&view, &refs, &reference("payments"), &target, &|| Ok(())),
            Err(SchemaError::Invalid(message))
                if message == "system impact target must use the static-route Handler definition"
        ));
    }
    let absent_provider = resolver
        .impact(
            &view,
            &refs,
            &reference("payments"),
            &reference("H2"),
            &|| Ok(()),
        )
        .unwrap();
    assert_eq!(absent_provider.service, reference("payments"));
    assert_eq!(absent_provider.handler, reference("H2"));
    assert_eq!(absent_provider.exact_site_count, Some(0));
    assert!(absent_provider.confirmed_sites.is_empty());
    assert!(absent_provider.possible_sites.is_empty());
    assert!(absent_provider.unresolved_sites.is_empty());
    assert!(absent_provider.unexamined_services.is_empty());
}
