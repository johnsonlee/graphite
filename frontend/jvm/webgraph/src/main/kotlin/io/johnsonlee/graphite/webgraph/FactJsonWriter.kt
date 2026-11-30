package io.johnsonlee.graphite.webgraph

import java.io.Writer
import java.nio.ByteBuffer
import java.nio.CharBuffer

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

    fun bytes(): ByteArray {
        val encoder = Charsets.UTF_8.newEncoder()
        val output = ByteBuffer.allocate(minOf(FACT_ITEM_BYTES, count * MAX_BYTES_PER_CHAR))
        val encoded = encoder.encode(CharBuffer.wrap(chars, 0, count), output, true)
        if (!encoded.isUnderflow) {
            require(!encoded.isOverflow) { "Oversized fact JSON item" }
            encoded.throwException()
        }
        // UTF-8 has no shift state or trailing bytes to flush after end-of-input.
        return output.array().let { if (output.position() == it.size) it else it.copyOf(output.position()) }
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
