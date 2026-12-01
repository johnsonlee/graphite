use super::*;
use crate::{invalid, MAX_ELEMENTS};
use std::collections::{BTreeMap, BTreeSet};

pub fn exact_route_resolver() -> impl SystemResolver {
    Exact
}
struct Exact;
use super::profile::RULE;

impl SystemResolver for Exact {
    fn resolve(
        &self,
        view: &SystemView,
        refs: &dyn ReferenceResolver,
        control: &dyn ResolutionControl,
    ) -> Result<Vec<Resolution>, SchemaError> {
        validate(view, refs, control)?;
        let mut work = 0usize;
        let mut output = 0usize;
        view.requests
            .iter()
            .map(|request| {
                let result = resolve_request(view, request, &mut work, control)?;
                output = output
                    .checked_add(
                        1 + result
                            .candidates
                            .iter()
                            .map(|candidate| 1 + candidate.routes.len() + candidate.providers.len())
                            .sum::<usize>(),
                    )
                    .ok_or(SchemaError::Limit("system resolution output"))?;
                if output > MAX_ELEMENTS {
                    return Err(SchemaError::Limit("system resolution output"));
                }
                Ok(result)
            })
            .collect()
    }
    fn impact(
        &self,
        view: &SystemView,
        refs: &dyn ReferenceResolver,
        service: &RecordRef,
        handler: &RecordRef,
        control: &dyn ResolutionControl,
    ) -> Result<Impact, SchemaError> {
        check_ref(service, refs)?;
        check_ref(handler, refs)?;
        if handler.definition != profile::definition_id("Handler") {
            return Err(invalid(
                "system impact target must use the static-route Handler definition",
            ));
        }
        if !view.services.iter().any(|entry| &entry.identity == service) {
            return Err(invalid("impact service is outside the view"));
        }
        let resolutions = self.resolve(view, refs, control)?;
        let mut result = Impact {
            service: service.clone(),
            handler: handler.clone(),
            confirmed_sites: vec![],
            possible_sites: vec![],
            unresolved_sites: vec![],
            unexamined_services: vec![],
            exact_site_count: None,
        };
        let mut closed = matches!(view.service_inventory, Coverage::Complete);
        for resolution in resolutions {
            let targets = resolution
                .candidates
                .iter()
                .any(|candidate| &candidate.service == service && &candidate.handler == handler);
            if resolution.status == BindingStatus::Bound && targets {
                result.confirmed_sites.push(resolution.request.clone());
            } else if targets {
                result.possible_sites.push(resolution.request.clone());
            }
            if !resolution.candidate_domain_closed {
                result.unresolved_sites.push(resolution.request);
                closed = false;
            } else if targets && resolution.status != BindingStatus::Bound {
                closed = false;
            }
        }
        for service in &view.services {
            control.checkpoint()?;
            if !matches!(service.request_coverage, Coverage::Complete) {
                closed = false;
                result.unexamined_services.push(service.identity.clone());
            }
        }
        if closed {
            result.exact_site_count = Some(result.confirmed_sites.len() as u64);
        }
        Ok(result)
    }
}

fn resolve_request(
    view: &SystemView,
    request: &Request,
    work: &mut usize,
    control: &dyn ResolutionControl,
) -> Result<Resolution, SchemaError> {
    // Charge the complete search domain before materializing any candidate. This
    // bounded first implementation may later use indexes without changing semantics.
    control.checkpoint()?;
    *work = work
        .checked_add(view.routes.len() + view.route_domains.len() + view.services.len())
        .ok_or(SchemaError::Limit("system resolution work"))?;
    if *work > 10_000_000 {
        return Err(SchemaError::Limit("system resolution work"));
    }
    let mut result = Resolution {
        view: view.identity.clone(),
        environment: view.environment.clone(),
        rule: RULE.into(),
        request: request.evidence.clone(),
        caller: request.service.clone(),
        status: BindingStatus::Unresolved,
        candidates: vec![],
        candidate_domain_closed: false,
        gaps: vec![],
    };
    let Some(alias) = &request.destination_alias else {
        result
            .gaps
            .push("destination alias was not observed".into());
        return Ok(result);
    };
    let routes_closed = view
        .route_domains
        .iter()
        .find(|domain| {
            domain.caller == request.service
                && domain.alias == *alias
                && domain.environment == view.environment
        })
        .is_some_and(|domain| matches!(domain.coverage, Coverage::Complete));
    if !routes_closed {
        result
            .gaps
            .push("applicable route enumeration is not complete".into());
    }
    let routes: Vec<_> = view
        .routes
        .iter()
        .filter(|route| {
            route.caller == request.service
                && route.alias == *alias
                && route.environment == view.environment
        })
        .collect();
    let priority = routes.iter().map(|route| route.priority).max();
    // In an open routing domain, even an observed winner can be shadowed by an
    // unobserved rule. Keep it only as a conditional candidate, never a binding.
    let routes: Vec<_> = routes
        .into_iter()
        .filter(|route| Some(route.priority) == priority)
        .collect();
    let mut closed = routes_closed;
    let mut candidates: BTreeMap<(RecordRef, RecordRef), Candidate> = BTreeMap::new();
    for route in routes {
        control.checkpoint()?;
        *work = work
            .checked_add(view.services.len() + view.providers.len())
            .ok_or(SchemaError::Limit("system resolution work"))?;
        if *work > 10_000_000 {
            return Err(SchemaError::Limit("system resolution work"));
        }
        let service = view
            .services
            .iter()
            .find(|service| service.identity == route.destination);
        if !service.is_some_and(|service| matches!(service.provider_coverage, Coverage::Complete)) {
            closed = false;
            result.gaps.push(format!(
                "provider enumeration is not complete for {:?}",
                route.destination
            ));
        }
        for provider in view.providers.iter().filter(|provider| {
            provider.service == route.destination
                && provider.protocol == request.protocol
                && provider.operation == request.operation
                && provider.path == request.path
        }) {
            control.checkpoint()?;
            let candidate = candidates
                .entry((provider.service.clone(), provider.handler.clone()))
                .or_insert_with(|| Candidate {
                    service: provider.service.clone(),
                    handler: provider.handler.clone(),
                    routes: vec![],
                    providers: vec![],
                });
            if !candidate.routes.contains(&route.evidence) {
                candidate.routes.push(route.evidence.clone());
            }
            if !candidate.providers.contains(&provider.evidence) {
                candidate.providers.push(provider.evidence.clone());
            }
        }
    }
    result.candidates = candidates.into_values().collect();
    result.candidate_domain_closed = closed;
    result.status = match (closed, result.candidates.len()) {
        (true, 0) => BindingStatus::Excluded,
        (true, 1) => BindingStatus::Bound,
        (_, 0) => BindingStatus::Unresolved,
        _ => BindingStatus::Candidates,
    };
    Ok(result)
}
fn check_ref(reference: &RecordRef, refs: &dyn ReferenceResolver) -> Result<(), SchemaError> {
    reference.validate()?;
    if !refs.has_record(reference) {
        return Err(SchemaError::MissingReference(format!("{reference:?}")));
    }
    Ok(())
}
fn validate(
    view: &SystemView,
    refs: &dyn ReferenceResolver,
    control: &dyn ResolutionControl,
) -> Result<(), SchemaError> {
    let count = [
        view.services.len(),
        view.requests.len(),
        view.routes.len(),
        view.route_domains.len(),
        view.providers.len(),
    ]
    .into_iter()
    .try_fold(0usize, |n, size| n.checked_add(size))
    .ok_or(SchemaError::Limit("system view size"))?;
    if count > MAX_ELEMENTS {
        return Err(SchemaError::Limit("system view size"));
    }
    crate::name(&view.environment)?;
    check_coverage(&view.service_inventory)?;
    check_ref(&view.identity, refs)?;
    let mut services = BTreeSet::new();
    for service in &view.services {
        control.checkpoint()?;
        check_ref(&service.identity, refs)?;
        if let Some(revision) = &service.revision {
            crate::name(revision)?;
        }
        check_coverage(&service.request_coverage)?;
        check_coverage(&service.provider_coverage)?;
        if !services.insert(&service.identity) {
            return Err(invalid("duplicate service occurrence"));
        }
    }
    let require_service = |reference: &RecordRef| {
        if services.contains(reference) {
            Ok(())
        } else {
            Err(invalid("observation names a service outside this view"))
        }
    };
    let mut evidence = BTreeSet::new();
    for request in &view.requests {
        control.checkpoint()?;
        check_ref(&request.evidence, refs)?;
        for value in [&request.protocol, &request.operation, &request.path] {
            crate::name(value)?;
        }
        if let Some(alias) = &request.destination_alias {
            crate::name(alias)?;
        }
        require_service(&request.service)?;
        if !evidence.insert(&request.evidence) {
            return Err(invalid("duplicate request occurrence"));
        }
    }
    evidence.clear();
    for route in &view.routes {
        control.checkpoint()?;
        check_ref(&route.evidence, refs)?;
        crate::name(&route.environment)?;
        crate::name(&route.alias)?;
        require_service(&route.caller)?;
        require_service(&route.destination)?;
        if !evidence.insert(&route.evidence) {
            return Err(invalid("duplicate route evidence"));
        }
    }
    evidence.clear();
    for provider in &view.providers {
        control.checkpoint()?;
        check_ref(&provider.evidence, refs)?;
        for value in [&provider.protocol, &provider.operation, &provider.path] {
            crate::name(value)?;
        }
        check_ref(&provider.handler, refs)?;
        require_service(&provider.service)?;
        if !evidence.insert(&provider.evidence) {
            return Err(invalid("duplicate provider evidence"));
        }
    }
    let mut domains = BTreeSet::new();
    for domain in &view.route_domains {
        control.checkpoint()?;
        require_service(&domain.caller)?;
        crate::name(&domain.alias)?;
        crate::name(&domain.environment)?;
        check_coverage(&domain.coverage)?;
        if !domains.insert((&domain.caller, &domain.alias, &domain.environment)) {
            return Err(invalid("duplicate routing coverage domain"));
        }
    }
    Ok(())
}

fn check_coverage(coverage: &Coverage) -> Result<(), SchemaError> {
    if let Coverage::Partial { gaps } = coverage {
        if gaps.is_empty() || gaps.len() > MAX_ELEMENTS {
            return Err(invalid("partial coverage requires bounded nonempty gaps"));
        }
        for gap in gaps {
            crate::name(gap)?;
        }
    }
    Ok(())
}
