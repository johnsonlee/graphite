package io.johnsonlee.graphite.cypher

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

private data class RelationshipRead(val source: Class<out Node>, val types: Set<String>, val incoming: Boolean)

internal fun validatePersistedRelationships(sources: List<CypherGraph>, clauses: List<CypherClause>, check: () -> Unit) {
    val readers = sources.mapNotNull { it.graph as? PersistedNodeIntegrity }
    if (readers.isEmpty()) return
    val domain = PersistedReadDomain()
    for (clause in clauses) {
        val patterns = when (clause) {
            is CypherClause.Match -> clause.patterns
            is CypherClause.Create -> clause.patterns
            else -> continue
        }
        patterns.filter { pattern ->
            pattern.elements.any { it is PatternElement.RelationshipPattern }
        }.forEach(domain::include)
    }
    for (reader in readers) domain.validate(reader, check)
}

private class PersistedReadDomain {
    private val nodes = linkedSetOf<Class<out Node>>()
    private val steps = linkedSetOf<RelationshipRead>()
    private var allKinds = false

    fun include(pattern: CypherPattern) {
        for ((index, part) in pattern.elements.withIndex()) {
            when (part) {
                is PatternElement.NodePattern -> {
                    if (part.labels.isEmpty()) allKinds = true
                    type(part)?.let(nodes::add)
                }
                is PatternElement.RelationshipPattern -> includeRelationship(pattern, index, part)
            }
        }
    }

    private fun includeRelationship(pattern: CypherPattern, index: Int, part: PatternElement.RelationshipPattern) {
        val intermediate = part.variableLength && (part.maxHops == null || part.maxHops > 1)
        if (intermediate) allKinds = true
        val zeroHops = part.variableLength && part.maxHops == 0
        val resolvable = part.types.isEmpty() || part.types.any { LegacyEdgeVocabulary.resolve(it) != null }
        if (zeroHops || !resolvable) return
        val left = type(pattern.elements.getOrNull(index - 1) as? PatternElement.NodePattern)
        val right = type(pattern.elements.getOrNull(index + 1) as? PatternElement.NodePattern)
        if (left != null && right != null) includeStep(part, left, right, intermediate)
    }

    private fun type(part: PatternElement.NodePattern?): Class<out Node>? =
        part?.takeIf { it.labels.none(MethodQueryExecutor::isMethodLabel) }?.let { resolveNodeClass(it.labels) }

    private fun includeStep(
        part: PatternElement.RelationshipPattern, left: Class<out Node>, right: Class<out Node>, intermediate: Boolean
    ) {
        val names = part.types.toSet()
        if (intermediate) {
            steps.add(RelationshipRead(Node::class.java, names, false))
            steps.add(RelationshipRead(Node::class.java, names, true))
        } else {
            if (part.direction != Direction.INCOMING) {
                steps.add(RelationshipRead(left, names, false))
                steps.add(RelationshipRead(right, names, true))
            }
            if (part.direction != Direction.OUTGOING) {
                steps.add(RelationshipRead(left, names, true))
                steps.add(RelationshipRead(right, names, false))
            }
        }
    }

    fun validate(reader: PersistedNodeIntegrity, check: () -> Unit) {
        if (allKinds || nodes.isNotEmpty()) reader.validateNodeRecords(nodes.takeUnless { allKinds }, check)
        for (step in steps) reader.validateRelationshipRecords(step.source, step.types, step.incoming, check)
    }
}
