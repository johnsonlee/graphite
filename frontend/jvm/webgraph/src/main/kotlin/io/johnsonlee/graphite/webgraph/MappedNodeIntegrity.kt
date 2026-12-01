package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.LegacyEdgeVocabulary
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.UnsupportedGraphEncodingException
import io.johnsonlee.graphite.graph.PreferredRawGraphWorkBatchConsumer
import io.johnsonlee.graphite.graph.GraphWorkConsumer
import it.unimi.dsi.fastutil.ints.Int2IntOpenHashMap
import it.unimi.dsi.fastutil.ints.IntArrayList
import it.unimi.dsi.fastutil.longs.LongOpenHashSet
import java.util.function.IntPredicate

internal fun MappedGraphContext.validateNodeFrame(offset: Long, check: () -> Unit) {
    val frames = physicalFrames(check)
    val proofs = nodeProofs
    if (proofs != null && frames.isCurrentStart(offset) && proofs.record(nodeTag(offset), offset)) {
        check()
        return
    }
    fun input(start: Long) = ByteBufferDataInput(mappedNodeData, start.toInt())
    val header = frames.validate(offset, input(offset), nodeDataVersion, stringTable, check) { target ->
        val at = frames.offset(target)
        if (at >= 0) frames.validate(at, input(at), nodeDataVersion, null, check, member = null)
        at >= 0
    }
    frames.checkTag(offset, header.second)
}

internal fun MappedGraphContext.validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit): Boolean {
    check()
    val selected = BooleanArray(LegacyNodeTags.COUNT) { tag ->
        val concrete = requireNotNull(nodeClassForTag(tag))
        types == null || types.any { it.isAssignableFrom(concrete) }
    }
    var mask = if (types == null) 1 shl LegacyNodeTags.COUNT else 0
    for (tag in selected.indices) if (selected[tag]) mask = mask or (1 shl tag)
    if (mask == 0 || nodeProofs?.includes(mask) == true) return nodeProofs?.compatible(selected) ?: true
    val frames = physicalFrames(check)
    val replacements = arrayOfNulls<LongOpenHashSet>(selected.size)
    val occurrences = Array(selected.size) { Int2IntOpenHashMap() }
    for (i in frames.starts.indices) {
        check()
        val tag = frames.tags[i].toUByte().toInt()
        if (selected.getOrNull(tag) == true) occurrences[tag].addTo(frames.ids[i], 1)
    }
    validateCurrentFrames(types == null, selected, frames, check)
    selected.forEachIndexed { tag, included ->
        if (included) replacements[tag] = validatePostings(tag, occurrences[tag], frames, check)
    }
    check()
    nodeProofs?.publish(mask, replacements)
    return replacements.all { it == null }
}

private fun MappedGraphContext.validateCurrentFrames(
    allKinds: Boolean, selected: BooleanArray, frames: LegacyPhysicalFrames, check: () -> Unit
) {
    // Occurrences describe postings; only offsets reachable through the current lookup describe queryable bodies.
    for (id in 0 until nodeOffsets.size) {
        if ((id and NODE_ID_SCAN_CANCELLATION_MASK) == 0) check()
        val current = frames.offset(id)
        if (current < 0) continue
        val actual = nodeTag(current)
        val claimed = frames.tags[frames.starts.binarySearch(current)].toUByte().toInt()
        if (allKinds || selected.getOrNull(actual) == true || selected.getOrNull(claimed) == true) {
            validateNodeFrame(current, check)
            integrity(actual == claimed) { "Node at $current has tag $actual, occurrence index declares $claimed" }
        }
    }
}

private fun MappedGraphContext.validatePostings(
    tag: Int, occurrences: Int2IntOpenHashMap, frames: LegacyPhysicalFrames, check: () -> Unit
): LongOpenHashSet? {
    reconcileMembers(tag, occurrences, frames, check)
    var replaced: LongOpenHashSet? = null
    val ids = nodeTypeIndex.idIterator(requireNotNull(nodeClassForTag(tag)))
    while (ids.hasNext()) {
        check()
        val id = ids.nextInt()
        val current = frames.offset(id)
        integrity(current >= 0) { "Invalid type index entry $id for tag $tag" }
        if (nodeTag(current) != tag) {
            validateNodeFrame(current, check)
            if (replaced == null) replaced = LongOpenHashSet()
            replaced.add(current)
        }
    }
    return replaced
}

/** A typed column reader may decline its accelerator when an old posting now names a different concrete record. */
internal fun MappedGraphContext.supportsCheckedStringColumns(type: Class<out Node>, check: () -> Unit): Boolean {
    verifyOccurrenceMembers(type, check)
    return rawTargetsCompatible(type, check)
}

internal fun MappedGraphContext.rawTargetsCompatible(type: Class<out Node>, check: () -> Unit): Boolean {
    val frames = physicalFrames(check)
    for (id in nodeTypeIndex.ids(type)) {
        check()
        val offset = frames.offset(id)
        if (offset < 0) continue
        val actual = nodeClassForTag(nodeTag(offset))
        if (actual == null || !type.isAssignableFrom(actual)) return false
    }
    return true
}

internal fun MappedGraphContext.validatePostingFrame(id: Int, check: () -> Unit) {
    val offset = physicalFrames(check).offset(id)
    integrity(offset >= 0) { absentPosting(id) }
    validateNodeFrame(offset, check)
}

internal fun MappedGraphContext.checkedNodes(
        type: Class<out Node>, posting: IntPredicate?, inspected: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<Node> = sequence {
    verifyOccurrenceMembers(type, check)
    for (id in nodeTypeIndex.ids(type)) {
        check()
        inspected?.consume()
        if (posting != null && !posting.test(id)) continue
        val node = node(NodeId(id), check) ?: throw GraphIntegrityException(absentPosting(id))
        if (posting == null || type.isInstance(node)) yield(node)
    }
}

internal fun MappedGraphContext.checkedNodeCount(type: Class<out Node>, check: () -> Unit): Long {
    verifyOccurrenceMembers(type, check)
    val frames = physicalFrames(check)
    var count = 0L
    for (id in nodeTypeIndex.ids(type)) {
        check()
        val start = frames.offset(id)
        integrity(start >= 0) { absentPosting(id) }
        frames.checkTag(start, nodeTag(start))
        count++
    }
    check()
    return count
}

/** Posting labels describe historical occurrences; the current lookup can have a different kind. */
internal fun MappedGraphContext.verifyOccurrenceMembers(type: Class<out Node>, check: () -> Unit) {
    val frames = physicalFrames(check)
    val selected = BooleanArray(LegacyNodeTags.COUNT) { type.isAssignableFrom(requireNotNull(nodeClassForTag(it))) }
    val remaining = Array(selected.size) { Int2IntOpenHashMap() }
    for (i in frames.starts.indices) {
        check()
        val tag = frames.tags[i].toUByte().toInt()
        // Header IDs in the payload may be aliases. The occurrence directory owns historical ID and tag.
        if (selected.getOrNull(tag) == true) remaining[tag].addTo(frames.ids[i], 1)
        if (frames.isCurrentOccurrence(i)) {
            val actual = nodeTag(frames.starts[i])
            if (type == Node::class.java && nodeClassForTag(actual) == null) {
                throw UnsupportedGraphEncodingException("Unknown persisted node tag $actual")
            }
            if (type == Node::class.java || selected.getOrNull(tag) == true || selected.getOrNull(actual) == true) {
                integrity(actual == tag) { "Occurrence tag $tag disagrees with stored tag $actual" }
            }
        }
    }
    for (tag in selected.indices) {
        if (!selected[tag]) continue
        reconcileMembers(tag, remaining[tag], frames, check)
    }
    check()
}

private fun Int2IntOpenHashMap.takeOne(id: Int): Boolean {
    val count = get(id)
    if (count <= 0) return false
    if (count == 1) remove(id) else put(id, count - 1)
    return true
}

private fun MappedGraphContext.reconcileMembers(
    tag: Int, remaining: Int2IntOpenHashMap, frames: LegacyPhysicalFrames, check: () -> Unit
) {
    val direct = Int2IntOpenHashMap()
    val aliases = IntArrayList()
    val ids = nodeTypeIndex.idIterator(requireNotNull(nodeClassForTag(tag)))
    while (ids.hasNext()) {
        check()
        val id = ids.nextInt()
        if (remaining.takeOne(id)) direct.addTo(id, 1) else aliases.add(id)
    }
    while (!aliases.isEmpty()) {
        check()
        val id = aliases.removeInt(aliases.size - 1)
        val at = frames.starts.binarySearch(frames.offset(id))
        integrity(at >= 0 && frames.tags[at].toUByte().toInt() == tag) { "Invalid type posting $id for tag $tag" }
        val owner = frames.ids[at]
        if (!remaining.takeOne(owner)) {
            // Reassign one direct reservation to its own lookup target. Each displacement consumes a reservation.
            integrity(direct.takeOne(owner)) { "Extra type posting $id for tag $tag" }
            aliases.add(owner)
        }
    }
    integrity(remaining.isEmpty()) { "Missing type postings for tag $tag" }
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

private fun absentPosting(id: Int): String = "Type posting refers to absent node $id"

/** A full cache hit ends at the last matched occurrence. A shorter result previously exhausted all postings. */
internal fun MappedGraphContext.validateRawMatchPrefix(hits: IntArray, limit: Int, check: () -> Unit) {
    var matched = 0
    for (id in nodeTypeIndex.ids(CallSiteNode::class.java)) {
        validatePostingFrame(id, check)
        if (matched < hits.size && id == hits[matched]) matched++
        if (matched == limit) break
    }
}


internal fun MappedGraphContext.canProjectColumns(
    type: Class<out Node>, work: GraphWorkConsumer?, check: (() -> Unit)?
): Boolean = when {
    check == null -> true
    work is PreferredRawGraphWorkBatchConsumer -> supportsCheckedStringColumns(type, check)
    else -> validateNodeRecords(setOf(type), check)
}
