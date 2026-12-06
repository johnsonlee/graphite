//! Partitioned evaluation: run an aggregating query once per class of nodes that its
//! expressions cannot tell apart, weighted by the size of the class.
//!
//! The general pipeline costs a row per matched node: the node bound into an
//! `IndexMap`, every projected expression interpreted on it, a group key encoded and
//! looked up. Most of what an agent asks a graph it has just met -- which labels
//! exist and how many nodes carry each, which keys a type exposes, how call sites
//! split by callee class, how the nodes split across graphs -- reads nothing of a
//! node that a million other nodes do not share. Paying a microsecond per node for
//! such a query is a timeout over a fleet, and recognising each phrasing of it by
//! shape is a race that cannot be won: every alias, function or `WITH` an agent
//! adds is a new shape.
//!
//! Instead the executor classifies each expression by what it reads:
//!
//! | level     | determined by                          | examples                          |
//! |-----------|----------------------------------------|-----------------------------------|
//! | `Const`   | nothing                                | `1`, `'x'`, `$p`, `count(*)`      |
//! | `Source`  | the graph                              | `n.graphId`                       |
//! | `Tag`     | the node's type                        | `labels(n)`, `keys(n)`, `type(r)` |
//! | `Column`  | a few string ids read raw off the record | `n.callee_class`, `n.name`      |
//! | `Keys`    | the node's set of property keys        | `keys(n)` of an annotation        |
//! | `Content` | the decoded record                     | `n.line`, `id(n)`, `n`            |
//!
//! and a pure function or operator is at the level of its arguments. For each type
//! of node in each graph, the coarsest partition that determines every expression
//! of the segment -- the WHERE, the unwound lists, the intermediate projections and
//! the aggregation's own items -- is enumerated: one weighted row per type, one per
//! distinct tuple of string ids, one per distinct key set, or, when the record
//! itself is read, one per node.
//! Each row binds a *representative* node of its partition, so the existing
//! evaluator computes every expression exactly as it would on any member, and
//! carries a hidden weight that the aggregation applies: `count` sums weights,
//! `sum` and `avg` weigh their inputs, `min`, `max` and the `DISTINCT` aggregates
//! ignore them. Rows come out in the order the pipeline would first meet each
//! partition, so first-seen group order, provenance, `ORDER BY` and `LIMIT` are
//! untouched, and the clauses after the match run unchanged over a few rows
//! instead of a few million.
//!
//! Nothing here interprets Cypher: a query is partitioned only when every
//! expression is classified and every aggregate can be weighted; anything else
//! takes the general pipeline, which remains the single source of truth.

use super::fastpath::{raw_string_field, read_string_field, StringField};
use super::matching::{rel_type_matches, resolve_node_class, MergedWalk, NodeClass};
use super::node_integrity::TraversalPoll;
use super::pipeline::{add_provenance, add_provenance_id, Row};
use super::scan::ScanPlan;
use super::Executor;
use crate::ast::{BinOp, Clause, Direction, Expr, Literal, Pattern, ReturnItem};
use crate::context::GraphContext;
use crate::eval::{is_aggregation_name, Evaluator};
use crate::value::{EdgeRef, MethodRef, NodeRef, SourceIdx, Value};
use crate::CypherResult;
use graphite_storage::node::{
    StrId, TAG_ANNOTATION_NODE, TAG_COUNT, TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE,
};
use graphite_storage::{Edge, Graph};
use indexmap::IndexMap;
use rayon::prelude::*;
use std::collections::HashMap;

/// Hidden row key carrying how many matches a row stands for. Absent means one.
pub const INTERNAL_WEIGHT_KEY: &str = "\u{0}graphite.weight";

/// How many matches a row stands for.
#[inline]
pub fn row_weight(row: &Row) -> i64 {
    match row.get(INTERNAL_WEIGHT_KEY) {
        Some(Value::Int(w)) => *w,
        _ => 1,
    }
}

// ---------------------------------------------------------------------------
// Dependence analysis
// ---------------------------------------------------------------------------

/// What an expression reads of a matched node, coarsest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Level {
    Const,
    Source,
    Tag,
    Column,
    /// The node's set of property keys: fixed per type for every type but the
    /// annotations, whose values add keys of their own.
    Keys,
    Content,
}

/// An expression's dependence: its level, at `Column` which of the type's raw
/// string columns it reads (a bit per column), and whether it reads the graph
/// itself (`graphId`), which a finer level does not imply.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Dep {
    level: Level,
    columns: u8,
    graph: bool,
}

impl Dep {
    const CONST: Dep = Dep {
        level: Level::Const,
        columns: 0,
        graph: false,
    };
    const SOURCE: Dep = Dep {
        level: Level::Source,
        columns: 0,
        graph: true,
    };
    const TAG: Dep = Dep {
        level: Level::Tag,
        columns: 0,
        graph: false,
    };
    const KEYS: Dep = Dep {
        level: Level::Keys,
        columns: 0,
        graph: false,
    };
    const CONTENT: Dep = Dep {
        level: Level::Content,
        columns: 0,
        graph: false,
    };

    fn column(i: usize) -> Dep {
        Dep {
            level: Level::Column,
            columns: 1 << i,
            graph: false,
        }
    }

    fn join(self, o: Dep) -> Dep {
        Dep {
            level: self.level.max(o.level),
            columns: self.columns | o.columns,
            graph: self.graph || o.graph,
        }
    }
}

// Analysis-only sentinel: Method is a metadata row, never a persisted node tag.
const METHOD_TAG: u8 = TAG_COUNT as u8;

/// The raw string columns a type exposes, by property name, in a fixed order so a
/// column bit means the same thing everywhere.
const COLUMN_PROPS: [&str; 12] = [
    "caller_class",
    "caller_name",
    "callee_class",
    "callee_name",
    "value",
    "name",
    "type",
    "class",
    "member",
    "path",
    "source",
    "format",
];

fn tag_columns(tag: u8) -> Vec<(&'static str, StringField)> {
    COLUMN_PROPS
        .iter()
        .filter_map(|p| raw_string_field(tag, p).map(|f| (*p, f)))
        .collect()
}

/// The type a node variable is analysed against.
struct TagCtx<'a> {
    /// `None` for the end of a hop, where the type is fixed per partition but the
    /// record is never read.
    tag: Option<u8>,
    /// The keys a node of the type exposes (`keys(n)`), read off one node.
    keys: &'a [String],
    /// Declaration properties may be present on only some nodes of this tag.
    declared_keys: bool,
    columns: &'a [(&'static str, StringField)],
}

struct Scope<'a> {
    cross: bool,
    nodes: Vec<(&'a str, &'a TagCtx<'a>)>,
    rel: Option<&'a str>,
    /// Variables whose dependence is already known: unwound lists, `WITH` aliases,
    /// comprehension variables.
    bound: Vec<(String, Dep)>,
}

impl<'a> Scope<'a> {
    fn node(&self, v: &str) -> Option<&'a TagCtx<'a>> {
        self.nodes
            .iter()
            .find(|(n, c)| *n == v && (c.tag != Some(METHOD_TAG) || self.bound(v).is_none()))
            .map(|(_, c)| *c)
    }
    fn bound(&self, v: &str) -> Option<Dep> {
        self.bound
            .iter()
            .rev()
            .find(|(n, _)| n == v)
            .map(|(_, d)| *d)
    }
}

/// Functions whose result depends on nothing but their arguments.
const PURE: [&str; 52] = [
    "coalesce",
    "exists",
    "tofloat",
    "toboolean",
    "tostring",
    "tointeger",
    "toint",
    "size",
    "length",
    "tolower",
    "tolowercase",
    "toupper",
    "touppercase",
    "trim",
    "ltrim",
    "rtrim",
    "replace",
    "substring",
    "split",
    "left",
    "right",
    "reverse",
    "head",
    "tail",
    "last",
    "range",
    "abs",
    "ceil",
    "floor",
    "round",
    "sqrt",
    "exp",
    "log",
    "log10",
    "sin",
    "cos",
    "tan",
    "cot",
    "asin",
    "acos",
    "atan",
    "degrees",
    "radians",
    "sign",
    "pi",
    "e",
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "collect",
];

fn dep(e: &Expr, scope: &Scope) -> Dep {
    let all = |es: &[Expr]| es.iter().fold(Dep::CONST, |d, e| d.join(dep(e, scope)));
    match e {
        Expr::LabelPredicate { .. }
        | Expr::PatternPredicate(_)
        | Expr::PatternComprehension { .. }
        | Expr::ExistsSubquery(_) => Dep::CONTENT,
        Expr::Literal(_) | Expr::Parameter(_) | Expr::CountStar => Dep::CONST,
        Expr::Variable(v) => scope.bound(v).unwrap_or(Dep::CONTENT),
        Expr::Property { expr, key } => match expr.as_ref() {
            Expr::Variable(v) if scope.node(v).is_some() => {
                property_dep(scope.node(v).unwrap(), key, scope.cross)
            }
            Expr::Variable(v) if scope.rel == Some(v.as_str()) => {
                rel_property_dep(key, scope.cross)
            }
            other => dep(other, scope),
        },
        Expr::Subscript { expr, index } => match (expr.as_ref(), index.as_ref()) {
            (Expr::Variable(v), Expr::Literal(Literal::Str(key))) if scope.node(v).is_some() => {
                property_dep(scope.node(v).unwrap(), key, scope.cross)
            }
            _ => dep(expr, scope).join(dep(index, scope)),
        },
        Expr::FunctionCall {
            name,
            args,
            distinct,
        } => {
            let lower = name.to_ascii_lowercase();
            let node_arg = match args.as_slice() {
                [Expr::Variable(v)] => scope.node(v),
                _ => None,
            };
            let rel_arg =
                matches!(args.as_slice(), [Expr::Variable(v)] if scope.rel == Some(v.as_str()));
            match lower.as_str() {
                // A bound node or relationship is never null: `count(n)` counts rows.
                // Counting them distinctly reads their identity.
                "count" if (node_arg.is_some() || rel_arg) && !*distinct => Dep::CONST,
                "labels" if node_arg.is_some() => Dep::TAG,
                "keys" => match node_arg {
                    // An annotation's values add keys of their own: its key set is
                    // read off each node, and partitions the type by itself.
                    Some(ctx) => match ctx.tag {
                        Some(METHOD_TAG) => Dep::CONTENT,
                        Some(t) if t != TAG_ANNOTATION_NODE && !ctx.declared_keys => Dep::TAG,
                        Some(_) => Dep::KEYS,
                        None => Dep::CONTENT,
                    },
                    None => Dep::CONTENT,
                },
                "type" if rel_arg => Dep::TAG,
                "graphid" if node_arg.is_some() || rel_arg => {
                    if scope.cross {
                        Dep::SOURCE
                    } else {
                        Dep::TAG
                    }
                }
                _ if node_arg.is_some() || rel_arg => Dep::CONTENT,
                _ if PURE.contains(&lower.as_str()) => all(args),
                _ => Dep::CONTENT,
            }
        }
        Expr::IsNull(e) | Expr::IsNotNull(e) => null_dep(e, scope),
        Expr::Distinct(e) | Expr::Not(e) => dep(e, scope),
        Expr::Unary { expr, .. } => dep(expr, scope),
        Expr::Binary { left, right, .. }
        | Expr::Comparison { left, right, .. }
        | Expr::StringOp { left, right, .. }
        | Expr::In { left, right } => dep(left, scope).join(dep(right, scope)),
        Expr::And(a, b) | Expr::Or(a, b) | Expr::Xor(a, b) => dep(a, scope).join(dep(b, scope)),
        Expr::Case {
            test,
            whens,
            else_expr,
        } => {
            let mut d = test.as_deref().map(|t| dep(t, scope)).unwrap_or(Dep::CONST);
            for (w, t) in whens {
                d = d.join(dep(w, scope)).join(dep(t, scope));
            }
            if let Some(e) = else_expr {
                d = d.join(dep(e, scope));
            }
            d
        }
        Expr::ListLiteral(items) => all(items),
        Expr::MapLiteral(entries) => entries
            .iter()
            .fold(Dep::CONST, |d, (_, e)| d.join(dep(e, scope))),
        Expr::ListComprehension {
            variable,
            list,
            filter,
            map,
        } => {
            let d = dep(list, scope);
            let inner = Scope {
                cross: scope.cross,
                nodes: scope.nodes.clone(),
                rel: scope.rel,
                bound: {
                    let mut b = scope.bound.clone();
                    b.push((variable.clone(), d));
                    b
                },
            };
            let f = filter
                .as_deref()
                .map(|f| dep(f, &inner))
                .unwrap_or(Dep::CONST);
            let m = map.as_deref().map(|m| dep(m, &inner)).unwrap_or(Dep::CONST);
            d.join(f).join(m)
        }
        Expr::PredicateFunction {
            variable,
            list,
            predicate,
            ..
        } => {
            let d = dep(list, scope);
            let inner = Scope {
                cross: scope.cross,
                nodes: scope.nodes.clone(),
                rel: scope.rel,
                bound: {
                    let mut b = scope.bound.clone();
                    b.push((variable.clone(), d));
                    b
                },
            };
            let p = predicate
                .as_deref()
                .map(|p| dep(p, &inner))
                .unwrap_or(Dep::CONST);
            d.join(p)
        }
        Expr::Slice { expr, from, to } => {
            let mut d = dep(expr, scope);
            if let Some(f) = from {
                d = d.join(dep(f, scope));
            }
            if let Some(t) = to {
                d = d.join(dep(t, scope));
            }
            d
        }
    }
}

fn null_dep(expr: &Expr, scope: &Scope) -> Dep {
    if let Expr::Property { expr, key } = expr {
        if let Expr::Variable(variable) = expr.as_ref() {
            // UNWIND/comprehensions and WITH aliases can shadow a node variable.
            // Only its original, still-bound declaration node has these keys.
            if scope.bound(variable).is_none()
                && scope.node(variable).is_some_and(|ctx| {
                    if ctx.tag == Some(METHOD_TAG) {
                        super::props::GENERIC_METHOD_KEYS.contains(&key.as_str())
                    } else {
                        ctx.declared_keys
                            && matches!(key.as_str(), "generic_type" | "type_info")
                            && matches!(
                                ctx.tag,
                                Some(TAG_FIELD_NODE | TAG_PARAMETER_NODE | TAG_RETURN_NODE)
                            )
                    }
                })
            {
                return Dep::KEYS;
            }
        }
    }
    dep(expr, scope)
}

/// `n.<key>` for a node of the context's type.
fn property_dep(ctx: &TagCtx, key: &str, cross: bool) -> Dep {
    if key == "graphId" {
        return if cross { Dep::SOURCE } else { Dep::TAG };
    }
    let Some(tag) = ctx.tag else {
        // A hop's end: only what the graph decides is known without the record.
        return Dep::CONTENT;
    };
    if tag == METHOD_TAG {
        // Method values, including generic text and maps, still require the
        // ordinary pipeline. Only null_dep can classify declaration presence.
        return Dep::CONTENT;
    }
    if cross && (key == "elementId" || key == "qualifiedId") {
        return Dep::CONTENT;
    }
    if let Some(i) = ctx.columns.iter().position(|(p, _)| *p == key) {
        return Dep::column(i);
    }
    if tag == TAG_ANNOTATION_NODE {
        // Values and the keys they add.
        return Dep::CONTENT;
    }
    if ctx.declared_keys && matches!(key, "generic_type" | "type_info") {
        return Dep::CONTENT;
    }
    if ctx.keys.iter().any(|k| k == key) {
        return Dep::CONTENT;
    }
    // A property the type never carries: null, or the type name for `type`.
    Dep::TAG
}

/// `r.<key>`: everything a relationship exposes follows from its label byte.
fn rel_property_dep(key: &str, cross: bool) -> Dep {
    match key {
        "graphId" => {
            if cross {
                Dep::SOURCE
            } else {
                Dep::TAG
            }
        }
        "type" | "kind" | "virtual" | "dynamic" => Dep::TAG,
        _ => Dep::TAG,
    }
}

// ---------------------------------------------------------------------------
// Plan
// ---------------------------------------------------------------------------

/// A clause between the match and the aggregation whose expressions the partition
/// must determine.
enum Step {
    Unwind {
        expr: Expr,
        variable: String,
    },
    With {
        items: Vec<ReturnItem>,
        where_clause: Option<Expr>,
    },
}

enum Shape {
    Method {
        variable: String,
    },
    Node {
        variable: String,
        tags: Vec<u8>,
    },
    Hop {
        a: Option<String>,
        r: Option<String>,
        b: Option<String>,
        tags_a: Vec<u8>,
        tags_b: Vec<u8>,
        types: Vec<String>,
        direction: Direction,
    },
}

/// How one type of one graph is enumerated.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Strategy {
    /// One row for the type, weighted by its population.
    Whole,
    /// One row per distinct tuple of the masked columns.
    Columns(u8),
    /// One row per distinct (key set, masked columns), the record decoded for its
    /// keys: the annotations.
    Keys(u8),
    /// Fixed keys plus optional declared-type keys, determined by member binding.
    DeclaredKeys(u8),
    /// One row per node.
    Each,
}

pub struct PartitionPlan {
    shape: Shape,
    where_clause: Option<Expr>,
    /// Per source, per tag: how the type is enumerated (node shape only).
    strategies: Vec<[Strategy; TAG_COUNT]>,
    /// The string pushdown of the WHERE clause, when it has one: survivors come from
    /// it instead of a raw sweep.
    scan: Option<ScanPlan>,
    /// Across graphs, when nothing reads the graph: partitions that are the same
    /// type (or the same hop slot) in every graph are one row, weighing them all
    /// and carrying every graph, placed where the first was met.
    merge: bool,
}

impl PartitionPlan {
    /// Build a plan for the segment starting at `clauses[0]` (a MATCH), or `None`
    /// when the segment is not an aggregation the partition can answer exactly.
    /// Returns the plan and how many clauses it consumed (the MATCH and its WHERE).
    pub fn build(ex: &Executor, clauses: &[Clause]) -> Option<(PartitionPlan, usize)> {
        if !ex.partition || super::optimizations_disabled() || ex.sources.is_empty() {
            return None;
        }
        let (patterns, match_where) = match clauses.first() {
            Some(Clause::Match {
                patterns,
                optional: false,
                where_clause,
            }) => (patterns, where_clause.clone()),
            _ => return None,
        };
        if patterns.len() != 1 {
            return None;
        }
        let p: &Pattern = &patterns[0];
        if p.path_variable.is_some() || p.rels.iter().any(|r| !r.properties.is_empty()) {
            return None;
        }
        // Partitions below classify a node by the resolved tag domain. Extra
        // labels must accept that entire domain, or the ordinary matcher must
        // enforce their intersection before aggregation.
        for node in &p.nodes {
            match resolve_node_class(&node.labels) {
                NodeClass::Method => {
                    if node
                        .labels
                        .iter()
                        .any(|label| !super::props::is_method_label(label))
                    {
                        return None;
                    }
                }
                NodeClass::Tags(tags) => {
                    for label in node.labels.iter().skip(1) {
                        let allowed = super::props::label_tags(label)?;
                        if tags.iter().any(|tag| !allowed.contains(tag)) {
                            return None;
                        }
                    }
                }
                NodeClass::None => return None,
            }
        }
        let mut consumed = 1;
        let mut where_clause = match_where;
        if let Some(Clause::Where(e)) = clauses.get(1) {
            if where_clause.is_some() {
                return None;
            }
            where_clause = Some(e.clone());
            consumed = 2;
        }
        // A property map `{k: v}` is `n.k = v` for every entry, as the matcher checks it.
        for np in &p.nodes {
            let Some(var) = &np.variable else {
                if !np.properties.is_empty() {
                    return None;
                }
                continue;
            };
            for (key, value) in &np.properties {
                if !matches!(value, Expr::Literal(_)) {
                    return None;
                }
                let eq = Expr::Comparison {
                    op: crate::ast::CmpOp::Eq,
                    left: Box::new(Expr::Property {
                        expr: Box::new(Expr::Variable(var.clone())),
                        key: key.clone(),
                    }),
                    right: Box::new(value.clone()),
                };
                where_clause = Some(match where_clause {
                    Some(w) => Expr::And(Box::new(eq), Box::new(w)),
                    None => eq,
                });
            }
        }
        let tags = |labels: &[String]| match resolve_node_class(labels) {
            NodeClass::Tags(t) => Some(t),
            _ => None,
        };
        let shape = match (p.nodes.len(), p.rels.len()) {
            (1, 0) => match resolve_node_class(&p.nodes[0].labels) {
                NodeClass::Method => Shape::Method {
                    variable: p.nodes[0].variable.clone()?,
                },
                NodeClass::Tags(tags) => Shape::Node {
                    variable: p.nodes[0].variable.clone()?,
                    tags,
                },
                NodeClass::None => return None,
            },
            (2, 1) => {
                let rel = &p.rels[0];
                if rel.variable_length || rel.direction == Direction::Both {
                    return None;
                }
                if p.nodes[0].variable.is_some() && p.nodes[0].variable == p.nodes[1].variable {
                    return None;
                }
                if rel.variable.is_some()
                    && (rel.variable == p.nodes[0].variable || rel.variable == p.nodes[1].variable)
                {
                    return None;
                }
                Shape::Hop {
                    a: p.nodes[0].variable.clone(),
                    r: rel.variable.clone(),
                    b: p.nodes[1].variable.clone(),
                    tags_a: tags(&p.nodes[0].labels)?,
                    tags_b: tags(&p.nodes[1].labels)?,
                    types: rel.types.clone(),
                    direction: rel.direction,
                }
            }
            _ => return None,
        };

        // The clauses up to and including the aggregation.
        let mut steps = Vec::new();
        let mut final_items: Option<&[ReturnItem]> = None;
        let mut j = consumed;
        while j < clauses.len() {
            match &clauses[j] {
                Clause::Unwind { expr, variable } => steps.push(Step::Unwind {
                    expr: expr.clone(),
                    variable: variable.clone(),
                }),
                Clause::With {
                    distinct,
                    items: Some(items),
                    where_clause: with_where,
                } => {
                    let aggregated = items
                        .iter()
                        .any(|it| crate::eval::contains_aggregation(&it.expr));
                    if aggregated || *distinct {
                        // The WHERE of the final WITH filters the aggregated rows,
                        // which the pipeline does after this segment.
                        final_items = Some(items);
                        break;
                    }
                    steps.push(Step::With {
                        items: items.clone(),
                        where_clause: with_where.clone(),
                    });
                    // A page or a sort over weighted rows would count each as one.
                    if matches!(
                        clauses.get(j + 1),
                        Some(Clause::OrderBy(_)) | Some(Clause::Skip(_)) | Some(Clause::Limit(_))
                    ) {
                        return None;
                    }
                }
                Clause::Return {
                    distinct,
                    items: Some(items),
                } => {
                    let aggregated = items
                        .iter()
                        .any(|it| crate::eval::contains_aggregation(&it.expr));
                    if !aggregated && !*distinct {
                        return None;
                    }
                    final_items = Some(items);
                    break;
                }
                _ => return None,
            }
            j += 1;
        }
        let final_items = final_items?;
        if !final_items.iter().all(|it| weighable(&it.expr)) {
            return None;
        }
        let final_aggregated = final_items
            .iter()
            .any(|it| crate::eval::contains_aggregation(&it.expr));

        // A partition materializes its aggregate. A DISTINCT prefix can stop
        // sooner; leave it to the streaming projector so the unused suffix is
        // not made a dependency by choosing this physical plan.
        let labels_only = matches!(&shape, Shape::Node { variable, .. }
            if where_clause.is_none() && steps.is_empty() && final_items.iter().all(|item|
                matches!(&item.expr, Expr::FunctionCall { name, args, .. }
                    if name.eq_ignore_ascii_case("labels") && matches!(args.as_slice(), [Expr::Variable(v)] if v == variable))));
        let bounded_distinct = !final_aggregated
            && clauses[j + 1..]
                .iter()
                .any(|c| matches!(c, Clause::Limit(_)));
        if bounded_distinct && !labels_only {
            return None;
        }

        let plan_deps = |scope: &mut Scope| -> Dep {
            let mut total = where_clause
                .as_ref()
                .map(|w| dep(w, scope))
                .unwrap_or(Dep::CONST);
            for step in &steps {
                match step {
                    Step::Unwind { expr, variable } => {
                        let d = dep(expr, scope);
                        total = total.join(d);
                        scope.bound.push((variable.clone(), d));
                    }
                    Step::With {
                        items,
                        where_clause,
                    } => {
                        // After a WITH only its columns are in scope: a node or
                        // relationship carried through by name stays what it was,
                        // anything else is a value with the dependence of its
                        // expression.
                        let mut aliases = Vec::with_capacity(items.len());
                        let mut kept_nodes = Vec::new();
                        let mut kept_rel = None;
                        for it in items {
                            let d = dep(&it.expr, scope);
                            total = total.join(d);
                            let name = it
                                .alias
                                .clone()
                                .unwrap_or_else(|| crate::render::to_cypher_string(&it.expr));
                            match &it.expr {
                                Expr::Variable(v) if name == *v && scope.node(v).is_some() => {
                                    kept_nodes.push((
                                        scope.nodes.iter().find(|(n, _)| n == v).unwrap().0,
                                        scope.node(v).unwrap(),
                                    ));
                                }
                                Expr::Variable(v)
                                    if name == *v && scope.rel == Some(v.as_str()) =>
                                {
                                    kept_rel = scope.rel;
                                }
                                _ => aliases.push((name, d)),
                            }
                        }
                        scope.bound = aliases;
                        scope.nodes = kept_nodes;
                        scope.rel = kept_rel;
                        // The WITH's own WHERE runs on the projected row: a
                        // predicate the partition does not determine (a volatile
                        // `rand()`, a decoded property of a carried node) would
                        // keep or drop a whole weighted partition on the strength
                        // of its representative.
                        if let Some(w) = where_clause {
                            total = total.join(dep(w, scope));
                        }
                    }
                }
            }
            for it in final_items {
                total = total.join(dep(&it.expr, scope));
            }
            total
        };

        match &shape {
            Shape::Method { variable } => {
                let method = TagCtx {
                    tag: Some(METHOD_TAG),
                    keys: &[],
                    declared_keys: true,
                    columns: &[],
                };
                let mut scope = Scope {
                    cross: ex.cross,
                    nodes: vec![(variable.as_str(), &method)],
                    rel: None,
                    bound: Vec::new(),
                };
                let d = plan_deps(&mut scope);
                // Keep this extension scoped to declaration presence. Existing
                // count-only fast paths and all method-content paths stay intact.
                if d.level != Level::Keys {
                    return None;
                }
                Some((
                    PartitionPlan {
                        shape,
                        where_clause,
                        strategies: Vec::new(),
                        scan: None,
                        merge: ex.cross && !d.graph,
                    },
                    consumed,
                ))
            }
            Shape::Hop {
                a,
                r,
                b,
                tags_a,
                tags_b,
                ..
            } => {
                let end = TagCtx {
                    tag: None,
                    keys: &[],
                    declared_keys: false,
                    columns: &[],
                };
                let mut nodes = Vec::new();
                if let Some(a) = a {
                    nodes.push((a.as_str(), &end));
                }
                if let Some(b) = b {
                    nodes.push((b.as_str(), &end));
                }
                let mut scope = Scope {
                    cross: ex.cross,
                    nodes,
                    rel: r.as_deref(),
                    bound: Vec::new(),
                };
                let d = plan_deps(&mut scope);
                if d.level > Level::Tag {
                    return None;
                }
                // The target bitmap and rank tables classify lookup IDs by historical
                // posting tags. A replacement or duplicate must use the ordinary walk.
                for src in &ex.sources {
                    for tags in [tags_a, tags_b] {
                        if !src.graph.type_index_layout_is_current_unique(Some(tags)) {
                            match src.inventory(ex, Some(tags)) {
                                Ok(layout) if layout.current_unique => {}
                                Ok(_) => return None,
                                Err(error) => {
                                    ex.note_access_failure(error);
                                    return None;
                                }
                            }
                        }
                    }
                }
                Some((
                    PartitionPlan {
                        shape,
                        where_clause,
                        strategies: Vec::new(),
                        scan: None,
                        merge: ex.cross && !d.graph,
                    },
                    consumed,
                ))
            }
            Shape::Node { variable, tags } => {
                if super::id_candidate::IdCandidatePlan::build(
                    patterns,
                    where_clause.as_ref(),
                    &Row::new(),
                )
                .is_some()
                {
                    return None;
                }
                // A weighted partition claims the full input population. The shape
                // is known before its representative or any property column is read.
                for source in &ex.sources {
                    match source.inventory(
                        ex,
                        (!p.nodes[0].labels.is_empty()).then_some(tags.as_slice()),
                    ) {
                        Ok(layout) if layout.current_unique => {}
                        Ok(_) => return None,
                        Err(crate::CypherError::Integrity { .. }) if bounded_distinct => {
                            return None;
                        }
                        Err(error) => {
                            ex.note_access_failure(error);
                            return None;
                        }
                    }
                }
                let scan = ScanPlan::build(patterns, where_clause.as_ref());
                let columns: Vec<Vec<(&'static str, StringField)>> =
                    (0..TAG_COUNT as u8).map(tag_columns).collect();
                // Reuse analysis per tag and declaration availability. Optional
                // declarations make keys vary within a tag, like annotation keys;
                // legacy graphs retain their whole-tag partition. `None` declines.
                let mut by_tag: [[Option<Option<Strategy>>; TAG_COUNT]; 2] = [[None; TAG_COUNT]; 2];
                let mut strategies = Vec::with_capacity(ex.sources.len());
                let mut any_partitioned = false;
                let mut reads_graph = false;
                for (si, s) in ex.sources.iter().enumerate() {
                    let mut per_tag = [Strategy::Each; TAG_COUNT];
                    for &tag in tags {
                        let Some(&first) = s.graph.ids_by_tag(tag).first() else {
                            continue;
                        };
                        let declared_keys = ex.declared_tag_available(&s.graph, tag);
                        let strategy = match by_tag[declared_keys as usize][tag as usize] {
                            Some(decided) => decided,
                            None => {
                                let keys = if labels_only {
                                    Vec::new()
                                } else {
                                    ex.node_keys(NodeRef {
                                        source: si as SourceIdx,
                                        id: first,
                                    })
                                };
                                let ctx = TagCtx {
                                    tag: Some(tag),
                                    keys: &keys,
                                    declared_keys,
                                    columns: &columns[tag as usize],
                                };
                                let mut scope = Scope {
                                    cross: ex.cross,
                                    nodes: vec![(variable.as_str(), &ctx)],
                                    rel: None,
                                    bound: Vec::new(),
                                };
                                let d = plan_deps(&mut scope);
                                reads_graph |= d.graph;
                                let decided = match d.level {
                                    // A type whose records the segment reads is a row
                                    // per node, as the pipeline would make anyway; the
                                    // segment is partitioned when at least one other
                                    // type is not.
                                    Level::Content => Some(Strategy::Each),
                                    Level::Column | Level::Keys => {
                                        // A DISTINCT projection without an aggregate
                                        // has no weight to apply: at column level its
                                        // partitions are its own output, enumerated in
                                        // full, where the row pipeline streams the same
                                        // tuples and stops at a LIMIT.
                                        if !final_aggregated && d.columns != 0 {
                                            None
                                        } else if d.level == Level::Keys {
                                            Some(if declared_keys {
                                                Strategy::DeclaredKeys(d.columns)
                                            } else {
                                                Strategy::Keys(d.columns)
                                            })
                                        } else {
                                            Some(Strategy::Columns(d.columns))
                                        }
                                    }
                                    _ => Some(Strategy::Whole),
                                };
                                by_tag[declared_keys as usize][tag as usize] = Some(decided);
                                decided
                            }
                        };
                        let strategy = strategy?;
                        if strategy != Strategy::Each {
                            any_partitioned = true;
                        }
                        per_tag[tag as usize] = strategy;
                    }
                    strategies.push(per_tag);
                }
                if !any_partitioned {
                    return None;
                }
                Some((
                    PartitionPlan {
                        shape,
                        where_clause,
                        strategies,
                        scan,
                        merge: ex.cross && !reads_graph,
                    },
                    consumed,
                ))
            }
        }
    }

    /// The first grouping can consume checked class pairs directly. Use native
    /// dictionary text as the group key, so duplicate text under different
    /// physical string IDs still groups exactly as expression evaluation does.
    pub(super) fn try_call_site_class_with(
        &self,
        ex: &Executor,
        clauses: &[Clause],
    ) -> CypherResult<Option<(Vec<String>, Vec<Row>)>> {
        let Shape::Node { variable, tags } = &self.shape else {
            return Ok(None);
        };
        let tag = graphite_storage::node::TAG_CALL_SITE_NODE;
        if tags.as_slice() != [tag]
            || self.where_clause.is_some()
            || self.scan.is_some()
            || !ex.cross
            || !ex.can_poll_fixed_reads()
        {
            return Ok(None);
        }
        let Some(Clause::With {
            distinct: false,
            items: Some(items),
            where_clause: None,
        }) = clauses.first()
        else {
            return Ok(None);
        };
        if matches!(
            clauses.get(1),
            Some(Clause::OrderBy(_) | Clause::Skip(_) | Clause::Limit(_))
        ) {
            return Ok(None);
        }
        let property = |expr: &Expr, name: &str| {
            matches!(expr, Expr::Property {expr, key} if key == name
                && matches!(expr.as_ref(), Expr::Variable(v) if v == variable))
        };
        let collect = match items.as_slice() {
            [graph, caller, target, count]
                if property(&graph.expr, "graphId")
                    && property(&caller.expr, "caller_class")
                    && property(&target.expr, "callee_class")
                    && matches!(count.expr, Expr::CountStar) =>
            {
                false
            }
            [graph, caller, targets]
                if property(&graph.expr, "graphId")
                    && property(&caller.expr, "caller_class")
                    && matches!(&targets.expr, Expr::FunctionCall { name, args, distinct: true }
                    if name.eq_ignore_ascii_case("collect")
                    && matches!(args.as_slice(), [arg] if property(arg, "callee_class"))) =>
            {
                true
            }
            _ => return Ok(None),
        };
        let names = super::pipeline::item_names(items);
        if names
            .iter()
            .any(|name| super::pipeline::is_internal_key(name))
            || names.iter().collect::<std::collections::HashSet<_>>().len() != names.len()
        {
            return Ok(None);
        }
        let columns = tag_columns(tag);
        let mask = call_site_class_mask(&columns);
        let mut graph_ids = std::collections::HashSet::new();
        if ex.sources.iter().enumerate().any(|(index, source)| {
            !source.graph.registered_postings_are_framed()
                || ex.adjacency_owner(index as SourceIdx).is_none()
                || !graph_ids.insert(source.id.as_ref())
                || !matches!(self.strategies[index][tag as usize], Strategy::Columns(bits) if bits == mask)
        }) {
            return Ok(None);
        }

        let mut rows = Vec::new();
        let mut polled = 0;
        for (index, source) in ex.sources.iter().enumerate() {
            let owner = ex
                .adjacency_owner(index as SourceIdx)
                .expect("checked generation");
            let Some(pairs) =
                call_site_class_counts(ex, source, owner, &columns, mask, &mut polled)?
            else {
                return Ok(None);
            };
            let mut template: Row = names
                .iter()
                .map(|name| (name.clone(), Value::Null))
                .collect();
            template[0] = Value::Str(source.id.clone());
            add_provenance_id(&mut template, source.id.clone());
            let mut texts = HashMap::new();
            let mut value = |text| {
                Value::Str(
                    texts
                        .entry(text)
                        .or_insert_with(|| std::sync::Arc::<str>::from(text))
                        .clone(),
                )
            };
            if collect {
                let mut callers: IndexMap<&str, indexmap::IndexSet<&str>> = IndexMap::new();
                for (ids, _) in pairs.iter() {
                    ex.tick()?;
                    callers
                        .entry(source.graph.str(ids[0]))
                        .or_default()
                        .insert(source.graph.str(ids[1]));
                }
                for (caller, targets) in callers {
                    ex.tick()?;
                    let mut row = template.clone();
                    row[1] = value(caller);
                    row[2] = Value::list(targets.into_iter().map(&mut value).collect());
                    rows.push(row);
                }
            } else {
                let mut groups = IndexMap::new();
                for (ids, (_, weight)) in pairs.iter() {
                    ex.tick()?;
                    *groups
                        .entry((source.graph.str(ids[0]), source.graph.str(ids[1])))
                        .or_insert(0) += *weight;
                }
                for ((caller, target), count) in groups {
                    ex.tick()?;
                    let mut row = template.clone();
                    row[1] = value(caller);
                    row[2] = value(target);
                    row[3] = Value::Int(count);
                    rows.push(row);
                }
            }
        }
        ex.cancel.integrity_checkpoint()?;
        Ok(Some((names, rows)))
    }

    /// The weighted rows of the match, WHERE applied, in the order the pipeline would
    /// first meet each partition.
    pub fn rows(&self, ex: &Executor, ev: &Evaluator) -> CypherResult<Vec<Row>> {
        match &self.shape {
            Shape::Method { variable } => self.method_rows(ex, ev, variable),
            Shape::Node { variable, tags } => self.node_rows(ex, ev, variable, tags),
            Shape::Hop {
                a,
                r,
                b,
                tags_a,
                tags_b,
                types,
                direction,
            } => {
                // Both a wildcard count and a relationship histogram consume
                // the same structural slots. The owner pins their graph generation;
                // ordinals, predicates and graph IDs remain specific to each query.
                let reuse_slots = *direction == Direction::Outgoing
                    && types.is_empty()
                    && tags_a.iter().copied().eq(0..TAG_COUNT as u8)
                    && tags_b.iter().copied().eq(0..TAG_COUNT as u8)
                    && !ex.has_work_budget();
                let swept: Vec<CypherResult<std::borrow::Cow<'_, [EdgeSlot]>>> = ex
                    .sources
                    .par_iter()
                    .enumerate()
                    .map(|(si, s)| {
                        let owner = if reuse_slots {
                            ex.adjacency_owner(si as SourceIdx)
                        } else {
                            None
                        };
                        if let Some(slots) = owner.and_then(|owner| owner.full_outgoing_slots()) {
                            ex.cancel.integrity_checkpoint()?;
                            return Ok(std::borrow::Cow::Borrowed(slots));
                        }
                        // Edges in the order the matcher meets them: its walk over the
                        // pattern's first node, then each node's edges in position order.
                        // Ascending type lists make that walk id order, so a slot's
                        // first edge is its smallest (id, position); a graph written
                        // out of id order pays for the walk itself, and the sweep ranks
                        // each node by it instead.
                        let walk: Option<(Vec<u32>, Vec<u32>)> =
                            if tags_a.iter().all(|&t| ascending(s.graph.ids_by_tag(t))) {
                                None
                            } else {
                                let mut rank = vec![u32::MAX; s.graph.node_capacity()];
                                let ids: Vec<u32> = MergedWalk::new(
                                    tags_a.iter().map(|&t| (t, s.graph.ids_by_tag(t))),
                                )
                                .map(|(_, id)| id)
                                .collect();
                                for (i, &id) in ids.iter().enumerate() {
                                    // A type index may name ids the graph does not hold (a
                                    // hand-made or damaged index): they rank nowhere.
                                    if let Some(slot) = rank.get_mut(id as usize) {
                                        *slot = i as u32;
                                    }
                                }
                                Some((rank, ids))
                            };
                        let mut cadence = TraversalPoll::default();
                        let rank = walk.as_ref().map(|(rank, _)| rank.as_slice());
                        let mut slots = if ex.cancel.parent.is_none() {
                            // The token's parent cannot change during this sweep.
                            sweep_edges(
                                ex,
                                si as SourceIdx,
                                (tags_a, tags_b),
                                types,
                                *direction,
                                rank,
                                || cadence.fixed_without_parent(&ex.cancel),
                            )
                        } else {
                            sweep_edges(
                                ex,
                                si as SourceIdx,
                                (tags_a, tags_b),
                                types,
                                *direction,
                                rank,
                                || cadence.fixed(&ex.cancel),
                            )
                        }?;
                        slots.sort_by_key(|slot| slot.first);
                        if let Some((_, ids)) = &walk {
                            for slot in &mut slots {
                                slot.first.0 = ids[slot.first.0 as usize];
                            }
                        }
                        if let Some(owner) = owner {
                            ex.cancel.integrity_checkpoint()?;
                            Ok(std::borrow::Cow::Borrowed(
                                owner.remember_full_outgoing_slots(slots),
                            ))
                        } else {
                            Ok(std::borrow::Cow::Owned(slots))
                        }
                    })
                    .collect();
                let mut out = Vec::new();
                let mut shared: HashMap<usize, Option<usize>> = HashMap::new();
                for (si, slots) in swept.into_iter().enumerate() {
                    let source = si as SourceIdx;
                    let graph = &ex.sources[si].graph;
                    let v2 = graph.node_version() < 3;
                    for slot in slots?.iter() {
                        if self.merge {
                            if let Some(joined) = shared.get(&slot.slot) {
                                if let Some(at) = *joined {
                                    weigh(ex, &mut out[at], source, slot.count);
                                }
                                continue;
                            }
                        }
                        let (id, pos) = slot.first;
                        let (targets, labels) = ex.sources[si].checked_neighbors(
                            ex,
                            id,
                            *direction != Direction::Outgoing,
                        )?;
                        let other = targets[pos as usize];
                        let label = labels[pos as usize];
                        let (from, to) = match direction {
                            Direction::Outgoing => (id, other),
                            _ => (other, id),
                        };
                        let edge = Edge {
                            from,
                            to,
                            label,
                            v2,
                        };
                        // The three bindings share one graph: its provenance is
                        // recorded once for the row.
                        let mut row = Row::with_capacity(5);
                        if ex.cross {
                            add_provenance_id(&mut row, ex.sources[si].id.clone());
                        }
                        if let Some(a) = a {
                            row.insert(a.to_string(), Value::Node(NodeRef { source, id }));
                        }
                        if let Some(r) = r {
                            row.insert(
                                r.to_string(),
                                Value::Rel(EdgeRef {
                                    property_id: None,
                                    source,
                                    edge,
                                }),
                            );
                        }
                        if let Some(b) = b {
                            row.insert(b.to_string(), Value::Node(NodeRef { source, id: other }));
                        }
                        row.insert(INTERNAL_WEIGHT_KEY.to_string(), Value::Int(slot.count));
                        let kept = self.keep(ev, &row)?;
                        if self.merge {
                            shared.insert(slot.slot, kept.then_some(out.len()));
                        }
                        if kept {
                            out.push(row);
                        }
                    }
                }
                ex.cancel.integrity_checkpoint()?;
                Ok(out)
            }
        }
    }

    fn keep(&self, ev: &Evaluator, row: &Row) -> CypherResult<bool> {
        match &self.where_clause {
            Some(w) => Ok(ev.eval(w, row)?.as_bool() == Some(true)),
            None => Ok(true),
        }
    }

    /// Method metadata remains publicly mutable. Summaries are query-local,
    /// so neither metadata edits nor declared-type edits can leave stale counts.
    /// Exactly one identity lookup and scan tick per method replaces repeated
    /// property lookups; no rendered type or erased descriptor is retained.
    fn method_rows(&self, ex: &Executor, ev: &Evaluator, variable: &str) -> CypherResult<Vec<Row>> {
        let mut out = Vec::new();
        let mut shared: HashMap<bool, Option<usize>> = HashMap::new();
        for (si, source) in ex.sources.iter().enumerate() {
            ex.cancel.check()?;
            let graph = &source.graph;
            let table = ex.declared(graph);
            let mut partitions: [Option<(u32, i64)>; 2] = [None, None];
            for (index, method) in graph.methods().iter().enumerate() {
                // Also poll absent-table scans: skipping identity lookup does
                // not skip the logical metadata traversal or cancellation.
                ex.tick()?;
                if table.is_some() {
                    ex.validate_method_read(
                        MethodRef {
                            source: si as SourceIdx,
                            index: index as u32,
                        },
                        super::method_integrity::MethodRead::All,
                    )?;
                }
                let bound = table.is_some_and(|t| t.method(method, graph.strings()).is_some());
                let part = partitions[usize::from(bound)].get_or_insert((index as u32, 0));
                part.1 += 1;
            }
            let mut ordered: Vec<_> = partitions
                .into_iter()
                .enumerate()
                .filter_map(|(bound, part)| part.map(|(first, count)| (first, count, bound != 0)))
                .collect();
            ordered.sort_by_key(|(first, _, _)| *first);
            for (index, weight, bound) in ordered {
                ex.cancel.check()?;
                if self.merge {
                    if let Some(joined) = shared.get(&bound) {
                        if let Some(at) = *joined {
                            weigh(ex, &mut out[at], si as SourceIdx, weight);
                        }
                        continue;
                    }
                }
                let mut row = Row::with_capacity(3);
                bind(
                    ex,
                    &mut row,
                    variable,
                    Value::Method(MethodRef {
                        source: si as SourceIdx,
                        index,
                    }),
                );
                if weight != 1 {
                    row.insert(INTERNAL_WEIGHT_KEY.to_string(), Value::Int(weight));
                }
                let kept = self.keep(ev, &row)?;
                if self.merge {
                    shared.insert(bound, kept.then_some(out.len()));
                }
                if kept {
                    out.push(row);
                }
            }
        }
        Ok(out)
    }

    fn node_rows(
        &self,
        ex: &Executor,
        ev: &Evaluator,
        variable: &str,
        tags: &[u8],
    ) -> CypherResult<Vec<Row>> {
        let columns: Vec<Vec<(&'static str, StringField)>> =
            (0..TAG_COUNT as u8).map(tag_columns).collect();
        // Per source: (first id, weight) per partition, keyed by (tag, column ids).
        let mut parts: Vec<Parts> = (0..ex.sources.len()).map(|_| IndexMap::new()).collect();
        let note = |source: usize, tag: u8, id: u32, parts: &mut Vec<Parts>| -> CypherResult<()> {
            let graph: &Graph = &ex.sources[source].graph;
            let masked = |mask: u8| -> CypherResult<Vec<StrId>> {
                if mask == 0 {
                    return Ok(Vec::new());
                }
                let offset = ex.sources[source].checked_offset(ex, id)?;
                columns[tag as usize]
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << i) != 0)
                    .map(|(_, (_, f))| {
                        let sid = read_string_field(graph.nodedata(), offset, *f);
                        ex.sources[source].check_string(ex, id, sid)?;
                        Ok(sid)
                    })
                    .collect::<CypherResult<Vec<_>>>()
            };
            let (ids, keys) = match self.strategies[source][tag as usize] {
                Strategy::Whole => (Vec::new(), KeySet::Fixed),
                Strategy::Columns(mask) => (masked(mask)?, KeySet::Fixed),
                // The key set is what `keys(n)` returns for the node, read the same way.
                Strategy::Keys(mask) => (
                    masked(mask)?,
                    KeySet::Dynamic(ex.node_keys(NodeRef {
                        source: source as SourceIdx,
                        id,
                    })),
                ),
                Strategy::DeclaredKeys(mask) => (
                    masked(mask)?,
                    if graph
                        .node(id)
                        .is_some_and(|node| ex.declared_node_type_present(graph, &node))
                    {
                        KeySet::Declared
                    } else {
                        KeySet::Fixed
                    },
                ),
                // A node of its own: the id keeps it apart.
                Strategy::Each => (vec![id as StrId], KeySet::Fixed),
            };
            parts[source]
                .entry((tag, ids, keys))
                .and_modify(|(_, n)| *n += 1)
                .or_insert((id, 1));
            Ok(())
        };
        let verified = self.scan.is_some();
        match &self.scan {
            Some(plan) => {
                // The survivors of the pushdown, WHERE already applied to each.
                plan.run_ids(ex, ev, self.where_clause.as_ref(), &mut |n| {
                    if let Some(tag) = ex.sources[n.source as usize].graph.node_tag(n.id) {
                        note(n.source as usize, tag, n.id, &mut parts)?;
                    }
                    Ok(true)
                })?;
            }
            None => {
                let mut polled = 0u32;
                for (si, s) in ex.sources.iter().enumerate() {
                    if let ([tag], None) = (tags, &self.where_clause) {
                        let strategy = self.strategies[si][*tag as usize];
                        if let Some(counts) = scalar_column_groups(
                            ex,
                            s,
                            *tag,
                            strategy,
                            &columns[*tag as usize],
                            &mut polled,
                        )? {
                            // Only distinct local string IDs enter the general partition map.
                            parts[si].extend(
                                counts
                                    .into_iter()
                                    .map(|(sid, part)| ((*tag, vec![sid], KeySet::Fixed), part)),
                            );
                            continue;
                        }
                    }
                    if let ([tag], None) = (tags, &self.where_clause) {
                        if add_pair_column_groups(
                            ex,
                            si,
                            *tag,
                            self.strategies[si][*tag as usize],
                            &columns[*tag as usize],
                            &mut polled,
                            &mut parts[si],
                        )? {
                            continue;
                        }
                    }
                    // The walk the matcher makes over the same types, a type
                    // enumerated whole standing in with its first node only: the
                    // nodes after it change nothing the walk would meet first.
                    let lists = tags.iter().map(|&tag| {
                        let ids = s.graph.ids_by_tag(tag);
                        match self.strategies[si][tag as usize] {
                            Strategy::Whole => (tag, &ids[..ids.len().min(1)]),
                            _ => (tag, ids),
                        }
                    });
                    // Ascending lists make that walk id order, so each type can be
                    // swept on its own and the partitions sorted by first node
                    // afterwards, without the merge's comparison per node.
                    let by_id = lists.clone().all(|(tag, ids)| {
                        matches!(self.strategies[si][tag as usize], Strategy::DeclaredKeys(0))
                            && s.graph.declared_key_partitions(tag).is_some()
                            || ascending(ids)
                    });
                    let mut meet = |tag: u8, id: u32, parts: &mut Vec<Parts>| -> CypherResult<()> {
                        polled = polled.wrapping_add(1);
                        if polled & 1023 == 0 {
                            ex.cancel.check()?;
                        }
                        match self.strategies[si][tag as usize] {
                            Strategy::Whole => {
                                parts[si].insert(
                                    (tag, Vec::new(), KeySet::Fixed),
                                    (id, s.graph.count_by_tag(tag) as i64),
                                );
                            }
                            _ => {
                                ex.reference_kind(NodeRef {
                                    source: si as SourceIdx,
                                    id,
                                })?;
                                note(si, tag, id, parts)?;
                            }
                        }
                        Ok(())
                    };
                    if by_id {
                        for (tag, ids) in lists {
                            if matches!(
                                self.strategies[si][tag as usize],
                                Strategy::DeclaredKeys(0)
                            ) {
                                if let Some(summary) = s.graph.declared_key_partitions(tag) {
                                    ex.cancel.check()?;
                                    for (bound, partition) in summary.iter().enumerate() {
                                        if partition.count > 0 {
                                            let key = if bound == 0 {
                                                KeySet::Fixed
                                            } else {
                                                KeySet::Declared
                                            };
                                            parts[si].insert(
                                                (tag, Vec::new(), key),
                                                (partition.first, partition.count as i64),
                                            );
                                        }
                                    }
                                    continue;
                                }
                            }
                            for &id in ids {
                                meet(tag, id, &mut parts)?;
                            }
                        }
                        parts[si].sort_by_cached_key(|_, (first, _)| *first);
                    } else {
                        for (tag, id) in MergedWalk::new(lists) {
                            meet(tag, id, &mut parts)?;
                        }
                    }
                }
            }
        }
        let mut out: Vec<Row> = Vec::new();
        // A whole type, or a key set, met again in a later graph: the row it joined,
        // or `None` when the WHERE dropped it.
        let mut shared: HashMap<(u8, KeySet), Option<usize>> = HashMap::new();
        for (si, per_source) in parts.into_iter().enumerate() {
            let source = si as SourceIdx;
            // Partitions in the order the walk first meets them: the pushdown's, or
            // the matcher's, which the group-by then meets in the same order.
            for ((tag, ids, keys), (id, weight)) in per_source {
                ex.tick()?;
                let mergeable = self.merge && ids.is_empty();
                if mergeable {
                    if let Some(joined) = shared.get(&(tag, keys.clone())) {
                        if let Some(at) = *joined {
                            weigh(ex, &mut out[at], source, weight);
                        }
                        continue;
                    }
                }
                let mut row = Row::with_capacity(3);
                bind(ex, &mut row, variable, Value::Node(NodeRef { source, id }));
                if weight != 1 {
                    row.insert(INTERNAL_WEIGHT_KEY.to_string(), Value::Int(weight));
                }
                let kept = verified || self.keep(ev, &row)?;
                if mergeable {
                    shared.insert((tag, keys), kept.then_some(out.len()));
                }
                if kept {
                    out.push(row);
                }
            }
        }
        Ok(out)
    }
}

/// Count one declared raw string column by its records' own string IDs.
fn scalar_column_groups(
    ex: &Executor,
    source: &super::Source,
    tag: u8,
    strategy: Strategy,
    columns: &[(&str, StringField)],
    polled: &mut u32,
) -> CypherResult<Option<IndexMap<StrId, (u32, i64)>>> {
    let graph = &source.graph;
    let Strategy::Columns(mask) = strategy else {
        return Ok(None);
    };
    if mask.count_ones() != 1 || !graph.ids_by_tag_sorted(tag) {
        return Ok(None);
    }
    let Some((_, field)) = columns.get(mask.trailing_zeros() as usize) else {
        return Ok(None);
    };
    let mut counts = IndexMap::new();
    let mut offset_of = source.column_scan_offsets(ex);
    for &id in graph.ids_by_tag(tag) {
        *polled = polled.wrapping_add(1);
        if *polled & 1023 == 0 {
            ex.cancel.check()?;
        }
        let offset = offset_of(id)?;
        let sid = read_string_field(graph.nodedata(), offset, *field);
        source.check_string(ex, id, sid)?;
        counts.entry(sid).or_insert((id, 0)).1 += 1;
    }
    Ok(Some(counts))
}

type PairColumnGroups = IndexMap<[StrId; 2], (u32, i64)>;
pub(super) type CallSiteClassPair = ([StrId; 2], (u32, i64));

// Keep one compact snapshot per loaded graph even when queries select many
// other column combinations. Larger domains still use the streaming scan.
const MAX_CACHED_CALL_SITE_CLASS_PAIRS: usize = 32_768;

fn call_site_class_mask(columns: &[(&str, StringField)]) -> u8 {
    columns
        .iter()
        .enumerate()
        .fold(0, |mask, (index, (name, _))| {
            if matches!(*name, "caller_class" | "callee_class") {
                mask | (1 << index)
            } else {
                mask
            }
        })
}

fn call_site_class_counts<'a>(
    ex: &Executor,
    source: &super::Source,
    owner: &'a super::CheckedAdjacency,
    columns: &[(&str, StringField)],
    mask: u8,
    polled: &mut u32,
) -> CypherResult<Option<std::borrow::Cow<'a, [CallSiteClassPair]>>> {
    use std::borrow::Cow;
    let tag = graphite_storage::node::TAG_CALL_SITE_NODE;
    if let Some(cached) = owner.call_site_class_pairs() {
        *polled = polled.wrapping_add(source.graph.ids_by_tag(tag).len() as u32);
        ex.cancel.integrity_checkpoint()?;
        return Ok(Some(Cow::Borrowed(cached)));
    }
    let Some(counts) =
        pair_column_groups(ex, source, tag, Strategy::Columns(mask), columns, polled)?
    else {
        return Ok(None);
    };
    let pairs = counts.into_iter().collect::<Vec<_>>();
    ex.cancel.integrity_checkpoint()?;
    if pairs.len() <= MAX_CACHED_CALL_SITE_CLASS_PAIRS {
        return Ok(Some(Cow::Borrowed(
            owner.remember_call_site_class_pairs(pairs.into_boxed_slice()),
        )));
    }
    Ok(Some(Cow::Owned(pairs)))
}

fn add_pair_column_groups(
    ex: &Executor,
    source: usize,
    tag: u8,
    strategy: Strategy,
    columns: &[(&str, StringField)],
    polled: &mut u32,
    parts: &mut Parts,
) -> CypherResult<bool> {
    let src = &ex.sources[source];
    let owner = match strategy {
        Strategy::Columns(mask)
            if tag == graphite_storage::node::TAG_CALL_SITE_NODE
                && mask.count_ones() == 2
                && ex.can_poll_fixed_reads()
                && src.graph.registered_postings_are_framed() =>
        {
            let class_mask = call_site_class_mask(columns);
            if mask == class_mask {
                ex.adjacency_owner(source as SourceIdx)
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(owner) = owner {
        let Some(pairs) = call_site_class_counts(
            ex,
            src,
            owner,
            columns,
            call_site_class_mask(columns),
            polled,
        )?
        else {
            return Ok(false);
        };
        for (index, (ids, part)) in pairs.iter().enumerate() {
            if index & 1023 == 0 {
                ex.cancel.integrity_checkpoint()?;
            }
            parts.insert((tag, ids.to_vec(), KeySet::Fixed), *part);
        }
        ex.cancel.integrity_checkpoint()?;
        return Ok(true);
    }

    let Some(counts) = pair_column_groups(ex, src, tag, strategy, columns, polled)? else {
        return Ok(false);
    };
    parts.extend(
        counts
            .into_iter()
            .map(|(ids, part)| ((tag, ids.to_vec(), KeySet::Fixed), part)),
    );
    Ok(true)
}

/// Two-column grouping uses inline keys while preserving the scalar sweep's
/// first representative, weights, polling and corrupt-record error behavior.
fn pair_column_groups(
    ex: &Executor,
    source: &super::Source,
    tag: u8,
    strategy: Strategy,
    columns: &[(&str, StringField)],
    polled: &mut u32,
) -> CypherResult<Option<PairColumnGroups>> {
    let graph = &source.graph;
    let Strategy::Columns(mask) = strategy else {
        return Ok(None);
    };
    if mask.count_ones() != 2 || !graph.ids_by_tag_sorted(tag) {
        return Ok(None);
    }
    let first = mask.trailing_zeros() as usize;
    let second = (mask & (mask - 1)).trailing_zeros() as usize;
    let (Some((_, left)), Some((_, right))) = (columns.get(first), columns.get(second)) else {
        return Ok(None);
    };
    let mut counts = IndexMap::new();
    let mut offset_of = source.column_scan_offsets(ex);
    for &id in graph.ids_by_tag(tag) {
        *polled = polled.wrapping_add(1);
        if *polled & 1023 == 0 {
            ex.cancel.check()?;
        }
        let offset = offset_of(id)?;
        let key = [
            read_string_field(graph.nodedata(), offset, *left),
            read_string_field(graph.nodedata(), offset, *right),
        ];
        for sid in key {
            source.check_string(ex, id, sid)?;
        }
        counts.entry(key).or_insert((id, 0)).1 += 1;
    }
    Ok(Some(counts))
}

/// Whether a type's id list is ascending, so the matcher's merged walk over such
/// lists is id order. One comparison per id, against the merge's one per list.
fn ascending(ids: &[u32]) -> bool {
    ids.windows(2).all(|w| w[0] < w[1])
}

/// The partitions of one source: (first id, weight), keyed by (tag, column ids,
/// property keys).
type Parts = IndexMap<(u8, Vec<StrId>, KeySet), (u32, i64)>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum KeySet {
    Fixed,
    Declared,
    Dynamic(Vec<String>),
}

/// Add a later graph's partition to the row of the same one: its weight and its
/// graph.
fn weigh(ex: &Executor, row: &mut Row, source: SourceIdx, weight: i64) {
    let total = row_weight(row) + weight;
    row.insert(INTERNAL_WEIGHT_KEY.to_string(), Value::Int(total));
    add_provenance_id(row, ex.sources[source as usize].id.clone());
}

/// Bind a value into a row, with its provenance across graphs.
fn bind(ex: &Executor, row: &mut Row, variable: &str, value: Value) {
    add_provenance(row, ex, &value);
    row.insert(variable.to_string(), value);
}

/// Whether every aggregate in a projected expression can apply a row weight.
fn weighable(e: &Expr) -> bool {
    let mut ok = true;
    walk(e, &mut |x| {
        if let Expr::FunctionCall {
            name,
            distinct,
            args,
        } = x
        {
            if is_aggregation_name(name) {
                let lower = name.to_ascii_lowercase();
                let allowed = if *distinct {
                    matches!(lower.as_str(), "count" | "collect")
                } else {
                    match lower.as_str() {
                        "count" | "min" | "max" => true,
                        // A weighted sum is the row-by-row fold to the bit only when
                        // every term is exact in floating point: bounded integers,
                        // whose partial sums neither round nor depend on their order.
                        "sum" | "avg" => args.len() == 1 && bounded_integer(&args[0]),
                        _ => false,
                    }
                };
                // Aggregates of the row itself (`collect(*)`) read what a
                // representative cannot stand for.
                if !allowed || (args.is_empty() && lower != "count") {
                    ok = false;
                }
            }
        }
    });
    ok
}

/// The largest integer literal a weighted `sum` or `avg` accepts.
const SMALL_LITERAL: i64 = 1 << 20;

/// Whether an expression can only produce a bounded integer or null: a `size` or
/// `length` (at most the 2^31 elements a stored string, list or map can have), the
/// sign of anything, a literal up to 2^20, or a sum, difference, remainder, `abs`,
/// `coalesce` or `CASE` of those. `sum` and `avg` over such values are weighed
/// exactly: each term is below 2^33 and the row pipeline adds the same integers, so
/// as long as the magnitudes total below 2^53 (which `aggregate_weighted` checks)
/// every partial sum of that fold is exact whatever its order, and the weighted
/// result is the same to the bit. A floating input (`sum(0.3)`, `avg(pi())`), a
/// product, a decoded property or a large literal would round differently, or
/// cannot be bounded, and is left to the pipeline.
fn bounded_integer(e: &Expr) -> bool {
    match e {
        Expr::Literal(Literal::Int(i)) => i.unsigned_abs() <= SMALL_LITERAL as u64,
        Expr::Literal(Literal::Null) => true,
        Expr::FunctionCall { name, args, .. } => match name.to_ascii_lowercase().as_str() {
            "size" | "length" => args.len() == 1,
            "sign" => true,
            "abs" | "coalesce" => !args.is_empty() && args.iter().all(bounded_integer),
            _ => false,
        },
        Expr::Unary { expr, .. } => bounded_integer(expr),
        Expr::Binary {
            op: BinOp::Add | BinOp::Sub | BinOp::Mod,
            left,
            right,
        } => bounded_integer(left) && bounded_integer(right),
        Expr::Case {
            whens, else_expr, ..
        } => {
            whens.iter().all(|(_, then)| bounded_integer(then))
                && else_expr.as_deref().is_none_or(bounded_integer)
        }
        _ => false,
    }
}

/// Visit every sub-expression.
fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match e {
        Expr::ExistsSubquery(_) => {}
        Expr::PatternComprehension {
            pattern,
            filter,
            map,
        } => {
            for (_, expr) in pattern
                .nodes
                .iter()
                .flat_map(|n| &n.properties)
                .chain(pattern.rels.iter().flat_map(|r| &r.properties))
            {
                walk(expr, f);
            }
            if let Some(filter) = filter {
                walk(filter, f);
            }
            walk(map, f);
        }
        Expr::LabelPredicate { expr, .. } => walk(expr, f),
        Expr::PatternPredicate(pattern) => {
            for (_, expr) in pattern
                .nodes
                .iter()
                .flat_map(|n| &n.properties)
                .chain(pattern.rels.iter().flat_map(|r| &r.properties))
            {
                walk(expr, f);
            }
        }
        Expr::Literal(_) | Expr::Variable(_) | Expr::Parameter(_) | Expr::CountStar => {}
        Expr::Property { expr, .. }
        | Expr::Distinct(expr)
        | Expr::Unary { expr, .. }
        | Expr::IsNull(expr)
        | Expr::IsNotNull(expr)
        | Expr::Not(expr) => walk(expr, f),
        Expr::FunctionCall { args, .. } | Expr::ListLiteral(args) => {
            args.iter().for_each(|a| walk(a, f))
        }
        Expr::Binary { left, right, .. }
        | Expr::Comparison { left, right, .. }
        | Expr::StringOp { left, right, .. }
        | Expr::In { left, right } => {
            walk(left, f);
            walk(right, f);
        }
        Expr::And(a, b) | Expr::Or(a, b) | Expr::Xor(a, b) => {
            walk(a, f);
            walk(b, f);
        }
        Expr::Case {
            test,
            whens,
            else_expr,
        } => {
            if let Some(t) = test {
                walk(t, f);
            }
            for (w, t) in whens {
                walk(w, f);
                walk(t, f);
            }
            if let Some(e) = else_expr {
                walk(e, f);
            }
        }
        Expr::MapLiteral(entries) => entries.iter().for_each(|(_, e)| walk(e, f)),
        Expr::ListComprehension {
            list, filter, map, ..
        } => {
            walk(list, f);
            if let Some(x) = filter {
                walk(x, f);
            }
            if let Some(x) = map {
                walk(x, f);
            }
        }
        Expr::PredicateFunction {
            list, predicate, ..
        } => {
            walk(list, f);
            if let Some(p) = predicate {
                walk(p, f);
            }
        }
        Expr::Subscript { expr, index } => {
            walk(expr, f);
            walk(index, f);
        }
        Expr::Slice { expr, from, to } => {
            walk(expr, f);
            if let Some(x) = from {
                walk(x, f);
            }
            if let Some(x) = to {
                walk(x, f);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Edge partitions
// ---------------------------------------------------------------------------

/// A non-empty slot of a graph's edge table: its count and the earliest
/// (node, position) that opened it.
#[derive(Clone)]
pub(super) struct EdgeSlot {
    /// Its index in the (source tag, label, target tag) table.
    slot: usize,
    count: i64,
    first: (u32, u32),
}

const NO_TAG: u8 = u8::MAX;

/// Tags for the node IDs a hop can reach. A sorted type index tells us which
/// leading IDs cannot match, without walking the list just to find its minimum.
struct TargetTags<T> {
    start: usize,
    tags: T,
}

impl TargetTags<Vec<u8>> {
    fn new<'a>(
        capacity: usize,
        lists: impl Iterator<Item = (u8, &'a [u32], bool)> + Clone,
    ) -> Self {
        let mut start = capacity;
        for (_, ids, sorted) in lists.clone() {
            if !sorted {
                start = 0;
                break;
            }
            if let Some(&first) = ids.first() {
                start = start.min(first as usize);
            }
        }
        let mut tags = vec![NO_TAG; capacity - start];
        for (tag, ids, _) in lists {
            for &id in ids {
                // An id past the offset index names no node (a hand-made or damaged index).
                if let Some(slot) = (id as usize)
                    .checked_sub(start)
                    .and_then(|i| tags.get_mut(i))
                {
                    *slot = tag;
                }
            }
        }
        Self { start, tags }
    }
}

impl<T: AsRef<[u8]>> TargetTags<T> {
    fn get(&self, id: u32) -> u8 {
        match (id as usize).checked_sub(self.start) {
            Some(i) => self.tags.as_ref()[i], // Keep the original upper bound at node_capacity.
            None => NO_TAG,
        }
    }
}

struct RowSweep<'a> {
    ex: &'a Executor,
    source: SourceIdx,
    incoming: bool,
    types: &'a [String],
    type_ok: [u8; 256],
    polled: u32,
}

impl RowSweep<'_> {
    fn visit<const CHECK: bool>(
        &mut self,
        tag: u8,
        fixed: &mut impl FnMut() -> CypherResult<()>,
        visit: impl FnMut(u32, usize, u32, u8),
    ) -> CypherResult<()> {
        let ex = self.ex;
        let endpoint = |node, fixed: &mut _| ex.endpoint_kind(node, fixed).map(|_| ());
        // A wildcard matches every label. Select that loop before walking the row.
        if self.types.is_empty() {
            self.visit_with_endpoint::<CHECK, false, _>(tag, fixed, endpoint, visit)
        } else {
            self.visit_with_endpoint::<CHECK, true, _>(tag, fixed, endpoint, visit)
        }
    }

    fn visit_with_endpoint<
        const CHECK: bool,
        const FILTER_TYPES: bool,
        F: FnMut() -> CypherResult<()>,
    >(
        &mut self,
        tag: u8,
        fixed: &mut F,
        mut endpoint: impl FnMut(NodeRef, &mut F) -> CypherResult<()>,
        mut visit: impl FnMut(u32, usize, u32, u8),
    ) -> CypherResult<()> {
        let ex = self.ex;
        let source = self.source;
        let src = &ex.sources[source as usize];
        let graph = &src.graph;
        let v2 = graph.node_version() < 3;
        for &id in graph.ids_by_tag(tag) {
            self.polled = self.polled.wrapping_add(1);
            if self.polled & 1023 == 0 {
                ex.cancel.check()?;
            }
            let origin = NodeRef { source, id };
            if CHECK {
                ex.traversal_candidate_kind(origin, &mut *fixed)?;
            }
            let mut checked_origin = false;
            fixed()?;
            let (targets, labels) = if CHECK {
                src.neighbor_slices(id, self.incoming)?
            } else {
                // A completed wildcard sweep already validated these exact rows
                // on this immutable graph, tag, and direction.
                let csr = if self.incoming {
                    &graph.backward
                } else {
                    &graph.forward
                };
                csr.neighbors(id as usize)
            };
            for (pos, (&other, &label)) in targets.iter().zip(labels).enumerate() {
                fixed()?;
                if FILTER_TYPES {
                    let ok = &mut self.type_ok[label as usize];
                    if *ok == 0 {
                        let probe = Edge {
                            from: id,
                            to: other,
                            label,
                            v2,
                        };
                        *ok = if rel_type_matches(self.types, &probe) {
                            1
                        } else {
                            2
                        };
                    }
                    if *ok == 2 {
                        continue;
                    }
                }
                if CHECK && !checked_origin {
                    endpoint(origin, fixed)?;
                    checked_origin = true;
                }
                if CHECK {
                    endpoint(NodeRef { source, id: other }, fixed)?;
                }
                visit(id, pos, other, label);
            }
        }
        Ok(())
    }
}

/// Prepare the outgoing wildcard partition proof for the registered source.
pub fn prepare_outgoing_adjacency(ex: &Executor, source: SourceIdx) -> CypherResult<()> {
    if ex.sources.get(source as usize).is_none() {
        return Ok(());
    }
    let Some(owner) = ex.adjacency_owner(source) else {
        return Ok(());
    };
    let checked = prepare_outgoing_mask(ex, source)?;
    owner.publish(checked);
    Ok(())
}

// A mask never crosses the executor's module boundary or becomes caller-provided authority.
pub(super) fn prepare_outgoing_mask(ex: &Executor, source: SourceIdx) -> CypherResult<u64> {
    let Some(src) = ex.sources.get(source as usize) else {
        return Ok(0);
    };
    src.membership(ex, None)?;
    // Startup has no projection work and may encounter the same logical endpoint
    // many times. Remember only full endpoint checks from this sweep. Bound the
    // scratch space by the occurrence count even for a sparse lookup table.
    let graph = &src.graph;
    let words = graph.node_capacity().min(graph.node_count()).div_ceil(64);
    let mut verified = Vec::new();
    if verified.try_reserve_exact(words).is_ok() {
        verified.resize(words, 0u64);
    }
    let mut endpoint = |node: NodeRef, fixed: &mut _| {
        let bit = 1u64 << (node.id % 64);
        let word = verified.get_mut(node.id as usize / 64);
        if word.as_deref().is_some_and(|seen| seen & bit != 0) {
            return Ok(());
        }
        ex.endpoint_kind(node, fixed)?;
        if let Some(word) = word {
            *word |= bit;
        }
        Ok(())
    };
    let mut cadence = TraversalPoll::default();
    let mut fixed = || cadence.fixed(&ex.cancel);
    let mut sweep = RowSweep {
        ex,
        source,
        incoming: false,
        types: &[],
        type_ok: [0; 256],
        polled: 0,
    };
    let mut checked = 0;
    for tag in 0..TAG_COUNT as u8 {
        sweep.visit_with_endpoint::<true, false, _>(
            tag,
            &mut fixed,
            &mut endpoint,
            |_, _, _, _| {},
        )?;
        checked |= 1u64 << (u32::from(tag) * 2);
    }
    ex.cancel.integrity_checkpoint()?;
    Ok(checked)
}

/// Count one graph's edges by (source tag, label byte, target tag) in a flat table
/// of 16 x 256 x 16 slots, keeping each slot's earliest (node, position) so the
/// partitions can be met in the order the pipeline meets them. Whether a label
/// byte matches the pattern's types is decided once per byte; a target's tag is
/// read without decoding its record. With `rank`, the walk order of the pattern's
/// first node, the earliest edge is the first the matcher meets rather than the
/// smallest by id, and the slot names the node by its rank. Cancellation is polled on a local counter:
/// the executor's shared one is an atomic that every thread would bounce between
/// cores once per node.
fn sweep_edges(
    ex: &Executor,
    source: SourceIdx,
    (tags_a, tags_b): (&[u8], &[u8]),
    types: &[String],
    direction: Direction,
    rank: Option<&[u32]>,
    mut fixed: impl FnMut() -> CypherResult<()>,
) -> CypherResult<Vec<EdgeSlot>> {
    let src = &ex.sources[source as usize];
    let graph = &src.graph;
    ex.cancel.integrity_checkpoint()?;
    // The slot table is two zero-initialised arrays, which the allocator hands out
    // as untouched pages, and the list of slots met: a graph pays for the slots it
    // has, not for the 65,536 it could have. A slot's first edge is packed as
    // (node + 1, position) so zero means none yet.
    const SLOTS: usize = TAG_COUNT * 256 * TAG_COUNT;
    let mut counts: Vec<i64> = vec![0; SLOTS];
    let mut firsts: Vec<u64> = vec![0; SLOTS];
    let mut met: Vec<usize> = Vec::new();
    let allocated;
    let dense = if tags_b.iter().copied().eq(0..TAG_COUNT as u8) {
        graph.proven_dense_posting_tags()
    } else {
        None
    };
    let tag_of = if let Some((start, tags)) = dense {
        TargetTags { start, tags }
    } else {
        allocated = TargetTags::new(
            graph.node_capacity(),
            tags_b
                .iter()
                .map(|&tag| (tag, graph.ids_by_tag(tag), graph.ids_by_tag_sorted(tag))),
        );
        TargetTags {
            start: allocated.start,
            tags: allocated.tags.as_slice(),
        }
    };
    let incoming = direction != Direction::Outgoing;
    let owner = ex.adjacency_owner(source);
    let complete = owner.map_or(0, |o| o.observed());
    let mut checked = 0;
    let mut sweep = RowSweep {
        ex,
        source,
        incoming,
        types,
        type_ok: [0; 256],
        polled: 0,
    };
    for &tag_a in tags_a {
        // The block permits the closure's inline attribute on stable Rust.
        let record = {
            #[inline(always)]
            |id, pos, other, label| {
                let tag_b = tag_of.get(other);
                if tag_b == NO_TAG {
                    return;
                }
                let slot = (tag_a as usize * 256 + label as usize) * TAG_COUNT + tag_b as usize;
                let first_hit = counts[slot] == 0;
                counts[slot] += 1;
                if first_hit {
                    met.push(slot);
                } else if rank.is_none() {
                    // The slot includes tag_a. Its source IDs are strictly ascending
                    // in this path, and positions increase within each source.
                    return;
                }
                let node = rank.map_or(id, |r| r[id as usize]);
                let first = ((node as u64 + 1) << 32) | pos as u64;
                if first_hit || first < firsts[slot] {
                    firsts[slot] = first;
                }
            }
        };
        let bit = 1u64 << (u32::from(tag_a) * 2 + u32::from(incoming));
        if complete & bit != 0 {
            sweep.visit::<false>(tag_a, &mut fixed, record)?;
        } else {
            sweep.visit::<true>(tag_a, &mut fixed, record)?;
            checked |= bit;
        }
    }
    ex.cancel.integrity_checkpoint()?;
    if types.is_empty() && checked != 0 {
        if let Some(owner) = owner {
            owner.publish(checked);
        }
    }
    Ok(met
        .into_iter()
        .map(|slot| EdgeSlot {
            slot,
            count: counts[slot],
            first: ((firsts[slot] >> 32) as u32 - 1, firsts[slot] as u32),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::super::pipeline::INTERNAL_PROVENANCE_KEY;
    use super::*;
    use crate::engine::{QueryResult, Source};
    use graphite_storage::node::{TAG_CALL_SITE_NODE, TAG_LOCAL_VARIABLE};
    use std::sync::Arc;

    fn endpoint_fixture(name: &str) -> Arc<Graph> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../explore/tests/fixtures/endpoint-dependencies")
            .join(format!("{name}.graphite"));
        Arc::new(Graph::load(&path).unwrap())
    }

    #[test]
    fn full_outgoing_slots_are_shared_by_counts_and_histograms_in_the_same_generation() {
        use crate::engine::CheckedAdjacency;
        let graph = endpoint_fixture("good");
        let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
        let executor = |id: &str| {
            Executor::new(
                vec![Source {
                    id: Arc::from(id),
                    graph: graph.clone(),
                }],
                true,
            )
            .with_checked_adjacency(vec![owner.clone()])
        };
        let histogram = "MATCH (a)-[r]->(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c ORDER BY c DESC LIMIT 40";
        let count = "MATCH (a)-[r]->(b) RETURN count(*) AS c";
        assert!(owner.full_outgoing_slots().is_none());
        let cold = executor("first").execute(histogram, None).unwrap();
        assert!(owner.full_outgoing_slots().is_some());
        assert!(!cold.rows.is_empty());
        let warm = executor("second").execute(histogram, None).unwrap();
        let expected = executor("second")
            .without_partitioning()
            .execute(histogram, None)
            .unwrap();
        assert_eq!(format!("{:?}", warm.rows), format!("{:?}", expected.rows));
        for row in &warm.rows {
            assert_eq!(QueryResult::graph_ids(row), ["second"]);
        }
        let warm_count = executor("second").execute(count, None).unwrap();
        let raw_count = executor("second")
            .without_partitioning()
            .execute(count, None)
            .unwrap();
        assert_eq!(
            format!("{:?}", warm_count.rows),
            format!("{:?}", raw_count.rows)
        );

        let foreign = endpoint_fixture("missing");
        let invalid = Executor::single("first", foreign).with_checked_adjacency(vec![owner]);
        assert!(matches!(
            invalid.execute(count, None),
            Err(crate::CypherError::Integrity { .. })
        ));
    }

    #[test]
    fn incomplete_filtered_incoming_and_budgeted_hops_leave_outgoing_slots_unpopulated() {
        use crate::engine::{CancelToken, CheckedAdjacency};
        let graph = endpoint_fixture("good");
        let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
        let executor =
            || Executor::single("g", graph.clone()).with_checked_adjacency(vec![owner.clone()]);
        let count = "MATCH (a)-[r]->(b) RETURN count(*) AS c";

        let cancelled = executor();
        cancelled.cancel.cancel();
        assert!(matches!(
            cancelled.execute(count, None),
            Err(crate::CypherError::Cancelled)
        ));
        for query in [
            "MATCH (a)-[r:DATA_FLOW]->(b) RETURN count(*) AS c",
            "MATCH (a)<-[r]-(b) RETURN count(*) AS c",
        ] {
            executor().execute(query, None).unwrap();
            assert!(owner.full_outgoing_slots().is_none());
        }
        let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, 1_000_000);
        executor().with_cancel(budget).execute(count, None).unwrap();
        assert!(owner.full_outgoing_slots().is_none());

        let missing = endpoint_fixture("missing");
        let invalid_owner = Arc::new(CheckedAdjacency::new(missing.clone()));
        let invalid =
            Executor::single("g", missing).with_checked_adjacency(vec![invalid_owner.clone()]);
        assert!(matches!(
            invalid.execute(count, None),
            Err(crate::CypherError::Integrity { .. })
        ));
        assert!(invalid_owner.full_outgoing_slots().is_none());
        executor().execute(count, None).unwrap();
        assert!(
            owner.full_outgoing_slots().is_some(),
            "cancelled attempts are retryable"
        );

        // A deliberately empty warm cache for a graph with edges makes cache
        // use observable even when the small fixture would fit both budgets.
        let bypassed_owner = Arc::new(CheckedAdjacency::new(graph.clone()));
        bypassed_owner.remember_full_outgoing_slots(Vec::new());
        let expected = executor().execute(count, None).unwrap();
        assert!(matches!(expected.rows[0]["c"], Value::Int(n) if n > 0));
        for inherited in [false, true] {
            let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, 1_000_000);
            let token = if inherited {
                Arc::new(CancelToken {
                    parent: Some(budget),
                    ..CancelToken::default()
                })
            } else {
                budget
            };
            let result = Executor::single("g", graph.clone())
                .with_checked_adjacency(vec![bypassed_owner.clone()])
                .with_cancel(token)
                .execute(count, None)
                .unwrap();
            assert_eq!(format!("{:?}", result.rows), format!("{:?}", expected.rows));
        }
    }

    #[test]
    fn preparation_only_publishes_complete_outgoing_proofs() {
        use crate::engine::CheckedAdjacency;

        let graph = endpoint_fixture("sid");
        let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
        let ex = Executor::single("same", graph).with_checked_adjacency(vec![owner.clone()]);
        ex.cancel.cancel();
        assert_eq!(
            prepare_outgoing_adjacency(&ex, 0),
            Err(crate::CypherError::Cancelled)
        );
        assert_eq!(owner.observed(), 0);

        let missing = endpoint_fixture("missing");
        let bad_owner = Arc::new(CheckedAdjacency::new(missing.clone()));
        let bad = Executor::single("same", missing).with_checked_adjacency(vec![bad_owner.clone()]);
        assert!(matches!(
            prepare_outgoing_adjacency(&bad, 0),
            Err(crate::CypherError::Integrity { node: Some(2), .. })
        ));
        assert_eq!(bad_owner.observed(), 0);

        let ready = ex.with_cancel(crate::engine::CancelToken::new());
        prepare_outgoing_adjacency(&ready, 0).unwrap();
        let outgoing = (0..TAG_COUNT).fold(0, |mask, tag| mask | (1 << (tag * 2)));
        assert_eq!(owner.observed(), outgoing);
    }

    #[test]
    fn completed_sweep_reuses_only_the_same_generation_tag_and_direction() {
        use crate::engine::CheckedAdjacency;
        use graphite_storage::node::{TAG_INT_CONSTANT, TAG_STRING_CONSTANT};
        let graph = endpoint_fixture("sid");
        let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
        let ex = Executor::single("same", graph).with_checked_adjacency(vec![owner.clone()]);
        let domains = (&[TAG_INT_CONSTANT][..], &[TAG_STRING_CONSTANT][..]);
        let data = ["DATA_FLOW".to_string()];
        let rows = |ex: &Executor, direction, types: &[String]| {
            sweep_edges(ex, 0, domains, types, direction, None, || Ok(())).map(|slots| {
                slots
                    .into_iter()
                    .map(|s| (s.slot, s.count, s.first))
                    .collect::<Vec<_>>()
            })
        };
        let filtered = rows(&ex, Direction::Outgoing, &data).unwrap();
        // The saved labels are 0 (ASSIGN) and 1 (CALL), in that order in row 0.
        let assign_slot =
            usize::from(TAG_STRING_CONSTANT) + usize::from(TAG_INT_CONSTANT) * 256 * TAG_COUNT;
        let call_slot = assign_slot + TAG_COUNT;
        assert_eq!(filtered, [(assign_slot, 1, (0, 0))]);
        assert_eq!(owner.observed(), 0, "filtered arcs do not cover a wildcard");
        let all = rows(&ex, Direction::Outgoing, &[]).unwrap();
        assert_eq!(all, [(assign_slot, 1, (0, 0)), (call_slot, 1, (0, 1))]);
        assert_eq!(owner.observed(), 1 << (2 * TAG_INT_CONSTANT));
        assert_eq!(rows(&ex, Direction::Outgoing, &data).unwrap(), filtered);
        assert_eq!(rows(&ex, Direction::Outgoing, &[]).unwrap(), all);
        assert!(rows(&ex, Direction::Incoming, &[]).unwrap().is_empty());
        assert_eq!(owner.observed(), 3 << (2 * TAG_INT_CONSTANT));
        let missing = endpoint_fixture("missing");
        let foreign =
            Executor::single("same", missing.clone()).with_checked_adjacency(vec![owner.clone()]);
        let failed = |ex: &Executor| {
            matches!(
                rows(ex, Direction::Outgoing, &[]),
                Err(crate::CypherError::Integrity { node: Some(2), .. })
            )
        };
        assert!(
            failed(&foreign),
            "an unrelated owner's completion cannot authorize this source"
        );
        let own = Arc::new(CheckedAdjacency::new(missing.clone()));
        let fresh = Executor::single("same", missing).with_checked_adjacency(vec![own.clone()]);
        assert!(failed(&fresh));
        assert_eq!(
            own.observed(),
            0,
            "first valid arc must not publish a partial sweep"
        );
    }

    #[test]
    fn completed_sweep_needs_the_final_checkpoint_and_preserves_warm_row_polls() {
        use crate::engine::CheckedAdjacency;
        use graphite_storage::node::TAG_INT_CONSTANT;
        let graph = endpoint_fixture("good");
        let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
        graph.checked_candidate_kind(0, || Ok::<_, ()>(())).unwrap();
        let ex = Executor::single("g", graph.clone()).with_checked_adjacency(vec![owner.clone()]);
        let domains = (&[TAG_INT_CONSTANT][..], &[TAG_INT_CONSTANT][..]);
        // The only origin is node 0. It has an empty incoming row. Let all fixed
        // checks pass to exercise the exact checkpoint after its last row.
        let result = sweep_edges(&ex, 0, domains, &[], Direction::Incoming, None, || {
            ex.cancel.cancel();
            Ok(())
        });
        assert!(matches!(result, Err(crate::CypherError::Cancelled)));
        assert_eq!(owner.observed(), 0);
        let warm = Executor::single("g", graph).with_checked_adjacency(vec![owner.clone()]);
        sweep_edges(&warm, 0, domains, &[], Direction::Incoming, None, || Ok(())).unwrap();
        assert_ne!(owner.observed(), 0);
        let result = sweep_edges(&warm, 0, domains, &[], Direction::Incoming, None, || {
            Err(crate::CypherError::Cancelled)
        });
        assert!(matches!(result, Err(crate::CypherError::Cancelled)));
    }

    #[test]
    fn traversal_cadence_checks_deadlines_on_first_step_and_every_1024_fixed_steps() {
        use crate::engine::CancelToken;
        let expired = CancelToken::with_timeout(0);
        assert!(matches!(
            TraversalPoll::default().fixed(&expired),
            Err(crate::CypherError::Timeout(0))
        ));
        let mut cadence = TraversalPoll::default();
        cadence.fixed(&CancelToken::new()).unwrap();
        let pending = CancelToken::with_timeout(0);
        for _ in 1..1024 {
            cadence.fixed(&pending).unwrap();
        }
        assert!(matches!(
            cadence.fixed(&pending),
            Err(crate::CypherError::Timeout(0))
        ));
    }

    #[test]
    fn root_traversal_cadence_preserves_signal_and_deadline() {
        let token = super::super::CancelToken::new();
        let mut cadence = TraversalPoll::default();
        cadence.fixed_without_parent(&token).unwrap();
        token.cancel();
        assert_eq!(
            cadence.fixed_without_parent(&token),
            Err(crate::CypherError::Cancelled),
        );

        let live = super::super::CancelToken::new();
        let expired = super::super::CancelToken::with_timeout(0);
        let mut cadence = TraversalPoll::default();
        cadence.fixed_without_parent(&live).unwrap();
        for _ in 1..1024 {
            cadence.fixed_without_parent(&expired).unwrap();
        }
        assert_eq!(
            cadence.fixed_without_parent(&expired),
            Err(crate::CypherError::Timeout(0)),
        );
    }

    #[test]
    fn traversal_cadence_preserves_immediate_parent_cancellation_and_error_precedence() {
        use crate::engine::CancelToken;
        let mut cadence = TraversalPoll::default();
        cadence.fixed(&CancelToken::new()).unwrap();
        let parent = CancelToken::new();
        let child = CancelToken::child_with_limits(parent.clone(), 60_000, 0);
        cadence.fixed(&child).unwrap();
        parent.cancel();
        assert!(matches!(
            cadence.fixed(&child),
            Err(crate::CypherError::Cancelled)
        ));
        let expired = CancelToken::with_timeout(0);
        let child = CancelToken::child_with_limits(expired, 60_000, 0);
        child.cancel();
        assert!(matches!(
            cadence.fixed(&child),
            Err(crate::CypherError::Timeout(0))
        ));
    }

    #[test]
    fn traversal_cadence_counts_filtered_arcs_and_empty_rows_and_checks_the_final_partial_batch() {
        use crate::engine::CancelToken;
        use graphite_storage::node::{TAG_INT_CONSTANT, TAG_STRING_CONSTANT};
        use serde_json::json;

        // The Int has only outgoing edges. All 1,025 Strings have empty outgoing rows.
        let mut nodes = vec![json!({"id":0,"kind":"IntConstant","value":0})];
        let mut edges = Vec::new();
        for id in 1..=1025 {
            nodes.push(json!({"id":id,"kind":"StringConstant","value":"target"}));
            edges.push(json!({"from":0,"to":id,"kind":"ASSIGN"}));
        }
        let dir =
            std::env::temp_dir().join(format!("graphite-sweep-cadence-{}", std::process::id()));
        let input = json!({"version":1,"nodes":nodes,"edges":edges,"methods":[]});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &dir).unwrap();
        let graph = Arc::new(Graph::load(&dir).unwrap());
        let filter = vec!["CALL".to_owned()];

        // Maintenance historically charges once per 1,024 source postings in this sweep.
        // Both the first pass and the pass reusing semantic proofs consume exactly one unit.
        for _ in 0..2 {
            let token = CancelToken::child_with_limits(CancelToken::new(), 60_000, 1);
            let ex = executor(&graph, &["a"]).with_cancel(token.clone());
            let mut cadence = TraversalPoll::default();
            let slots = sweep_edges(
                &ex,
                0,
                (&[TAG_STRING_CONSTANT], &[TAG_INT_CONSTANT]),
                &filter,
                Direction::Outgoing,
                None,
                || cadence.fixed(&token),
            )
            .unwrap();
            assert!(slots.is_empty());
            assert!(matches!(
                token.check(),
                Err(crate::CypherError::BudgetExceeded(1))
            ));
        }

        let ex = executor(&graph, &["a"]);
        for tag in [TAG_INT_CONSTANT, TAG_STRING_CONSTANT] {
            let expired = CancelToken::with_timeout(0);
            let mut cadence = TraversalPoll::default();
            let mut steps = 0;
            let result = sweep_edges(
                &ex,
                0,
                (&[tag], &[TAG_INT_CONSTANT]),
                &filter,
                Direction::Outgoing,
                None,
                || {
                    steps += 1;
                    // First deadline check succeeds. The next one must fire while scanning
                    // the filtered arcs or empty rows, even though no output slot is produced.
                    cadence.fixed(if steps == 1 { &ex.cancel } else { &expired })
                },
            );
            assert!(matches!(result, Err(crate::CypherError::Timeout(0))));
            assert_eq!(steps, 1025);
        }

        // This short incoming sweep has one warm source and no arcs. Expire the
        // real request after the last fixed step, before any batch boundary is due.
        let mut steps = 0;
        let short = |fixed: &mut dyn FnMut() -> CypherResult<()>| {
            sweep_edges(
                &ex,
                0,
                (&[TAG_INT_CONSTANT], &[TAG_STRING_CONSTANT]),
                &[],
                Direction::Incoming,
                None,
                fixed,
            )
        };
        assert!(short(&mut || {
            steps += 1;
            Ok(())
        })
        .unwrap()
        .is_empty());
        assert!((1..1024).contains(&steps));
        let mut remaining = steps;
        let result = short(&mut || {
            remaining -= 1;
            if remaining == 0 {
                ex.cancel.timeout(9);
            }
            Ok(())
        });
        assert!(matches!(result, Err(crate::CypherError::Timeout(9))));
        assert_eq!(remaining, 0);
        let expired = executor(&graph, &["a"]).with_cancel(CancelToken::with_timeout(0));
        assert!(matches!(
            sweep_edges(
                &expired,
                0,
                (&[], &[]),
                &[],
                Direction::Outgoing,
                None,
                || panic!("empty domain has no fixed steps")
            ),
            Err(crate::CypherError::Timeout(0))
        ));
        drop((ex, expired, graph));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn target_tags_skip_only_the_proven_empty_prefix() {
        let table = TargetTags::new(
            12,
            [(4, &[8, 8, 10][..], true), (3, &[10, 11], true)].into_iter(),
        );
        assert_eq!(table.tags.len(), 4);
        assert_eq!(
            (0..12).map(|id| table.get(id)).collect::<Vec<_>>(),
            [NO_TAG, NO_TAG, NO_TAG, NO_TAG, NO_TAG, NO_TAG, NO_TAG, NO_TAG, 4, NO_TAG, 3, 3]
        );
        let empty = TargetTags::new(12, [(7, &[][..], true)].into_iter());
        assert!(empty.tags.is_empty());
        assert_eq!(empty.get(11), NO_TAG);
        let unsorted = TargetTags::new(
            12,
            [(3, &[10, 11][..], true), (4, &[8, 1], false)].into_iter(),
        );
        assert_eq!(unsorted.tags.len(), 12);
        assert_eq!(
            (unsorted.get(0), unsorted.get(1), unsorted.get(8)),
            (NO_TAG, 4, 4)
        );
    }

    #[test]
    fn borrowed_wildcard_target_tags_match_a_shifted_owned_table() {
        let borrowed = TargetTags {
            start: 1,
            tags: [4, 3, 4].as_slice(),
        };
        let owned = TargetTags::new(4, [(3, &[2][..], true), (4, &[1, 3], true)].into_iter());
        assert_eq!(borrowed.get(0), NO_TAG);
        for id in 0..4 {
            assert_eq!(borrowed.get(id), owned.get(id));
        }
        assert!(std::panic::catch_unwind(|| borrowed.get(4)).is_err());
    }

    #[test]
    fn target_tags_keep_the_capacity_bound_for_indices_and_edges() {
        // An id past the capacity (a hand-made or damaged type index) is skipped, so the
        // table still never grows past the offset index and the query does not panic.
        let past = TargetTags::new(4, [(3, &[1, 9][..], true)].into_iter());
        assert_eq!(past.get(1), 3);
        assert_eq!(past.get(0), NO_TAG);
        assert_eq!(
            past.tags.len(),
            3,
            "bounded by the capacity, not by the stray id"
        );
        let shifted = TargetTags::new(4, [(3, &[2][..], true)].into_iter());
        assert!(std::panic::catch_unwind(|| shifted.get(4)).is_err());
        let empty = TargetTags::new(4, [(3, &[][..], true)].into_iter());
        assert!(std::panic::catch_unwind(|| empty.get(4)).is_err());
    }

    fn expr(text: &str) -> Expr {
        let clauses = crate::parser::parse(&format!("RETURN {text}")).unwrap();
        match clauses.into_iter().next().unwrap() {
            Clause::Return {
                items: Some(items), ..
            } => items.into_iter().next().unwrap().expr,
            other => panic!("unexpected {other:?}"),
        }
    }

    /// A call-site context: four raw columns, a handful of decoded keys.
    fn call_site_ctx<'a>(
        keys: &'a [String],
        columns: &'a [(&'static str, StringField)],
    ) -> TagCtx<'a> {
        TagCtx {
            tag: Some(TAG_CALL_SITE_NODE),
            keys,
            declared_keys: false,
            columns,
        }
    }

    fn keys() -> Vec<String> {
        [
            "id",
            "type",
            "caller_class",
            "caller_name",
            "callee_class",
            "callee_name",
            "line",
            "graphId",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    fn classify(text: &str, cross: bool, ctx: &TagCtx) -> Dep {
        let scope = Scope {
            cross,
            nodes: vec![("n", ctx)],
            rel: Some("r"),
            bound: vec![("bound".to_string(), Dep::TAG)],
        };
        dep(&expr(text), &scope)
    }

    #[test]
    fn a_dependence_joins_to_the_finer_level_and_unions_columns() {
        assert_eq!(Dep::CONST.join(Dep::SOURCE), Dep::SOURCE);
        let joined = Dep::TAG.join(Dep::SOURCE);
        assert_eq!(joined.level, Level::Tag);
        assert!(joined.graph && !Dep::TAG.join(Dep::CONTENT).graph);
        assert_eq!(Dep::column(0).join(Dep::column(2)).columns, 0b101);
        assert_eq!(Dep::column(0).join(Dep::CONTENT).level, Level::Content);
        assert!(Level::Const < Level::Source && Level::Column < Level::Content);
    }

    #[test]
    fn expressions_that_read_nothing_of_the_node_are_constant() {
        let keys = keys();
        let cols = tag_columns(TAG_CALL_SITE_NODE);
        let ctx = call_site_ctx(&keys, &cols);
        for e in [
            "1", "'x'", "$p", "count(*)", "count(n)", "count(r)", "[1, 2]", "{a: 1}",
        ] {
            assert_eq!(classify(e, true, &ctx), Dep::CONST, "{e}");
        }
        // Counting distinct nodes reads their identity.
        assert_eq!(classify("count(DISTINCT n)", true, &ctx), Dep::CONTENT);
    }

    #[test]
    fn the_graph_decides_graph_ids_only_across_graphs() {
        let keys = keys();
        let cols = tag_columns(TAG_CALL_SITE_NODE);
        let ctx = call_site_ctx(&keys, &cols);
        for e in ["n.graphId", "graphId(n)", "r.graphId", "graphId(r)"] {
            assert_eq!(classify(e, true, &ctx), Dep::SOURCE, "{e}");
            assert_eq!(classify(e, false, &ctx), Dep::TAG, "{e}");
        }
        // Element ids embed the graph id across graphs, so they are per node there.
        assert_eq!(classify("n.elementId", true, &ctx), Dep::CONTENT);
        assert_eq!(classify("n.qualifiedId", true, &ctx), Dep::CONTENT);
    }

    #[test]
    fn the_type_decides_labels_keys_relationship_types_and_absent_properties() {
        let keys = keys();
        let cols = tag_columns(TAG_CALL_SITE_NODE);
        let ctx = call_site_ctx(&keys, &cols);
        for e in [
            "labels(n)",
            "keys(n)",
            "type(r)",
            "r.kind",
            "r.anything",
            "n.absent",
            "size(labels(n))",
            "toLower(type(r))",
            "labels(n)[0]",
            "labels(n)[0..1]",
            "head(keys(n))",
            "[x IN labels(n) WHERE x <> 'a' | toUpper(x)]",
            "any(x IN keys(n) WHERE x = 'id')",
            "CASE WHEN size(labels(n)) > 1 THEN 'multi' ELSE 'single' END",
            "CASE type(r) WHEN 'CALL' THEN 1 END",
            "NOT (labels(n) IS NULL)",
            "keys(n) IS NOT NULL",
            "-size(keys(n))",
            "bound",
            "labels(n) + [bound]",
            "'x' IN keys(n)",
            "type(r) STARTS WITH 'D'",
            "DISTINCT labels(n)",
        ] {
            assert_eq!(classify(e, true, &ctx), Dep::TAG, "{e}");
        }
    }

    #[test]
    fn raw_string_columns_are_read_by_bit() {
        let keys = keys();
        let cols = tag_columns(TAG_CALL_SITE_NODE);
        let ctx = call_site_ctx(&keys, &cols);
        let callee_class = cols.iter().position(|(p, _)| *p == "callee_class").unwrap();
        let caller_class = cols.iter().position(|(p, _)| *p == "caller_class").unwrap();
        assert_eq!(
            classify("n.callee_class", true, &ctx),
            Dep::column(callee_class)
        );
        assert_eq!(
            classify("n['callee_class']", true, &ctx),
            Dep::column(callee_class)
        );
        let both = classify(
            "n.callee_class STARTS WITH 'a' AND NOT n.caller_class STARTS WITH 'a'",
            true,
            &ctx,
        );
        assert_eq!(both.level, Level::Column);
        assert_eq!(both.columns, (1 << callee_class) | (1 << caller_class));
        // A pure function of a column is at the column's level; the graph id joins in.
        assert_eq!(
            classify(
                "split(replace(n.callee_class, 'a', ''), '.')[0]",
                true,
                &ctx
            ),
            Dep::column(callee_class)
        );
        let with_graph = classify("[n.graphId, n.callee_class]", true, &ctx);
        assert_eq!(with_graph.level, Level::Column);
        assert_eq!(with_graph.columns, Dep::column(callee_class).columns);
        assert!(with_graph.graph);
        // A comprehension over a column-level list stays column-level.
        assert_eq!(
            classify("[x IN split(n.callee_class, '.') | x]", true, &ctx),
            Dep::column(callee_class)
        );
    }

    #[test]
    fn decoded_properties_and_opaque_functions_read_the_record() {
        let keys = keys();
        let cols = tag_columns(TAG_CALL_SITE_NODE);
        let ctx = call_site_ctx(&keys, &cols);
        for e in [
            "n.line",
            "n.id",
            "n",
            "id(n)",
            "elementId(n)",
            "properties(n)",
            "unknown(1)",
            "unbound",
            // Volatile: a representative's value stands for nobody else's.
            "rand()",
            "timestamp()",
            "randomUUID()",
            "size(labels(n)) + n.line",
            "CASE n.line WHEN 1 THEN 'a' END",
            "[x IN labels(n) | n.line]",
            "all(x IN keys(n) WHERE n[x] IS NULL)",
            "n[bound]",
            "keys(n)[n.line]",
            "labels(n)[0..n.line]",
        ] {
            assert_eq!(classify(e, true, &ctx), Dep::CONTENT, "{e}");
        }
    }

    #[test]
    fn optional_declarations_partition_keys_only_when_available_in_the_source() {
        use graphite_storage::node::TAG_FIELD_NODE;
        let columns = tag_columns(TAG_FIELD_NODE);
        let mut context = TagCtx {
            tag: Some(TAG_FIELD_NODE),
            keys: &[],
            declared_keys: false,
            columns: &columns,
        };
        assert_eq!(classify("keys(n)", true, &context), Dep::TAG);
        assert_eq!(classify("n.generic_type", true, &context), Dep::TAG);
        context.declared_keys = true;
        assert_eq!(classify("keys(n)", true, &context), Dep::KEYS);
        assert_eq!(classify("n.generic_type", true, &context), Dep::CONTENT);
        assert_eq!(classify("n.type_info", true, &context), Dep::CONTENT);
        assert_eq!(
            classify("n.generic_type IS NULL", true, &context),
            Dep::KEYS
        );
        assert_eq!(
            classify("n.type_info IS NOT NULL", true, &context),
            Dep::KEYS
        );
        assert_eq!(classify("labels(n)", true, &context), Dep::TAG);
    }

    #[test]
    fn declaration_null_dependency_keeps_shadowed_nodes_and_other_kinds_conservative() {
        for tag in [TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE] {
            let ctx = TagCtx {
                tag: Some(tag),
                keys: &[],
                declared_keys: true,
                columns: &[],
            };
            for property in ["generic_type", "type_info"] {
                assert_eq!(
                    classify(&format!("n.{property} IS NULL"), true, &ctx),
                    Dep::KEYS
                );
                assert_eq!(
                    classify(&format!("n.{property} IS NOT NULL"), true, &ctx),
                    Dep::KEYS
                );
            }
            // Subscripts still evaluate the ordinary property, so cannot use a
            // presence-only strategy until their evaluator path supports it.
            assert_eq!(
                classify("n['generic_type'] IS NULL", true, &ctx),
                Dep::CONTENT
            );
            assert_eq!(
                classify("[n IN [null] | n.generic_type IS NULL]", true, &ctx),
                Dep::CONTENT
            );
            let scope = Scope {
                cross: true,
                nodes: vec![("n", &ctx)],
                rel: None,
                bound: vec![("n".into(), Dep::CONTENT)],
            };
            assert_eq!(
                dep(&expr("n.generic_type IS NOT NULL"), &scope),
                Dep::CONTENT
            );
        }
        for tag in [Some(TAG_ANNOTATION_NODE), None] {
            let ctx = TagCtx {
                tag,
                keys: &[],
                declared_keys: true,
                columns: &[],
            };
            assert_eq!(classify("n.generic_type IS NULL", true, &ctx), Dep::CONTENT);
        }
    }

    #[test]
    fn annotation_keys_and_hop_ends_are_not_decided_by_the_type_alone() {
        let keys = keys();
        let cols = tag_columns(TAG_ANNOTATION_NODE);
        let annotation = TagCtx {
            tag: Some(TAG_ANNOTATION_NODE),
            keys: &keys,
            declared_keys: false,
            columns: &cols,
        };
        assert_eq!(classify("keys(n)", true, &annotation), Dep::KEYS);
        assert_eq!(classify("size(keys(n))", true, &annotation), Dep::KEYS);
        assert_eq!(classify("n.absent", true, &annotation), Dep::CONTENT);
        assert_eq!(
            classify("[keys(n), n.name]", true, &annotation).level,
            Level::Keys
        );
        assert_eq!(classify("labels(n)", true, &annotation), Dep::TAG);
        let name = cols.iter().position(|(p, _)| *p == "name").unwrap();
        assert_eq!(classify("n.name", true, &annotation), Dep::column(name));

        let end = TagCtx {
            tag: None,
            keys: &[],
            declared_keys: false,
            columns: &[],
        };
        assert_eq!(classify("keys(n)", true, &end), Dep::CONTENT);
        assert_eq!(classify("n.name", true, &end), Dep::CONTENT);
        assert_eq!(classify("labels(n)", true, &end), Dep::TAG);
        assert_eq!(classify("n.graphId", true, &end), Dep::SOURCE);
    }

    #[test]
    fn local_variable_columns_are_name_and_type() {
        let cols = tag_columns(TAG_LOCAL_VARIABLE);
        assert_eq!(
            cols.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            vec!["name", "type"]
        );
        assert!(tag_columns(TAG_RETURN_NODE_FOR_TEST).is_empty());
    }
    const TAG_RETURN_NODE_FOR_TEST: u8 = graphite_storage::node::TAG_RETURN_NODE;

    #[test]
    fn only_integer_valued_sums_and_averages_are_weighed() {
        for e in [
            "sum(size(keys(n)))",
            "avg(size(labels(n)) + 1)",
            "sum(CASE WHEN size(labels(n)) > 1 THEN 1 ELSE 0 END)",
            "avg(coalesce(size(n.name), 0))",
            "sum(-abs(length(keys(n))))",
            "sum(sign(size(keys(n)) % 3))",
            "sum(1048576)",
            "count(n.line)",
            "min(n.score)",
            "max(0.5)",
            "count(DISTINCT n.score)",
            "collect(DISTINCT 0.5)",
        ] {
            assert!(weighable(&expr(e)), "{e}");
        }
        for e in [
            "sum(0.3)",
            "avg(pi())",
            "sum(n.line)",
            "avg(toFloat(size(keys(n))))",
            "sum(size(keys(n)) / 2)",
            // Products and unbounded conversions or literals can carry the fold past
            // the exact range.
            "sum(size(labels(n)) * 2)",
            "avg(toInteger(n.line))",
            "sum(1048577)",
            "sum(9007199254740892)",
            "sum(CASE WHEN size(labels(n)) > 1 THEN 1 END + 0.5)",
            "avg(coalesce())",
            "collect(n)",
            "percentileDisc(size(keys(n)), 0.5)",
            "stDev(size(keys(n)))",
        ] {
            assert!(!weighable(&expr(e)), "{e}");
        }
    }

    /// A type enumerated whole stands in the walk with its first node only, and the
    /// walk still meets every type, and every node of the other types, in the same
    /// order as the full walk the matcher makes: whatever order the types' lists are in.
    #[test]
    fn a_type_walked_whole_meets_the_walk_where_its_first_node_does() {
        let a = [5u32, 1, 8];
        let whole = [4u32, 0, 9];
        let b = [3u32, 7];
        let full: Vec<(u8, u32)> =
            MergedWalk::new([(0u8, &a[..]), (1, &whole[..]), (2, &b[..])]).collect();
        let truncated: Vec<(u8, u32)> =
            MergedWalk::new([(0u8, &a[..]), (1, &whole[..1]), (2, &b[..])]).collect();
        let first_met = |walk: &[(u8, u32)]| {
            let mut seen = Vec::new();
            for (t, _) in walk {
                if !seen.contains(t) {
                    seen.push(*t);
                }
            }
            seen
        };
        assert_eq!(first_met(&full), [2, 1, 0]);
        assert_eq!(first_met(&truncated), first_met(&full));
        let others = |walk: &[(u8, u32)]| -> Vec<(u8, u32)> {
            walk.iter().filter(|(t, _)| *t != 1).cloned().collect()
        };
        assert_eq!(others(&truncated), others(&full));
    }

    #[test]
    fn weights_default_to_one_and_are_read_from_the_hidden_key() {
        let mut row = Row::new();
        assert_eq!(row_weight(&row), 1);
        row.insert(INTERNAL_WEIGHT_KEY.to_string(), Value::Int(7));
        assert_eq!(row_weight(&row), 7);
        row.insert(INTERNAL_WEIGHT_KEY.to_string(), Value::Str("x".into()));
        assert_eq!(row_weight(&row), 1);
        assert!(super::super::pipeline::is_internal_key(INTERNAL_WEIGHT_KEY));
    }

    /// The WHERE of an intermediate WITH is part of what the partition must
    /// determine: the same segment partitions without it and not with a volatile one.
    #[test]
    fn a_with_predicate_the_partition_cannot_determine_declines_the_segment() {
        let Some(graph) = fixture() else { return };
        let ex = executor(&graph, &["a"]);
        let plain =
            crate::parser::parse("MATCH (n) WITH labels(n) AS l RETURN l, count(*) AS c").unwrap();
        assert!(PartitionPlan::build(&ex, &plain).is_some());
        let volatile = crate::parser::parse(
            "MATCH (n) WITH labels(n) AS l WHERE rand() < 0.5 RETURN l, count(*) AS c",
        )
        .unwrap();
        assert!(PartitionPlan::build(&ex, &volatile).is_none());
        let determined = crate::parser::parse(
            "MATCH (n) WITH labels(n) AS l WHERE size(l) > 1 RETURN l, count(*) AS c",
        )
        .unwrap();
        assert!(PartitionPlan::build(&ex, &determined).is_some());
    }

    #[test]
    fn nothing_is_partitioned_without_a_source() {
        let ex = Executor::new(vec![], true);
        let clauses = crate::parser::parse("MATCH (n) RETURN labels(n), count(*)").unwrap();
        assert!(PartitionPlan::build(&ex, &clauses).is_none());
    }

    fn fixture() -> Option<Arc<Graph>> {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return None;
        };
        Some(Arc::new(Graph::load(std::path::Path::new(&dir)).unwrap()))
    }

    fn executor(graph: &Arc<Graph>, ids: &[&str]) -> Executor {
        let sources: Vec<Source> = ids
            .iter()
            .map(|id| Source {
                id: Arc::from(*id),
                graph: graph.clone(),
            })
            .collect();
        Executor::new(sources, ids.len() > 1)
    }

    fn render(r: &QueryResult) -> Vec<String> {
        let mut out = vec![format!("columns={:?}", r.columns)];
        for row in &r.rows {
            let cells: Vec<String> = r
                .columns
                .iter()
                .map(|c| format!("{:?}", row.get(c)))
                .collect();
            out.push(format!(
                "{} | {:?}",
                cells.join(" | "),
                QueryResult::graph_ids(row)
            ));
        }
        out
    }

    /// Segments the partition answers: every phrasing an agent exploring a graph
    /// might reach for, and compositions no shape list would name.
    const PARTITIONED: &[&str] = &[
        "MATCH (n) RETURN labels(n) AS labels, count(*) AS c ORDER BY c DESC LIMIT 40",
        "MATCH (n) RETURN labels(n), count(*)",
        "MATCH (n) RETURN DISTINCT labels(n) AS labels",
        "MATCH (n) RETURN DISTINCT labels(n) AS labels LIMIT 3",
        "MATCH (n:Constant) RETURN labels(n) AS l, count(n) AS c ORDER BY c DESC, l ASC",
        "MATCH (n) RETURN labels(n) AS labels, keys(n) AS keys, count(*) AS c ORDER BY c DESC LIMIT 40",
        "MATCH (n) RETURN DISTINCT keys(n) AS keys",
        // An annotation's keys depend on its values: one partition per key set.
        "MATCH (n:AnnotationNode) RETURN keys(n) AS k, count(n) AS c ORDER BY c DESC",
        "MATCH (n:AnnotationNode) UNWIND keys(n) AS k RETURN DISTINCT k",
        "MATCH (n:AnnotationNode) RETURN n.name AS name, size(keys(n)) AS k, count(*) AS c ORDER BY c DESC, name LIMIT 10",
        "MATCH (n) RETURN size(labels(n)) AS s, count(*) AS c ORDER BY c DESC",
        "MATCH (n) RETURN head(keys(n)) AS k, count(*) AS c ORDER BY c DESC LIMIT 10",
        "MATCH (n) RETURN CASE WHEN size(labels(n)) > 1 THEN 'multi' ELSE 'single' END AS kind, count(*) AS c ORDER BY c DESC",
        "MATCH (n) WITH labels(n) AS l WHERE size(l) > 1 RETURN l, count(*) AS c ORDER BY c DESC",
        "MATCH (n) WITH DISTINCT labels(n) AS l RETURN l ORDER BY l ASC",
        "MATCH (n) WITH DISTINCT labels(n) AS l RETURN count(*) AS c",
        "MATCH (n) UNWIND keys(n) AS k RETURN k, count(*) AS c ORDER BY c DESC LIMIT 50",
        "MATCH (n) UNWIND keys(n) AS k RETURN labels(n) AS l, k, count(*) AS c ORDER BY c DESC LIMIT 30",
        "MATCH (n) UNWIND keys(n) AS k WITH k WHERE k STARTS WITH 'c' RETURN k, count(*) AS c ORDER BY c DESC",
        "MATCH (n) UNWIND labels(n) AS l RETURN l, count(*) AS c ORDER BY c DESC",
        "MATCH (n) RETURN n.graphId AS g, count(*) AS c",
        "MATCH (n) RETURN DISTINCT n.graphId AS g",
        "MATCH (n) RETURN count(DISTINCT n.graphId) AS d",
        "MATCH (n:CallSiteNode) RETURN n.graphId AS g, labels(n) AS l, count(n) AS c ORDER BY g DESC LIMIT 5",
        "MATCH (n) RETURN n.graphId AS g, size(keys(n)) AS k, count(*) AS c ORDER BY g ASC, c DESC LIMIT 20",
        "MATCH (n) RETURN labels(n) AS l, sum(size(keys(n))) AS s, avg(size(keys(n))) AS a, min(size(keys(n))) AS mn, max(size(keys(n))) AS mx ORDER BY s DESC",
        "MATCH (n) RETURN sum(size(labels(n)) + 1) AS s, avg(CASE WHEN size(labels(n)) > 1 THEN 1 ELSE 0 END) AS a",
        "MATCH (n) RETURN labels(n) AS l, min(0.5) AS mn, max(pi()) AS mx, sum(1) AS s ORDER BY l ASC",
        "MATCH (n) RETURN labels(n) AS l, count(DISTINCT keys(n)) AS d ORDER BY d DESC, l ASC",
        "MATCH (n) RETURN labels(n) AS l, collect(DISTINCT size(keys(n))) AS d ORDER BY l ASC",
        "MATCH (n) RETURN count(DISTINCT labels(n)) AS d",
        "MATCH (n) RETURN 1 AS one, count(*) AS c",
        // Each segment of a union is partitioned on its own.
        "MATCH (n) RETURN labels(n) AS l, count(*) AS c UNION MATCH (n) RETURN labels(n) AS l, count(*) AS c",
        "MATCH (n) RETURN n.nonexistent AS t, count(*) AS c",
        "MATCH (n) RETURN n.type AS t, count(*) AS c ORDER BY c DESC LIMIT 10",
        // A column of some types, a decoded property of others, absent from the rest.
        "MATCH (n) RETURN labels(n) AS l, n.name AS name, count(*) AS c ORDER BY c DESC LIMIT 5",
        "MATCH (n {type: 'CallSiteNode'}) RETURN n.callee_class AS cc, count(*) AS c ORDER BY c DESC LIMIT 10",
        "MATCH (n {type: 'CallSiteNode'}) WHERE n.callee_class STARTS WITH 'java.util.' AND NOT n.caller_class STARTS WITH 'java.util.' WITH n.graphId AS graphId, split(replace(n.callee_class, 'java.util.', ''), '.')[0] AS provider, count(*) AS calls RETURN graphId, provider, calls ORDER BY graphId ASC, calls DESC LIMIT 160",
        "MATCH (n) WHERE n.callee_class STARTS WITH 'java.util.' RETURN labels(n) AS l, count(*) AS c ORDER BY c DESC",
        "MATCH (n:CallSiteNode) WHERE n.callee_name = 'get' RETURN n.callee_class AS c, count(*) AS k ORDER BY k DESC, c LIMIT 15",
        "MATCH (n:LocalVariable) RETURN n.type AS t, count(*) AS c ORDER BY c DESC, t LIMIT 10",
        "MATCH (n:LocalVariable) WHERE n.name STARTS WITH 'a' RETURN n.name AS t, count(*) AS c ORDER BY c DESC, t LIMIT 10",
        "MATCH ()-[r]->() RETURN type(r) AS t, count(*) AS c ORDER BY c DESC",
        "MATCH ()-[r]->() RETURN DISTINCT type(r) AS t",
        "MATCH ()-[r]->() RETURN count(r) AS c",
        "MATCH ()-[r:DATAFLOW]->() RETURN count(r) AS c",
        "MATCH ()-[r]->() RETURN toLower(type(r)) AS t, count(*) AS c ORDER BY c DESC",
        "MATCH ()-[r]->() RETURN r.graphId AS g, type(r) AS t, count(*) AS c ORDER BY c DESC LIMIT 5",
        "MATCH (a)-[r]->(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c ORDER BY c DESC LIMIT 40",
        "MATCH (a)<-[r]-(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c ORDER BY c DESC LIMIT 10",
        "MATCH (a:CallSiteNode)-[r:DATAFLOW]->(b:LocalVariable) RETURN type(r) AS t, count(*) AS c",
        "MATCH (a:CallSiteNode)-[r]->(b) RETURN DISTINCT labels(b) AS b",
        "MATCH (a)-[r]->(b) WHERE type(r) = 'DATAFLOW' RETURN labels(a) AS a, labels(b) AS b, count(*) AS c ORDER BY c DESC LIMIT 10",
        "MATCH (a)-[r]->(b) WHERE labels(a) = labels(b) RETURN type(r) AS t, count(*) AS c ORDER BY c DESC",
        "MATCH (a)-[r]->(b) RETURN a.graphId = b.graphId AS same, count(*) AS c",
        "MATCH (a)-[r]->(b) RETURN labels(a) + labels(b) AS ab, count(*) AS c ORDER BY c DESC LIMIT 5",
        "MATCH (a)-[r]->(b) RETURN r.nonexistent AS x, count(*) AS c",
        "MATCH (a)-[r:NOSUCH]->(b) RETURN type(r) AS t, count(*) AS c",
        "MATCH (a)-[r]->(b) RETURN max(size(labels(a))) AS m, min(size(labels(b))) AS n, avg(size(labels(a))) AS a, sum(size(labels(b))) AS s",
        "MATCH (a)-[r]->(b) RETURN labels(a) AS l, count(*) AS c, count(DISTINCT type(r)) AS t ORDER BY c DESC LIMIT 5",
    ];

    /// Segments left to the general pipeline: a record read under a pushdown, a
    /// node carried into the aggregation, an undirected or variable-length hop, an
    /// aggregate that cannot be weighted, a page between the match and the aggregation.
    const NOT_PARTITIONED: &[&str] = &[
        // A DISTINCT projection at column level is its own partition: the row pipeline
        // streams the same tuples and stops at the LIMIT.
        "MATCH (n) WHERE n.value CONTAINS 'java' RETURN DISTINCT n.value ORDER BY n.value LIMIT 5",
        "MATCH (n:CallSite) WHERE n.callee_class CONTAINS 'a' RETURN DISTINCT n.callee_class ORDER BY n.callee_class DESC LIMIT 5",
        "MATCH (n:CallSiteNode) RETURN DISTINCT n.callee_class, n.callee_name LIMIT 200",
        "MATCH (n) WHERE toLower(coalesce(n.caller_class, '')) CONTAINS 'java' RETURN DISTINCT n.caller_class, n.callee_class LIMIT 200",
        // An unknown label matches nothing: the general pipeline is already instant.
        "MATCH (n:NoSuchLabel) RETURN labels(n) AS l, count(*) AS c",
        "MATCH (a:NoSuch)-[r]->(b) RETURN type(r) AS t, count(*) AS c",
        "MATCH (n) WITH labels(n) AS l, n RETURN l, count(n) AS c ORDER BY c DESC LIMIT 5",
        // The WITH's WHERE reads what its items do not: a volatile predicate, or a
        // decoded property of a node carried through.
        "MATCH (n) WITH labels(n) AS l WHERE rand() < 2 RETURN l, count(*) AS c",
        "MATCH (n:CallSiteNode) WITH n, labels(n) AS l WHERE n.line > 0 RETURN l, count(*) AS c",
        "MATCH (n:CallSiteNode) WITH n, labels(n) AS l WHERE n.callee_name STARTS WITH 'get' RETURN l, count(*) AS c",
        "MATCH (n) RETURN n LIMIT 2",
        "MATCH (n:CallSiteNode) WHERE n.callee_name = 'get' RETURN n.line AS l, count(*) AS c",
        "MATCH (a)-[r]-(b) RETURN type(r) AS t, count(*) AS c ORDER BY c DESC LIMIT 10",
        "MATCH (a)-[r*1..2]->(b) RETURN count(*) AS c",
        "MATCH (a)-[r]->(b) RETURN a.name AS x, count(*) AS c LIMIT 3",
        "MATCH (a)-[r]->(b) RETURN percentileDisc(size(labels(a)), 0.5) AS p",
        // A floating sum or average rounds in the order the rows fold.
        "MATCH (n) RETURN avg(pi()) AS a",
        "MATCH (n) RETURN sum(0.3) AS s",
        "MATCH (n) RETURN labels(n) AS l, sum(toFloat(size(keys(n)))) AS s",
        "MATCH (a)-[r]->(b) RETURN avg(size(labels(a)) / 2) AS a",
        "MATCH (n) RETURN sum(9007199254740892) AS s",
        "MATCH (n) RETURN avg(size(keys(n)) * 2) AS a",
        "MATCH (a)-[r]->(b) RETURN stDev(size(labels(a))) AS p",
        "MATCH (n) WITH labels(n) AS l LIMIT 3 RETURN l, count(*) AS c",
        "MATCH (n) WITH labels(n) AS l ORDER BY l RETURN l, count(*) AS c",
        "MATCH (n), (m) RETURN labels(n) AS l, count(*) AS c",
        "MATCH p = (a)-[r]->(b) RETURN count(*) AS c",
        "MATCH (a)-[r {kind: 'x'}]->(b) RETURN count(*) AS c",
        "MATCH (n {type: n.type}) RETURN count(*) AS c",
        "OPTIONAL MATCH (n) RETURN labels(n) AS l, count(*) AS c",
        "MATCH (n) RETURN labels(n) AS l",
        "MATCH (n) RETURN labels(n) AS l, keys(n) AS k LIMIT 3",
        "MATCH (n) UNWIND keys(n) AS k RETURN k LIMIT 5",
        "MATCH (n) WITH * RETURN labels(n) AS l, count(*) AS c",
        "MATCH (n) RETURN *",
        "MATCH (n)-[r]->(n) RETURN count(*) AS c",
        "MATCH (r)-[r]->(b) RETURN count(*) AS c",
    ];

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`, the core jar in CI), as two
    /// sources in cross-graph mode and as one source: every partitioned segment
    /// produces the rows, columns and provenance the row-per-node pipeline produces,
    /// and the plan builds exactly for the segments it claims.
    #[test]
    fn partitioned_segments_answer_as_the_row_per_node_pipeline_does() {
        let Some(graph) = fixture() else { return };
        for ids in [&["a", "b"][..], &["a"][..]] {
            let ex = executor(&graph, ids);
            let plain = executor(&graph, ids).without_partitioning();
            for q in PARTITIONED {
                let clauses = crate::parser::parse(q).unwrap();
                assert!(
                    PartitionPlan::build(&ex, &clauses).is_some(),
                    "should partition: {q}"
                );
                let fast = ex
                    .execute(q, Some(1000))
                    .unwrap_or_else(|e| panic!("partitioned {q}: {e:?}"));
                let slow = plain
                    .execute(q, Some(1000))
                    .unwrap_or_else(|e| panic!("row-per-node {q}: {e:?}"));
                assert_eq!(render(&fast), render(&slow), "{ids:?}: {q}");
            }
            for q in NOT_PARTITIONED {
                let clauses = crate::parser::parse(q).unwrap();
                assert!(
                    PartitionPlan::build(&ex, &clauses).is_none(),
                    "should not partition: {q}"
                );
            }
        }
    }

    /// A copy of the fixture whose every type list is written back to front, so the
    /// matcher's walk over a type is not id order, as a frontend that persists a
    /// type out of id order makes it.
    fn reversed_fixture() -> Option<(Arc<Graph>, std::path::PathBuf)> {
        let dir = std::env::var_os("GRAPHITE_INDEX_FIXTURE")?;
        let src = std::path::PathBuf::from(dir);
        if !src.is_dir() {
            eprintln!("GRAPHITE_INDEX_FIXTURE is not a directory; skipping");
            return None;
        }
        let dst = std::env::temp_dir().join(format!(
            "graphite-reversed-fixture-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dst).unwrap();
        for entry in std::fs::read_dir(&src).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), dst.join(entry.file_name())).unwrap();
            }
        }
        // `graph.typeindex`: a header, then 13-byte entries (tag, big-endian count,
        // big-endian offset) into big-endian id lists.
        let path = dst.join("graph.typeindex");
        let mut data = std::fs::read(&path).unwrap();
        let be32 = |d: &[u8], at: usize| u32::from_be_bytes(d[at..at + 4].try_into().unwrap());
        let entries = be32(&data, 4) as usize;
        for i in 0..entries {
            let p = 8 + i * 13;
            let count = be32(&data, p + 1) as usize;
            let off = u64::from_be_bytes(data[p + 5..p + 13].try_into().unwrap()) as usize;
            let ids: Vec<u32> = (0..count).map(|j| be32(&data, off + j * 4)).collect();
            for (j, id) in ids.iter().rev().enumerate() {
                data[off + j * 4..off + j * 4 + 4].copy_from_slice(&id.to_be_bytes());
            }
        }
        std::fs::write(&path, data).unwrap();
        let graph = Arc::new(Graph::load(&dst).unwrap());
        Some((graph, dst))
    }

    /// On a graph whose types are not in id order, the partition still meets each
    /// group where the matcher first does: the walk over the pattern's first node
    /// ranks the nodes, the sweep keeps each hop slot's earliest edge by that rank,
    /// and so the tie order of a stable `ORDER BY` is the row-per-node pipeline's,
    /// for node and hop segments in either direction.
    #[test]
    fn a_graph_written_out_of_id_order_meets_the_groups_where_the_matcher_does() {
        let Some((graph, dir)) = reversed_fixture() else {
            return;
        };
        assert!(
            !ascending(graph.ids_by_tag(TAG_LOCAL_VARIABLE)),
            "the copy should be out of id order"
        );
        assert!(!graph.ids_by_tag_sorted(TAG_CALL_SITE_NODE));
        let ex = executor(&graph, &["a", "b"]);
        let mut polled = 0;
        assert!(scalar_column_groups(
            &ex,
            &ex.sources[0],
            TAG_CALL_SITE_NODE,
            Strategy::Columns(4),
            &tag_columns(TAG_CALL_SITE_NODE),
            &mut polled
        )
        .unwrap()
        .is_none());
        assert!(pair_column_groups(
            &ex,
            &ex.sources[0],
            TAG_CALL_SITE_NODE,
            Strategy::Columns(5),
            &tag_columns(TAG_CALL_SITE_NODE),
            &mut polled,
        )
        .unwrap()
        .is_none());
        assert_eq!(polled, 0);
        let hops = [
            "MATCH (a)<-[r]-(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c ORDER BY c DESC",
            "MATCH (a)-[r]->(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c ORDER BY c DESC",
            "MATCH (a)<-[r]-(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c",
            "MATCH (a)-[r]->(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c",
            "MATCH (a)-[r]->(b) WHERE type(r) = 'DATAFLOW' RETURN labels(a) AS a, labels(b) AS b, count(*) AS c ORDER BY c DESC",
        ];
        for ids in [&["a", "b"][..], &["a"][..]] {
            let ex = executor(&graph, ids);
            let plain = executor(&graph, ids).without_partitioning();
            for q in PARTITIONED.iter().chain(hops.iter()) {
                let fast = ex
                    .execute(q, Some(1000))
                    .unwrap_or_else(|e| panic!("partitioned {q}: {e:?}"));
                let slow = plain
                    .execute(q, Some(1000))
                    .unwrap_or_else(|e| panic!("row-per-node {q}: {e:?}"));
                assert_eq!(render(&fast), render(&slow), "{ids:?}: {q}");
            }
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn shifted_target_tags_preserve_hop_representatives_counts_and_provenance() {
        use graphite_storage::node::{TAG_COUNT, TAG_STRING_CONSTANT};
        let dir = std::env::temp_dir().join(format!(
            "graphite-hop-targets-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data = br#"{"version":1,"methods":[],"nodes":[
            {"id":0,"kind":"IntConstant","value":0},{"id":1,"kind":"IntConstant","value":1},
            {"id":2,"kind":"StringConstant","value":"left"},{"id":3,"kind":"NullConstant"},
            {"id":4,"kind":"StringConstant","value":"right"},{"id":5,"kind":"IntConstant","value":5}],"edges":[
            {"from":0,"to":1,"kind":"ASSIGN"},{"from":0,"to":2,"kind":"ASSIGN"},
            {"from":0,"to":4,"kind":"ASSIGN"},{"from":1,"to":3,"kind":"ASSIGN"},
            {"from":3,"to":4,"kind":"RETURN_VALUE"},{"from":4,"to":1,"kind":"ASSIGN"},
            {"from":5,"to":2,"kind":"ASSIGN"},{"from":2,"to":5,"kind":"ASSIGN"}]}"#;
        graphite_storage::interchange::import_json(&data[..], &dir).unwrap();
        let graph = Arc::new(Graph::load(&dir).unwrap());
        let ex = executor(&graph, &["a", "b"]);
        let plain = executor(&graph, &["a", "b"]).without_partitioning();
        let all: Vec<_> = (0..TAG_COUNT as u8).collect();
        let representatives = |rank: Option<&[u32]>| {
            let slots = sweep_edges(
                &ex,
                0,
                (&all, &[TAG_STRING_CONSTANT]),
                &[],
                Direction::Outgoing,
                rank,
                || ex.cancel.integrity_checkpoint(),
            )
            .unwrap();
            let mut counts: Vec<_> = slots.into_iter().map(|s| (s.first, s.count)).collect();
            counts.sort_unstable();
            counts
        };
        // 0→1 is filtered but occupies position zero. Both 0→4 and 5→2
        // share the slot opened by 0→2. The null source opens a different slot.
        assert_eq!(representatives(None), [((0, 1), 3), ((3, 0), 1)]);
        // Give source 5 the earliest encounter rank. Its later visit in the
        // physical sweep must replace the representative originally set by 0.
        assert_eq!(
            representatives(Some(&[2, 1, 3, 4, 5, 0])),
            [((0, 0), 3), ((4, 0), 1)]
        );
        for (arrow, expected_count) in [("-[r]->", 8), ("<-[r]-", 4)] {
            let query = format!("MATCH (a){arrow}(b:StringConstant) RETURN count(*) AS n");
            let clauses = crate::parser::parse(&query).unwrap();
            assert!(PartitionPlan::build(&ex, &clauses).is_some());
            let actual = ex.execute(&query, None).unwrap();
            assert_eq!(
                render(&actual),
                render(&plain.execute(&query, None).unwrap())
            );
            assert!(matches!(actual.rows[0].get("n"), Some(Value::Int(n)) if *n == expected_count));
            assert_eq!(QueryResult::graph_ids(&actual.rows[0]), ["a", "b"]);
        }
        drop((plain, ex, graph));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Across graphs, a type met in every graph is one row weighing them all and
    /// carrying every graph, unless the segment reads the graph; a hop slot the same.
    #[test]
    fn partitions_alike_in_every_graph_are_one_row_across_graphs() {
        let Some(graph) = fixture() else { return };
        let ex = executor(&graph, &["a", "b"]);
        let ev = Evaluator::new(&ex, &ex.params);
        let types = (0..TAG_COUNT as u8)
            .filter(|&t| graph.count_by_tag(t) > 0)
            .count();
        let rows_of = |q: &str| {
            let clauses = crate::parser::parse(q).unwrap();
            let (plan, _) = PartitionPlan::build(&ex, &clauses).unwrap();
            plan.rows(&ex, &ev).unwrap()
        };
        let both = |row: &Row| match row.get(INTERNAL_PROVENANCE_KEY) {
            Some(Value::List(l)) => l.len() == 2,
            _ => false,
        };

        let rows = rows_of("MATCH (n) RETURN labels(n) AS l, count(*) AS c");
        assert_eq!(rows.len(), types);
        assert!(rows.iter().all(both));
        let total: i64 = rows.iter().map(row_weight).sum();
        assert_eq!(total, 2 * graph.node_count() as i64);

        // The graph id keeps each graph's row apart.
        let rows = rows_of("MATCH (n) RETURN n.graphId AS g, labels(n) AS l, count(*) AS c");
        assert_eq!(rows.len(), 2 * types);
        assert!(rows.iter().all(|r| !both(r)));

        // A hop slot met in both graphs is one row too, and a WHERE the slot fails
        // drops it from both.
        let single = executor(&graph, &["a"]);
        let ev1 = Evaluator::new(&single, &single.params);
        let one = |q: &str| {
            let clauses = crate::parser::parse(q).unwrap();
            let (plan, _) = PartitionPlan::build(&single, &clauses).unwrap();
            plan.rows(&single, &ev1).unwrap()
        };
        for q in [
            "MATCH (a)-[r]->(b) RETURN labels(a) AS a, type(r) AS t, labels(b) AS b, count(*) AS c",
            "MATCH (a)-[r]->(b) WHERE type(r) = 'DATAFLOW' RETURN labels(a) AS a, labels(b) AS b, count(*) AS c",
        ] {
            let rows = rows_of(q);
            let alone = one(q);
            assert_eq!(rows.len(), alone.len(), "{q}");
            assert!(rows.iter().all(both), "{q}");
            let total: i64 = rows.iter().map(row_weight).sum();
            let expected: i64 = alone.iter().map(row_weight).sum();
            assert_eq!(total, 2 * expected, "{q}");
        }
    }

    /// The population of a type is the weight of its row: the schema histogram from
    /// the partition matches the type index directly.
    #[test]
    fn a_whole_type_row_weighs_its_population() {
        let Some(graph) = fixture() else { return };
        let ex = executor(&graph, &["a"]);
        let r = ex
            .execute("MATCH (n:CallSiteNode) RETURN count(*) AS c", None)
            .unwrap();
        let expected = graph.count_by_tag(TAG_CALL_SITE_NODE) as i64;
        assert!(expected > 0);
        assert_eq!(
            r.rows[0].get("c").map(|v| format!("{v:?}")),
            Some(format!("{:?}", Value::Int(expected)))
        );

        let clauses =
            crate::parser::parse("MATCH (n:CallSiteNode) RETURN labels(n), count(*)").unwrap();
        let (plan, consumed) = PartitionPlan::build(&ex, &clauses).unwrap();
        assert_eq!(consumed, 1);
        assert_eq!(
            plan.strategies[0][TAG_CALL_SITE_NODE as usize],
            Strategy::Whole
        );
        let ev = Evaluator::new(&ex, &ex.params);
        let rows = plan.rows(&ex, &ev).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(row_weight(&rows[0]), expected);
        assert!(matches!(rows[0].get("n"), Some(Value::Node(_))));
    }

    /// An annotation's key set partitions the type: one row per distinct key list,
    /// weighing as many nodes as share it.
    #[test]
    fn annotations_partition_by_their_key_set() {
        let Some(graph) = fixture() else { return };
        let ex = executor(&graph, &["a"]);
        let q = "MATCH (n:AnnotationNode) RETURN keys(n) AS k, count(*) AS c";
        let clauses = crate::parser::parse(q).unwrap();
        let (plan, _) = PartitionPlan::build(&ex, &clauses).unwrap();
        assert_eq!(
            plan.strategies[0][TAG_ANNOTATION_NODE as usize],
            Strategy::Keys(0)
        );
        let ev = Evaluator::new(&ex, &ex.params);
        let rows = plan.rows(&ex, &ev).unwrap();
        let total: i64 = rows.iter().map(row_weight).sum();
        assert_eq!(total, graph.count_by_tag(TAG_ANNOTATION_NODE) as i64);
        let distinct = ex
            .execute(
                "MATCH (n:AnnotationNode) RETURN DISTINCT keys(n) AS k",
                None,
            )
            .unwrap();
        // How far the type compresses is the graph's business: a graph whose
        // annotations all differ has one row per annotation, and is right to.
        assert_eq!(rows.len(), distinct.rows.len());
    }

    #[test]
    fn grouped_with_counts_match_decoded_calls_in_first_seen_order() {
        let Some(graph) = fixture() else { return };
        let ex = executor(&graph, &["a", "b"]);
        let q = "MATCH (n:CallSite) WITH n.callee_class AS c, count(*) AS k WHERE k > 5 RETURN c, k LIMIT 50";
        let clauses = crate::parser::parse(q).unwrap();
        let (plan, consumed) = PartitionPlan::build(&ex, &clauses).unwrap();
        assert_eq!(consumed, 1);
        assert!(plan.scan.is_none());
        for strategy in &plan.strategies {
            assert!(
                matches!(strategy[TAG_CALL_SITE_NODE as usize], Strategy::Columns(mask) if mask.count_ones() == 1)
            );
        }

        // Derive the oracle from decoded call records, not partition keys or the index.
        let mut counts = IndexMap::<String, (u32, i64)>::new();
        for &id in graph.ids_by_tag(TAG_CALL_SITE_NODE) {
            let graphite_storage::NodeKind::CallSite { callee, .. } = graph.node(id).unwrap().kind
            else {
                panic!("expected CallSite")
            };
            counts
                .entry(graph.str(callee.declaring_class).to_owned())
                .or_insert((id, 0))
                .1 += 1;
        }
        let mut polled = 17;
        let scalar = scalar_column_groups(
            &ex,
            &ex.sources[0],
            TAG_CALL_SITE_NODE,
            plan.strategies[0][TAG_CALL_SITE_NODE as usize],
            &tag_columns(TAG_CALL_SITE_NODE),
            &mut polled,
        )
        .unwrap()
        .expect("the CI fixture must exercise the scalar path");
        assert_eq!(
            polled as usize,
            17 + graph.ids_by_tag(TAG_CALL_SITE_NODE).len()
        );
        assert_eq!(scalar.len(), counts.len());
        for ((sid, part), (class, expected)) in scalar.iter().zip(&counts) {
            assert_eq!(graph.str(*sid), class);
            assert_eq!(part, expected);
        }
        let ev = Evaluator::new(&ex, &ex.params);
        let partitions = plan.rows(&ex, &ev).unwrap();
        assert_eq!(partitions.len(), 2 * counts.len());
        assert!(counts.values().any(|&(_, weight)| weight > 1));
        for (source, rows) in partitions.chunks_exact(counts.len()).enumerate() {
            for (row, &(first, weight)) in rows.iter().zip(counts.values()) {
                assert!(
                    matches!(row.get("n"), Some(Value::Node(n)) if n.source as usize == source && n.id == first)
                );
                assert_eq!(row_weight(row), weight);
                assert_eq!(
                    QueryResult::graph_ids(row),
                    [ex.sources[source].id.as_ref()]
                );
            }
        }

        let expected: Vec<_> = counts
            .into_iter()
            .map(|(c, (_, k))| (c, 2 * k))
            .filter(|(_, k)| *k > 5)
            .take(50)
            .collect();
        assert!(!expected.is_empty());
        let result = ex.execute(q, None).unwrap();
        assert_eq!(result.columns, ["c", "k"]);
        assert_eq!(result.rows.len(), expected.len());
        for (row, (class, count)) in result.rows.iter().zip(expected) {
            assert!(matches!(row.get("c"), Some(Value::Str(c)) if c.as_ref() == class));
            assert!(matches!(row.get("k"), Some(Value::Int(k)) if *k == count));
            assert_eq!(QueryResult::graph_ids(row), ["a", "b"]);
        }
    }

    #[test]
    fn fixed_string_column_groups_keep_order_and_reject_missing_offsets() {
        let dir = std::env::temp_dir().join(format!(
            "graphite-partition-offset-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let method = serde_json::json!({"declaringClass":"C","name":"m","parameterTypes":[],"returnType":"void"});
        let nodes = ["z", "a", "z"]
            .iter()
            .enumerate()
            .map(|(id, name)| {
                serde_json::json!({
                    "id":id,"kind":"LocalVariable","name":name,"varType":"string","method":method
                })
            })
            .collect::<Vec<_>>();
        let input = serde_json::json!({"version":1,"methods":[method],"nodes":nodes,"edges":[]});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &dir).unwrap();
        let single = "MATCH (n:LocalVariable) WITH n.name AS c, count(*) AS k RETURN c, k";
        let tuple =
            "MATCH (n:LocalVariable) WITH n.name AS c, n.type AS t, count(*) AS k RETURN c, t, k";
        {
            let graph = Arc::new(Graph::load(&dir).unwrap());
            let ex = executor(&graph, &["a", "b"]);
            let clauses = crate::parser::parse(single).unwrap();
            let (plan, _) = PartitionPlan::build(&ex, &clauses).unwrap();
            let mut polled = 0;
            let groups = scalar_column_groups(
                &ex,
                &ex.sources[0],
                TAG_LOCAL_VARIABLE,
                plan.strategies[0][TAG_LOCAL_VARIABLE as usize],
                &tag_columns(TAG_LOCAL_VARIABLE),
                &mut polled,
            )
            .unwrap()
            .unwrap();
            assert_eq!(
                groups
                    .into_iter()
                    .map(|(sid, p)| (graph.str(sid), p))
                    .collect::<Vec<_>>(),
                [("z", (0, 2)), ("a", (1, 1))]
            );
            assert_eq!(polled, 3);
            let result = ex.execute(single, None).unwrap();
            assert_eq!(result.rows.len(), 2);
            for (row, (name, count)) in result.rows.iter().zip([("z", 4), ("a", 2)]) {
                assert!(matches!(row.get("c"), Some(Value::Str(c)) if c.as_ref()==name));
                assert!(matches!(row.get("k"), Some(Value::Int(k)) if *k==count));
                assert_eq!(QueryResult::graph_ids(row), ["a", "b"]);
            }
        }
        // Node 1 is still in the type index, but its offset now marks a missing record.
        let path = dir.join("graph.nodeoffsets");
        let mut offsets = std::fs::read(&path).unwrap();
        offsets[16..24].fill(0);
        std::fs::write(path, offsets).unwrap();
        let graph = Arc::new(Graph::load(&dir).unwrap());
        let ex = executor(&graph, &["a"]);
        for query in [single, tuple] {
            assert!(matches!(
                ex.execute(query, None),
                Err(crate::CypherError::Integrity { graph, node: Some(1), .. }) if graph == "a"
            ));
        }
        drop((ex, graph));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn caller_callee_pair_groups_match_decoded_real_records() {
        let Some(graph) = fixture() else { return };
        let ex = executor(&graph, &["a", "b"]);
        let query = "MATCH (n:CallSite) WITH n.caller_class AS caller, n.callee_class AS target, count(*) AS calls RETURN caller, target, calls";
        let clauses = crate::parser::parse(query).unwrap();
        let (plan, _) = PartitionPlan::build(&ex, &clauses).unwrap();
        let mut expected = IndexMap::<(String, String), (u32, i64)>::new();
        for &id in graph.ids_by_tag(TAG_CALL_SITE_NODE) {
            let graphite_storage::NodeKind::CallSite { caller, callee, .. } =
                graph.node(id).unwrap().kind
            else {
                panic!("expected CallSite");
            };
            expected
                .entry((
                    graph.str(caller.declaring_class).to_owned(),
                    graph.str(callee.declaring_class).to_owned(),
                ))
                .or_insert((id, 0))
                .1 += 1;
        }
        assert!(!expected.is_empty());
        let mut polled = 0;
        let actual = pair_column_groups(
            &ex,
            &ex.sources[0],
            TAG_CALL_SITE_NODE,
            plan.strategies[0][TAG_CALL_SITE_NODE as usize],
            &tag_columns(TAG_CALL_SITE_NODE),
            &mut polled,
        )
        .unwrap()
        .expect("real caller/callee grouping must hit inline pair path");
        assert_eq!(actual.len(), expected.len());
        for ((ids, part), ((caller, target), expected_part)) in actual.iter().zip(&expected) {
            assert_eq!(
                (graph.str(ids[0]), graph.str(ids[1])),
                (caller.as_str(), target.as_str())
            );
            assert_eq!(part, expected_part);
        }
        let result = ex.execute(query, None).unwrap();
        assert_eq!(result.rows.len(), expected.len());
        for (row, ((caller, target), (_, count))) in result.rows.iter().zip(&expected) {
            assert!(matches!(row.get("caller"), Some(Value::Str(v)) if v.as_ref() == caller));
            assert!(matches!(row.get("target"), Some(Value::Str(v)) if v.as_ref() == target));
            assert!(matches!(row.get("calls"), Some(Value::Int(v)) if *v == 2 * count));
            assert_eq!(QueryResult::graph_ids(row), ["a", "b"]);
        }
    }

    #[test]
    fn pair_column_groups_preserve_tuple_order_weights_and_provenance() {
        let dir = std::env::temp_dir().join(format!(
            "graphite-partition-pair-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let method = serde_json::json!({"declaringClass":"C","name":"m","parameterTypes":[],"returnType":"void"});
        let nodes = [("z", "string"), ("a", "int"), ("z", "string"), ("z", "int")]
            .iter()
            .enumerate()
            .map(|(id, (name, kind))| {
                serde_json::json!({
                    "id":id,"kind":"LocalVariable","name":name,"varType":kind,"method":method
                })
            })
            .collect::<Vec<_>>();
        let input = serde_json::json!({"version":1,"methods":[method],"nodes":nodes,"edges":[]});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &dir).unwrap();
        let mut graph = Graph::load(&dir).unwrap();
        graph
            .check_dense_outgoing_registration(|| Ok::<_, ()>(()), || Ok(()))
            .unwrap();
        assert!(graph.registered_postings_are_framed());
        let graph = Arc::new(graph);
        let ex = executor(&graph, &["a", "b"])
            .with_cancel(crate::engine::CancelToken::with_timeout(60_000));
        let query =
            "MATCH (n:LocalVariable) WITH n.name AS c, n.type AS t, count(*) AS k RETURN c, t, k";
        let clauses = crate::parser::parse(query).unwrap();
        let (plan, _) = PartitionPlan::build(&ex, &clauses).unwrap();
        let strategy = plan.strategies[0][TAG_LOCAL_VARIABLE as usize];
        let columns = tag_columns(TAG_LOCAL_VARIABLE);
        let mut polled = 0;
        let groups = pair_column_groups(
            &ex,
            &ex.sources[0],
            TAG_LOCAL_VARIABLE,
            strategy,
            &columns,
            &mut polled,
        )
        .unwrap()
        .expect("two raw columns must use inline pairs");
        assert_eq!(polled, 4);
        assert_eq!(
            groups
                .iter()
                .map(|(ids, part)| ((graph.str(ids[0]), graph.str(ids[1])), *part))
                .collect::<Vec<_>>(),
            [
                (("z", "string"), (0, 2)),
                (("a", "int"), (1, 1)),
                (("z", "int"), (3, 1))
            ]
        );
        let rows = plan.rows(&ex, &Evaluator::new(&ex, &ex.params)).unwrap();
        assert_eq!(rows.len(), 6);
        for (source, chunk) in rows.as_chunks::<3>().0.iter().enumerate() {
            for (row, (first, weight)) in chunk.iter().zip([(0, 2), (1, 1), (3, 1)]) {
                assert_eq!(row_weight(row), weight);
                assert!(
                    matches!(row.get("n"), Some(Value::Node(n)) if n.id == first && n.source as usize == source)
                );
                assert_eq!(
                    QueryResult::graph_ids(row),
                    [ex.sources[source].id.as_ref()]
                );
            }
        }
        let actual = ex.execute(query, None).unwrap();
        assert_eq!(actual.columns, ["c", "t", "k"]);
        assert_eq!(actual.rows.len(), 3);
        for (row, (name, kind, count)) in
            actual
                .rows
                .iter()
                .zip([("z", "string", 4), ("a", "int", 2), ("z", "int", 2)])
        {
            assert!(matches!(row.get("c"), Some(Value::Str(v)) if v.as_ref() == name));
            assert!(matches!(row.get("t"), Some(Value::Str(v)) if v.as_ref() == kind));
            assert!(matches!(row.get("k"), Some(Value::Int(v)) if *v == count));
            assert_eq!(QueryResult::graph_ids(row), ["a", "b"]);
        }
        for unsupported in [
            Strategy::Whole,
            Strategy::Columns(0),
            Strategy::Columns(1),
            Strategy::Columns(7),
            Strategy::Columns(0x81),
            Strategy::Keys(3),
        ] {
            let mut polled = 7;
            assert!(pair_column_groups(
                &ex,
                &ex.sources[0],
                TAG_LOCAL_VARIABLE,
                unsupported,
                &columns,
                &mut polled
            )
            .unwrap()
            .is_none());
            assert_eq!(polled, 7);
        }
        // This fixture has no optional declared types; including that absent
        // key partition forces the pre-existing generic tuple sweep.
        // Compare identical partition rows and work charges, not the
        // unpartitioned executor's intentionally different per-node boundary.
        for limit in [1, 3, 100] {
            let parent = || {
                crate::engine::CancelToken::child_with_limits(
                    crate::engine::CancelToken::new(),
                    60_000,
                    limit,
                )
            };
            let left_parent = parent();
            let right_parent = parent();
            let fast = executor(&graph, &["a", "b"]).with_cancel(left_parent.clone());
            let slow = executor(&graph, &["a", "b"]).with_cancel(right_parent.clone());
            let (mut generic, _) = PartitionPlan::build(&slow, &clauses).unwrap();
            let Strategy::Columns(mask) = strategy else {
                panic!("expected raw columns")
            };
            for strategies in &mut generic.strategies {
                strategies[TAG_LOCAL_VARIABLE as usize] = Strategy::DeclaredKeys(mask);
            }
            let actual = plan.rows(&fast, &Evaluator::new(&fast, &fast.params));
            let expected = generic.rows(&slow, &Evaluator::new(&slow, &slow.params));
            assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
            assert_eq!(
                left_parent
                    .work
                    .as_ref()
                    .unwrap()
                    .consumed
                    .load(std::sync::atomic::Ordering::Relaxed),
                right_parent
                    .work
                    .as_ref()
                    .unwrap()
                    .consumed
                    .load(std::sync::atomic::Ordering::Relaxed)
            );
            assert_eq!(actual.is_ok(), limit == 100);
        }
        let cancelled = crate::engine::CancelToken::new();
        cancelled.cancel();
        let inherited = Arc::new(crate::engine::CancelToken {
            parent: Some(cancelled.clone()),
            ..crate::engine::CancelToken::default()
        });
        for token in [
            cancelled,
            inherited,
            crate::engine::CancelToken::with_timeout(0),
        ] {
            let checked = executor(&graph, &["a", "b"]).with_cancel(token.clone());
            let mut polled = 1023;
            let err = pair_column_groups(
                &checked,
                &checked.sources[0],
                TAG_LOCAL_VARIABLE,
                strategy,
                &columns,
                &mut polled,
            )
            .unwrap_err();
            assert_eq!(err.to_string(), token.check().unwrap_err().to_string());
            assert_eq!(polled, 1024);
        }
        drop((ex, graph));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scalar_column_sweep_preserves_cancellation_and_deadline_checks() {
        let Some(graph) = fixture() else { return };
        let cancelled = crate::engine::CancelToken::new();
        cancelled.cancel();
        for token in [cancelled, crate::engine::CancelToken::with_timeout(0)] {
            let ex = executor(&graph, &["a", "b"]).with_cancel(token.clone());
            let mut polled = 1023;
            let actual = scalar_column_groups(
                &ex,
                &ex.sources[0],
                TAG_CALL_SITE_NODE,
                Strategy::Columns(4),
                &tag_columns(TAG_CALL_SITE_NODE),
                &mut polled,
            )
            .unwrap_err();
            assert_eq!(actual.to_string(), token.error().unwrap().to_string());
            assert_eq!(polled, 1024);
        }
    }

    /// A column-level segment enumerates one row per distinct tuple of the columns
    /// it reads, and the WHERE consumes a following clause.
    #[test]
    fn a_column_level_segment_is_one_row_per_distinct_tuple() {
        let Some(graph) = fixture() else { return };
        let ex = executor(&graph, &["a"]);
        let q = "MATCH (n:CallSiteNode) WHERE n.callee_name = 'get' RETURN n.callee_class AS c, count(*) AS k";
        let clauses = crate::parser::parse(q).unwrap();
        let (plan, consumed) = PartitionPlan::build(&ex, &clauses).unwrap();
        assert_eq!(consumed, 2);
        assert!(matches!(
            plan.strategies[0][TAG_CALL_SITE_NODE as usize],
            Strategy::Columns(_)
        ));
        let ev = Evaluator::new(&ex, &ex.params);
        let rows = plan.rows(&ex, &ev).unwrap();
        let distinct = ex
            .execute(
                "MATCH (n:CallSiteNode) WHERE n.callee_name = 'get' RETURN DISTINCT n.callee_class AS c",
                None,
            )
            .unwrap();
        assert_eq!(rows.len(), distinct.rows.len());
        let total: i64 = rows.iter().map(row_weight).sum();
        let counted = ex
            .execute(
                "MATCH (n:CallSiteNode) WHERE n.callee_name = 'get' RETURN count(*) AS c",
                None,
            )
            .unwrap();
        assert_eq!(
            counted.rows[0].get("c").map(|v| format!("{v:?}")),
            Some(format!("{:?}", Value::Int(total)))
        );
    }
}

#[cfg(test)]
#[path = "partition_method_tests.rs"]
mod method_tests;
