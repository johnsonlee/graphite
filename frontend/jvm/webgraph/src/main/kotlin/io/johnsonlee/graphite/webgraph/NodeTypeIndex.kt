package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.Node
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.nio.MappedByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.util.function.IntPredicate

internal interface NodeTypeIndex {
    fun ids(type: Class<out Node>): Sequence<Int>
    fun idIterator(type: Class<out Node>): IntIterator = object : IntIterator() {
        private val delegate = ids(type).iterator()

        override fun hasNext(): Boolean = delegate.hasNext()

        override fun nextInt(): Int = delegate.next()
    }
    fun forEachIdWhile(
        type: Class<out Node>,
        startIndex: Int,
        endIndex: Int,
        action: IntPredicate
    ) {
        for (nodeId in ids(type).drop(startIndex).take(endIndex - startIndex)) {
            if (!action.test(nodeId)) return
        }
    }
    fun count(type: Class<out Node>): Long
}

internal class MappedNodeTypeIndex private constructor(
    private val buffer: MappedByteBuffer,
    private val rangesByType: Map<Class<out Node>, NodeTypeRange>
) : NodeTypeIndex {

    // Class identity hashes differ between JVMs; superclass scans must follow the persisted ranges.
    private val rangesInStorageOrder = rangesByType.entries.sortedBy { it.value.offset }

    override fun ids(type: Class<out Node>): Sequence<Int> = Sequence { idIterator(type) }

    override fun idIterator(type: Class<out Node>): IntIterator = MappedNodeIdIterator(buffer, ranges(type))

    override fun forEachIdWhile(
        type: Class<out Node>,
        startIndex: Int,
        endIndex: Int,
        action: IntPredicate
    ) {
        require(startIndex >= 0 && endIndex >= startIndex)
        var ordinal = 0
        for (range in ranges(type)) {
            val rangeEnd = ordinal + range.count
            if (startIndex < rangeEnd && endIndex > ordinal) {
                val localStart = (startIndex - ordinal).coerceAtLeast(0)
                val localEnd = (endIndex - ordinal).coerceAtMost(range.count)
                var offset = range.offset + localStart * Int.SIZE_BYTES
                repeat(localEnd - localStart) {
                    if (!action.test(buffer.getInt(offset))) return
                    offset += Int.SIZE_BYTES
                }
            }
            ordinal = rangeEnd
            if (ordinal >= endIndex) break
        }
    }

    override fun count(type: Class<out Node>): Long =
        ranges(type).sumOf { it.count.toLong() }

    private fun ranges(type: Class<out Node>): List<NodeTypeRange> {
        rangesByType[type]?.let { return listOf(it) }
        return rangesInStorageOrder
            .filter { type.isAssignableFrom(it.key) }
            .map { it.value }
    }

    companion object {
        fun load(path: Path): MappedNodeTypeIndex {
            val ranges = HashMap<Class<out Node>, NodeTypeRange>()
            DataInputStream(BufferedInputStream(path.toFile().inputStream())).use { dis ->
                NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_TYPEINDEX)
                val entryCount = dis.readInt()
                require(entryCount >= 0) { "Invalid mapped node type index entry count: $entryCount" }
                repeat(entryCount) {
                    val tag = dis.readUnsignedByte()
                    val count = dis.readInt()
                    val offset = dis.readLong()
                    require(count >= 0) { "Invalid mapped node type index count: $count" }
                    require(offset <= Int.MAX_VALUE) { "Mapped node type index offset exceeds Int range: $offset" }
                    val type = nodeClassForTag(tag)
                    // A writer that knows more kinds lists them all, and an empty list is no node. Nodes of a kind this build
                    // cannot decode are not skipped: every count and scan would answer as if they were not in the graph.
                    if (type == null && count > 0) {
                        throw GraphIntegrityException(
                            "$path: lists $count nodes of tag $tag, a kind this reader does not know; " +
                                "the graph was written by a newer producer")
                    }
                    if (type != null) ranges[type] = NodeTypeRange(count, offset.toInt())
                }
            }

            val channel = FileChannel.open(path, StandardOpenOption.READ)
            val mapped = try {
                channel.map(FileChannel.MapMode.READ_ONLY, 0, channel.size())
            } finally {
                channel.close()
            }
            return MappedNodeTypeIndex(mapped, ranges)
        }
    }
}

internal data class NodeTypeRange(
    val count: Int,
    val offset: Int
)

private class MappedNodeIdIterator(
    private val buffer: MappedByteBuffer,
    private val ranges: List<NodeTypeRange>
) : IntIterator() {
    private var rangeIndex = -1
    private var offset = 0
    private var remaining = 0

    override fun hasNext(): Boolean {
        while (remaining == 0 && ++rangeIndex < ranges.size) {
            val range = ranges[rangeIndex]
            offset = range.offset
            remaining = range.count
        }
        return remaining > 0
    }

    override fun nextInt(): Int {
        if (!hasNext()) throw NoSuchElementException()
        val nodeId = buffer.getInt(offset)
        offset += Int.SIZE_BYTES
        remaining--
        return nodeId
    }
}

/** The model class of [tag]'s nodes (generated from `schema/node-records.txt`), or null for a tag this build does not know. */
internal fun nodeClassForTag(tag: Int): Class<out Node>? = GRAPH_NODE_CLASSES.getOrNull(tag)

internal fun nodeTagEntries(): IntArray = IntArray(GRAPH_NODE_CLASSES.size) { it }
