package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.io.ByteBufferInputStream
import java.io.InputStream
import java.io.SequenceInputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.security.MessageDigest
import java.util.Collections

/**
 * Stable address of an additive field. [family] selects a namespace in [GraphFieldIds], [kind] a record kind in
 * that namespace. The first 65535 field numbers are reserved for native records. Never reuse a field number.
 */
data class GraphFieldKey(val family: Int, val kind: Int, val id: Int) : Comparable<GraphFieldKey> {
    init {
        require(isValid(family, kind, id)) { "Invalid field address ($family, $kind, $id)" }
    }

    override fun compareTo(other: GraphFieldKey): Int = when {
        family != other.family -> family.compareTo(other.family)
        kind != other.kind -> kind.compareTo(other.kind)
        else -> id.compareTo(other.id)
    }

    internal fun accepts(wire: Int): Boolean =
        wire in 1..UByte.MAX_VALUE.toInt() && (GraphFieldIds.registeredWire(family, kind, id) ?: wire) == wire

    internal companion object {
        fun isValid(family: Int, kind: Int, id: Int): Boolean =
            family in GraphFieldIds.NODE..GraphFieldIds.INDEX && kind >= 0 && id >= GraphFieldIds.FIRST_EXTENSION
    }
}

/**
 * Immutable optional field stored in the node file. [GraphStore.field] returns a checked view of one column.
 * Reuse this handle for multiple rows. Unrecognized optional encodings are available as raw bytes.
 */
sealed interface GraphField {
    val key: GraphFieldKey
    val wire: Int
    val size: Long
    fun openStream(): InputStream

    /** Sparse integer value, or null for an absent row. Calling this on a different encoding is an error. */
    fun value(row: Long): Int?

    companion object {
        /** Row keys are stable within the field's scope. For node fields the key is the node ID. */
        fun sparse(key: GraphFieldKey, values: Map<Long, Int>): GraphField {
            val buffer = ByteBuffer.allocate(Math.multiplyExact(values.size, ROW_BYTES))
            for ((row, value) in values.toSortedMap()) buffer.putLong(row).putInt(value)
            return field(key, GraphFieldIds.SPARSE_I32, buffer.array())
        }

        /** Snapshot the caller's bytes. Unknown positive byte encodings remain opaque and can round-trip. */
        fun bytes(key: GraphFieldKey, wire: Int, bytes: ByteArray): GraphField = field(key, wire, bytes.copyOf())

        private fun field(key: GraphFieldKey, wire: Int, bytes: ByteArray): GraphField {
            require(key.accepts(wire)) { "Unsupported encoding $wire for $key" }
            return FieldColumn(key, wire, bytes.size.toLong()) { start, length ->
                ByteBuffer.wrap(bytes, start.toInt(), length).slice()
            }.also { it.validateRows() }
        }
    }
}

private const val ROW_BYTES = Long.SIZE_BYTES + Int.SIZE_BYTES
private const val ROWS_PER_BLOCK = 1 shl 24
private const val BLOCK_BYTES = ROW_BYTES * ROWS_PER_BLOCK

/** Primitive row checks avoid boxing each key during the initial scan of a sparse column. */
internal fun interface FieldNodeCheck {
    fun matches(row: Long, tag: Int): Boolean
}

/** Each block ends on a row boundary. A single field can exceed the JVM's limit for a ByteBuffer. */
internal class FieldColumn(
    override val key: GraphFieldKey,
    override val wire: Int,
    override val size: Long,
    map: (Long, Int) -> ByteBuffer
) : GraphField {
    private val data = Array(Math.toIntExact(if (size == 0L) 0L else (size - 1) / BLOCK_BYTES + 1)) { index ->
        val start = index.toLong() * BLOCK_BYTES
        map(start, minOf(size - start, BLOCK_BYTES.toLong()).toInt())
    }

    override fun openStream(): InputStream =
        SequenceInputStream(Collections.enumeration(data.map { ByteBufferInputStream(it.duplicate()) }))

    override fun value(row: Long): Int? {
        require(wire == GraphFieldIds.SPARSE_I32) { "$key is not a sparse integer field" }
        var lo = 0L
        var hi = size / ROW_BYTES
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            val block = data[(mid / ROWS_PER_BLOCK).toInt()]
            val offset = (mid % ROWS_PER_BLOCK).toInt() * ROW_BYTES
            val candidate = block.getLong(offset)
            when {
                candidate < row -> lo = mid + 1
                candidate > row -> hi = mid
                else -> return block.getInt(offset + Long.SIZE_BYTES)
            }
        }
        return null
    }

    internal fun digest(): ByteArray {
        val sha = MessageDigest.getInstance(NodeSerializer.DIGEST_ALGORITHM)
        for (block in data) sha.update(block.duplicate())
        return sha.digest()
    }

    internal fun validateRows(nodes: FieldNodeCheck? = null) {
        if (wire != GraphFieldIds.SPARSE_I32) return
        checkGraphIntegrity(size % ROW_BYTES == 0L) { truncated(key) }
        val rows = SparseRows(key, nodes)
        for (block in data) rows.check(block)
    }
}

private class SparseRows(private val key: GraphFieldKey, private val nodes: FieldNodeCheck?) {
    private var previous = -1L

    fun check(block: ByteBuffer) {
        for (index in 0 until block.limit() step ROW_BYTES) {
            val row = block.getLong(index)
            checkGraphIntegrity(row > previous) { "Invalid or unsorted row $row in $key" }
            if (key.family == GraphFieldIds.NODE && nodes != null) {
                checkGraphIntegrity(nodes.matches(row, key.kind)) { "Wrong or absent node $row in $key" }
            }
            previous = row
        }
    }
}

private const val CHECK_WINDOW = ROW_BYTES * 4096

private fun truncated(key: GraphFieldKey) = "Truncated sparse field $key"

internal class FieldEntry(
    val key: GraphFieldKey,
    val wire: Int,
    val offset: Long,
    val size: Long,
    val digest: ByteArray
) {
    private fun mapped(channel: FileChannel) = FieldColumn(key, wire, size) { start, length ->
        channel.map(FileChannel.MapMode.READ_ONLY, offset + start, length.toLong())
    }

    fun readFrom(channel: FileChannel): FieldColumn = mapped(channel).also { checkDigest(it.digest()) }

    private fun checkDigest(actual: ByteArray) {
        checkGraphIntegrity(actual.contentEquals(digest)) { "Field digest mismatch for $key" }
    }

    /** A point lookup need not fault every page of the retained mapping. Node keys also require core validation. */
    val canStreamRows: Boolean
        get() = wire == GraphFieldIds.SPARSE_I32 &&
            size >= CHECK_WINDOW && size % ROW_BYTES == 0L

    fun readSparse(channel: FileChannel, nodes: FieldNodeCheck? = null): FieldColumn {
        require(canStreamRows && (key.family != GraphFieldIds.NODE || nodes != null))
        val length = channel.size()
        checkGraphIntegrity(offset <= length - size) { truncated(key) }
        val buffer = ByteBuffer.allocate(CHECK_WINDOW)
        val sha = MessageDigest.getInstance(NodeSerializer.DIGEST_ALGORITHM)
        val rows = SparseRows(key, nodes)
        var invalid: GraphIntegrityException? = null
        var pos = 0L
        while (pos < size) {
            buffer.clear().limit(minOf(size - pos, CHECK_WINDOW.toLong()).toInt())
            while (buffer.hasRemaining()) {
                checkGraphIntegrity(channel.read(buffer, offset + pos + buffer.position()) > 0) { truncated(key) }
            }
            buffer.flip()
            sha.update(buffer.array(), 0, buffer.limit())
            // As for a mapped column, a digest mismatch takes precedence over any invalid row.
            if (invalid == null) {
                try {
                    rows.check(buffer)
                } catch (failure: GraphIntegrityException) {
                    invalid = failure
                }
            }
            pos += buffer.limit()
        }
        checkDigest(sha.digest())
        invalid?.let { throw it }
        checkGraphIntegrity(channel.size() == length) { "File size changed while reading $key" }
        return mapped(channel)
    }
}
