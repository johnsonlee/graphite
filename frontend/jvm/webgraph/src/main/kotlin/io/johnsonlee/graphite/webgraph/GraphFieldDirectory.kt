package io.johnsonlee.graphite.webgraph

import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.MappedByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.StandardOpenOption.READ
import java.security.DigestOutputStream
import java.security.MessageDigest
import java.util.Collections
import java.util.HexFormat

internal const val FIELD_DIRECTORY = "field-directory"
internal const val FIELD_MARKER = 0x80
private const val DIRECTORY_MAGIC = 0x47465831 // GFX1
private const val ENTRY_BYTES = 64
private const val FOOTER_BYTES = 24
private const val MAX_FIELDS = 65535
private const val HEADER_BYTES = 2L * Int.SIZE_BYTES
private const val CORE_BLOCK = 1L shl 30
private const val FIELD_NODE_CODEC = "required 2"

/**
 * The first eight bytes still precede the same node records. The marked version byte and the sealed
 * directory name must agree. Unmarked files never probe their tail for an accidental magic number.
 */
internal class GraphFieldDirectory private constructor(
    private val dir: Path,
    val coreEnd: Long,
    private val entries: Map<GraphFieldKey, FieldEntry>
) {
    val keys = Collections.unmodifiableSet(entries.keys)
    private val nodeRows = lazy { FieldNodeRows(dir, coreEnd) }
    private val nodes by nodeRows

    // The mapped loader uses the very same mappings whose bounds have already been checked.
    val nodeOffsets: NodeOffsetIndex get() = nodes.offsets
    val mappedCore: MappedByteBuffer get() = nodes.core.single()

    /** Validate every offset once, even the nodes without a field. A column can never be a node record. */
    fun checkOffsets() {
        // The first open checks the full stream. Explicit rechecks must still detect in-place changes.
        if (nodeRows.isInitialized()) nodes.recheckOffsets() else nodeRows.value
    }

    fun read(key: GraphFieldKey): FieldColumn =
        FileChannel.open(dir.resolve(GraphStore.NODE_DATA_FILE), READ, NOFOLLOW_LINKS).use { channel ->
            val entry = entries.getValue(key)
            if (nodeRows.isInitialized() && entry.canStreamRows) entry.readSparse(channel) else checked(entry, channel)
        }

    private fun checked(entry: FieldEntry, channel: FileChannel): FieldColumn =
        entry.readFrom(channel).also { it.validateRows(nodes) }

    fun requireIdentical(key: GraphFieldKey, digest: ByteArray) {
        checkGraphIntegrity(entries.getValue(key).digest.contentEquals(digest)) { "Field changed while copying $key" }
    }

    fun verify(accept: (GraphField) -> Unit = {}) {
        checkOffsets()
        FileChannel.open(dir.resolve(GraphStore.NODE_DATA_FILE), READ, NOFOLLOW_LINKS).use { channel ->
            for (entry in entries.values) accept(checked(entry, channel))
        }
    }

    companion object {
        fun nativeDeclaration(name: String, attributes: Map<String, String>): String =
            if (name == GraphStore.NODE_DATA_FILE && FIELD_DIRECTORY in attributes) FIELD_NODE_CODEC else "required 1"

        fun read(dir: Path, seal: String): GraphFieldDirectory {
            val path = dir.resolve(GraphStore.NODE_DATA_FILE)
            checkGraphIntegrity(Files.isRegularFile(path, NOFOLLOW_LINKS)) { "Missing or unsafe $path" }
            FileChannel.open(path, READ, NOFOLLOW_LINKS).use { channel ->
                val end = channel.size() - FOOTER_BYTES
                checkGraphIntegrity(end >= HEADER_BYTES) { "Truncated field footer in $path" }
                val header = channel.readAt(0, Int.SIZE_BYTES).int
                val first = NodeSerializer.MAGIC_NODEDATA or FIELD_MARKER or NodeSerializer.LEGACY_FORMAT_VERSION
                val last = NodeSerializer.MAGIC_NODEDATA or FIELD_MARKER or NEWEST_NODE_FORMAT
                checkGraphIntegrity(header in first..last) { "Missing marker or unknown node format for $path" }
                val footer = channel.readAt(end, FOOTER_BYTES)
                val magic = footer.int
                val count = footer.int
                val coreEnd = footer.long
                val start = footer.long
                checkGraphIntegrity(magic == DIRECTORY_MAGIC && count in 1..MAX_FIELDS) { "Invalid field footer in $path" }
                val length = count * ENTRY_BYTES
                checkGraphIntegrity(start == end - length && coreEnd in HEADER_BYTES..start) { "Invalid field bounds in $path" }
                val table = channel.readAt(start, length)
                val sha = MessageDigest.getInstance(NodeSerializer.DIGEST_ALGORITHM)
                sha.update(table.array())
                val computed = HexFormat.of().formatHex(sha.digest(footer.array()))
                checkGraphIntegrity(computed == seal) { "Field directory digest mismatch in $path" }
                val entries = readEntries(table, coreEnd, start)
                return GraphFieldDirectory(dir, coreEnd, entries)
            }
        }

        private fun readEntries(table: ByteBuffer, coreEnd: Long, start: Long): Map<GraphFieldKey, FieldEntry> {
            val result = linkedMapOf<GraphFieldKey, FieldEntry>()
            var previous: GraphFieldKey? = null
            var next = coreEnd
            while (table.hasRemaining()) {
                val family = table.get().toUByte().toInt()
                val wire = table.get().toUByte().toInt()
                val flags = table.short
                val kind = table.int
                val field = table.int
                val reserved = table.int
                checkGraphIntegrity(GraphFieldKey.isValid(family, kind, field)) { "Invalid field address ($family, $kind, $field)" }
                val key = GraphFieldKey(family, kind, field)
                checkGraphIntegrity(flags.toInt() == 0 && reserved == 0) { "Unsupported required field or flags for $key" }
                checkGraphIntegrity(key.accepts(wire) && (previous == null || previous < key)) { "Invalid or unordered field $key" }
                val offset = table.long
                val size = table.long
                checkGraphIntegrity(next == offset && size in 0L..(start - next)) { "Invalid field range for $key" }
                result[key] = FieldEntry(key, wire, offset, size, ByteArray(NodeSerializer.DIGEST_BYTES).also(table::get))
                previous = key
                next += size
            }
            checkGraphIntegrity(next == start) { "Unclaimed bytes before the field directory" }
            return result
        }

        private fun FileChannel.readAt(offset: Long, size: Int): ByteBuffer {
            val dst = ByteBuffer.allocate(size)
            while (dst.hasRemaining()) checkGraphIntegrity(read(dst, offset + dst.position()) > 0) { "Truncated field directory" }
            return dst.flip()
        }
    }
}

/** A save owns one immutable set of columns, sorted by logical address independently of insertion order. */
internal class GraphFieldWriter(
    private val original: GraphFieldDirectory?,
    changes: Iterable<GraphField>,
    private val attributes: MutableMap<String, String>
) {
    private val fields = sortedMapOf<GraphFieldKey, GraphField>()
    private val supplied = mutableSetOf<GraphFieldKey>()

    init {
        original?.verify { fields[it.key] = it }
        for (field in changes) {
            require(supplied.add(field.key)) { "Duplicate graph field ${field.key}" }
            val replaced = fields.put(field.key, field)
            require(replaced == null || replaced.wire == field.wire) { "Encoding change for ${field.key} requires a new field id" }
        }
        require(fields.size <= MAX_FIELDS) { "Too many fields" }
    }

    val marker get() = if (fields.isEmpty()) 0 else FIELD_MARKER

    /** All bytes go through NodeDataWriter's existing layout digest, including the directory and footer. */
    fun finish(output: DataOutputStream, coreEnd: Long) {
        if (fields.isEmpty()) return
        val table = ByteBuffer.allocate(fields.size * ENTRY_BYTES + FOOTER_BYTES)
        var next = coreEnd
        for ((key, column) in fields) {
            val digest = MessageDigest.getInstance(NodeSerializer.DIGEST_ALGORITHM)
            val length = column.openStream().use { it.copyTo(DigestOutputStream(output, digest)) }
            checkGraphIntegrity(length == column.size) { "Truncated field $key" }
            table.put(key.family.toByte()).put(column.wire.toByte()).putShort(0)
            table.putInt(key.kind).putInt(key.id).putInt(0)
            // An mmap view can change after verification. Check the bytes actually written before sealing the new graph.
            val copied = digest.digest()
            if (key !in supplied) original?.requireIdentical(key, copied)
            table.putLong(next).putLong(length).put(copied)
            next = Math.addExact(next, length)
        }
        table.putInt(DIRECTORY_MAGIC).putInt(fields.size).putLong(coreEnd).putLong(next)
        output.write(table.array())
        val digest = MessageDigest.getInstance(NodeSerializer.DIGEST_ALGORITHM).digest(table.array())
        attributes[FIELD_DIRECTORY] = HexFormat.of().formatHex(digest)
        attributes[GraphSections.ATTRIBUTE + GraphStore.NODE_DATA_FILE] = FIELD_NODE_CODEC
    }
}

/** Node fields have meaningful row keys even when node IDs are sparse. Never read a header across the core boundary. */
private class FieldNodeRows(dir: Path, private val coreEnd: Long) : FieldNodeCheck {
    val offsets = dir.resolve(NODE_OFFSETS_FILE).let { path ->
        checkGraphIntegrity(Files.isRegularFile(path, NOFOLLOW_LINKS)) { "Missing or unsafe $path" }
        try {
            MappedNodeOffsetIndex.loadChecked(path, ::checkOffset)
        } catch (invalid: IllegalArgumentException) {
            throw GraphIntegrityException("Invalid $path: ${invalid.message}", invalid)
        }
    }
    // Use one mapping for ordinary graphs, and split only when the native data exceeds ByteBuffer's limit.
    // The small overlap keeps a node header crossing a segment boundary available in the preceding block.
    private val blockSize = if (coreEnd <= Int.MAX_VALUE) coreEnd else CORE_BLOCK
    val core by lazy {
        FileChannel.open(dir.resolve(GraphStore.NODE_DATA_FILE), READ, NOFOLLOW_LINKS).use { channel ->
            Array(Math.toIntExact((coreEnd - 1) / blockSize + 1)) { index ->
                val start = index * blockSize
                channel.map(FileChannel.MapMode.READ_ONLY, start, minOf(coreEnd - start, blockSize + NODE_HEADER_BYTES - 1))
            }
        }
    }

    fun recheckOffsets() {
        for (id in 0 until offsets.size) checkOffset(id, offsets.offset(id))
    }

    private fun checkOffset(id: Int, position: Long) {
        checkGraphIntegrity(position == -1L || position in HEADER_BYTES..(coreEnd - NODE_HEADER_BYTES)) {
            "Node offset outside core for $id"
        }
    }

    override fun matches(row: Long, tag: Int): Boolean {
        val start = if (row < offsets.size) offsets.offset(row.toInt()) else -1L
        if (start !in HEADER_BYTES..(coreEnd - NODE_HEADER_BYTES)) return false
        val block = core[(start / blockSize).toInt()]
        val pos = (start % blockSize).toInt()
        return block.getInt(pos) == row.toInt() && block.get(pos + Int.SIZE_BYTES).toUByte().toInt() == tag
    }
}
