package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.LegacyEdgeVocabulary
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.Graph
import it.unimi.dsi.fastutil.ints.Int2IntOpenHashMap
import it.unimi.dsi.fastutil.longs.LongOpenHashSet

internal fun MappedGraphContext.validateNodeFrame(offset: Long, check: () -> Unit) {
    val frames = physicalFrames(check)
    val proofs = nodeProofs
    if (proofs != null && frames.isCurrentStart(offset) && proofs.record(nodeTag(offset), offset)) {
        check()
        return
    }
    fun input(start: Long) = ByteBufferDataInput(mappedNodeData, start.toInt())
    frames.validate(offset, input(offset), nodeDataVersion, stringTable, check) { target ->
        val at = frames.offset(target)
        if (at >= 0) frames.validate(at, input(at), nodeDataVersion, null, check, member = null)
        at >= 0
    }
}

internal fun MappedGraphContext.validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit) {
    check()
    if (types?.isEmpty() == true) return
    val selected = BooleanArray(LegacyNodeTags.COUNT) { tag ->
        val concrete = requireNotNull(nodeClassForTag(tag))
        types == null || types.any { it.isAssignableFrom(concrete) }
    }
    var mask = if (types == null) 1 shl LegacyNodeTags.COUNT else 0
    for (tag in selected.indices) if (selected[tag]) mask = mask or (1 shl tag)
    if (nodeProofs?.includes(mask) == true) return
    val frames = physicalFrames(check)
    val replacements = arrayOfNulls<LongOpenHashSet>(selected.size)
    val occurrences = Array(selected.size) { Int2IntOpenHashMap() }
    for (i in frames.starts.indices) {
        check()
        val tag = frames.tags[i].toUByte().toInt()
        if (selected.getOrNull(tag) == true) occurrences[tag].addTo(frames.ids[i], 1)
    }
    // Occurrences describe postings; only offsets reachable through the current lookup describe queryable bodies.
    for (id in 0 until nodeOffsets.size) {
        if ((id and NODE_ID_SCAN_CANCELLATION_MASK) == 0) check()
        val current = frames.offset(id)
        if (current < 0) continue
        val actual = nodeTag(current)
        val claimed = frames.tags[frames.starts.binarySearch(current)].toUByte().toInt()
        if (types == null || selected.getOrNull(actual) == true || selected.getOrNull(claimed) == true) {
            validateNodeFrame(current, check)
            integrity(actual == claimed) { "Node at $current has tag $actual, occurrence index declares $claimed" }
        }
    }
    selected.forEachIndexed { tag, included ->
        if (included) replacements[tag] = validatePostings(tag, occurrences[tag], frames, check)
    }
    check()
    nodeProofs?.publish(mask, replacements)
}

private fun MappedGraphContext.validatePostings(
    tag: Int, occurrences: Int2IntOpenHashMap, frames: LegacyPhysicalFrames, check: () -> Unit
): LongOpenHashSet? {
    var replaced: LongOpenHashSet? = null
    val ids = nodeTypeIndex.idIterator(requireNotNull(nodeClassForTag(tag)))
    while (ids.hasNext()) {
        check()
        val id = ids.nextInt()
        val count = occurrences.get(id)
        val current = frames.offset(id)
        integrity(count > 0 && current >= 0) { "Invalid type index entry $id for tag $tag" }
        if (count == 1) occurrences.remove(id) else occurrences.put(id, count - 1)
        if (nodeTag(current) != tag) {
            validateNodeFrame(current, check)
            if (replaced == null) replaced = LongOpenHashSet()
            replaced.add(current)
        }
    }
    integrity(occurrences.isEmpty()) { "Missing type index entries for tag $tag" }
    return replaced
}

private fun MappedGraphContext.nodeTag(offset: Long): Int = mappedNodeData.get(offset.toInt() + Int.SIZE_BYTES).toUByte().toInt()

internal fun Graph.validateEdgeTargets(
    sourceIds: Sequence<Int>,
    edgeTypes: Set<String>,
    incoming: Boolean,
    check: () -> Unit,
    validate: (NodeId) -> Unit
) {
    for (source in sourceIds) {
        check()
        val edges = if (incoming) incoming(NodeId(source)) else outgoing(NodeId(source))
        for (edge in edges) {
            check()
            if (edgeTypes.isEmpty() || edgeTypes.any { LegacyEdgeVocabulary.matches(edge, it) }) {
                validate(if (incoming) edge.from else edge.to)
            }
        }
    }
    check()
}
