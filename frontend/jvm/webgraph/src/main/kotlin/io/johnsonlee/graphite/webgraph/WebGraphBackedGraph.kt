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
import io.johnsonlee.graphite.graph.FactInventorySource
import io.johnsonlee.graphite.ir.CheckedFactInventorySource
import io.johnsonlee.graphite.ir.FactInventories
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphWorkBatchConsumer
import io.johnsonlee.graphite.graph.MethodPattern

/**
 * A [Graph] implementation backed by WebGraph's compressed adjacency structure.
 *
 * Edges are reconstructed on-the-fly from the BVGraph successor lists and a compact label map (8 bits per edge) instead of storing full
 * [Edge] objects. [ControlFlowEdge.comparison] data is stored in a separate map keyed by `(from << 32 | to)`.
 */
// The implementation exposes Graph's stable capability contract; private responsibilities remain small.
@Suppress("TooManyFunctions")
internal class WebGraphBackedGraph(nodes: EagerNodeStorage, edges: EagerEdgeStorage, sidecars: EagerGraphSidecars) :
    Graph, EnumValueIndexSource, FactInventorySource, CheckedFactInventorySource, GraphManifestCarrier,
    io.johnsonlee.graphite.graph.TypeHierarchyEntrySource,
    io.johnsonlee.graphite.graph.MethodGapAttestationSource {
    override var savedOrigin: SavedGraphOrigin? = null
    private val forward = edges.forward
    private val backward = edges.backward
    private val nodesById = nodes.nodesById
    private val nodeDataVersion = nodes.nodeDataVersion
    private val forwardLabels = edges.forwardLabels
    private val cumulativeOutdeg = edges.cumulativeOutdeg
    private val comparisonLookup = edges.comparisonLookup
    private val parallel = edges.parallel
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

    override fun edgeCount(): Long = forwardLabels.size.toLong() + parallel.size

    override fun outgoing(id: NodeId): Sequence<Edge> {
        val nodeIdx = id.value
        if (nodeIdx >= forward.numNodes()) return emptySequence()
        val reader = forward.copy()
        val succs = reader.successorArray(nodeIdx)
        val outdeg = reader.outdegree(nodeIdx)
        val labelStart = cumulativeOutdeg[nodeIdx]
        // A failed decode must terminate this iterator, even if the caller retries next().
        return sequence {
            for (i in 0 until outdeg) {
                val to = succs[i]
                val index = labelStart + i
                val label = forwardLabels[index].toInt() and BYTE_MASK
                val comparison = comparisonForEdge(label, nodeIdx, to, nodeDataVersion, comparisonLookup)
                val primary = NodeSerializer.decodeEdge(label, id, NodeId(to), comparison, nodeDataVersion)
                yieldAll(parallel.expand(index, primary))
            }
        }
    }

    override fun incoming(id: NodeId): Sequence<Edge> {
        val nodeIdx = id.value
        val backwardGraph = backward.value
        if (nodeIdx >= backwardGraph.numNodes()) return emptySequence()
        val reader = backwardGraph.copy()
        val preds = reader.successorArray(nodeIdx)
        val indeg = reader.outdegree(nodeIdx)
        return sequence {
            val labels = ForwardArcIndex(forward, cumulativeOutdeg)
            for (i in 0 until indeg) {
                val from = preds[i]
                val index = labels.find(from, nodeIdx)
                val label = forwardLabels[index].toInt() and BYTE_MASK
                val comparison = comparisonForEdge(label, from, nodeIdx, nodeDataVersion, comparisonLookup)
                val primary = NodeSerializer.decodeEdge(label, NodeId(from), NodeId(nodeIdx), comparison, nodeDataVersion)
                yieldAll(parallel.expand(index, primary))
            }
        }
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

    override fun factInventory(): ByteArray? = metadata.factInventory?.copyOf()

    // Check stored facts on first use. Eager graph loading still reads the original metadata and specialized records.
    private val checkedFacts = CheckedFactInventoryCache { work ->
        metadata.factInventory?.let { FactInventories.parse(it, work, nodesById::containsKey) }
    }
    private val evidenceBinding = sidecars.evidenceBinding

    // Whether the inventory holds the statement about the evidence this graph binds. Only a save asks.
    override fun methodGapsEnumerated(): Boolean =
        io.johnsonlee.graphite.ir.MethodGapEnumeration.names(metadata.factInventory) { evidenceBinding?.invoke() }

    // What the graph answers: the checked inventory, less a statement about evidence the graph does not bind. The bytes
    // above stay what the file holds.
    override fun checkedFactInventory(): FactInventory? = checkedFactInventory(null)

    override fun checkedFactInventory(work: GraphWorkBatchConsumer?): FactInventory? =
        checkedFacts.get(work)?.let { io.johnsonlee.graphite.ir.MethodGapEnumeration.projected(it) { evidenceBinding?.invoke() } }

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

    override fun supertypeEntry(typeName: String): Set<TypeDescriptor>? = metadata.supertypes[typeName]

    override fun subtypeEntry(typeName: String): Set<TypeDescriptor>? = metadata.subtypes[typeName]
}
