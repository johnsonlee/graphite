package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.EnumValueIndexSource
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphWorkConsumer
import io.johnsonlee.graphite.graph.MethodMetadataScanConsumer
import io.johnsonlee.graphite.graph.MethodPattern
import io.johnsonlee.graphite.graph.NodeIdCandidateLookup
import io.johnsonlee.graphite.graph.NodePropertyTextCandidates
import io.johnsonlee.graphite.graph.PersistedNodeIntegrity
import io.johnsonlee.graphite.graph.PreparedStringPropertyDisjunctionLookup
import io.johnsonlee.graphite.graph.ReleasableStringPropertyDisjunctionCache
import io.johnsonlee.graphite.graph.RetainedStringPropertyDisjunctionLookup
import io.johnsonlee.graphite.graph.StreamingMethodLookup
import io.johnsonlee.graphite.graph.StringPropertyDisjunctionDistinctProjection
import io.johnsonlee.graphite.graph.StringPropertyDisjunctionLookupStrategy
import io.johnsonlee.graphite.graph.StringPropertyDisjunctionProjection
import io.johnsonlee.graphite.graph.StringPropertyLookupOrder
import io.johnsonlee.graphite.graph.StringPropertyPredicate
import io.johnsonlee.graphite.graph.StringPropertyProjectionRow
import io.johnsonlee.graphite.graph.WorkAwareStreamingStringPropertyProjection
import io.johnsonlee.graphite.graph.WorkAwareStringPropertyDisjunctionAggregation
import io.johnsonlee.graphite.graph.WorkAwareStringPropertyDisjunctionLookup
import io.johnsonlee.graphite.graph.WorkAwareStringPropertyLookup
import io.johnsonlee.graphite.graph.WorkAwareTransformedStringPropertyLookup
import java.io.Closeable
import java.util.function.IntPredicate

/** A mapped graph facade whose capability processors share one context and cache lifetime. */
internal class MappedWebGraphBackedGraph private constructor(internal val context: MappedGraphContext) :
    Graph by context.graphCapabilities,
    PersistedNodeIntegrity,
    EnumValueIndexSource by context.graphCapabilities,
    NodePropertyTextCandidates by context.nodeCapabilities,
    NodeIdCandidateLookup by context.nodeCapabilities,
    StringPropertyLookupOrder by context.nodeCapabilities,
    StreamingMethodLookup by context.methodCapabilities,
    WorkAwareStringPropertyLookup by context.lookupCapabilities,
    WorkAwareTransformedStringPropertyLookup by context.lookupCapabilities,
    WorkAwareStringPropertyDisjunctionLookup by context.lookupCapabilities,
    PreparedStringPropertyDisjunctionLookup by context.lookupCapabilities,
    RetainedStringPropertyDisjunctionLookup by context.lookupCapabilities,
    StringPropertyDisjunctionLookupStrategy by context.lookupCapabilities,
    WorkAwareStringPropertyDisjunctionAggregation by context.projectionCapabilities,
    StringPropertyDisjunctionProjection by context.projectionCapabilities,
    WorkAwareStreamingStringPropertyProjection by context.projectionCapabilities,
    StringPropertyDisjunctionDistinctProjection by context.projectionCapabilities,
    ReleasableStringPropertyDisjunctionCache by context.cacheCapabilities,
    Closeable {
    internal constructor(
        nodes: MappedNodeStorage,
        edges: MappedEdgeStorage,
        sidecars: MappedGraphSidecars,
        indexes: MappedIndexFiles
    ) : this(MappedGraphContext(nodes, edges, sidecars, indexes))

    override fun <T : Node> checkedStringNodes(
        type: Class<T>, predicate: StringPropertyPredicate, limit: Int, work: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<T>? = context.lookupStringProperty(type, predicate, limit, work, check)

    override fun <T : Node> checkedStringNodes(
        type: Class<T>, predicates: List<StringPropertyPredicate>, limit: Int, work: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<T>? = context.lookupStringPropertyDisjunction(type, predicates, limit, work, check)

    override fun checkedStringRows(
        type: Class<out Node>, predicates: List<StringPropertyPredicate>, properties: List<String>, limit: Int,
        work: GraphWorkConsumer?, check: () -> Unit
    ): List<StringPropertyProjectionRow>? = context.projectStringPropertyDisjunction(type, predicates, properties, limit, work, check)

    override fun validateNodeMembers(type: Class<out Node>, check: () -> Unit) = context.verifyOccurrenceMembers(type, check)

    override fun checkedNodes(
        type: Class<out Node>, posting: IntPredicate?, inspected: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<Node> = context.checkedNodes(type, posting, inspected, check)

    override fun checkedNodeCount(type: Class<out Node>, check: () -> Unit): Long = context.checkedNodeCount(type, check)

    override fun checkedNode(id: NodeId, check: () -> Unit): Node? = context.node(id, check)

    override fun validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit) {
        context.validateNodeRecords(types, check)
    }

    override fun checkedColumnLayout(type: Class<out Node>, check: () -> Unit): Boolean = context.validateNodeRecords(setOf(type), check)

    override fun validateRelationshipRecords(sourceType: Class<out Node>, edgeTypes: Set<String>, incoming: Boolean, check: () -> Unit) {
        validateEdgeTargets(context.nodeTypeIndex.ids(sourceType), edgeTypes, incoming, check) { id ->
            val offset = context.physicalFrames(check).offset(id.value)
            integrity(offset >= 0) { "Stored relationship refers to absent node ${id.value}" }
            context.validateNodeFrame(offset, check)
        }
    }

    // Keep the concrete graph's non-null capability results visible to same-module callers.
    override fun nodeCount(type: Class<out Node>): Long = context.nodeCount(type)

    override fun edgeCount(): Long = context.edgeCount()

    override fun methodCount(): Long = context.methodCount()

    override fun methodSlice(pattern: MethodPattern, limit: Int): List<MethodDescriptor> = context.methodSlice(pattern, limit)

    override fun methodSlice(pattern: MethodPattern, limit: Int, scanConsumer: MethodMetadataScanConsumer): List<MethodDescriptor> =
        context.methodSlice(pattern, limit, scanConsumer)

    override fun memberAnnotationIndex(): Map<String, Map<String, Map<String, Any?>>> = context.memberAnnotationIndex()

    override fun preservation() = GraphFactSnapshots.preservation(this)

    override fun close() {
        try { context.close() } finally { GraphFactSnapshots.release(this) }
    }
}

internal fun MappedWebGraphBackedGraph.clearStringPropertyIndexes() = context.clearStringPropertyIndexes()

/**
 * Prepares the complete CallSite string search path before the graph is exposed to queries. A denied shared-memory reservation is a normal
 * fallback and leaves raw scans available.
 */
internal fun MappedWebGraphBackedGraph.prepareCallSiteStringIndex(
    workConsumer: GraphWorkConsumer = CALL_SITE_INDEX_PREPARATION_WORK_CONSUMER
): Boolean = context.prepareCallSiteStringIndex(workConsumer)

internal fun MappedWebGraphBackedGraph.persistPreparedCallSiteStringIndex(): Boolean = context.persistPreparedCallSiteStringIndex()
