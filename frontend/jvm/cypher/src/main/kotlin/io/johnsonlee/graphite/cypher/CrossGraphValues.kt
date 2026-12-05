package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.graph.RelationshipEndpoint
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.graph.Graph

internal const val INTERNAL_PROVENANCE_KEY = "\u0000graphite.graphIds"
const val RESULT_METADATA_KEY = "\$metadata"
const val RESULT_GRAPH_IDS_KEY = "graphIds"
internal const val METHOD_LABEL = "Method"
internal const val METHOD_SIGNATURE_PROPERTY = "signature"
internal const val METHOD_CLASS_PROPERTY = "class"
internal const val METHOD_NAME_PROPERTY = "name"
internal const val METHOD_PARAMETER_TYPES_PROPERTY = "parameter_types"
internal const val METHOD_RETURN_TYPE_PROPERTY = "return_type"

/**
 * A graph participating in a cross-graph query.
 *
 * [id] is the stable namespace for every graph-local node and edge identity.
 */
data class CypherGraph(
    val id: String,
    val graph: Graph
)

/** Virtual node backed by the method metadata index rather than the graph node store. */
internal data class MethodValue(
    val graphId: String?,
    val method: MethodDescriptor,
    val graph: Graph? = null
) {
    fun property(name: String): Any? = when (name) {
        METHOD_SIGNATURE_PROPERTY -> method.signature
        METHOD_CLASS_PROPERTY -> method.declaringClass.className
        METHOD_NAME_PROPERTY -> method.name
        METHOD_PARAMETER_TYPES_PROPERTY -> method.parameterTypes.map { it.className }
        METHOD_RETURN_TYPE_PROPERTY -> method.returnType.className
        GRAPH_ID_PROPERTY -> graphId
        else -> DeclaredTypeProperties.methodProperty(method, name, graph)
    }

    override fun equals(other: Any?): Boolean =
        other is MethodValue && graphId == other.graphId && method == other.method

    override fun hashCode(): Int = 31 * (graphId?.hashCode() ?: 0) + method.hashCode()

    fun properties(): Map<String, Any?> = linkedMapOf<String, Any?>(
        METHOD_SIGNATURE_PROPERTY to method.signature,
        METHOD_CLASS_PROPERTY to method.declaringClass.className,
        METHOD_NAME_PROPERTY to method.name,
        METHOD_PARAMETER_TYPES_PROPERTY to method.parameterTypes.map { it.className },
        METHOD_RETURN_TYPE_PROPERTY to method.returnType.className
    ).apply {
        putAll(DeclaredTypeProperties.methodProperties(method, graph))
        if (graphId != null) put(GRAPH_ID_PROPERTY, graphId)
    }
}

internal fun RelationshipEndpoint.property(name: String, graph: Graph?): Any? = when {
    name == "id" -> id.value
    !propertyMayExist(type, name, crossGraph = false) -> {
        checkFrame()
        null
    }
    else -> property(name) { NodePropertyAccessor.getProperty(read(), name, graph) }
}

/** A node value whose identity is qualified by its owning graph. */
internal class QualifiedNode(
    val graphId: String,
    val graph: Graph,
    val endpoint: RelationshipEndpoint
) {
    constructor(graphId: String, graph: Graph, node: Node) : this(graphId, graph, node.asEndpoint())

    val node: Node get() = endpoint.read()
    val elementId: String get() = "$graphId:${endpoint.id.value}"

    fun property(name: String): Any? = when (name) {
        GRAPH_ID_PROPERTY -> graphId
        ELEMENT_ID_PROPERTY, QUALIFIED_ID_PROPERTY -> elementId
        else -> endpoint.property(name, graph)
    }

    override fun equals(other: Any?): Boolean =
        other is QualifiedNode && graphId == other.graphId && endpoint.id == other.endpoint.id

    override fun hashCode(): Int = 31 * graphId.hashCode() + endpoint.id.hashCode()
    override fun toString(): String = "QualifiedNode(graphId=$graphId, graph=$graph, node=$node)"
}

/** An edge value whose endpoints live in the same named graph. */
internal data class QualifiedEdge(
    val graphId: String,
    val graph: Graph,
    val edge: Edge
) {
    override fun equals(other: Any?): Boolean =
        other is QualifiedEdge && graphId == other.graphId && edge == other.edge

    override fun hashCode(): Int = 31 * graphId.hashCode() + edge.hashCode()
}

/** A variable-length path that retains the graph namespace of its elements. */
internal data class QualifiedPath(
    val graphId: String,
    val nodes: List<QualifiedNode>,
    val edges: List<QualifiedEdge>
)

internal fun Node.asEndpoint(): RelationshipEndpoint = object : RelationshipEndpoint {
    override val id = this@asEndpoint.id
    override val type = this@asEndpoint.javaClass
    override fun checkFrame() = Unit
    override fun read() = this@asEndpoint
}

internal fun nodeType(value: Any?): Class<out Node>? = when (value) {
    is RelationshipEndpoint -> value.type
    is QualifiedNode -> value.endpoint.type
    is Node -> value.javaClass
    else -> null
}

internal fun nodeValue(value: Any?): Node? = when (value) {
    is RelationshipEndpoint -> value.read()
    is Node -> value
    is QualifiedNode -> value.node
    else -> null
}

internal fun edgeValue(value: Any?): Edge? = when (value) {
    is Edge -> value
    is QualifiedEdge -> value.edge
    else -> null
}

/** Keep path functions on the same bindings as the MATCH; public Path.nodes still yields decoded nodes. */
internal class BoundPathNodes(val bindings: List<Any>) : AbstractList<Node>() {
    override val size get() = bindings.size
    override fun get(index: Int): Node = requireNotNull(nodeValue(bindings[index]))
}

internal fun PathFinder.Path.nodeBindings(): List<Any> = (nodes as? BoundPathNodes)?.bindings ?: nodes
