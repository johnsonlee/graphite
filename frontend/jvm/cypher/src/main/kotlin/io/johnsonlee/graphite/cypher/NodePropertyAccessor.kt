package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.TypeEdge
import io.johnsonlee.graphite.graph.Graph
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap

/**
 * Resolves Cypher property names to actual values on Graphite nodes.
 *
 * What each kind of node answers (its properties, their order, its labels and the names a pattern may use for it) is defined once,
 * in `backend/storage/schema/projection.txt`, and generated for this engine and the Rust one (`GeneratedNodeProjection.kt`).
 */
object NodePropertyAccessor {
    private val propertyNamesByType = ConcurrentHashMap<Class<out Node>, List<String>>()

    private val declaredPropertyNamesByType = ConcurrentHashMap<Class<out Node>, List<String>>()

    internal fun getPropertyNames(node: Node, graph: Graph? = null): List<String> {
        val erased = erasedPropertyNames(node)
        return if (DeclaredTypeProperties.hasNodeProperties(node, graph)) {
            declaredPropertyNamesByType.computeIfAbsent(node.javaClass) {
                Collections.unmodifiableList(erased + DeclaredTypeProperties.nodePropertyNames)
            }
        } else {
            erased
        }
    }

    private fun erasedPropertyNames(node: Node): List<String> =
        if (node is AnnotationNode) {
            getAllProperties(node).keys.toList()
        } else {
            propertyNamesByType[node.javaClass]
                ?: propertyNamesByType.computeIfAbsent(node.javaClass) {
                    Collections.unmodifiableList(getAllProperties(node).keys.toList())
                }
        }

    private const val PROPERTY_ID = "id"
    private const val PROPERTY_TYPE = "type"

    /**
     * The erased property first: every read of a stored property, which is nearly every read, costs nothing beyond what it cost before
     * declared types existed. Only a name no node type stores (`generic_type`, `type_info`, or an absent one) reaches the declaration
     * binding, and those two are never stored, so the order changes no value.
     */
    fun getProperty(node: Node, property: String, graph: Graph?): Any? =
        getProperty(node, property)
            ?: if (DeclaredTypeProperties.isNodeProperty(node, property)) {
                DeclaredTypeProperties.nodeProperty(node, property, graph)
            } else {
                null
            }

    fun getProperty(node: Node, property: String): Any? {
        // Check global properties first (except PROPERTY_TYPE which is ambiguous)
        if (property == PROPERTY_ID) return node.id.value

        // The kind's own properties take precedence; the global `type` answers only where the kind has none of that name.
        return kindProperty(node, property)
            ?: when (property) {
                PROPERTY_TYPE -> nodeTypeName(node)
                else -> null
            }
    }

    fun nodeTypeName(node: Node): String = kindTypeName(node)

    /** Returns all properties of a node as a map. */
    fun getAllProperties(node: Node, graph: Graph?): Map<String, Any?> {
        val properties = getAllProperties(node)
        val declared = DeclaredTypeProperties.nodeProperties(node, graph)
        return if (declared.isEmpty()) properties else properties + declared
    }

    fun getAllProperties(node: Node): Map<String, Any?> = kindProperties(node)

    /**
     * Maps a Cypher label string to the corresponding Graphite [Node] subclass.
     *
     * Unknown labels resolve to `null`. Treating an unknown label as [Node] makes `MATCH (n:MissingLabel)` indistinguishable from `MATCH
     * (n)` and violates Cypher label semantics.
     */
    fun resolveNodeLabelOrNull(label: String): Class<out Node>? = NODE_TYPES_BY_PATTERN_NAME[label.lowercase()]

    /**
     * Resolve a known Graphite node label.
     *
     * Prefer [resolveNodeLabelOrNull] in query execution, where an unknown label means that the pattern has no candidates.
     */
    fun resolveNodeLabel(label: String): Class<out Node> = resolveNodeLabelOrNull(label) ?: Node::class.java

    /** Maps a Cypher relationship type string to the corresponding Graphite [Edge] subclass. */
    fun resolveEdgeType(type: String): Class<out Edge>? =
        when (type.uppercase()) {
            "DATAFLOW",
            "DATA_FLOW" -> DataFlowEdge::class.java
            "CALL" -> CallEdge::class.java
            "TYPE" -> TypeEdge::class.java
            "CONTROL_FLOW",
            "CONTROLFLOW" -> ControlFlowEdge::class.java
            "RESOURCE",
            "RESOURCE_OPEN",
            "RESOURCE_LOAD",
            "RESOURCE_BUNDLE_CANDIDATE",
            "RESOURCE_LOOKUP",
            "RESOURCE_KEYS" -> ResourceEdge::class.java
            else -> null
        }
}
