//! Dependency-injection wiring, derived from what a saved graph holds.
//!
//! The second view of the framework-semantic layer, beside [`crate::endpoints`]: both read a
//! graph's annotations, methods, fields and type hierarchy and answer a question a framework
//! defines, so no frontend has to know the framework and a graph built before the view
//! existed answers it too. What a framework means is data ([`FRAMEWORKS`]): the annotations
//! that declare a bean, a factory method, an injection point, a qualifier and a preference.
//! Adding a container is a row of that table.
//!
//! The view answers three things: which beans the build declares, where a bean is injected,
//! and which beans can fill each injection point (by type through the hierarchy, then by
//! qualifier, then by preference). It reads declarations only. Beans registered in code or
//! XML, conditions, profiles, scopes and generic element types (`List<Handler>`) are outside
//! it, and an annotation on a parameter is not in the graph, so a qualifier is read from the
//! member that carries the parameter.

use graphite_storage::node::TAG_FIELD_NODE;
use graphite_storage::{AnyValue, Graph, MethodDesc, NodeKind, StrId};
use serde_json::{json, Value as J};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The annotations by which one container declares its wiring.
pub struct Framework {
    pub name: &'static str,
    /// On a class: the class is a bean.
    pub components: &'static [&'static str],
    /// On a method: its return value is a bean and its parameters are injected.
    pub factories: &'static [&'static str],
    /// On a field, a constructor or a method: the member is injected.
    pub injections: &'static [&'static str],
    /// `(annotation, attribute)`: the attribute names the bean a point asks for, or the bean a
    /// class or factory declares.
    pub names: &'static [(&'static str, &'static str)],
    /// On a bean: preferred when several fit.
    pub preferences: &'static [&'static str],
}

pub const FRAMEWORKS: &[Framework] = &[
    Framework {
        name: "spring",
        components: &[
            "org.springframework.stereotype.Component",
            "org.springframework.stereotype.Service",
            "org.springframework.stereotype.Repository",
            "org.springframework.stereotype.Controller",
            "org.springframework.web.bind.annotation.RestController",
            "org.springframework.web.bind.annotation.ControllerAdvice",
            "org.springframework.web.bind.annotation.RestControllerAdvice",
            "org.springframework.context.annotation.Configuration",
            "org.springframework.boot.SpringBootConfiguration",
            "org.springframework.boot.autoconfigure.SpringBootApplication",
            "org.springframework.boot.autoconfigure.AutoConfiguration",
        ],
        factories: &["org.springframework.context.annotation.Bean"],
        injections: &["org.springframework.beans.factory.annotation.Autowired"],
        names: &[
            (
                "org.springframework.beans.factory.annotation.Qualifier",
                "value",
            ),
            ("org.springframework.context.annotation.Bean", "name"),
            ("org.springframework.context.annotation.Bean", "value"),
        ],
        preferences: &["org.springframework.context.annotation.Primary"],
    },
    Framework {
        name: "jsr-330",
        components: &[
            "jakarta.inject.Named",
            "jakarta.inject.Singleton",
            "javax.inject.Named",
            "javax.inject.Singleton",
        ],
        factories: &[],
        injections: &[
            "jakarta.inject.Inject",
            "javax.inject.Inject",
            "jakarta.annotation.Resource",
            "javax.annotation.Resource",
        ],
        names: &[
            ("jakarta.inject.Named", "value"),
            ("javax.inject.Named", "value"),
            ("jakarta.annotation.Resource", "name"),
            ("javax.annotation.Resource", "name"),
        ],
        preferences: &[],
    },
    Framework {
        name: "cdi",
        components: &[
            "jakarta.enterprise.context.ApplicationScoped",
            "jakarta.enterprise.context.RequestScoped",
            "jakarta.enterprise.context.SessionScoped",
            "jakarta.enterprise.context.Dependent",
            "javax.enterprise.context.ApplicationScoped",
            "javax.enterprise.context.RequestScoped",
            "javax.enterprise.context.SessionScoped",
            "javax.enterprise.context.Dependent",
        ],
        factories: &[
            "jakarta.enterprise.inject.Produces",
            "javax.enterprise.inject.Produces",
        ],
        injections: &[],
        names: &[],
        preferences: &[],
    },
    Framework {
        name: "guice",
        components: &["com.google.inject.Singleton"],
        factories: &["com.google.inject.Provides"],
        injections: &["com.google.inject.Inject"],
        names: &[("com.google.inject.name.Named", "value")],
        preferences: &[],
    },
    Framework {
        name: "dagger",
        components: &[],
        factories: &["dagger.Provides", "dagger.Binds"],
        injections: &[],
        names: &[],
        preferences: &[],
    },
];

/// The class a graph records a class's own annotations under.
const CLASS_MEMBER: &str = "<class>";
const CONSTRUCTOR: &str = "<init>";
/// The interface every annotation type extends.
const ANNOTATION_TYPE: &str = "java.lang.annotation.Annotation";
/// How many annotation types a stereotype is followed through to the one that declares it.
const META_DEPTH: usize = 4;

/// What an annotation means to some container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Component,
    Factory,
    Injection,
    Preference,
}

fn role_of(annotation: &str) -> Option<(Role, &'static str)> {
    FRAMEWORKS.iter().find_map(|f| {
        let has = |list: &[&str]| list.contains(&annotation);
        let role = if has(f.components) {
            Role::Component
        } else if has(f.factories) {
            Role::Factory
        } else if has(f.injections) {
            Role::Injection
        } else if has(f.preferences) {
            Role::Preference
        } else {
            return None;
        };
        Some((role, f.name))
    })
}

fn name_attribute(annotation: &str) -> impl Iterator<Item = &'static str> + '_ {
    FRAMEWORKS
        .iter()
        .flat_map(|f| f.names.iter())
        .filter(move |(fqn, _)| *fqn == annotation)
        .map(|(_, attribute)| *attribute)
}

/// Where a bean comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The annotated class itself.
    Class,
    /// A factory method of `class`.
    Factory { class: String, method: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bean {
    pub name: String,
    /// Other names of the same bean (`@Bean(name = {"a", "b"})`): a qualifier may ask for any.
    pub aliases: Vec<String>,
    pub bean_type: String,
    pub source: Source,
    /// The annotation that declares it.
    pub annotation: String,
    pub preferred: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointKind {
    Field,
    Constructor,
    Method,
    FactoryParameter,
}

impl PointKind {
    fn as_str(self) -> &'static str {
        match self {
            PointKind::Field => "field",
            PointKind::Constructor => "constructor",
            PointKind::Method => "method",
            PointKind::FactoryParameter => "factory-parameter",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectionPoint {
    pub class: String,
    pub member: String,
    pub kind: PointKind,
    /// The parameter's position; `None` for a field.
    pub index: Option<usize>,
    pub required_type: String,
    /// The bean name the member asks for, if it names one.
    pub qualifier: Option<String>,
    /// The annotation that makes it an injection point; `None` for the one constructor of a
    /// bean class, which a container calls without one.
    pub annotation: Option<String>,
}

/// How an injection point is filled by the beans a build declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// One bean fits.
    Unique,
    /// Several fit by type; the point's qualifier names one.
    Qualified,
    /// Several fit; one is preferred.
    Preferred,
    /// Several fit and nothing chooses: a container fails, or the build does not hold what does.
    Ambiguous,
    /// The type is a class of the build and no bean of the build has it.
    Unresolved,
    /// The type is not a class of the build: the container, a library or the platform provides it.
    External,
}

impl Resolution {
    pub fn as_str(self) -> &'static str {
        match self {
            Resolution::Unique => "unique",
            Resolution::Qualified => "qualified",
            Resolution::Preferred => "preferred",
            Resolution::Ambiguous => "ambiguous",
            Resolution::Unresolved => "unresolved",
            Resolution::External => "external",
        }
    }
}

/// The beans that fill `point`, as indexes into `beans`, and how the choice was made.
///
/// `by_type` is every bean whose type is the point's or a subtype of it, by the build's type
/// hierarchy; `known(type)` says whether the build holds the class. A qualifier keeps the
/// candidates of that name or alias (and is not a fallback: a name no candidate carries
/// resolves to nothing); among several, the preferred one wins if there is exactly one.
pub fn resolve(
    point: &InjectionPoint,
    beans: &[Bean],
    by_type: Vec<usize>,
    known: &dyn Fn(&str) -> bool,
) -> (Resolution, Vec<usize>) {
    if let Some(name) = &point.qualifier {
        let named: Vec<usize> = by_type
            .iter()
            .copied()
            .filter(|&i| &beans[i].name == name || beans[i].aliases.contains(name))
            .collect();
        return match named.len() {
            0 => (absent(point, known), named),
            1 => (Resolution::Qualified, named),
            _ => (Resolution::Ambiguous, named),
        };
    }
    match by_type.len() {
        0 => (absent(point, known), by_type),
        1 => (Resolution::Unique, by_type),
        _ => {
            let preferred: Vec<usize> = by_type
                .iter()
                .copied()
                .filter(|&i| beans[i].preferred)
                .collect();
            if preferred.len() == 1 {
                (Resolution::Preferred, preferred)
            } else {
                (Resolution::Ambiguous, by_type)
            }
        }
    }
}

fn absent(point: &InjectionPoint, known: &dyn Fn(&str) -> bool) -> Resolution {
    if known(&point.required_type) {
        Resolution::Unresolved
    } else {
        Resolution::External
    }
}

/// The name a container gives a bean class without one: its short name with the first letter
/// lowered, unless the first two are capitals (`URLParser` stays `URLParser`).
pub fn default_bean_name(class: &str) -> String {
    let short = class.rsplit('.').next().unwrap_or(class).replace('$', ".");
    let mut chars = short.chars();
    match (chars.next(), chars.next()) {
        (Some(first), Some(second)) if first.is_uppercase() && second.is_uppercase() => short,
        (Some(first), _) => first.to_lowercase().chain(short.chars().skip(1)).collect(),
        _ => short,
    }
}

/// The wiring a graph declares.
#[derive(Debug, Default)]
pub struct Wiring {
    /// The containers whose annotations the graph carries.
    pub frameworks: BTreeSet<&'static str>,
    pub beans: Vec<Bean>,
    pub points: Vec<InjectionPoint>,
}

type Annotations = [(StrId, Vec<(StrId, AnyValue)>)];

/// The non-empty strings of an attribute's value: one, or each element of an array.
fn texts(g: &Graph, value: Option<&AnyValue>) -> Vec<String> {
    let strings: Vec<&str> = match value {
        Some(AnyValue::Str(s)) => vec![g.str(*s)],
        Some(AnyValue::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                AnyValue::Str(s) => Some(g.str(*s)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    strings
        .into_iter()
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .collect()
}

/// The bean names `annotations` give, the first being the name and the rest its aliases: a
/// naming annotation's attribute (an array names one bean several times), or a stereotype's
/// `value`.
fn declared_names(g: &Graph, annotations: &Annotations, stereotype: Option<StrId>) -> Vec<String> {
    for (fqn, attributes) in annotations {
        let annotation = g.str(*fqn);
        let attribute = |name: &str| {
            let value = attributes.iter().find(|(key, _)| g.str(*key) == name);
            texts(g, value.map(|(_, v)| v))
        };
        let named = name_attribute(annotation)
            .map(attribute)
            .find(|names| !names.is_empty());
        if let Some(names) = named {
            return names;
        }
        if Some(*fqn) == stereotype {
            let names = attribute("value");
            if !names.is_empty() {
                return names;
            }
        }
    }
    Vec::new()
}

/// The one name `annotations` ask for or give.
fn declared_name(
    g: &Graph,
    annotations: &Annotations,
    stereotype: Option<StrId>,
) -> Option<String> {
    declared_names(g, annotations, stereotype)
        .into_iter()
        .next()
}

/// A bean's name and aliases: what its annotations declare, else `default`.
fn bean_names(declared: Vec<String>, default: impl FnOnce() -> String) -> (String, Vec<String>) {
    let mut names = declared.into_iter();
    match names.next() {
        Some(name) => (name, names.collect()),
        None => (default(), Vec::new()),
    }
}

struct Reader<'g> {
    g: &'g Graph,
    /// What each annotation type of the graph means, itself or through the annotations it carries.
    roles: HashMap<StrId, Option<(Role, &'static str)>>,
}

impl<'g> Reader<'g> {
    /// The role of `annotation`: its own, or the role of an annotation its type carries (a
    /// stereotype the application declares, `@Service`-like, is in the graph with its own
    /// class annotations).
    fn role(&mut self, annotation: StrId, depth: usize) -> Option<(Role, &'static str)> {
        if let Some(known) = self.roles.get(&annotation) {
            return *known;
        }
        let name = self.g.str(annotation);
        let mut role = role_of(name);
        if role.is_none() && depth < META_DEPTH {
            // Marked before descending, so two annotation types that carry each other end.
            self.roles.insert(annotation, None);
            let carried: Vec<StrId> = self
                .g
                .member_annotations(name, CLASS_MEMBER)
                .iter()
                .map(|(fqn, _)| *fqn)
                .collect();
            role = carried
                .into_iter()
                .find_map(|meta| self.role(meta, depth + 1))
                .filter(|(role, _)| *role == Role::Component);
        }
        self.roles.insert(annotation, role);
        role
    }

    fn first(&mut self, annotations: &Annotations, wanted: Role) -> Option<(StrId, &'static str)> {
        annotations.iter().find_map(|(fqn, _)| {
            self.role(*fqn, 0)
                .filter(|(role, _)| *role == wanted)
                .map(|(_, framework)| (*fqn, framework))
        })
    }
}

/// Reads the wiring `g` declares. A graph without a container's annotations costs a pass over
/// its annotated members and nothing else. `step` is called once before anything is read and
/// once for every annotated member, method and field the pass examines; its error ends the
/// pass, which is how a request's budget, deadline and cancellation reach it.
pub fn extract<E>(g: &Graph, step: &mut dyn FnMut() -> Result<(), E>) -> Result<Wiring, E> {
    step()?;
    let mut wiring = Wiring::default();
    let mut reader = Reader {
        g,
        roles: HashMap::new(),
    };
    // (class, member) of every annotated member that declares or receives a bean.
    let mut bean_classes: Vec<(StrId, StrId, &'static str)> = Vec::new();
    let mut factories: HashMap<(String, String), StrId> = HashMap::new();
    let mut injected: HashMap<(String, String), StrId> = HashMap::new();
    for (key, annotations) in &g.metadata.member_annotations {
        step()?;
        let Some((class, member)) = g.str(*key).rsplit_once('#') else {
            continue;
        };
        if member == CLASS_MEMBER {
            if let Some((annotation, framework)) = reader.first(annotations, Role::Component) {
                let Some(class_id) = g.strings().index_of(class) else {
                    continue;
                };
                bean_classes.push((class_id as StrId, annotation, framework));
            }
            continue;
        }
        let at = (class.to_string(), member.to_string());
        if let Some((annotation, framework)) = reader.first(annotations, Role::Factory) {
            wiring.frameworks.insert(framework);
            factories.insert(at, annotation);
        } else if let Some((annotation, framework)) = reader.first(annotations, Role::Injection) {
            wiring.frameworks.insert(framework);
            injected.insert(at, annotation);
        }
    }
    if bean_classes.is_empty() && factories.is_empty() && injected.is_empty() {
        return Ok(wiring);
    }

    // A stereotype the application declares carries the annotation that makes its users beans;
    // the annotation type itself is not one.
    bean_classes.retain(|&(class_id, _, _)| {
        let supertypes = g.supertypes(g.str(class_id));
        !supertypes
            .iter()
            .any(|&parent| g.str(parent) == ANNOTATION_TYPE)
    });
    for &(class_id, annotation, framework) in &bean_classes {
        wiring.frameworks.insert(framework);
        let class = g.str(class_id);
        let annotations = g.member_annotations(class, CLASS_MEMBER);
        let (name, aliases) = bean_names(declared_names(g, annotations, Some(annotation)), || {
            default_bean_name(class)
        });
        wiring.beans.push(Bean {
            name,
            aliases,
            bean_type: class.to_string(),
            source: Source::Class,
            annotation: g.str(annotation).to_string(),
            preferred: reader.first(annotations, Role::Preference).is_some(),
        });
    }

    // One pass over the methods: factories, injected constructors and methods, and the
    // constructors of bean classes, of which a lone one is injected without an annotation.
    let bean_class_ids: HashSet<StrId> = bean_classes.iter().map(|(class, _, _)| *class).collect();
    let mut constructors: HashMap<StrId, Vec<&MethodDesc>> = HashMap::new();
    for method in g.methods() {
        step()?;
        let (class, name) = (g.str(method.declaring_class), g.str(method.name));
        let at = (class.to_string(), name.to_string());
        let member = g.member_annotations(class, name);
        let factory = factories.get(&at);
        let injection = injected.get(&at).copied();
        // The writer also indexes annotations by descriptor. Charge each entry above,
        // but never search fields for a method alias, even when a factory wins by name.
        if factory.is_some() || injection.is_some() {
            let alias = format!("{name}{}", method.descriptor(g.strings()));
            injected.remove(&(at.0.clone(), alias));
        }
        if let Some(annotation) = factory {
            let (bean_name, aliases) =
                bean_names(declared_names(g, member, None), || name.to_string());
            wiring.beans.push(Bean {
                name: bean_name,
                aliases,
                bean_type: g.str(method.return_type).to_string(),
                source: Source::Factory {
                    class: at.0.clone(),
                    method: at.1.clone(),
                },
                annotation: g.str(*annotation).to_string(),
                preferred: reader.first(member, Role::Preference).is_some(),
            });
            parameters(
                g,
                &mut wiring.points,
                method,
                PointKind::FactoryParameter,
                member,
                Some(*annotation),
            );
        } else if let Some(annotation) = injection {
            let kind = if name == CONSTRUCTOR {
                PointKind::Constructor
            } else {
                PointKind::Method
            };
            parameters(
                g,
                &mut wiring.points,
                method,
                kind,
                member,
                Some(annotation),
            );
        }
        if name == CONSTRUCTOR && bean_class_ids.contains(&method.declaring_class) {
            constructors
                .entry(method.declaring_class)
                .or_default()
                .push(method);
        }
    }
    for (class_id, declared) in constructors {
        let at = (g.str(class_id).to_string(), CONSTRUCTOR.to_string());
        if let ([only], false) = (declared.as_slice(), injected.contains_key(&at)) {
            parameters(
                g,
                &mut wiring.points,
                only,
                PointKind::Constructor,
                &[],
                None,
            );
        }
    }

    // Injected members that are not methods are fields; their types are in the field nodes.
    let methods: HashSet<(&str, &str)> = wiring
        .points
        .iter()
        .map(|p| (p.class.as_str(), p.member.as_str()))
        .collect();
    let fields: HashMap<&(String, String), StrId> = injected
        .iter()
        .filter(|(at, _)| !methods.contains(&(at.0.as_str(), at.1.as_str())))
        .map(|(at, annotation)| (at, *annotation))
        .collect();
    if !fields.is_empty() {
        let mut found = Vec::new();
        for &id in g.ids_by_tag(TAG_FIELD_NODE) {
            step()?;
            let Some(NodeKind::Field {
                declaring_class,
                name,
                field_type,
                ..
            }) = g.node(id).map(|node| node.kind)
            else {
                continue;
            };
            let at = (g.str(declaring_class).to_string(), g.str(name).to_string());
            if let Some(annotation) = fields.get(&at) {
                let member = g.member_annotations(&at.0, &at.1);
                found.push(InjectionPoint {
                    qualifier: declared_name(g, member, None),
                    class: at.0,
                    member: at.1,
                    kind: PointKind::Field,
                    index: None,
                    required_type: g.str(field_type).to_string(),
                    annotation: Some(g.str(*annotation).to_string()),
                });
            }
        }
        wiring.points.extend(found);
    }

    wiring
        .beans
        .sort_by(|a, b| (&a.name, &a.bean_type).cmp(&(&b.name, &b.bean_type)));
    wiring.beans.dedup();
    wiring.points.sort_by(|a, b| {
        (&a.class, &a.member, a.index, &a.required_type).cmp(&(
            &b.class,
            &b.member,
            b.index,
            &b.required_type,
        ))
    });
    wiring.points.dedup();
    Ok(wiring)
}

fn parameters(
    g: &Graph,
    points: &mut Vec<InjectionPoint>,
    method: &MethodDesc,
    kind: PointKind,
    member: &Annotations,
    annotation: Option<StrId>,
) {
    // A member's qualifier names its one dependency; with several parameters it names none of them.
    let qualifier = if method.parameter_types.len() == 1 && kind != PointKind::FactoryParameter {
        declared_name(g, member, None)
    } else {
        None
    };
    for (index, parameter) in method.parameter_types.iter().enumerate() {
        points.push(InjectionPoint {
            class: g.str(method.declaring_class).to_string(),
            member: g.str(method.name).to_string(),
            kind,
            index: Some(index),
            required_type: g.str(*parameter).to_string(),
            qualifier: qualifier.clone(),
            annotation: annotation.map(|a| g.str(a).to_string()),
        });
    }
}

/// Every type each bean can be injected as: its own and, through the build's hierarchy, each
/// of its supertypes. One walk per bean, so filling a point is a lookup whatever the number
/// of beans.
fn candidates_by_type<E>(
    g: &Graph,
    beans: &[Bean],
    step: &mut dyn FnMut() -> Result<(), E>,
) -> Result<HashMap<String, Vec<usize>>, E> {
    let mut by_type: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, bean) in beans.iter().enumerate() {
        let mut seen: HashSet<StrId> = HashSet::new();
        let mut pending: Vec<&str> = vec![&bean.bean_type];
        while let Some(current) = pending.pop() {
            step()?;
            by_type.entry(current.to_string()).or_default().push(index);
            for &parent in g.supertypes(current) {
                if seen.insert(parent) && g.str(parent) != bean.bean_type {
                    pending.push(g.str(parent));
                }
            }
        }
    }
    Ok(by_type)
}

/// The view as the service answers it: beans, then each injection point with the beans that
/// fill it. `class` keeps the points of one class; `limit` bounds the points and the beans.
pub fn payload<E>(
    g: &Graph,
    class: Option<&str>,
    limit: usize,
    step: &mut dyn FnMut() -> Result<(), E>,
) -> Result<J, E> {
    let wiring = extract(g, step)?;
    let by_type = candidates_by_type(g, &wiring.beans, step)?;
    let known = |name: &str| g.class_origin(name).is_some() || !g.supertypes(name).is_empty();
    let bean_json = |bean: &Bean| {
        let mut out = json!({
            "name": bean.name,
            "aliases": bean.aliases,
            "type": bean.bean_type,
            "annotation": bean.annotation,
            "preferred": bean.preferred,
        });
        match &bean.source {
            Source::Class => out["source"] = json!("class"),
            Source::Factory { class, method } => {
                out["source"] = json!("factory");
                out["factoryClass"] = json!(class);
                out["factoryMethod"] = json!(method);
            }
        }
        out
    };
    let selected: Vec<&InjectionPoint> = wiring
        .points
        .iter()
        .filter(|point| class.is_none_or(|c| point.class == c))
        .collect();
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    let mut injections = Vec::new();
    for point in &selected {
        step()?;
        let fitting = by_type
            .get(&point.required_type)
            .cloned()
            .unwrap_or_default();
        let (resolution, candidates) = resolve(point, &wiring.beans, fitting, &known);
        *counts.entry(resolution.as_str()).or_default() += 1;
        if injections.len() < limit {
            injections.push(json!({
                "class": point.class,
                "member": point.member,
                "kind": point.kind.as_str(),
                "index": point.index,
                "type": point.required_type,
                "qualifier": point.qualifier,
                "annotation": point.annotation,
                "resolution": resolution.as_str(),
                "candidates": candidates.iter().map(|&i| bean_json(&wiring.beans[i])).collect::<Vec<_>>(),
            }));
        }
    }
    let mut resolutions = serde_json::Map::new();
    let mut names: Vec<_> = counts.into_iter().collect();
    names.sort();
    for (name, count) in names {
        resolutions.insert(name.to_string(), json!(count));
    }
    Ok(json!({
        "frameworks": wiring.frameworks,
        "beanCount": wiring.beans.len(),
        "beans": wiring.beans.iter().take(limit).map(bean_json).collect::<Vec<_>>(),
        "injectionCount": selected.len(),
        "resolutions": resolutions,
        "injections": injections,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_alias_does_not_turn_a_setter_into_a_field_scan() {
        check_descriptor_budget(false);
    }

    #[test]
    fn a_factory_overload_does_not_leave_an_injected_alias_for_field_lookup() {
        check_descriptor_budget(true);
    }

    fn check_descriptor_budget(factory: bool) {
        const BEAN: &str = "org.springframework.context.annotation.Bean";
        const CLASS: &str = "regression.Client";
        const AUTOWIRED: &str = "org.springframework.beans.factory.annotation.Autowired";
        let setter = format!("{CLASS}#setService");
        let descriptor = format!("{setter}(Ljava/lang/Runnable;)V");
        let field = format!("{CLASS}#injected");
        let factory_key = format!("{setter}(Ljava/lang/String;)Ljava/lang/String;");
        let mut nodes: Vec<_> = [AUTOWIRED, BEAN, &setter, &descriptor, &field, &factory_key]
            .iter()
            .enumerate()
            .map(|(id, value)| json!({"id":id,"kind":"StringConstant","value":value}))
            .collect();
        for index in 0..=64 {
            let name = if index == 64 {
                "injected".to_string()
            } else {
                format!("value{index}")
            };
            nodes.push(
                json!({"id":nodes.len(),"kind":"Field","declaringClass":CLASS,
                "name":name,"fieldType":"java.lang.Runnable","isStatic":false}),
            );
        }
        let mut methods = vec![json!({"declaringClass":CLASS,"name":"setService",
            "parameterTypes":["java.lang.Runnable"],"returnType":"void"})];
        if factory {
            methods.push(json!({"declaringClass":CLASS,"name":"setService",
                "parameterTypes":["java.lang.String"],"returnType":"java.lang.String"}));
        }
        let fixture = json!({"version":1,"methods":methods,"nodes":nodes,"edges":[]});
        let dir = std::env::temp_dir().join(format!("wiring-{}", uuid::Uuid::new_v4()));
        graphite_storage::interchange::import_json(fixture.to_string().as_bytes(), &dir).unwrap();
        let mut g = Graph::load(&dir).unwrap();
        let annotate = |g: &mut Graph, key: &str, annotation: &str| {
            let id = g.strings().index_of(key).unwrap() as StrId;
            let annotation = g.strings().index_of(annotation).unwrap() as StrId;
            g.metadata
                .member_annotation_index
                .insert(id, g.metadata.member_annotations.len());
            g.metadata
                .member_annotations
                .push((id, vec![(annotation, Vec::new())]));
        };
        let run = |g: &Graph, budget: usize| {
            let mut visits = 0;
            let result = payload(g, None, 500, &mut || {
                visits += 1;
                if visits > budget {
                    Err("exhausted")
                } else {
                    Ok(())
                }
            });
            (result, visits)
        };
        annotate(&mut g, &setter, AUTOWIRED);
        if factory {
            let bean = g.strings().index_of(BEAN).unwrap() as StrId;
            g.metadata.member_annotations[0].1.push((bean, Vec::new()));
        }
        let (legacy, visits) = run(&g, 24);
        let legacy = legacy.unwrap();
        if factory {
            assert_eq!(legacy["injectionCount"], 2);
            assert_eq!(legacy["injections"][0]["kind"], "factory-parameter");
            assert_eq!(legacy["injections"][1]["kind"], "factory-parameter");
            annotate(&mut g, &factory_key, BEAN);
            annotate(&mut g, &descriptor, AUTOWIRED);
            assert_eq!(run(&g, 24), (Ok(legacy), visits + 2));
            std::fs::remove_dir_all(dir).unwrap();
            return;
        }
        assert_eq!(legacy["injectionCount"], 1);
        let method = &legacy["injections"][0];
        assert_eq!(method["member"], "setService");
        assert_eq!(method["kind"], "method");
        assert_eq!(method["type"], "java.lang.Runnable");
        annotate(&mut g, &descriptor, AUTOWIRED);
        let (indexed, charged) = run(&g, 24);
        assert_eq!(indexed.unwrap(), legacy);
        // Charge the extra metadata entry, but no unrelated fields.
        assert_eq!(charged, visits + 1);
        assert_eq!(run(&g, visits).0, Err("exhausted"));
        annotate(&mut g, &field, AUTOWIRED);
        assert_eq!(run(&g, 24), (Err("exhausted"), 25));
        let both = run(&g, usize::MAX).0.unwrap();
        assert_eq!(both["injectionCount"], 2);
        assert_eq!(both["injections"][0]["member"], "injected");
        assert_eq!(both["injections"][0]["kind"], "field");
        assert_eq!(both["injections"][0]["type"], "java.lang.Runnable");
        assert_eq!(&both["injections"][1], method);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn bean(name: &str, bean_type: &str, preferred: bool) -> Bean {
        Bean {
            name: name.to_string(),
            aliases: Vec::new(),
            bean_type: bean_type.to_string(),
            source: Source::Class,
            annotation: "org.springframework.stereotype.Service".to_string(),
            preferred,
        }
    }

    fn point(required: &str, qualifier: Option<&str>) -> InjectionPoint {
        InjectionPoint {
            class: "app.Client".to_string(),
            member: "dependency".to_string(),
            kind: PointKind::Field,
            index: None,
            required_type: required.to_string(),
            qualifier: qualifier.map(str::to_string),
            annotation: Some("jakarta.inject.Inject".to_string()),
        }
    }

    /// `app.Fast` and `app.Slow` implement `app.Store`; `app.Clock` is a class no bean has.
    fn hierarchy(bean: &str, required: &str) -> bool {
        bean == required || (required == "app.Store" && (bean == "app.Fast" || bean == "app.Slow"))
    }

    fn known(name: &str) -> bool {
        name.starts_with("app.")
    }

    fn resolved(point: &InjectionPoint, beans: &[Bean]) -> (Resolution, Vec<String>) {
        let by_type = (0..beans.len())
            .filter(|&i| hierarchy(&beans[i].bean_type, &point.required_type))
            .collect();
        let (resolution, picked) = resolve(point, beans, by_type, &known);
        (
            resolution,
            picked.into_iter().map(|i| beans[i].name.clone()).collect(),
        )
    }

    #[test]
    fn a_point_is_filled_by_type_through_the_hierarchy_then_by_name_then_by_preference() {
        let one = [bean("fast", "app.Fast", false)];
        let two = [
            bean("fast", "app.Fast", false),
            bean("slow", "app.Slow", false),
        ];
        let preferred = [
            bean("fast", "app.Fast", false),
            bean("slow", "app.Slow", true),
        ];
        let both_preferred = [
            bean("fast", "app.Fast", true),
            bean("slow", "app.Slow", true),
        ];
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();

        // The interface is filled by the one implementation; the implementation by itself.
        assert_eq!(
            resolved(&point("app.Store", None), &one),
            (Resolution::Unique, names(&["fast"]))
        );
        assert_eq!(
            resolved(&point("app.Fast", None), &two),
            (Resolution::Unique, names(&["fast"]))
        );
        // Two implementations and nothing to choose by: every candidate is reported.
        assert_eq!(
            resolved(&point("app.Store", None), &two),
            (Resolution::Ambiguous, names(&["fast", "slow"]))
        );
        assert_eq!(
            resolved(&point("app.Store", Some("slow")), &two),
            (Resolution::Qualified, names(&["slow"]))
        );
        assert_eq!(
            resolved(&point("app.Store", None), &preferred),
            (Resolution::Preferred, names(&["slow"]))
        );
        // Two preferred beans choose nothing.
        assert_eq!(
            resolved(&point("app.Store", None), &both_preferred),
            (Resolution::Ambiguous, names(&["fast", "slow"]))
        );
        // A qualifier beats a preference, and is not a fallback: a name no bean has fills nothing.
        assert_eq!(
            resolved(&point("app.Store", Some("fast")), &preferred),
            (Resolution::Qualified, names(&["fast"]))
        );
        assert_eq!(
            resolved(&point("app.Store", Some("other")), &two),
            (Resolution::Unresolved, names(&[]))
        );
        // A name alone fills nothing either: the bean must fit the type.
        assert_eq!(
            resolved(&point("app.Clock", Some("fast")), &two),
            (Resolution::Unresolved, names(&[]))
        );
    }

    #[test]
    fn a_qualifier_may_ask_for_any_name_of_a_bean() {
        // `@Bean(name = {"fast", "quick"})` is one bean with two names, not two beans.
        let mut fast = bean("fast", "app.Fast", false);
        fast.aliases = vec!["quick".to_string()];
        let beans = [fast, bean("slow", "app.Slow", false)];
        for name in ["fast", "quick"] {
            assert_eq!(
                resolved(&point("app.Store", Some(name)), &beans),
                (Resolution::Qualified, vec!["fast".to_string()]),
                "{name}"
            );
        }
        assert_eq!(
            resolved(&point("app.Store", Some("rapid")), &beans).0,
            Resolution::Unresolved
        );
        assert_eq!(
            bean_names(vec!["a".to_string(), "b".to_string()], || "c".to_string()),
            ("a".to_string(), vec!["b".to_string()])
        );
        assert_eq!(
            bean_names(Vec::new(), || "c".to_string()),
            ("c".to_string(), Vec::new())
        );
    }

    #[test]
    fn a_point_no_bean_fills_says_whether_the_build_holds_the_type() {
        let beans = [bean("fast", "app.Fast", false)];
        assert_eq!(
            resolved(&point("app.Clock", None), &beans).0,
            Resolution::Unresolved
        );
        assert_eq!(
            resolved(&point("javax.sql.DataSource", None), &beans).0,
            Resolution::External
        );
        assert_eq!(
            resolved(&point("app.Clock", None), &[]).0,
            Resolution::Unresolved
        );
    }

    #[test]
    fn a_bean_class_without_a_name_is_named_as_a_container_names_it() {
        assert_eq!(default_bean_name("app.orders.OrderService"), "orderService");
        assert_eq!(default_bean_name("app.URLParser"), "URLParser");
        assert_eq!(default_bean_name("app.Outer$Inner"), "outer.Inner");
        assert_eq!(default_bean_name("Plain"), "plain");
        assert_eq!(default_bean_name("app.X"), "x");
        assert_eq!(default_bean_name(""), "");
    }

    #[test]
    fn every_annotation_has_one_role_and_one_container() {
        let mut seen = HashSet::new();
        for framework in FRAMEWORKS {
            for annotation in framework
                .components
                .iter()
                .chain(framework.factories)
                .chain(framework.injections)
                .chain(framework.preferences)
            {
                assert!(seen.insert(*annotation), "{annotation} is listed twice");
                assert_eq!(
                    role_of(annotation).map(|(_, name)| name),
                    Some(framework.name)
                );
            }
        }
        assert_eq!(
            role_of("jakarta.inject.Inject"),
            Some((Role::Injection, "jsr-330"))
        );
        assert_eq!(role_of("dagger.Binds"), Some((Role::Factory, "dagger")));
        assert_eq!(role_of("app.Unrelated"), None);
        assert_eq!(
            name_attribute("org.springframework.context.annotation.Bean").collect::<Vec<_>>(),
            ["name", "value"]
        );
    }
}
