//! Abstraction over graph sources used by the expression evaluator.
//!
//! The executor implements this for one or many `graphite_storage::Graph`s.

use crate::value::{EdgeRef, MethodRef, NodeRef, SourceIdx, Value};
use indexmap::IndexMap;

pub trait GraphContext {
    /// Check explicit graph references when an expression accesses a bound value.
    /// Pure scalar values and contexts without persisted references need no work.
    fn validate_value_access(&self, _value: &Value) -> crate::CypherResult<()> {
        Ok(())
    }

    fn pattern_rows(
        &self,
        _pattern: &crate::ast::Pattern,
        _row: &IndexMap<String, Value>,
    ) -> crate::CypherResult<Vec<IndexMap<String, Value>>> {
        Err(crate::CypherError::NotImplemented(
            "pattern comprehensions require a graph executor".into(),
        ))
    }
    fn subquery_rows(
        &self,
        _clauses: &[crate::ast::Clause],
        _row: &IndexMap<String, Value>,
    ) -> crate::CypherResult<Vec<IndexMap<String, Value>>> {
        Err(crate::CypherError::NotImplemented(
            "correlated subqueries require a graph executor".into(),
        ))
    }
    /// Correlated existence using the production matcher's graph semantics.
    fn pattern_exists(
        &self,
        _pattern: &crate::ast::Pattern,
        _row: &IndexMap<String, Value>,
    ) -> crate::CypherResult<bool> {
        Err(crate::CypherError::NotImplemented(
            "pattern predicates require a graph executor".into(),
        ))
    }
    /// Query compatibility mode; external contexts preserve Graphite extensions by default.
    fn dialect(&self) -> crate::CypherDialect {
        crate::CypherDialect::Graphite
    }
    fn property_graph(&self) -> Option<&crate::property_graph::PropertyGraph> {
        None
    }
    /// Stable transaction/statement clock; callers may override for explicit query scopes.
    fn temporal_clock(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now()
    }
    /// Number of graph sources (1 for a single-graph executor).
    fn source_count(&self) -> usize;
    /// True when the executor runs in cross-graph mode (values become "qualified":
    /// `graphId`, `elementId`, `qualifiedId` are exposed and `$metadata.graphIds` provenance is tracked).
    fn is_cross_graph(&self) -> bool;
    /// Graph id string of a source (e.g. "orders").
    fn graph_id(&self, source: SourceIdx) -> &str;

    /// `NodePropertyAccessor.getProperty(node, key)` semantics, including the `id` and `type` fallbacks.
    /// Returns `Value::Null` when absent.
    fn node_property(&self, node: NodeRef, key: &str) -> Value;
    /// Resolve the explicit reference and read a bound property in one operation
    /// when the context can reuse the result of the reference check.
    fn try_bound_node_property(
        &self,
        _node: NodeRef,
        _key: &str,
    ) -> Option<crate::CypherResult<Value>> {
        None
    }
    /// Nullness with the same semantics as `node_property`. Contexts may avoid
    /// materialising values whose presence is known from declaration bindings.
    fn node_property_is_null(&self, node: NodeRef, key: &str) -> bool {
        self.node_property(node, key).is_null()
    }
    /// `getAllProperties(node)` — fixed per-type map including `id` (no `type`).
    fn node_properties(&self, node: NodeRef) -> IndexMap<String, Value>;
    /// Ordered property names, without requiring values to be materialised.
    fn node_keys(&self, node: NodeRef) -> Vec<String> {
        self.node_properties(node).into_keys().collect()
    }
    /// The map a node materialises to in a query result. This differs from
    /// `node_properties`: signatures are omitted and null-valued keys are dropped,
    /// matching `CypherExecutor.nodeToMap` and Gson's null handling.
    fn node_result_properties(&self, node: NodeRef) -> IndexMap<String, Value>;
    /// `node_result_properties` before null-valued keys are dropped, for `toString()`
    /// rendering, which shows them where JSON does not.
    fn node_display_properties(&self, node: NodeRef) -> IndexMap<String, Value>;
    /// `labels(n)` list, in Kotlin order (e.g. ["IntConstant","Constant"]).
    fn node_labels(&self, node: NodeRef) -> Vec<&'static str>;
    /// Concrete node type name (e.g. "CallSiteNode").
    fn node_type_name(&self, node: NodeRef) -> &'static str;

    /// Relationship property (`kind`, `virtual`, `dynamic`, `type`, `graphId`), else Null.
    fn rel_property(&self, rel: EdgeRef, key: &str) -> Value;
    /// The branch comparison a ControlFlowEdge carries, as (operator, comparand node id).
    /// `None` for every other family, and for a branch edge that records none.
    fn edge_comparison(&self, rel: EdgeRef) -> Option<(String, u32)>;
    /// `type(r)` string, e.g. "DATAFLOW".
    fn rel_type(&self, rel: EdgeRef) -> &'static str;

    /// Method virtual node properties: signature, class, name, parameter_types, return_type, graphId.
    fn method_property(&self, m: MethodRef, key: &str) -> Value;
    fn method_property_is_null(&self, m: MethodRef, key: &str) -> bool {
        self.method_property(m, key).is_null()
    }
    fn method_properties(&self, m: MethodRef) -> IndexMap<String, Value>;
    /// `method.signature`
    fn method_signature(&self, m: MethodRef) -> String;
    /// The complete method identity (`class.name` plus the JVM descriptor): what `elementId` and
    /// `qualifiedId` name a Method by, so a bridge and its covariant override never share one.
    fn method_identity(&self, m: MethodRef) -> String;

    /// `analysisStatus(x)`: for a Method, or a CallSite's callee, whether the graph holds
    /// everything the body produces (`ANALYZED`) or why not (`EXCLUDED_BY_SCOPE`,
    /// `EXTERNAL`, ...); null for any other value and for a graph without completeness
    /// evidence, where an absent edge cannot be told from an unread body.
    fn analysis_status(&self, _value: &Value) -> crate::CypherResult<Value> {
        Ok(Value::Null)
    }

    /// `dispatchGap(callSite)`: why a call on a function value dispatches to no body, or
    /// not only to the bodies the graph holds; null when its dispatch is complete or unknown.
    fn dispatch_gap(&self, _value: &Value) -> crate::CypherResult<Value> {
        Ok(Value::Null)
    }

    /// Whether DISTINCT currently means "the first occurrence of each row, as it is": no
    /// merging of the graphs later duplicates came from, so a scan may stop once it has the
    /// rows it was asked for. True only while the engine reads a branch of a deduplicating
    /// UNION to which it added the DISTINCT itself; a DISTINCT the query wrote keeps its
    /// provenance.
    fn first_occurrence_distinct(&self) -> bool {
        false
    }

    /// Cancellation / timeout polling hook; returns Err when cancelled.
    fn check_cancelled(&self) -> crate::CypherResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Expr;
    use crate::eval::Evaluator;
    use std::cell::Cell;

    struct DynamicContext {
        reads: Cell<usize>,
    }

    // An external context keeps its ordinary property semantics through the
    // default hooks, including annotation values with generic-looking names.
    impl GraphContext for DynamicContext {
        fn source_count(&self) -> usize {
            1
        }
        fn is_cross_graph(&self) -> bool {
            false
        }
        fn graph_id(&self, _: SourceIdx) -> &str {
            "test"
        }
        fn node_property(&self, _: NodeRef, key: &str) -> Value {
            self.reads.set(self.reads.get() + 1);
            match key {
                "generic_type" => Value::str("dynamic annotation value"),
                _ => Value::Null,
            }
        }
        fn node_properties(&self, _: NodeRef) -> IndexMap<String, Value> {
            unreachable!()
        }
        fn node_result_properties(&self, _: NodeRef) -> IndexMap<String, Value> {
            unreachable!()
        }
        fn node_display_properties(&self, _: NodeRef) -> IndexMap<String, Value> {
            unreachable!()
        }
        fn node_labels(&self, _: NodeRef) -> Vec<&'static str> {
            vec!["AnnotationNode"]
        }
        fn node_type_name(&self, _: NodeRef) -> &'static str {
            "AnnotationNode"
        }
        fn rel_property(&self, _: EdgeRef, _: &str) -> Value {
            unreachable!()
        }
        fn edge_comparison(&self, _: EdgeRef) -> Option<(String, u32)> {
            unreachable!()
        }
        fn rel_type(&self, _: EdgeRef) -> &'static str {
            unreachable!()
        }
        fn method_property(&self, _: MethodRef, _: &str) -> Value {
            self.reads.set(self.reads.get() + 1);
            Value::list(vec![])
        }
        fn method_properties(&self, _: MethodRef) -> IndexMap<String, Value> {
            unreachable!()
        }
        fn method_signature(&self, _: MethodRef) -> String {
            unreachable!()
        }
        fn method_identity(&self, _: MethodRef) -> String {
            unreachable!()
        }
    }

    #[test]
    fn default_presence_hooks_preserve_dynamic_values_and_read_once() {
        let ctx = DynamicContext {
            reads: Cell::new(0),
        };
        let params = IndexMap::new();
        let evaluator = Evaluator::new(&ctx, &params);
        for (base, key, expected_null) in [
            (
                Value::Node(NodeRef { source: 0, id: 1 }),
                "generic_type",
                false,
            ),
            (Value::Node(NodeRef { source: 0, id: 1 }), "type_info", true),
            (
                Value::Method(MethodRef {
                    source: 0,
                    index: 0,
                }),
                "type_parameters",
                false,
            ),
        ] {
            let row = IndexMap::from([("value".into(), base)]);
            let property = Expr::Property {
                expr: Box::new(Expr::Variable("value".into())),
                key: key.into(),
            };
            let before = ctx.reads.get();
            assert_eq!(
                evaluator
                    .eval(&Expr::IsNull(Box::new(property.clone())), &row)
                    .unwrap()
                    .as_bool(),
                Some(expected_null)
            );
            assert_eq!(ctx.reads.get(), before + 1);
            assert_eq!(
                evaluator
                    .eval(&Expr::IsNotNull(Box::new(property)), &row)
                    .unwrap()
                    .as_bool(),
                Some(!expected_null)
            );
            assert_eq!(ctx.reads.get(), before + 2);
        }
    }
}
