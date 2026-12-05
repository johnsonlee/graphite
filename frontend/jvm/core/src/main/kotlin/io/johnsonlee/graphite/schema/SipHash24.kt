package io.johnsonlee.graphite.schema

import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Keyed probe hash for the private scratch index. Full key bytes decide equality.
 *
 * SipHash-2-4, following Aumasson and Bernstein's CC0 reference implementation.
 */
@Suppress("MagicNumber") // Keep the fixed algorithm constants next to their operations.
internal class SipHash24(private val key0: Long, private val key1: Long) {
    private var v0 = 0L
    private var v1 = 0L
    private var v2 = 0L
    private var v3 = 0L

    fun hash(bytes: ByteArray): Long {
        v0 = key0 xor 0x736f6d6570736575L
        v1 = key1 xor 0x646f72616e646f6dL
        v2 = key0 xor 0x6c7967656e657261L
        v3 = key1 xor 0x7465646279746573L

        val input = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        while (input.remaining() >= Long.SIZE_BYTES) compress(input.long)
        var tail = bytes.size.toLong() shl 56
        for (i in 0 until input.remaining()) {
            tail = tail or ((input.get().toLong() and 0xffL) shl (i * Byte.SIZE_BITS))
        }
        compress(tail)

        v2 = v2 xor 0xffL
        repeat(4) { round() }
        return v0 xor v1 xor v2 xor v3
    }

    private fun compress(word: Long) {
        v3 = v3 xor word
        repeat(2) { round() }
        v0 = v0 xor word
    }

    private fun round() {
        v0 += v1
        v1 = java.lang.Long.rotateLeft(v1, 13) xor v0
        v0 = java.lang.Long.rotateLeft(v0, 32)
        v2 += v3
        v3 = java.lang.Long.rotateLeft(v3, 16) xor v2
        v0 += v3
        v3 = java.lang.Long.rotateLeft(v3, 21) xor v0
        v2 += v1
        v1 = java.lang.Long.rotateLeft(v1, 17) xor v2
        v2 = java.lang.Long.rotateLeft(v2, 32)
    }
}
