package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.checkThreadInterrupted
import io.johnsonlee.graphite.graph.GraphWorkConsumer
import io.johnsonlee.graphite.graph.propertyTextFragment
import java.util.concurrent.CancellationException
import java.util.function.IntPredicate

internal fun MappedGraphContext.node(id: NodeId, check: () -> Unit = {}): Node? {
    check()
    val nodeId = id.value
    if (nodeId < 0 || nodeId >= nodeOffsets.size) return null
    return nodeOffsets.offset(nodeId).takeUnless { it == -1L }?.let { readNodeAt(it, check, nodeId) }
}

@Suppress("UNCHECKED_CAST")
internal fun <T : Node> MappedGraphContext.nodes(type: Class<T>): Sequence<T> {
    return nodeTypeIndex.ids(type).mapNotNull { node(NodeId(it)) as? T }
}

internal fun MappedGraphContext.nodeCount(type: Class<out Node>): Long = nodeTypeIndex.count(type)

internal fun <T : Node> MappedGraphContext.nodesMatchingId(
    type: Class<T>,
    predicate: IntPredicate,
    workConsumer: GraphWorkConsumer?
): Sequence<T> = sequence {
    val ids = nodeTypeIndex.idIterator(type)
    var inspected = 0
    while (ids.hasNext()) {
        if ((inspected++ and NODE_ID_SCAN_CANCELLATION_MASK) == 0) {
            checkThreadInterrupted { CancellationException("Node ID candidate scan interrupted") }
        }
        val id = ids.nextInt()
        workConsumer?.consume()
        if (predicate.test(id)) {
            node(NodeId(id))?.takeIf(type::isInstance)?.let { yield(type.cast(it)) }
        }
    }
}

internal fun <T : Node> MappedGraphContext.propertyTextCandidates(
    type: Class<T>,
    fragment: String,
    workConsumer: GraphWorkConsumer?
): Sequence<T>? = propertyTextCandidates(type, listOf(fragment), workConsumer)

internal fun <T : Node> MappedGraphContext.propertyTextCandidates(
    type: Class<T>,
    fragments: List<String>,
    workConsumer: GraphWorkConsumer?
): Sequence<T>? {
    val invalidShape = fragments.isEmpty() || fragments.size > 2 || fragments.distinct().size != fragments.size
    if (invalidShape || fragments.any { propertyTextFragment(it) != it }) return null
    return MappedPropertyTextCandidates(mappedNodeData, nodeOffsets, nodeTypeIndex, stringTable, declaredTypeTable.value)
        .ids(type, fragments, workConsumer)
        .mapNotNull { nodeId -> node(NodeId(nodeId))?.takeIf(type::isInstance)?.let(type::cast) }
}

internal inline fun MappedGraphContext.forEachRawCallSiteStringIds(
    workConsumer: GraphWorkConsumer?,
    action: (Int, Int, Int, Int, Int) -> Unit
) {
    val accounting = BufferedGraphWorkConsumer(workConsumer)
    var index = 0
    try {
        for (nodeId in nodeTypeIndex.ids(CallSiteNode::class.java)) {
            if ((index++ and RAW_SCAN_INTERRUPTION_POLL_MASK) == 0) {
                checkThreadInterrupted { CancellationException("Mapped CallSite string index build interrupted") }
            }
            accounting.consume()
            withRawCallSiteStringIds(nodeId) { callerClass, callerName, calleeClass, calleeName ->
                action(nodeId, callerClass, callerName, calleeClass, calleeName)
            }
        }
    } finally {
        accounting.flush()
    }
}

internal inline fun MappedGraphContext.withRawCallSiteStringIds(nodeId: Int, action: (Int, Int, Int, Int) -> Unit) {
    validatePostingFrame(nodeId) {
        checkThreadInterrupted { CancellationException(MAPPED_STRING_PROPERTY_SCAN_INTERRUPTED) }
    }
    val fields = nodeOffsets.offset(nodeId).toInt() + NODE_HEADER_BYTES
    val callerParameters = mappedNodeData.getInt(fields + 2 * Int.SIZE_BYTES)
    val calleeFields = fields + (METHOD_DESCRIPTOR_FIXED_INTS + callerParameters) * Int.SIZE_BYTES
    action(
        mappedNodeData.getInt(fields),
        mappedNodeData.getInt(fields + Int.SIZE_BYTES),
        mappedNodeData.getInt(calleeFields),
        mappedNodeData.getInt(calleeFields + Int.SIZE_BYTES))
}

internal fun MappedGraphContext.rawStringPropertyIndex(nodeId: Int, type: Class<out Node>, property: String): Int? {
    val offset = nodeOffsets.offset(nodeId)
    if (offset < 0L) return null
    validatePostingFrame(nodeId) {
        checkThreadInterrupted { CancellationException(MAPPED_STRING_PROPERTY_SCAN_INTERRUPTED) }
    }
    val fields = offset.toInt() + NODE_HEADER_BYTES
    val id = if (type == CallSiteNode::class.java) rawCallSiteStringProperty(fields, property)
    else rawFixedStringOffset(type, property)?.let { mappedNodeData.getInt(fields + it * Int.SIZE_BYTES) }
    if (id != null) integrity(id in 0 until stringTable.size()) { "String reference $id outside dictionary of size ${stringTable.size()}" }
    return id
}

internal fun MappedGraphContext.rawCallSiteStringProperty(fields: Int, property: String): Int? {
    val callerParameters = mappedNodeData.getInt(fields + 2 * Int.SIZE_BYTES)
    val calleeFields = fields + (METHOD_DESCRIPTOR_FIXED_INTS + callerParameters) * Int.SIZE_BYTES
    return rawCallSiteStringId(mappedNodeData, fields, calleeFields, property)
}

internal fun MappedGraphContext.requiredCallSiteStringPropertyIndex(property: String): Int =
    callSiteStringPropertyIndex(property).also { propertyIndex ->
        check(propertyIndex >= 0) { "Unsupported CallSite string property: $property" }
    }

internal fun MappedGraphContext.rawCallSiteStringPropertyId(nodeId: Int, propertyIndex: Int): Int {
    val fields = nodeOffsets.offset(nodeId).toInt() + NODE_HEADER_BYTES
    return when (propertyIndex) {
        CALLER_CLASS_PROPERTY_INDEX -> mappedNodeData.getInt(fields)
        CALLER_NAME_PROPERTY_INDEX -> mappedNodeData.getInt(fields + Int.SIZE_BYTES)
        CALLEE_CLASS_PROPERTY_INDEX,
        CALLEE_NAME_PROPERTY_INDEX -> {
            val callerParameters = mappedNodeData.getInt(fields + 2 * Int.SIZE_BYTES)
            val calleeFields = fields + (METHOD_DESCRIPTOR_FIXED_INTS + callerParameters) * Int.SIZE_BYTES
            mappedNodeData.getInt(calleeFields + if (propertyIndex == CALLEE_NAME_PROPERTY_INDEX) Int.SIZE_BYTES else 0)
        }
        else -> error("Unknown CallSite string property index: $propertyIndex")
    }
}

internal fun MappedGraphContext.readNodeAt(offset: Long, check: () -> Unit, lookupId: Int = -1): Node {
    validateNodeFrame(offset, check, lookupId)
    val position = offset.toInt()
    // A malformed header still goes through the serializer's EOF/unknown-tag validation.
    val isCallSite =
        position >= 0 &&
            position <= mappedNodeData.limit() - NODE_HEADER_BYTES &&
            mappedNodeData.get(position + Int.SIZE_BYTES).toInt() == LegacyNodeTags.TAG_CALL_SITE_NODE
    val ordinals = if (isCallSite) callSiteOrdinals.value else CallSiteOrdinals.EMPTY
    val input = ByteBufferDataInput(mappedNodeData, position)
    return readGraphNode(input, stringTable, nodeDataVersion, ordinals).also { check() }
}
