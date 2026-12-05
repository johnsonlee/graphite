package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.graph.RelationshipEndpoint
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.graph.Graph

/** Evaluate a direct property's receiver once, including the ordinary-property fallback. */
internal inline fun isPropertyPresent(
    expression: CypherExpr,
    bindings: Map<String, Any?>,
    evaluate: (CypherExpr, Map<String, Any?>) -> Any?,
    resolveProperty: (Any?, String) -> Any?,
    graph: Graph?
): Boolean {
    if (expression !is CypherExpr.Property) return evaluate(expression, bindings) != null
    val receiver = evaluate(expression.expression, bindings)
    val property = expression.propertyName
    val declaredPresence = when (receiver) {
        is Node -> DeclaredTypeProperties.nodePropertyPresent(receiver, property, graph)
        is RelationshipEndpoint -> if (!propertyMayExist(receiver.type, property, crossGraph = false)) {
            receiver.checkFrame()
            false
        } else if (isDeclaredProperty(property)) {
            endpointDeclaredPresence(receiver, property, graph)
        } else null
        is QualifiedNode -> if (!propertyMayExist(receiver.endpoint.type, property, crossGraph = true)) {
            receiver.endpoint.checkFrame()
            false
        } else if (isDeclaredProperty(property)) {
            endpointDeclaredPresence(receiver.endpoint, property, receiver.graph)
        } else null
        is MethodValue -> {
            var kind = expression.declaredMethodKind
            if (kind == DeclaredTypeProperties.KIND_UNRESOLVED) {
                kind = methodPropertyKind(property)
                expression.declaredMethodKind = kind
            }
            DeclaredTypeProperties.methodPropertyPresent(receiver.method, kind, property, receiver.graph)
        }
        else -> null
    }
    return declaredPresence ?: (resolveProperty(receiver, property) != null)
}

private fun isDeclaredProperty(property: String) = property == GENERIC_TYPE_PROPERTY || property == TYPE_INFO_PROPERTY

/** Presence needs a declaration binding, not unrelated erased node values. Keep PRESENT's table validation. */
private fun endpointDeclaredPresence(endpoint: RelationshipEndpoint, property: String, graph: Graph?): Boolean? {
    if (!supportsDeclaredNodeProperties(endpoint.type)) return null
    val keys = endpoint.propertyKeys(emptyList(), listOf(property)) {
        if (DeclaredTypeProperties.nodePropertyPresent(endpoint.read(), property, graph) == true) listOf(property) else emptyList()
    }
    val present = property in keys
    if (present) graph?.declaredTypes()?.validate()
    return present
}
