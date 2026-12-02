//! Assemble the inferred architecture into a Structurizr workspace.

use super::boundary;
use super::components;
use super::constants::*;
use super::containers;
use super::external::DependencyKind;
use super::subject;
use super::util::slugify;
use graphite_storage::metadata::{CheckedOrigins, MetadataReadError};
use graphite_storage::Graph;
use serde_json::{json, Map, Value as J};

fn tags(base: &str, kind: &str) -> String {
    format!("{base},{GRAPHITE_TAG},{kind}")
}

/// Structurizr properties are `Map<String, String>`, so every value is rendered as a
/// string: scalars via their own text, anything structured as pretty-printed JSON.
fn props(entries: Vec<(&str, J)>) -> J {
    let mut m = Map::new();
    for (k, v) in entries {
        if v.is_null() {
            continue;
        }
        m.insert(k.to_string(), J::String(property_string(&v)));
    }
    J::Object(m)
}

fn property_string(v: &J) -> String {
    match v {
        J::String(s) => s.clone(),
        // Metadata passes through a Gson round-trip into Map<String, Any?>, which turns
        // every number into a Double, so integers render with a trailing ".0".
        J::Number(n) => match n.as_i64() {
            Some(i) => format!("{i}.0"),
            None => n.to_string(),
        },
        J::Bool(b) => b.to_string(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn element(id: &str, name: &str, description: &str, tag_set: String, properties: J) -> J {
    json!({
        "id": id,
        "name": name,
        "description": description,
        "tags": tag_set,
        "properties": properties,
        "relationships": [],
        "containers": [],
        "components": [],
    })
}

/// Id and name the baseline falls back to when no system context view was built.
///
/// At `level=container` and `level=component` the baseline's mapper has no context view
/// to read the subject from, so it never learns the subject's real id, name or
/// evidence: it seeds a placeholder and only ever adds the system boundary to it. That
/// is why the same graph is `system:application` / "It" at `level=context` and
/// `system:subject` / "Subject" one level down.
const SUBJECT_FALLBACK_ID: &str = "system:subject";
const SUBJECT_FALLBACK_NAME: &str = "Subject";

/// Build the Structurizr workspace for one graph at the requested level.
pub fn build_model(g: &Graph, level: &str) -> J {
    Inference::of(g).assemble(level)
}

/// Everything the levels share, inferred from the graph once.
///
/// Inference walks every method and call site several times and is where a C4 request
/// spends its time; assembling a level's workspace from the result is cheap. A server
/// keeps one of these per loaded graph so every level, format and repeat request pays
/// for inference once (see `AppState::c4_model`).
pub struct Inference {
    /// Of the gathered inputs, only what assembly reads is kept: the endpoint lists that
    /// drove inference are reduced to their count. What remains is the inferred layout,
    /// one entry per container, component and dependency with each entry's lists capped
    /// by the C4 constants, so a retained inference is of the order of the workspaces it
    /// assembles (tens of kilobytes for a 1.55M-node graph) and never grows with the
    /// graph's classes or methods (see `c4::cache` and `tests/c4_footprint.rs`).
    system_boundary: String,
    subject: subject::Subject,
    endpoint_count: usize,
    capability_layout: containers::ContainerLayout,
    runtime_layout: containers::ContainerLayout,
    /// `None` when the subject has no runtime container (a library).
    component_view: Option<components::ComponentView>,
    class_count: usize,
    method_count: usize,
}

impl Inference {
    pub fn of(g: &Graph) -> Inference {
        Self::try_of(g).expect("valid C4 metadata")
    }

    pub fn try_of(g: &Graph) -> Result<Inference, MetadataReadError> {
        let mut origins = g.checked_origins();
        let inputs = Inputs::gather(g, &mut origins)?;
        let capability_layout = containers::infer_layout(
            g,
            &mut origins,
            &inputs.system_boundary,
            &inputs.endpoint_classes,
            &inputs.endpoint_paths,
            usize::MAX,
        )?;
        let runtime_layout = containers::infer_operational_layout(
            &inputs.subject.role,
            &inputs.subject.name,
            &capability_layout,
        );
        let component_view = components::build_view(
            g,
            &inputs.system_boundary,
            &inputs.endpoint_classes,
            &inputs.subject.role,
            &inputs.subject.name,
            &capability_layout,
            usize::MAX,
        );
        Ok(Inference {
            system_boundary: inputs.system_boundary,
            subject: inputs.subject,
            endpoint_count: inputs.endpoint_classes.len(),
            capability_layout,
            runtime_layout,
            component_view,
            class_count: distinct_class_count(g),
            method_count: g.method_count(),
        })
    }

    /// The Structurizr workspace at `level`, exactly as `build_model` builds it.
    pub fn assemble(&self, level: &str) -> J {
        match level {
            "container" => build_container_model(self),
            "component" => build_component_model(self),
            _ => build_context_model(self, level),
        }
    }
}

/// The `level=container` workspace.
///
/// Built separately rather than by toggling flags on the context workspace, because the
/// baseline builds it from a different view: only the container view exists, so the
/// subject degenerates to a placeholder, the dependencies are described and tagged as
/// plain external dependencies rather than by kind, and every relationship hangs off the
/// runtime container instead of the system.
fn build_container_model(inf: &Inference) -> J {
    let Inference {
        capability_layout,
        runtime_layout,
        ..
    } = inf;
    let deps = &runtime_layout.external_dependencies;

    // Every dependency is "an external dependency" here: the kind survives only as a
    // property, where the context view puts it in the description and the tag too.
    let systems: Vec<J> = deps
        .iter()
        .map(|d| {
            element(
                &d.id,
                &d.name,
                "External dependency inferred from code graph evidence",
                tags("Software System", "External Dependency"),
                props(vec![
                    ("graphite.kind", json!(d.kind.wire())),
                    (
                        "graphite.architectureType",
                        json!(d.kind.architecture_type()),
                    ),
                    ("graphite.source", json!(d.source)),
                    ("graphite.confidence", json!(d.confidence)),
                    ("graphite.responsibility", json!(d.responsibility)),
                ]),
            )
        })
        .collect();

    let internal_capabilities: Vec<J> = capability_layout
        .containers
        .iter()
        .map(|cap| {
            let mut units = cap.package_units.clone();
            units.sort();
            json!({
                "name": cap.name,
                "kind": containers::container_kind(cap),
                "packageUnits": units,
                // Doubles, not integers. This metadata is nested inside a property
                // string, and the baseline builds that string by round-tripping the
                // metadata through Gson into `Map<String, Any?>`, which makes every
                // number a Double -- so the counts carry a trailing `.0` here exactly as
                // they do at the top level.
                "methods": cap.method_count as f64,
                "callSites": cap.call_site_count as f64,
                "endpoints": cap.endpoint_count as f64,
                "primaryClasses": cap.primary_classes,
                "whySelected": cap.rationale,
            })
        })
        .collect();

    let mut rel_id = 0usize;
    let mut next_rel = || {
        rel_id += 1;
        format!("rel-{rel_id}")
    };
    let mut containers_json: Vec<J> = Vec::new();
    for c in &runtime_layout.containers {
        let kind = containers::container_kind(c);
        let mut units = c.package_units.clone();
        units.sort();
        let mut entries = vec![
            ("graphite.type", json!("container")),
            ("graphite.kind", json!(kind)),
            (
                "graphite.architectureType",
                json!(containers::architecture_type(&kind)),
            ),
            (
                "graphite.responsibility",
                containers::operational_responsibility(&kind)
                    .map(|r| json!(r))
                    .unwrap_or(J::Null),
            ),
            ("graphite.whySelected", json!(c.rationale)),
            ("graphite.methods", json!(c.method_count)),
            ("graphite.callSites", json!(c.call_site_count)),
            ("graphite.endpoints", json!(c.endpoint_count)),
        ];
        // An empty list is dropped rather than rendered as `[]`, which is what the
        // baseline's metadata encoder does with an absent collection.
        if !c.entrypoints.is_empty() {
            entries.push(("graphite.entrypoints", json!(c.entrypoints)));
        }
        entries.push(("graphite.packageUnits", json!(units)));
        entries.push(("graphite.primaryClasses", json!(c.primary_classes)));
        entries.push((
            "graphite.internalCapabilities",
            json!(internal_capabilities),
        ));

        let rels = container_dependency_relationships(c, deps, &mut next_rel);

        let mut e = json!({
            "id": c.id,
            "name": c.name,
            "description": containers::description(&kind),
            "technology": TECHNOLOGY_JVM_BYTECODE,
            "tags": tags("Container", &kind),
            "properties": props(entries),
            "relationships": rels,
            "containers": [],
            "components": [],
        });
        let _ = e.as_object_mut();
        containers_json.push(e);
    }

    let mut subject_element = element(
        SUBJECT_FALLBACK_ID,
        SUBJECT_FALLBACK_NAME,
        "Derived from the Graphite code graph",
        tags("Software System", "Application"),
        props(vec![(
            "graphite.systemBoundary",
            json!(runtime_layout.system_boundary),
        )]),
    );
    if let Some(o) = subject_element.as_object_mut() {
        // Replaced in place, so the key order the baseline emits is preserved:
        // relationships, then containers, then components.
        o.insert("containers".into(), json!(containers_json));
    }
    let mut all_systems = vec![subject_element];
    all_systems.extend(systems);

    let relationship_refs: Vec<J> = (1..=rel_id)
        .map(|i| json!({"id": format!("rel-{i}")}))
        .collect();
    let level_prop = json!("container");
    let available = json!(super::LEVELS);
    let mut views = Map::new();
    views.insert("systemContextViews".into(), json!([]));
    views.insert(
        "containerViews".into(),
        json!([{
            "key": "graphite-container",
            "description": "Graphite-derived C4 container view",
            "softwareSystemId": SUBJECT_FALLBACK_ID,
            "elements": container_refs(
                &containers_json,
                deps.iter().map(|d| d.id.clone()).collect(),
            ),
            "relationships": relationship_refs,
            "properties": {
                "graphite.level": level_prop,
                "graphite.systemBoundary": runtime_layout.system_boundary,
            },
        }]),
    );
    views.insert("componentViews".into(), json!([]));
    views.insert(
        "configuration".into(),
        json!({
            "scope": "softwareSystem",
            "properties": {
                "graphite.level": level_prop,
                "graphite.availableLevels": property_string(&available),
            },
        }),
    );
    json!({
        "name": "Graphite C4 Workspace",
        "description": "Structurizr workspace derived from the Graphite code graph",
        "properties": {
            "graphite.level": level_prop,
            "graphite.availableLevels": property_string(&available),
            "graphite.format": "structurizr-workspace",
        },
        "model": { "people": [], "softwareSystems": all_systems },
        "views": J::Object(views),
    })
}

/// A runtime container's edges to the external dependencies around it.
///
/// One per dependency: the language runtime as `runs-on`, everything else as
/// `depends-on`. The wire tag carries the relationship kind but the technology field
/// carries the verb, and for a dependency those differ -- it is `depends-on` and reads
/// as "uses".
fn container_dependency_relationships(
    c: &containers::Container,
    deps: &[crate::c4::external::ExternalDependency],
    next_rel: &mut dyn FnMut() -> String,
) -> Vec<J> {
    deps.iter()
        .map(|d| {
            let runtime = d.kind == DependencyKind::Runtime;
            let (rel_kind, verb, technology) = if runtime {
                ("runs-on", "runs on", "runs-on")
            } else {
                ("depends-on", "uses", "uses")
            };
            let evidence = json!({
                "crossBoundaryCalls": d.weight,
                "source": d.source,
                "confidence": d.confidence,
            });
            json!({
                "id": next_rel(),
                "destinationId": d.id,
                "description": format!("{} {verb} {}", c.name, d.name),
                "technology": technology,
                "tags": format!("Relationship,{GRAPHITE_TAG},{rel_kind}"),
                "properties": {
                    "graphite.view": "container",
                    "graphite.relationshipKind": rel_kind,
                    "graphite.evidence": serde_json::to_string_pretty(&evidence)
                        .unwrap_or_default(),
                    "graphite.weight": d.weight.to_string(),
                },
            })
        })
        .collect()
}

/// Component relationships as Structurizr entries, keyed by source component, with ids
/// handed out in the view's order so they follow whatever the container level issued.
fn component_relationships(
    view: &components::ComponentView,
    next_rel: &mut dyn FnMut() -> String,
) -> Vec<(String, J)> {
    view.relationships
        .iter()
        .map(|r| {
            let evidence = json!({ "calls": r.weight });
            let entry = json!({
                "id": next_rel(),
                "destinationId": r.to,
                "description": r.description,
                "technology": r.kind,
                "tags": format!("Relationship,{GRAPHITE_TAG},{}", r.kind),
                "properties": {
                    "graphite.view": "component",
                    "graphite.relationshipKind": r.kind,
                    "graphite.evidence": serde_json::to_string_pretty(&evidence)
                        .unwrap_or_default(),
                    "graphite.weight": r.weight.to_string(),
                },
            });
            (r.from.clone(), entry)
        })
        .collect()
}

/// Attach each component's relationships inside `containers_json`, returning per
/// container the view refs of every relationship whose source component sits in it,
/// in relationship order.
fn attach_component_relationships(
    containers_json: &mut [J],
    relationships: &[(String, J)],
) -> indexmap::IndexMap<String, Vec<J>> {
    let mut refs: indexmap::IndexMap<String, Vec<J>> = indexmap::IndexMap::new();
    for container in containers_json.iter_mut() {
        let Some(container_id) = container
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
        else {
            continue;
        };
        let Some(comps) = container
            .get_mut("components")
            .and_then(|c| c.as_array_mut())
        else {
            continue;
        };
        let mut members: std::collections::HashSet<String> = std::collections::HashSet::new();
        for comp in comps.iter_mut() {
            let Some(id) = comp.get("id").and_then(|v| v.as_str()).map(str::to_string) else {
                continue;
            };
            let rels: Vec<&J> = relationships
                .iter()
                .filter(|(from, _)| *from == id)
                .map(|(_, r)| r)
                .collect();
            if rels.is_empty() {
                continue;
            }
            comp["relationships"] = json!(rels);
            members.insert(id);
        }
        let container_refs: Vec<J> = relationships
            .iter()
            .filter(|(from, _)| members.contains(from))
            .filter_map(|(_, r)| r.get("id").map(|i| json!({ "id": i })))
            .collect();
        if !container_refs.is_empty() {
            refs.insert(container_id, container_refs);
        }
    }
    refs
}

/// What every level's inference starts from, gathered once.
struct Inputs {
    endpoint_classes: Vec<String>,
    endpoint_paths: indexmap::IndexMap<String, Vec<String>>,
    system_boundary: String,
    subject: subject::Subject,
}

impl Inputs {
    fn gather(g: &Graph, origins: &mut CheckedOrigins<'_>) -> Result<Inputs, MetadataReadError> {
        let endpoints = crate::endpoints::extract_endpoints(g)?;
        let endpoint_classes: Vec<String> = endpoints
            .iter()
            .filter_map(|e| {
                e.get("class")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        let mut endpoint_paths: indexmap::IndexMap<String, Vec<String>> = indexmap::IndexMap::new();
        for e in &endpoints {
            if let (Some(c), Some(p)) = (
                e.get("class").and_then(|v| v.as_str()),
                e.get("path").and_then(|v| v.as_str()),
            ) {
                endpoint_paths
                    .entry(c.to_string())
                    .or_default()
                    .push(p.to_string());
            }
        }
        // Classes seen anywhere in the graph drive boundary detection.
        let mut primary_classes: Vec<String> = g
            .methods()
            .iter()
            .map(|m| g.str(m.declaring_class).to_string())
            .collect();
        if primary_classes.is_empty() {
            for &id in g.ids_by_tag(graphite_storage::node::TAG_CALL_SITE_NODE) {
                if let Some(s) = g.call_site_strings(id) {
                    primary_classes.push(g.str(s.caller_class).to_string());
                }
            }
        }
        let system_boundary = boundary::derive(&primary_classes);
        let subject = subject::infer(g, origins, &system_boundary, endpoint_classes.len())?;
        Ok(Inputs {
            endpoint_classes,
            endpoint_paths,
            system_boundary,
            subject,
        })
    }
}

/// The `level=component` workspace.
///
/// Thinner than either of the others. With neither a context nor a container view, the
/// baseline's mapper has no subject and no container to describe: it emits a bare
/// placeholder system, and synthesises a container purely to hang the components off --
/// which is why the container here carries no properties and is described as
/// "synthesized for component view" rather than by what it is.
fn build_component_model(inf: &Inference) -> J {
    let view = &inf.component_view;

    let level_prop = json!("component");
    let available = json!(super::LEVELS);
    let mut views = Map::new();
    views.insert("systemContextViews".into(), json!([]));
    views.insert("containerViews".into(), json!([]));

    let mut containers_json: Vec<J> = Vec::new();
    let mut component_views: Vec<J> = Vec::new();
    if let Some(view) = &view {
        let components_json: Vec<J> = view
            .components
            .iter()
            .map(|c| {
                let mut entries = vec![
                    ("graphite.type", json!("component")),
                    ("graphite.kind", json!(c.kind)),
                    ("graphite.architectureType", json!(c.architecture_type)),
                    ("graphite.responsibility", json!(c.responsibility)),
                    ("graphite.whySelected", json!(c.why_selected)),
                    ("graphite.container", json!(c.container)),
                    ("graphite.containerId", json!(c.container_id)),
                    ("graphite.fullName", json!(c.full_name)),
                    ("graphite.methods", json!(c.methods)),
                    ("graphite.callSites", json!(c.call_sites)),
                    ("graphite.endpoints", json!(c.endpoints)),
                ];
                // Empty collections are dropped, as the baseline's metadata encoder
                // drops them; a zero count is still a fact and stays.
                if !c.entrypoints.is_empty() {
                    entries.push(("graphite.entrypoints", json!(c.entrypoints)));
                }
                entries.push(("graphite.classes", json!(c.classes)));
                entries.push(("graphite.packageUnits", json!(c.package_units)));
                json!({
                    "id": c.id,
                    "name": c.name,
                    // The description is the responsibility: a component element carries
                    // no separate description of its own.
                    "description": c.responsibility,
                    "tags": tags("Component", &c.kind),
                    "properties": props(entries),
                    "relationships": [],
                    "containers": [],
                    "components": [],
                })
            })
            .collect();
        if !components_json.is_empty() {
            containers_json.push(json!({
                "id": view.container.id,
                "name": view.container.name,
                "description": "Inferred runtime container synthesized for component view",
                "technology": TECHNOLOGY_JVM_BYTECODE,
                "tags": tags("Container", "Internal Container"),
                "properties": {},
                "relationships": [],
                "containers": [],
                "components": components_json.clone(),
            }));
            let mut rel_id = 0usize;
            let mut next_rel = || {
                rel_id += 1;
                format!("rel-{rel_id}")
            };
            let rels = component_relationships(view, &mut next_rel);
            let refs = attach_component_relationships(&mut containers_json, &rels);
            component_views.push(json!({
                "key": format!("graphite-component-{}", slugify(&view.container.id)),
                "description": format!(
                    "Graphite-derived C4 component view for {}",
                    view.container.name
                ),
                "containerId": view.container.id,
                "elements": components_json
                    .iter()
                    .filter_map(|c| c.get("id").map(|i| json!({"id": i})))
                    .collect::<Vec<_>>(),
                "relationships": refs.get(&view.container.id).cloned().unwrap_or_default(),
                "properties": {
                    "graphite.level": level_prop,
                    "graphite.containerId": view.container.id,
                    "graphite.container": view.container.name,
                },
            }));
        }
    }
    views.insert("componentViews".into(), json!(component_views));
    views.insert(
        "configuration".into(),
        json!({
            "scope": "softwareSystem",
            "properties": {
                "graphite.level": level_prop,
                "graphite.availableLevels": property_string(&available),
            },
        }),
    );

    let mut subject_element = element(
        SUBJECT_FALLBACK_ID,
        SUBJECT_FALLBACK_NAME,
        "Derived from the Graphite code graph",
        tags("Software System", "Application"),
        props(vec![]),
    );
    if let Some(o) = subject_element.as_object_mut() {
        o.insert("containers".into(), json!(containers_json));
    }
    json!({
        "name": "Graphite C4 Workspace",
        "description": "Structurizr workspace derived from the Graphite code graph",
        "properties": {
            "graphite.level": level_prop,
            "graphite.availableLevels": property_string(&available),
            "graphite.format": "structurizr-workspace",
        },
        "model": { "people": [], "softwareSystems": [subject_element] },
        "views": J::Object(views),
    })
}

fn build_context_model(inf: &Inference, level: &str) -> J {
    let Inference {
        system_boundary,
        subject,
        endpoint_count,
        ..
    } = inf;
    let endpoint_count = *endpoint_count;
    let capability_layout = &inf.capability_layout;
    let runtime_layout = &inf.runtime_layout;

    let want_context = level == "context" || level == "all";
    let want_container = level == "container" || level == "all";
    let want_component = level == "component" || level == "all";

    let mut people: Vec<J> = Vec::new();
    let mut systems: Vec<J> = Vec::new();
    let mut relationships: Vec<J> = Vec::new();
    // Ids are handed out in view-registration order, which starts at the actor.
    let mut rel_id = usize::from(want_context);
    let mut next_rel = || {
        rel_id += 1;
        format!("rel-{rel_id}")
    };

    if want_context {
        people.push(element(
            &subject.actor_id,
            &subject.actor_name,
            &subject.actor_description,
            tags("Person", "actor"),
            props(vec![
                ("graphite.type", json!("person")),
                ("graphite.kind", json!("actor")),
                ("graphite.architectureType", json!("actor")),
                (
                    "graphite.responsibility",
                    json!(subject.actor_responsibility),
                ),
            ]),
        ));
    }

    // External dependencies become software systems: libraries and external systems
    // first, then runtimes, with the subject appended last.
    let deps = &capability_layout.external_dependencies;
    let ordered_deps: Vec<&crate::c4::external::ExternalDependency> = deps
        .iter()
        .filter(|d| d.kind != DependencyKind::Runtime)
        .chain(deps.iter().filter(|d| d.kind == DependencyKind::Runtime))
        .collect();
    for d in &ordered_deps {
        let description = if d.kind == DependencyKind::Runtime {
            // The context view describes runtimes in terms of what they support.
            "Language and platform runtime supporting the application and its libraries"
        } else {
            d.kind.description()
        };
        systems.push(element(
            &d.id,
            &d.name,
            description,
            tags("Software System", d.kind.wire()),
            props(vec![
                ("graphite.type", json!("softwareSystem")),
                ("graphite.kind", json!(d.kind.wire())),
                (
                    "graphite.architectureType",
                    json!(d.kind.architecture_type()),
                ),
                ("graphite.responsibility", json!(d.responsibility)),
                // At `all` the container view's dependencies are merged onto the same
                // elements, and they carry the evidence the context view leaves out.
                (
                    "graphite.source",
                    if want_container {
                        json!(d.source)
                    } else {
                        J::Null
                    },
                ),
                (
                    "graphite.confidence",
                    if want_container {
                        json!(d.confidence)
                    } else {
                        J::Null
                    },
                ),
            ]),
        ));
    }

    // The actor and the dependencies hang off the subject. Computed before the
    // containers, because relationship ids are handed out in view-registration order:
    // at `level=all` the context view's edges are numbered before the container view's,
    // and building the containers first would swap them.
    let subject_rels: Vec<J> = {
        let mut rels: Vec<J> = Vec::new();
        for d in &ordered_deps {
            let runtime = d.kind == DependencyKind::Runtime;
            let (kind, verb) = if runtime {
                ("runs-on", "runs on")
            } else {
                ("uses", "uses")
            };
            let mut properties = Map::new();
            properties.insert("graphite.view".into(), json!("context"));
            properties.insert("graphite.relationshipKind".into(), json!(kind));
            let evidence = if runtime {
                json!({ "source": d.source, "kind": d.kind.wire() })
            } else {
                json!({
                    "crossContainerCalls": d.weight,
                    "source": d.source,
                    "confidence": d.confidence,
                    // A dependency that stands alone lists itself as its one artifact.
                    "artifacts": if d.artifacts.is_empty() {
                        vec![d.name.clone()]
                    } else {
                        d.artifacts.clone()
                    },
                })
            };
            properties.insert(
                "graphite.evidence".into(),
                json!(serde_json::to_string_pretty(&evidence).unwrap_or_default()),
            );
            // A "runs on" edge carries no weight, so it sorts last in diagrams.
            if !runtime {
                properties.insert("graphite.weight".into(), json!(d.weight.to_string()));
            }
            rels.push(json!({
                "id": next_rel(),
                "destinationId": d.id,
                "description": format!("{} {verb} {}", subject.name, d.name),
                "technology": kind,
                "tags": format!("Relationship,{GRAPHITE_TAG},{kind}"),
                "properties": J::Object(properties),
            }));
        }
        rels
    };

    // The subject system carries the containers. At `all` this is the container view
    // and the component view merged onto the context model, so the container element,
    // its dependency edges and its components are the ones those views produce -- not
    // an approximation assembled from the capability layout.
    let component_view = want_component.then_some(inf.component_view.as_ref());
    let internal_capabilities: Vec<J> = capability_layout
        .containers
        .iter()
        .map(|cap| {
            let mut units = cap.package_units.clone();
            units.sort();
            json!({
                "name": cap.name,
                "kind": containers::container_kind(cap),
                "packageUnits": units,
                "methods": cap.method_count as f64,
                "callSites": cap.call_site_count as f64,
                "endpoints": cap.endpoint_count as f64,
                "primaryClasses": cap.primary_classes,
                "whySelected": cap.rationale,
            })
        })
        .collect();
    let mut containers_json: Vec<J> = if want_container || want_component {
        runtime_layout
            .containers
            .iter()
            .map(|c| {
                let kind = containers::container_kind(c);
                let components: Vec<J> = component_view
                    .as_ref()
                    .and_then(|v| v.as_ref())
                    .map(|v| {
                        v.components
                            .iter()
                            .map(|comp| {
                                let mut entries = vec![
                                    ("graphite.type", json!("component")),
                                    ("graphite.kind", json!(comp.kind)),
                                    ("graphite.architectureType", json!(comp.architecture_type)),
                                    ("graphite.responsibility", json!(comp.responsibility)),
                                    ("graphite.whySelected", json!(comp.why_selected)),
                                    ("graphite.container", json!(comp.container)),
                                    ("graphite.containerId", json!(comp.container_id)),
                                    ("graphite.fullName", json!(comp.full_name)),
                                    ("graphite.methods", json!(comp.methods)),
                                    ("graphite.callSites", json!(comp.call_sites)),
                                    ("graphite.endpoints", json!(comp.endpoints)),
                                ];
                                if !comp.entrypoints.is_empty() {
                                    entries.push(("graphite.entrypoints", json!(comp.entrypoints)));
                                }
                                entries.push(("graphite.classes", json!(comp.classes)));
                                entries.push(("graphite.packageUnits", json!(comp.package_units)));
                                json!({
                                    "id": comp.id,
                                    "name": comp.name,
                                    "description": comp.responsibility,
                                    "tags": tags("Component", &comp.kind),
                                    "properties": props(entries),
                                    "relationships": [],
                                    "containers": [],
                                    "components": [],
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut units = c.package_units.clone();
                units.sort();
                let mut entries = vec![
                    ("graphite.type", json!("container")),
                    ("graphite.kind", json!(kind)),
                    (
                        "graphite.architectureType",
                        json!(containers::architecture_type(&kind)),
                    ),
                    (
                        "graphite.responsibility",
                        containers::operational_responsibility(&kind)
                            .map(|r| json!(r))
                            .unwrap_or(J::Null),
                    ),
                    ("graphite.whySelected", json!(c.rationale)),
                    ("graphite.methods", json!(c.method_count)),
                    ("graphite.callSites", json!(c.call_site_count)),
                    ("graphite.endpoints", json!(c.endpoint_count)),
                ];
                if !c.entrypoints.is_empty() {
                    entries.push(("graphite.entrypoints", json!(c.entrypoints)));
                }
                entries.push(("graphite.packageUnits", json!(units)));
                entries.push(("graphite.primaryClasses", json!(c.primary_classes)));
                if want_container {
                    entries.push((
                        "graphite.internalCapabilities",
                        json!(internal_capabilities),
                    ));
                }
                let rels: Vec<J> = if want_container {
                    container_dependency_relationships(c, deps, &mut next_rel)
                } else {
                    Vec::new()
                };
                json!({
                    "id": c.id,
                    "name": c.name,
                    "description": containers::description(&kind),
                    "technology": TECHNOLOGY_JVM_BYTECODE,
                    "tags": tags("Container", &kind),
                    "properties": props(entries),
                    "relationships": rels,
                    "containers": [],
                    "components": components,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    let mut subject_element = element(
        &subject.id,
        &subject.name,
        &subject.description,
        tags(
            "Software System",
            if subject.role == "application" { "application" } else { "library" },
        ),
        props(vec![
            ("graphite.type", json!("softwareSystem")),
            ("graphite.kind", json!(subject.role)),
            (
                "graphite.architectureType",
                json!(if subject.role == "application" { "software-system" } else { "library" }),
            ),
            ("graphite.responsibility", json!(subject.responsibility)),
            (
                "graphite.whySelected",
                json!("Dominant namespace boundary inferred from internal classes and call-site traffic"),
            ),
            ("graphite.methods", json!(inf.method_count)),
            ("graphite.endpoints", json!(endpoint_count)),
            ("graphite.classes", json!(inf.class_count)),
            // At `all` the container view's boundary is merged onto the same subject
            // element, after the context view has already described it.
            (
                "graphite.systemBoundary",
                if want_container {
                    json!(runtime_layout.system_boundary)
                } else {
                    J::Null
                },
            ),
        ]),
    );
    // Component relationships take their ids after every container relationship, and
    // go into the containers before those are placed on the subject.
    let component_refs = match component_view.as_ref().and_then(|v| v.as_ref()) {
        Some(v) if want_component => {
            let rels = component_relationships(v, &mut next_rel);
            attach_component_relationships(&mut containers_json, &rels)
        }
        _ => indexmap::IndexMap::new(),
    };
    if let Some(o) = subject_element.as_object_mut() {
        o.insert("containers".into(), json!(containers_json));
        o.insert("relationships".into(), json!(subject_rels));
    }
    // The Structurizr model declares the subject first (the mapper seeds it before
    // walking the view), while diagrams follow the view's own element order.
    systems.insert(0, subject_element);

    if want_context {
        if let Some(actor) = people.first_mut() {
            if let Some(o) = actor.as_object_mut() {
                o.insert(
                    "relationships".into(),
                    json!([{
                        "id": "rel-1",
                        "destinationId": subject.id,
                        "description": subject::describe_invocation(subject, endpoint_count),
                        "technology": "uses",
                        "tags": format!("Relationship,{GRAPHITE_TAG},uses"),
                        "properties": {
                            "graphite.view": "context",
                            "graphite.relationshipKind": "uses",
                            "graphite.evidence": serde_json::to_string_pretty(
                                &subject::invocation_evidence(subject, endpoint_count)
                            ).unwrap_or_default(),
                        },
                    }]),
                );
            }
        }
    }
    relationships.clear();

    let mut views = Map::new();
    let level_prop = json!(level);
    let available = json!(super::LEVELS);
    // Diagram order: actor, then dependencies as ordered above, then the subject.
    let context_order: Vec<String> = people
        .iter()
        .chain(systems.iter().skip(1))
        .chain(systems.iter().take(1))
        .filter_map(|e| e.get("id").and_then(|i| i.as_str()).map(|s| s.to_string()))
        .collect();
    if want_context {
        views.insert(
            "systemContextViews".into(),
            json!([{
                "key": "graphite-context",
                "description": "Graphite-derived C4 system context view",
                "softwareSystemId": subject.id,
                "elements": context_order.iter().map(|id| json!({"id": id})).collect::<Vec<_>>(),
                "relationships": collect_relationship_ids(&people, &systems),
                "properties": { "graphite.level": level_prop },
            }]),
        );
    } else {
        views.insert("systemContextViews".into(), json!([]));
    }
    if want_container {
        // The container view lists the containers, then the dependencies, then the
        // people -- the actor belongs to the context view but is registered by the time
        // this one is built, and the baseline includes it.
        let mut elements = container_refs(
            &containers_json,
            deps.iter().map(|d| d.id.clone()).collect(),
        );
        elements.extend(
            people
                .iter()
                .filter_map(|p| p.get("id").map(|i| json!({ "id": i }))),
        );
        views.insert(
            "containerViews".into(),
            json!([{
                "key": "graphite-container",
                "description": "Graphite-derived C4 container view",
                "softwareSystemId": subject.id,
                "elements": elements,
                "relationships": collect_relationship_ids(&[], &containers_json),
                "properties": {
                    "graphite.level": level_prop,
                    "graphite.systemBoundary": system_boundary,
                },
            }]),
        );
    } else {
        views.insert("containerViews".into(), json!([]));
    }
    if want_component && !containers_json.is_empty() {
        let component_views: Vec<J> = containers_json
            .iter()
            .filter_map(|c| {
                let o = c.as_object()?;
                let id = o.get("id")?.as_str()?;
                let name = o.get("name")?.as_str()?;
                let comps = o.get("components")?.as_array()?;
                if comps.is_empty() {
                    return None;
                }
                Some(json!({
                    "key": format!("graphite-component-{}", slugify(id)),
                    "description": format!("Graphite-derived C4 component view for {name}"),
                    "containerId": id,
                    "elements": comps.iter().filter_map(|c| c.get("id").map(|i| json!({"id": i}))).collect::<Vec<_>>(),
                    "relationships": component_refs.get(id).cloned().unwrap_or_default(),
                    "properties": {
                        "graphite.level": level_prop,
                        "graphite.containerId": id,
                        "graphite.container": name,
                    },
                }))
            })
            .collect();
        views.insert("componentViews".into(), json!(component_views));
    } else {
        views.insert("componentViews".into(), json!([]));
    }
    views.insert(
        "configuration".into(),
        json!({
            "scope": "softwareSystem",
            "properties": {
                "graphite.level": level_prop,
                "graphite.availableLevels": property_string(&available),
            },
        }),
    );

    let _ = relationships;
    json!({
        "name": "Graphite C4 Workspace",
        "description": "Structurizr workspace derived from the Graphite code graph",
        "properties": {
            "graphite.level": level_prop,
            "graphite.availableLevels": property_string(&available),
            "graphite.format": "structurizr-workspace",
        },
        "model": {
            "people": people,
            "softwareSystems": systems,
        },
        "views": J::Object(views),
    })
}

/// Ids of every relationship declared on the model's elements, in walk order.
fn collect_relationship_ids(people: &[J], systems: &[J]) -> Vec<J> {
    people
        .iter()
        .chain(systems.iter())
        .filter_map(|e| e.get("relationships")?.as_array())
        .flatten()
        .filter_map(|r| r.get("id").map(|i| json!({ "id": i })))
        .collect()
}

/// Distinct non-synthetic classes named anywhere in the graph, as subject evidence.
fn distinct_class_count(g: &Graph) -> usize {
    let mut seen: std::collections::HashSet<graphite_storage::StrId> =
        std::collections::HashSet::new();
    let add = |id: graphite_storage::StrId, seen: &mut std::collections::HashSet<_>| {
        if !boundary::is_synthetic_class(g.str(id)) {
            seen.insert(id);
        }
    };
    for m in g.methods() {
        add(m.declaring_class, &mut seen);
    }
    for &id in g.ids_by_tag(graphite_storage::node::TAG_CALL_SITE_NODE) {
        if let Some(cs) = g.call_site_strings(id) {
            add(cs.caller_class, &mut seen);
            add(cs.callee_class, &mut seen);
        }
    }
    seen.len()
}

fn container_refs(containers: &[J], dependency_ids: Vec<String>) -> Vec<J> {
    let mut out: Vec<J> = containers
        .iter()
        .filter_map(|e| e.get("id").map(|i| json!({ "id": i })))
        .collect();
    out.extend(dependency_ids.into_iter().map(|id| json!({ "id": id })));
    out
}
