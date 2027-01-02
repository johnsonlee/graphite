package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.webgraph.ImmutableGraph
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.nio.ByteBuffer
import java.nio.channels.Channels
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.Path
import java.util.Arrays
import java.util.Objects

private const val BLOCK_SIZE = 4096
private const val BLOCK_BYTES = BLOCK_SIZE * Int.SIZE_BYTES
private const val BUFFER_BYTES = 256 * 1024

/** Immutable snapshot. A block with no changes needs just its common offset, even across large gaps in node ids. */
internal class MappedLabelOffsets(private val size: Int, readBlock: (Int) -> IntArray) {
    private val blocks = Array(1 + (size - 1) / BLOCK_SIZE) { index ->
        readBlock(minOf(BLOCK_SIZE, size - index * BLOCK_SIZE))
    }

    operator fun get(index: Int): Int {
        Objects.checkIndex(index, size)
        val block = blocks[index / BLOCK_SIZE]
        return if (block.size == 1) block[0] else block[index % BLOCK_SIZE]
    }
}

internal fun loadMappedLabelOffsets(dir: Path, forward: ImmutableGraph): MappedLabelOffsets {
    val path = dir.resolve(LABEL_PREFIX_FILE)
    val size = Math.addExact(forward.numNodes(), 1)
    if (Files.isRegularFile(path)) {
        try {
            return readLabelOffsets(path, size, forward.numArcs())
        } catch (_: Exception) {
            // Same fallback as eager loading. The forward graph is authoritative.
        }
    }
    var node = 0
    var total = 0L
    val scratch = IntArray(BLOCK_SIZE)
    return MappedLabelOffsets(size) { count ->
        for (i in 0 until count) {
            if (node > 0) total += forward.outdegree(node - 1)
            require(total <= Int.MAX_VALUE) { "Graph has too many edges for byte-addressed labels: $total" }
            scratch[i] = total.toInt()
            node++
        }
        if (Arrays.equals(scratch, 0, count - 1, scratch, 1, count)) intArrayOf(scratch[0]) else scratch.copyOf(count)
    }
}

private fun readLabelOffsets(path: Path, size: Int, arcs: Long): MappedLabelOffsets =
    FileChannel.open(path).use { channel ->
        // BinIO counts complete big-endian words. Check the sentinel on this same handle before allocating blocks.
        require(channel.size() / Int.SIZE_BYTES == size.toLong())
        val stream = Channels.newInputStream(channel)
        channel.position((size - 1L) * Int.SIZE_BYTES)
        require(DataInputStream(stream).readInt().toLong() == arcs)
        channel.position(0)
        val input = DataInputStream(BufferedInputStream(stream, BUFFER_BYTES))
        val bytes = ByteArray(BLOCK_BYTES)
        val words = ByteBuffer.wrap(bytes).asIntBuffer()
        val offsets = MappedLabelOffsets(size) { count ->
            val length = count * Int.SIZE_BYTES
            input.readFully(bytes, 0, length)
            // Compare every adjacent word. Equal endpoints alone do not imply a constant block.
            if (Arrays.equals(bytes, 0, length - Int.SIZE_BYTES, bytes, Int.SIZE_BYTES, length)) {
                intArrayOf(words[0])
            } else {
                IntArray(count).also { words.get(0, it) }
            }
        }
        require(offsets[size - 1].toLong() == arcs)
        offsets
    }
