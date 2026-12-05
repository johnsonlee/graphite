package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.UnsupportedGraphEncodingException
import java.io.DataInput

internal fun integrity(condition: Boolean, message: () -> String) {
    if (!condition) throw GraphIntegrityException(message())
}

/** Reads the generated legacy layout against an exclusive physical end, before allocating decoded collections. */
internal class LegacyQueryFrame(
    private val input: DataInput,
    start: Long,
    private val end: Long,
    private val version: Int,
    private val dictionarySize: Int?,
    private val member: ((Int) -> Boolean)?,
    private val check: () -> Unit = {}
) {
    var position = start
        private set

    private var fields = 0

    fun read(): Pair<Int, Int> {
        val id = int()
        val tag = byte()
        checkNodeFields(tag)
        return id to tag
    }

    fun skip(bytes: Int) {
        reserve(bytes)
        integrity(input.skipBytes(bytes) == bytes) { "Truncated node field at $position" }
    }

    private fun reserve(bytes: Int) {
        if ((fields++ and NODE_ID_SCAN_CANCELLATION_MASK) == 0) check()
        integrity(bytes >= 0 && bytes.toLong() <= end - position) { "Truncated node field at $position (frame ends at $end)" }
        position += bytes
    }

    private fun int(): Int {
        reserve(Int.SIZE_BYTES)
        return input.readInt()
    }

    private fun byte(): Int {
        reserve(1)
        return input.readUnsignedByte()
    }

    fun stringId() {
        val id = int()
        if (dictionarySize == null) return
        integrity(id in 0 until dictionarySize) { "String reference $id outside dictionary of size $dictionarySize" }
    }

    fun stringIds(count: Int) = repeat(count) { stringId() }

    fun optionalString() {
        if (byte() != 0) stringId()
    }

    private fun count(minimumBytes: Int, negativeIsEmpty: Boolean = true): Int {
        val raw = int()
        // Host range/repeat counts accept a negative as empty. Kotlin List(size) rejects it.
        val size = if (negativeIsEmpty) raw.coerceAtLeast(0) else raw
        integrity(size >= 0 && size.toLong() <= (end - position) / minimumBytes) { "Invalid count $raw at $position" }
        return size
    }

    fun method() {
        stringIds(2)
        stringIds(count(Int.SIZE_BYTES))
        stringId()
    }

    private fun reference(nullable: Boolean) {
        val id = int()
        if (member == null || (nullable && id == -1)) return
        integrity(id >= 0 && member(id)) { "Invalid node reference $id at $position" }
    }

    fun optionalNodeId() = reference(true)

    fun nodeIds() = repeat(count(Int.SIZE_BYTES)) { reference(false) }

    fun enumValues() = repeat(count(1)) { value() }

    fun annotationValues() {
        val legacy = version == NodeSerializer.LEGACY_FORMAT_VERSION
        repeat(count(if (legacy) 2 * Int.SIZE_BYTES else Int.SIZE_BYTES + 1)) {
            stringId()
            if (legacy) stringId() else value()
        }
    }

    fun listSize(): Int {
        if (version == NodeSerializer.LEGACY_FORMAT_VERSION) throw UnsupportedGraphEncodingException("List literal in version $version")
        return count(1, negativeIsEmpty = false)
    }

    /** Every value is self-delimiting; child counts can be walked without allocating a stack or imposing a portable record budget. */
    fun value() {
        var pending = 1L
        while (pending > 0) {
            pending += checkValueFields(byte()).toLong() - 1
        }
    }

    fun unsupportedNode(tag: Int): Nothing = throw UnsupportedGraphEncodingException("Unknown persisted node tag $tag")
}
