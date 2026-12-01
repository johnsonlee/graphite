package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.graph.RelationshipEndpointSource
import io.johnsonlee.graphite.graph.RelationshipEndpoint
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.LegacyEdgeVocabulary
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.PersistedNodeIntegrity

/** A user-supplied lookup can miss. A stored edge that names a missing endpoint is corrupt. */
internal fun readQueryNode(graph: Graph, id: NodeId, referenced: Boolean, check: () -> Unit): Node? {
    if (graph !is PersistedNodeIntegrity) return graph.node(id)
    val node = graph.checkedNode(id, check)
    if (node == null && referenced) throw GraphIntegrityException("Stored relationship refers to absent node ${id.value}")
    return node
}

internal fun Graph.queryNodes(type: Class<out Node>, tracker: CypherWorkTracker?): Sequence<Node> =
    if (this is PersistedNodeIntegrity) checkedNodes(type) { tracker?.checkCancelled() } else nodes(type)

internal fun Graph.queryNodeCount(type: Class<out Node>, check: () -> Unit): Long? =
    if (this is PersistedNodeIntegrity) checkedNodeCount(type, check) else nodeCount(type)

internal fun Graph.hasQueryNodes(type: Class<out Node>, check: () -> Unit): Boolean? {
    (this as? PersistedNodeIntegrity)?.validateNodeMembers(type, check)
    return nodeCount(type)?.let { it > 0L }
}

/** Stored search indexes can exclude rows without decoding them. Validate the represented family on this source. */
internal fun Graph.checkIndexedNodes(type: Class<out Node>, tracker: CypherWorkTracker?): Boolean =
    (this as? PersistedNodeIntegrity)?.checkedColumnLayout(type) { tracker?.checkCancelled() } ?: true

internal fun matchesEdgeTypes(edge: Edge, types: List<String>): Boolean =
    types.isEmpty() || types.any { LegacyEdgeVocabulary.matches(edge, it) }

/** When a persisted arc is consumed, inspect its actual endpoint before applying residual predicates. */
internal fun Graph.persistedEndpoint(id: NodeId, tracker: CypherWorkTracker?): RelationshipEndpoint? = when (this) {
    is RelationshipEndpointSource -> endpoint(id) { tracker?.checkCancelled() }?.also(RelationshipEndpoint::checkFrame)
        ?: throw GraphIntegrityException("Stored relationship refers to absent node ${id.value}")
    is PersistedNodeIntegrity -> readQueryNode(this, id, referenced = true) { tracker?.checkCancelled() }?.asEndpoint()
    else -> null
}
