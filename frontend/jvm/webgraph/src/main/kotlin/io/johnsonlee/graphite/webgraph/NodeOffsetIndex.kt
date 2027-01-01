package io.johnsonlee.graphite.webgraph

import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.EOFException
import java.nio.ByteBuffer
import java.nio.MappedByteBuffer
import java.nio.channels.Channels
import java.nio.channels.FileChannel
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.util.Arrays
import java.util.concurrent.atomic.AtomicReference

internal fun interface OffsetCheck {
    fun check(id: Int, offset: Long)
}

internal interface NodeOffsetIndex {
    val size: Int
    fun offset(nodeId: Int): Long
}

internal interface MutableNodeOffsetIndex : NodeOffsetIndex {
    fun set(nodeId: Int, offset: Long)
    fun ensureSize(size: Int)
}

internal class IntNodeOffsetIndex(initialSize: Int) : MutableNodeOffsetIndex {
    private var offsets = IntArray(initialSize) { MISSING_OFFSET_INT }

    override val size: Int
        get() = offsets.size

    override fun offset(nodeId: Int): Long = offsets[nodeId].toLong()

    override fun set(nodeId: Int, offset: Long) {
        require(offset <= Int.MAX_VALUE) { "Node data offset exceeds Int range: $offset" }
        offsets[nodeId] = offset.toInt()
    }

    override fun ensureSize(size: Int) {
        if (size <= offsets.size) return
        val oldSize = offsets.size
        offsets = offsets.copyOf(size)
        Arrays.fill(offsets, oldSize, offsets.size, MISSING_OFFSET_INT)
    }

    private companion object {
        const val MISSING_OFFSET_INT = -1
    }
}

internal class LongNodeOffsetIndex(initialSize: Int) : MutableNodeOffsetIndex {
    private var offsets = LongArray(initialSize) { MISSING_OFFSET_LONG }

    override val size: Int
        get() = offsets.size

    override fun offset(nodeId: Int): Long = offsets[nodeId]

    override fun set(nodeId: Int, offset: Long) {
        offsets[nodeId] = offset
    }

    override fun ensureSize(size: Int) {
        if (size <= offsets.size) return
        val oldSize = offsets.size
        offsets = offsets.copyOf(size)
        Arrays.fill(offsets, oldSize, offsets.size, MISSING_OFFSET_LONG)
    }

    private companion object {
        const val MISSING_OFFSET_LONG = -1L
    }
}

internal class MappedNodeOffsetIndex private constructor(
    private val buffer: MappedByteBuffer,
    override val size: Int
) : NodeOffsetIndex {

    override fun offset(nodeId: Int): Long {
        val stored = buffer.getLong(DATA_START + nodeId * Long.SIZE_BYTES)
        return if (stored == MISSING_OFFSET_STORED) MISSING_OFFSET else stored - 1L
    }

    companion object {
        private const val DATA_START = Int.SIZE_BYTES + Int.SIZE_BYTES
        private const val MISSING_OFFSET_STORED = 0L
        private const val MISSING_OFFSET = -1L

        private const val CHECK_BYTES = 64 * 1024

        // Initialize only for graphs with fields. A direct destination avoids the extra
        // copy from FileChannel's temporary native buffer on the ordinary serial path.
        private object OffsetScan {
            val available = AtomicReference<ByteBuffer?>(ByteBuffer.allocateDirect(CHECK_BYTES))
        }

        /** Validate every slot without faulting the entire retained mapping into this process. */
        fun loadChecked(path: Path, check: OffsetCheck): MappedNodeOffsetIndex =
            FileChannel.open(path, StandardOpenOption.READ, NOFOLLOW_LINKS).use { channel ->
                val length = channel.size()
                checkGraphIntegrity(length in DATA_START.toLong()..Int.MAX_VALUE.toLong()) { "Invalid size of $path" }
                val input = DataInputStream(Channels.newInputStream(channel))
                val count = try {
                    NodeSerializer.readHeader(input, NodeSerializer.MAGIC_NODEOFFSETS)
                    val size = input.readInt()
                    require(size >= 0) { "Invalid mapped node offset count: $size" }
                    checkGraphIntegrity(size.toLong() * Long.SIZE_BYTES + DATA_START == length) { "Bad offset count in $path" }
                    checkRows(channel, size, check)
                    size
                } catch (truncated: EOFException) {
                    throw GraphIntegrityException("Truncated offsets in $path", truncated)
                }
                checkGraphIntegrity(channel.size() == length) { "Offset length changed in $path" }
                MappedNodeOffsetIndex(channel.map(FileChannel.MapMode.READ_ONLY, 0, length), count)
            }

        private fun checkRows(channel: FileChannel, count: Int, check: OffsetCheck) {
            // Nested and concurrent scans keep their own cursors without retaining more direct memory.
            val borrowed = OffsetScan.available.getAndSet(null)
            val block = borrowed ?: ByteBuffer.allocate(CHECK_BYTES)
            try {
                var id = 0
                while (id < count) {
                    val rows = minOf(count - id, CHECK_BYTES / Long.SIZE_BYTES)
                    readBlock(channel, block, rows)
                    repeat(rows) { check.check(id++, block.long - 1L) }
                }
            } finally {
                if (borrowed != null) OffsetScan.available.set(borrowed)
            }
        }

        private fun readBlock(channel: FileChannel, block: ByteBuffer, rows: Int) {
            block.clear().limit(rows * Long.SIZE_BYTES)
            while (block.hasRemaining()) {
                if (channel.read(block) < 0) throw EOFException()
            }
            block.flip()
        }

        fun load(path: Path): MappedNodeOffsetIndex {
            val count = DataInputStream(BufferedInputStream(path.toFile().inputStream())).use { dis ->
                NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_NODEOFFSETS)
                dis.readInt()
            }
            require(count >= 0) { "Invalid mapped node offset count: $count" }

            val channel = FileChannel.open(path, StandardOpenOption.READ)
            val mapped = try {
                channel.map(FileChannel.MapMode.READ_ONLY, 0, channel.size())
            } finally {
                channel.close()
            }
            return MappedNodeOffsetIndex(mapped, count)
        }
    }
}
