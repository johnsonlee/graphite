package io.johnsonlee.graphite.webgraph

import java.io.Writer
import java.nio.ByteBuffer
import java.nio.CharBuffer
import java.nio.charset.CharsetEncoder

/** Buffer Gson's tokens without allocating an encoder or a temporary array for each token. */
internal class FactJsonWriter : Writer() {
    private var chars = CharArray(INITIAL_CAPACITY)
    private var count = 0

    override fun write(value: Int) {
        reserve(1)
        chars[count++] = value.toChar()
    }

    override fun write(value: CharArray, offset: Int, length: Int) {
        java.util.Objects.checkFromIndexSize(offset, length, value.size)
        reserve(length)
        value.copyInto(chars, count, offset, offset + length)
        count += length
    }

    override fun write(value: String, offset: Int, length: Int) {
        java.util.Objects.checkFromIndexSize(offset, length, value.length)
        reserve(length)
        value.toCharArray(chars, count, offset, offset + length)
        count += length
    }

    override fun flush() = Unit
    override fun close() = Unit

    fun reset() {
        count = 0
        if (chars.size > DEFAULT_BUFFER_SIZE) chars = CharArray(INITIAL_CAPACITY)
    }

    fun bytes(encoder: CharsetEncoder = Charsets.UTF_8.newEncoder(), scratch: ByteBuffer? = null): ByteArray {
        val maximum = minOf(FACT_ITEM_BYTES, count * MAX_BYTES_PER_CHAR)
        val output = if (scratch != null && maximum <= scratch.capacity()) {
            scratch.clear().limit(maximum)
        } else {
            ByteBuffer.allocate(maximum)
        }
        val encoded = encoder.encode(CharBuffer.wrap(chars, 0, count), output, true)
        if (!encoded.isUnderflow) {
            require(!encoded.isOverflow) { "Oversized fact JSON item" }
            encoded.throwException()
        }
        // UTF-8 has no shift state or trailing bytes to flush after end-of-input.
        val data = output.array()
        // Each record owns its bytes after the next call reuses the scratch buffer.
        return if (output !== scratch && output.position() == data.size) data else data.copyOf(output.position())
    }

    private fun reserve(length: Int) {
        // Every valid UTF-16 code unit contributes at least one UTF-8 byte.
        require(length <= FACT_ITEM_BYTES - count) { "Oversized fact JSON item" }
        val needed = count + length
        if (needed > chars.size) chars = chars.copyOf(minOf(FACT_ITEM_BYTES, maxOf(needed, chars.size * 2)))
    }

    private companion object {
        const val INITIAL_CAPACITY = 256
        const val MAX_BYTES_PER_CHAR = 3
    }
}
