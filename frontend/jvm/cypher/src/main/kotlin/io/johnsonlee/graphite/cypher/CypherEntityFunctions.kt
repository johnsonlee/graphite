package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.graph.RelationshipEndpoint
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.LegacyEdgeVocabulary
import io.johnsonlee.graphite.core.Node

internal fun entityId(value: Any?): Any? =
    when (value) {
        is Node -> value.id.value
        is QualifiedNode -> value.endpoint.id.value
        is RelationshipEndpoint -> value.id.value
        else -> null
    }

internal fun elementId(value: Any?): String? =
    when (value) {
        // The complete identity: a bridge and its covariant override share a signature, never an element id.
        is MethodValue -> listOfNotNull(value.graphId, METHOD_LABEL, value.method.identity).joinToString(":")
        is QualifiedNode -> value.elementId
        is RelationshipEndpoint -> value.id.value.toString()
        is Node -> value.id.value.toString()
        else -> null
    }

internal fun graphId(value: Any?): String? =
    when (value) {
        is MethodValue -> value.graphId
        is QualifiedNode -> value.graphId
        is QualifiedEdge -> value.graphId
        is QualifiedPath -> value.graphId
        else -> null
    }

internal fun entityProperties(value: Any?): Map<String, Any?>? =
    when (value) {
        is MethodValue -> value.properties()
        is RelationshipEndpoint -> entityProperties(value.read())
        is Node -> NodePropertyAccessor.getAllProperties(value, null)
        is QualifiedNode ->
            NodePropertyAccessor.getAllProperties(value.node, value.graph) +
                mapOf(GRAPH_ID_PROPERTY to value.graphId, ELEMENT_ID_PROPERTY to value.elementId, QUALIFIED_ID_PROPERTY to value.elementId)
        else -> null
    }

internal fun entityKeys(value: Any?): List<String>? = dynamicPropertyKeys(value)

private val labelsByType = nodeLabelDescriptors.associate { it.type to it.labels }

internal fun entityLabels(value: Any?): List<String> =
    when (value) {
        is MethodValue -> listOf(METHOD_LABEL)
        is QualifiedNode -> labelsByType[value.endpoint.type].orEmpty().toList()
        is RelationshipEndpoint -> labelsByType[value.type].orEmpty().toList()
        is Node -> labelsByType[value.javaClass]?.toList().orEmpty()
        else -> emptyList()
    }

internal fun relationshipType(value: Any?): String? =
    when (value) {
        is QualifiedEdge -> relationshipType(value.edge)
        is Edge -> LegacyEdgeVocabulary.relationshipType(value)
        else -> null
    }
