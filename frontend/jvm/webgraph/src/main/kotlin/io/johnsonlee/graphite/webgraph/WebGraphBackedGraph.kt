package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchScope
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.LocalDefinition
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.ClassOverview
import io.johnsonlee.graphite.graph.DeclaredTypeTable
import io.johnsonlee.graphite.graph.EnumValueIndexSource
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphWorkConsumer
import io.johnsonlee.graphite.graph.MethodPattern
import io.johnsonlee.graphite.graph.PersistedNodeIntegrity
import java.util.function.IntPredicate

/**
 * A [Graph] implementation backed by WebGraph's compressed adjacency structure.
 *
 * Edges are reconstructed on-the-fly from the BVGraph successor lists and a compact label map (8 bits per edge) instead of storing full
 * [Edge] objects. [ControlFlowEdge.comparison] data is stored in a separate map keyed by `(from << 32 | to)`.
 */
// The implementation exposes Graph's stable capability contract; private responsibilities remain small.
@Suppress("TooManyFunctions")
internal class WebGraphBackedGraph(nodes: EagerNodeStorage, edges: EagerEdgeStorage, sidecars: EagerGraphSidecars) :
    Graph, EnumValueIndexSource, PersistedNodeIntegrity, java.io.Closeable {
    // Eager loading validates every physical record before publishing this graph.
    override fun validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit) = check()

    override fun validateRelationshipRecords(sourceType: Class<out Node>, edgeTypes: Set<String>, incoming: Boolean, check: () -> Unit) {
        validateEdgeTargets(nodes(sourceType).map { it.id.value }, edgeTypes, incoming, check) { id ->
            integrity(nodesById.containsKey(id.value)) { "Stored relationship refers to absent node ${id.value}" }
        }
    }

    override fun validateNodeMembers(type: Class<out Node>, check: () -> Unit) = check()

    override fun checkedNodes(
        type: Class<out Node>, posting: IntPredicate?, inspected: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<Node> =
        nodes(type).filter { node -> inspected?.consume(); posting?.test(node.id.value) != false }.onEach { check() }

    override fun checkedNodeCount(type: Class<out Node>, check: () -> Unit): Long {
        check()
        return nodeCount(type)
    }

    override fun checkedNode(id: NodeId, check: () -> Unit): Node? {
        check()
        return node(id)
    }

    override fun preservation() = GraphFactSnapshots.preservation(this)

    override fun close() = GraphFactSnapshots.release(this)

    private val forward = edges.forward
    private val backward = edges.backward
    private val nodesById = nodes.nodesById
    private val nodeDataVersion = nodes.nodeDataVersion
    private val forwardLabels = edges.forwardLabels
    private val cumulativeOutdeg = edges.cumulativeOutdeg
    private val comparisonLookup = edges.comparisonLookup
    private val metadata = sidecars.metadata
    private val classOverviewProvider = sidecars.classOverviewProvider
    override val resources = sidecars.resources
    private val branchDefinitions = sidecars.branchDefinitions
    private val declaredTypeTable = sidecars.declaredTypeTable
    private val analysisCompleteness = sidecars.analysisCompleteness

    /** Pre-computed index: concrete node class -> list of nodes of that class. */
    private val nodesByType: Map<Class<out Node>, List<Node>> = nodesById.values.groupBy { it::class.java }

    // Lazy branch scope materialization
    private val branchScopeIndex: Map<Int, List<BranchScope>> by lazy {
        val sidecar = branchDefinitions.value.scopes
        metadata.branchScopes.mapIndexed { index, raw -> raw.toBranchScope(sidecar.getOrNull(index)) }.groupBy { it.conditionNodeId.value }
    }

    private val localDefinitionIndex: Map<NodeId, List<LocalDefinition>> by lazy {
        BranchScope.unpackDefinitionTable(branchDefinitions.value.locals)
    }

    override fun declaredTypes(): DeclaredTypeTable = declaredTypeTable.value

    override fun localDefinitions(): Map<NodeId, List<LocalDefinition>> = localDefinitionIndex

    override fun node(id: NodeId): Node? = nodesById[id.value]

    @Suppress("UNCHECKED_CAST")
    override fun <T : Node> nodes(type: Class<T>): Sequence<T> {
        // Fast path: exact type match
        nodesByType[type]?.let {
            return (it as List<T>).asSequence()
        }
        // Slow path: supertype match
        return nodesByType.entries.asSequence().filter { type.isAssignableFrom(it.key) }.flatMap { it.value.asSequence() } as Sequence<T>
    }

    override fun nodeCount(type: Class<out Node>): Long =
        nodesByType[type]?.size?.toLong()
            ?: nodesByType.entries.asSequence().filter { type.isAssignableFrom(it.key) }.sumOf { it.value.size.toLong() }

    override fun edgeCount(): Long = forwardLabels.size.toLong()

    override fun outgoing(id: NodeId): Sequence<Edge> {
        val nodeIdx = id.value
        if (nodeIdx >= forward.numNodes()) return emptySequence()
        val succs = forward.successorArray(nodeIdx)
        val outdeg = forward.outdegree(nodeIdx)
        val labelStart = cumulativeOutdeg[nodeIdx]
        return (0 until outdeg).asSequence().map { i ->
            val to = succs[i]
            val label = forwardLabels[labelStart + i].toInt() and BYTE_MASK
            val comparison = comparisonForEdge(label, nodeIdx, to, nodeDataVersion, comparisonLookup)
            NodeSerializer.decodeEdge(label, NodeId(nodeIdx), NodeId(to), comparison, nodeDataVersion)
        }
    }

    override fun incoming(id: NodeId): Sequence<Edge> {
        val nodeIdx = id.value
        val backwardGraph = backward.value
        if (nodeIdx >= backwardGraph.numNodes()) return emptySequence()
        val preds = backwardGraph.successorArray(nodeIdx)
        val indeg = backwardGraph.outdegree(nodeIdx)
        return (0 until indeg).asSequence().map { i ->
            val from = preds[i]
            val label = lookupForwardLabel(from, nodeIdx)
            val comparison = comparisonForEdge(label, from, nodeIdx, nodeDataVersion, comparisonLookup)
            NodeSerializer.decodeEdge(label, NodeId(from), NodeId(nodeIdx), comparison, nodeDataVersion)
        }
    }

    private fun lookupForwardLabel(from: Int, to: Int): Int {
        val succs = forward.successorArray(from)
        val outdeg = forward.outdegree(from)
        val pos = java.util.Arrays.binarySearch(succs, 0, outdeg, to)
        return if (pos >= 0) forwardLabels[cumulativeOutdeg[from] + pos].toInt() and BYTE_MASK else 0
    }

    @Suppress("UNCHECKED_CAST")
    override fun <T : Edge> outgoing(id: NodeId, type: Class<T>): Sequence<T> = outgoing(id).filter { type.isInstance(it) } as Sequence<T>

    @Suppress("UNCHECKED_CAST")
    override fun <T : Edge> incoming(id: NodeId, type: Class<T>): Sequence<T> = incoming(id).filter { type.isInstance(it) } as Sequence<T>

    override fun callSites(methodPattern: MethodPattern): Sequence<CallSiteNode> =
        nodes(CallSiteNode::class.java).filter { methodPattern.matches(it.callee) }

    override fun supertypes(type: TypeDescriptor): Sequence<TypeDescriptor> =
        metadata.supertypes[type.className]?.asSequence() ?: emptySequence()

    override fun subtypes(type: TypeDescriptor): Sequence<TypeDescriptor> =
        metadata.subtypes[type.className]?.asSequence() ?: emptySequence()

    override fun methods(pattern: MethodPattern): Sequence<MethodDescriptor> =
        metadata.methods.values.asSequence().filter { pattern.matches(it) }

    override fun methodCount(): Long = metadata.methods.size.toLong()

    override fun methodSlice(pattern: MethodPattern, limit: Int): List<MethodDescriptor> =
        methods(pattern).take(limit.coerceAtLeast(0)).toList()

    override fun enumValues(enumClass: String, enumName: String): List<Any?>? = metadata.enumValues["$enumClass#$enumName"]

    override fun enumValueIndex(): Map<String, List<Any?>> = metadata.enumValues

    override fun memberAnnotations(className: String, memberName: String): Map<String, Map<String, Any?>> =
        metadata.memberAnnotations["$className#$memberName"] ?: emptyMap()

    override fun memberAnnotationIndex(): Map<String, Map<String, Map<String, Any?>>> = metadata.memberAnnotations

    override fun classOrigin(className: String): String? = metadata.classOrigins[className]

    override fun classOrigins(): Map<String, String> = metadata.classOrigins

    override fun syntheticIdentity(member: String): String? = metadata.syntheticIdentities[member]

    override fun syntheticIdentities(): Map<String, String> = metadata.syntheticIdentities

    override fun artifactDependencies(): Map<String, Map<String, Int>> = metadata.artifactDependencies

    override fun classOverview(limit: Int): ClassOverview? = classOverviewProvider(limit)

    override fun hasMethod(method: MethodDescriptor): Boolean = metadata.methods.containsKey(method.identity)

    override fun analysisCompleteness(): AnalysisCompleteness? = analysisCompleteness.value

    override fun branchScopes(): Sequence<BranchScope> = branchScopeIndex.values.asSequence().flatMap { it.asSequence() }

    override fun branchScopesFor(conditionNodeId: NodeId): Sequence<BranchScope> =
        branchScopeIndex[conditionNodeId.value]?.asSequence() ?: emptySequence()

    override fun typeHierarchyTypes(): Set<String> = metadata.supertypes.keys + metadata.subtypes.keys
}
