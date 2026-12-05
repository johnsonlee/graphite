package io.johnsonlee.graphite.webgraph

import java.io.RandomAccessFile

internal const val MAX_LEGACY_LIST_DEPTH = 128

/** Walk untrusted historical node records using their declared fields, without materializing nodes or indexing by input counts. */
internal class LegacyFrameReader(
    internal val input: RandomAccessFile,
    internal val version: Int,
    stringCount: (() -> Int)? = null
) {
    constructor(input: RandomAccessFile, version: Int, stringCount: Int) : this(input, version, { stringCount })

    private val end = input.length()
    private val dictionarySize by lazy(LazyThreadSafetyMode.NONE) { stringCount?.invoke()?.also { require(it >= 0) } }

    init {
        require(version in NodeSerializer.LEGACY_FORMAT_VERSION..NodeSerializer.FORMAT_VERSION)
    }

    fun readNodeId(): Int {
        val id = input.readInt()
        checkFields(input.readUnsignedByte())
        return id
    }

    internal fun skip(bytes: Long) {
        val at = input.filePointer
        require(bytes >= 0 && bytes <= end - at) { "Truncated node record at $at" }
        input.seek(at + bytes)
    }

    internal fun stringId() {
        val id = input.readInt()
        val size = dictionarySize ?: return
        require(id in 0 until size) { "Invalid string reference $id" }
    }

    internal fun stringIds(count: Int) = repeat(count) { stringId() }

    internal fun optionalString() {
        if (input.readBoolean()) stringId()
    }

    internal fun method() {
        stringIds(2)
        stringIds(count(Int.SIZE_BYTES))
        stringId()
    }

    internal fun nodeIds() = skip(count(Int.SIZE_BYTES).toLong() * Int.SIZE_BYTES)

    internal fun values(depth: Int) = repeat(count(1)) { value(depth) }

    internal fun annotationValues() {
        val legacy = version == NodeSerializer.LEGACY_FORMAT_VERSION
        repeat(count(if (legacy) 2 * Int.SIZE_BYTES else Int.SIZE_BYTES + 1)) {
            stringId()
            if (legacy) stringId() else value(0)
        }
    }

    private fun count(minimumBytes: Int): Int {
        val size = input.readInt()
        require(size >= 0 && size <= (end - input.filePointer) / minimumBytes) { "Invalid legacy record count $size" }
        return size
    }
}
