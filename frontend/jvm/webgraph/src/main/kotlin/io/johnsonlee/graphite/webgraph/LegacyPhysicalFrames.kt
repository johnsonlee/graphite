package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.fastutil.ints.Int2LongOpenHashMap
import it.unimi.dsi.fastutil.io.FastBufferedInputStream
import java.io.DataInput
import java.io.DataInputStream
import java.io.FileInputStream
import java.nio.file.Files
import java.nio.file.Path

private const val DATA_START = 8L
private const val HEADER_BYTES = 5

/** Offsets may be sparse, out of physical order, or alias a record whose stored ID differs from the lookup ID. */
internal class LegacyPhysicalFrames private constructor(
    val starts: LongArray,
    private val length: Long,
    val ids: IntArray,
    val tags: ByteArray,
    private val reachable: BooleanArray?,
    private val lookup: (Int) -> Long
) {
    fun offset(id: Int): Long = lookup(id)

    fun isCurrentOccurrence(index: Int): Boolean = reachable?.get(index) ?: (offset(ids[index]) == starts[index])

    fun isCurrentStart(offset: Long): Boolean {
        val index = starts.binarySearch(offset)
        return index >= 0 && isCurrentOccurrence(index)
    }

    fun checkTag(start: Long, actual: Int) {
        val i = starts.binarySearch(start)
        integrity(i >= 0 && tags[i].toUByte().toInt() == actual) { "Invalid physical occurrence at $start for tag $actual" }
    }

    fun validate(
        start: Long,
        input: DataInput,
        version: Int,
        strings: StringTable?,
        check: () -> Unit = {},
        member: ((Int) -> Boolean)?
    ): Pair<Int, Int> {
        val index = starts.binarySearch(start)
        integrity(index >= 0) { "Node offset $start is outside the physical inventory" }
        val end = if (index == starts.lastIndex) length else starts[index + 1]
        val frame = LegacyQueryFrame(input, start, end, version, strings?.size(), member, check)
        val header = frame.read()
        integrity(frame.position == end) { "Node at $start ends at ${frame.position}, expected $end" }
        return header
    }

    companion object {
        private fun checkStart(starts: LongArray, length: Long) {
            integrity(if (starts.isEmpty()) length == DATA_START else starts.first() == DATA_START) { "Unindexed leading node bytes" }
        }

        private fun fromLegacyIndex(path: Path, length: Long, count: Int, check: () -> Unit): LegacyPhysicalFrames {
            val width = Int.SIZE_BYTES + 1 + Long.SIZE_BYTES
            integrity(Files.size(path) == DATA_START + count.toLong() * width) { "Invalid legacy node index size" }
            val lookup = Int2LongOpenHashMap().apply { defaultReturnValue(-1L) }
            val starts = LongArray(count)
            val ids = IntArray(count)
            val tags = ByteArray(count)
            LegacyNodeFile(path).use { input ->
                NodeSerializer.readHeader(input, NodeSerializer.MAGIC_NODEINDEX)
                val entries = input.readInt()
                integrity(entries == count) { "Invalid legacy node index count $entries" }
                repeat(entries) { i ->
                    check()
                    val id = input.readInt()
                    val tag = input.readByte()
                    val offset = input.readLong()
                    integrity(id >= 0 && offset >= DATA_START && offset <= length - HEADER_BYTES) {
                        "Invalid legacy node index entry $id at $offset"
                    }
                    starts[i] = offset
                    ids[i] = id
                    tags[i] = tag
                    lookup.put(id, offset)
                }
            }
            if (!starts.isSorted(check)) reorder(starts, ids, tags, check)
            checkStart(starts, length)
            for (i in 1 until count) {
                check()
                integrity(starts[i] - starts[i - 1] >= HEADER_BYTES) { "Overlapping node headers at ${starts[i]}" }
            }
            return LegacyPhysicalFrames(starts, length, ids, tags, null, lookup::get)
        }

        private fun LongArray.isSorted(check: () -> Unit): Boolean {
            for (i in 1 until size) {
                if ((i and NODE_ID_SCAN_CANCELLATION_MASK) == 0) check()
                if (this[i] < this[i - 1]) return false
            }
            return true
        }

        private fun reorder(starts: LongArray, ids: IntArray, tags: ByteArray, check: () -> Unit) {
            // Keep lookup IDs and claimed tags attached when historical indexes use a different physical order.
            var comparisons = 0
            it.unimi.dsi.fastutil.Arrays.quickSort(0, starts.size, { a, b ->
                if ((comparisons++ and NODE_ID_SCAN_CANCELLATION_MASK) == 0) check()
                starts[a].compareTo(starts[b])
            }, { a, b ->
                val start = starts[a]
                starts[a] = starts[b]
                starts[b] = start
                val id = ids[a]
                ids[a] = ids[b]
                ids[b] = id
                val tag = tags[a]
                tags[a] = tags[b]
                tags[b] = tag
            })
        }

        fun read(dir: Path, file: LegacyNodeFile, version: Int, count: Int): LegacyPhysicalFrames {
            val offsets = dir.resolve(NODE_OFFSETS_FILE)
            val lookup = if (Files.exists(offsets)) MappedNodeOffsetIndex.load(offsets) else null
            return inventory(dir, file.length(), version, count, lookup, {}) { at ->
                file.seek(at)
                file
            }
        }

        fun inventory(
            dir: Path, length: Long, version: Int, count: Int, offsets: NodeOffsetIndex?,
            check: () -> Unit, inputAt: (Long) -> DataInput
        ): LegacyPhysicalFrames {
            integrity(count >= 0 && count.toLong() <= (length - DATA_START) / HEADER_BYTES) { "Invalid node record count $count" }
            val index = dir.resolve(NODE_INDEX_FILE)
            val physical = if (Files.exists(index)) fromLegacyIndex(index, length, count, check)
                else scan(length, version, count, check, inputAt)
            if (offsets == null) return physical
            val reachable = BooleanArray(count)
            for (id in 0 until offsets.size) {
                if ((id and NODE_ID_SCAN_CANCELLATION_MASK) == 0) check()
                val start = offsets.offset(id)
                if (start != -1L) {
                    val i = physical.starts.binarySearch(start)
                    integrity(i >= 0) { "Invalid node offset $start for $id" }
                    reachable[i] = true
                }
            }
            return LegacyPhysicalFrames(physical.starts, length, physical.ids, physical.tags, reachable) { id ->
                if (id in 0 until offsets.size) offsets.offset(id) else -1L
            }
        }

        private fun scan(
            length: Long, version: Int, count: Int, check: () -> Unit, inputAt: (Long) -> DataInput
        ): LegacyPhysicalFrames {
            val lookup = Int2LongOpenHashMap().apply { defaultReturnValue(-1L) }
            val starts = LongArray(count)
            val ids = IntArray(count)
            val tags = ByteArray(count)
            var start = DATA_START
            repeat(count) { i ->
                val frame = LegacyQueryFrame(inputAt(start), start, length, version, null, null, check)
                val (id, tag) = frame.read()
                ids[i] = id
                tags[i] = tag.toByte()
                integrity(id >= 0) { "Invalid sequential node ID $id" }
                lookup.put(id, start)
                starts[i] = start
                start = frame.position
            }
            integrity(start == length) { "Unconsumed bytes after the last node" }
            return LegacyPhysicalFrames(starts, length, ids, tags, null, lookup::get)
        }
    }
}

/** Keep sequential eager/rebuild I/O buffered while permitting a second pass over one verified record. */
internal class LegacyNodeFile private constructor(
    private val buffer: FastBufferedInputStream,
    private val data: DataInputStream
) : DataInput by data, AutoCloseable {
    private constructor(buffer: FastBufferedInputStream) : this(buffer, DataInputStream(buffer))

    constructor(path: Path) : this(FastBufferedInputStream(FileInputStream(path.toFile())))

    fun seek(offset: Long) = buffer.position(offset)
    fun length(): Long = buffer.length()
    override fun close() = data.close()
}
