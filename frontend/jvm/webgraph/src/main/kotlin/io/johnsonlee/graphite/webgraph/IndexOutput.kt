package io.johnsonlee.graphite.webgraph

import java.io.Closeable
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.MappedByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.util.Objects

internal interface IndexOutput : Closeable {
    fun put(position: Int, value: Byte)
    fun putInt(position: Int, value: Int)
    fun putLong(position: Int, value: Long)
}

/** Windows must release all handles into the staged directory before publication. */
internal fun openIndexOutput(
    path: Path, size: Long, positional: Boolean, header: IndexOutput.() -> Unit
): IndexOutput {
    require(size in 1L..Int.MAX_VALUE.toLong()) { "Invalid fixed graph index size: $size" }
    val channel = FileChannel.open(
        path, StandardOpenOption.CREATE, StandardOpenOption.TRUNCATE_EXISTING, StandardOpenOption.READ, StandardOpenOption.WRITE)
    var transferred = false
    val cleanup = Closeable { if (!transferred) channel.close() }
    return cleanup.use {
        val output = if (positional) {
            zeroIndex(channel, size)
            PositionalIndexOutput(channel, size.toInt())
        } else {
            channel.write(ByteBuffer.wrap(byteArrayOf(0)), size - 1)
            MappedIndexOutput(channel, channel.map(FileChannel.MapMode.READ_WRITE, 0, size))
        }
        output.header()
        transferred = true
        output
    }
}

private class MappedIndexOutput(private val channel: FileChannel, private val bytes: MappedByteBuffer) : IndexOutput {
    override fun put(position: Int, value: Byte) { bytes.put(position, value) }
    override fun putInt(position: Int, value: Int) { bytes.putInt(position, value) }
    override fun putLong(position: Int, value: Long) { bytes.putLong(position, value) }
    override fun close() {
        channel.use { bytes.force() }
    }
}

private class PositionalIndexOutput(private val channel: FileChannel, private val size: Int) : IndexOutput {
    private val scratch = ByteBuffer.allocate(Long.SIZE_BYTES)

    override fun put(position: Int, value: Byte) {
        scratch.clear().put(value).flip()
        writeAt(position)
    }
    override fun putInt(position: Int, value: Int) {
        scratch.clear().putInt(value).flip()
        writeAt(position)
    }
    override fun putLong(position: Int, value: Long) {
        scratch.clear().putLong(value).flip()
        writeAt(position)
    }
    private fun writeAt(position: Int) {
        Objects.checkFromIndexSize(position, scratch.remaining(), size)
        writeFully(channel, position.toLong(), scratch)
    }
    override fun close() = channel.use { it.force(false) }
}

private const val ZERO_BLOCK_BYTES = 64 * 1024

private fun zeroIndex(channel: FileChannel, size: Long) {
    val zeros = ByteBuffer.allocate(minOf(size, ZERO_BLOCK_BYTES.toLong()).toInt())
    var offset = 0L
    while (offset < size) {
        zeros.clear().limit(minOf(size - offset, zeros.capacity().toLong()).toInt())
        offset = writeFully(channel, offset, zeros)
    }
}

private fun writeFully(channel: FileChannel, position: Long, bytes: ByteBuffer): Long {
    var offset = position
    while (bytes.hasRemaining()) {
        val count = channel.write(bytes, offset)
        if (count <= 0) throw IOException("No progress writing graph index at byte $offset")
        offset += count
    }
    return offset
}
