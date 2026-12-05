package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.graph.RelationshipEndpoint
import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.graph.Graph
import java.util.Collections
import java.util.LinkedHashMap
import java.util.concurrent.ConcurrentHashMap

private const val MAX_DYNAMIC_PROPERTY_PLANS = 256
private const val PLAN_CACHE_LOAD_FACTOR = 0.75f
private val methodPropertyNames =
    Collections.unmodifiableList(
        listOf(
            METHOD_SIGNATURE_PROPERTY,
            METHOD_CLASS_PROPERTY,
            METHOD_NAME_PROPERTY,
            METHOD_PARAMETER_TYPES_PROPERTY,
            METHOD_RETURN_TYPE_PROPERTY))
private val qualifiedMethodPropertyNames = Collections.unmodifiableList(methodPropertyNames + GRAPH_ID_PROPERTY)
private val declaredMethodPropertyNames = Collections.unmodifiableList(methodPropertyNames + DeclaredTypeProperties.methodPropertyNames)
private val qualifiedDeclaredMethodPropertyNames = Collections.unmodifiableList(declaredMethodPropertyNames + GRAPH_ID_PROPERTY)
private val graphPropertyNames = listOf(GRAPH_ID_PROPERTY, ELEMENT_ID_PROPERTY, QUALIFIED_ID_PROPERTY)
private val qualifiedNodePropertyNames = ConcurrentHashMap<List<String>, List<String>>()

/** The same ordered keys as properties(), without materializing static property values. */
internal fun dynamicPropertyKeys(value: Any?, graph: Graph? = null): List<String>? =
    when (value) {
        is Map<*, *> -> value.keys.filterIsInstance<String>()
        is MethodValue ->
            if (DeclaredTypeProperties.hasMethodProperties(value.method, value.graph)) {
                if (value.graphId == null) declaredMethodPropertyNames else qualifiedDeclaredMethodPropertyNames
            } else {
                if (value.graphId == null) methodPropertyNames else qualifiedMethodPropertyNames
            }
        is RelationshipEndpoint -> endpointPropertyKeys(value, graph)
        is Node -> NodePropertyAccessor.getPropertyNames(value, graph)
        is QualifiedNode -> {
            val names = endpointPropertyKeys(value.endpoint, value.graph)
            if (value.endpoint.type == AnnotationNode::class.java) {
                // Annotation values can override metadata keys without changing their position.
                (names + graphPropertyNames).distinct()
            } else {
                qualifiedNodePropertyNames.computeIfAbsent(names) { Collections.unmodifiableList(it + graphPropertyNames) }
            }
        }
        else -> null
    }

private fun endpointPropertyKeys(endpoint: RelationshipEndpoint, graph: Graph?): List<String> {
    val fixed = publicNodePropertyNames(endpoint.type) ?: return NodePropertyAccessor.getPropertyNames(endpoint.read(), graph)
    return endpoint.propertyKeys(fixed, DeclaredTypeProperties.nodePropertyNames) {
        NodePropertyAccessor.getPropertyNames(endpoint.read(), graph)
    }
}

internal class DynamicPropertyContainsPlan private constructor(val nodeVariable: String, val keyVariable: String, val term: CypherExpr) {
    fun evaluate(
        target: Any,
        expected: Any?,
        resolveProperty: (Any?, String) -> Any?,
        checkCancelled: (() -> Unit)?,
        graph: Graph? = null
    ): Boolean? {
        val names = requireNotNull(dynamicPropertyKeys(target, graph))
        val text = expected as? String
        var matched = false
        var unknown = false
        checkCancelled?.invoke()
        for (name in names) {
            checkCancelled?.invoke()
            // Deliberately read the accessor rather than properties()[name]: annotation
            // overrides and global properties can make those values differ.
            val value = resolveProperty(target, name)?.toString()
            if (value == null || text == null) unknown = true else if (value.contains(text)) matched = true
        }
        checkCancelled?.invoke()
        return when {
            matched -> true
            unknown -> null
            else -> false
        }
    }

    companion object {
        fun compile(expression: CypherExpr.PredicateFunction): DynamicPropertyContainsPlan? =
            keysNode(expression)?.let { node ->
                containsTerm(expression, node)?.let { DynamicPropertyContainsPlan(node.name, expression.variable, it) }
            }

        private fun keysNode(expression: CypherExpr.PredicateFunction): CypherExpr.Variable? {
            val keys =
                (expression.listExpr as? CypherExpr.FunctionCall)?.takeIf {
                    expression.name.equals("any", ignoreCase = true) && !it.distinct && it.name.equals("keys", ignoreCase = true)
                }
            return (keys?.args?.singleOrNull() as? CypherExpr.Variable)?.takeIf { it.name != expression.variable }
        }

        private fun containsTerm(expression: CypherExpr.PredicateFunction, node: CypherExpr.Variable): CypherExpr? {
            val predicate = expression.predicate as? CypherExpr.StringOp
            return if (predicate?.op == "CONTAINS" &&
                isConstantTerm(predicate.right) &&
                readsDynamicKey(predicate.left, node, expression.variable))
                predicate.right
            else null
        }

        private fun isConstantTerm(expression: CypherExpr): Boolean = expression is CypherExpr.Literal || expression is CypherExpr.Parameter

        private fun readsDynamicKey(expression: CypherExpr, node: CypherExpr.Variable, keyVariable: String): Boolean {
            val conversion =
                (expression as? CypherExpr.FunctionCall)?.takeIf { !it.distinct && it.name.equals("toString", ignoreCase = true) }
            val subscript = conversion?.args?.singleOrNull() as? CypherExpr.Subscript
            return subscript?.expression == node && subscript.index == CypherExpr.Variable(keyVariable)
        }
    }
}

/** Cache unsupported shapes too, so an ordinary predicate is not recompiled for every row. */
internal class DynamicPropertyContainsCache {
    private val plans =
        object :
            LinkedHashMap<CypherExpr.PredicateFunction, DynamicPropertyContainsPlan?>(
                MAX_DYNAMIC_PROPERTY_PLANS, PLAN_CACHE_LOAD_FACTOR, true) {
            override fun removeEldestEntry(
                eldest: MutableMap.MutableEntry<CypherExpr.PredicateFunction, DynamicPropertyContainsPlan?>?
            ): Boolean = size > MAX_DYNAMIC_PROPERTY_PLANS
        }

    fun get(expression: CypherExpr.PredicateFunction): DynamicPropertyContainsPlan? =
        synchronized(plans) {
            if (!plans.containsKey(expression)) plans[expression] = DynamicPropertyContainsPlan.compile(expression)
            plans[expression]
        }
}
