package io.johnsonlee.graphite.webgraph

import java.io.DataInputStream
import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.CRC32

/** Verify the persistent index without allocating arrays from file counts or deserializing graph.strings. */
internal fun checkDerivedIndex(dir: Path) {
    val path = dir.resolve(GraphStore.CALL_SITE_STRING_INDEX_FILE)
    val checksum = CRC32()
    DataInputStream(Files.newInputStream(path).buffered()).use { input ->
        fun int() = input.readInt().also(checksum::updateInt)
        require(int() == CALL_SITE_STRING_INDEX_MAGIC && int() == CALL_SITE_STRING_INDEX_VERSION)
        val strings = int()
        val calls = int()
        require(strings >= 0 && calls in 0..readGraphNodeDataHeader(dir).second)
        val identity = ByteArray(CALL_SITE_STRING_INDEX_CONTENT_IDENTITY_BYTES)
        input.readFully(identity)
        checksum.update(identity)
        val binding = dir.resolve(CALL_SITE_STRING_CONTENT_IDENTITY_FILE)
        require(Files.size(binding) == identity.size.toLong() && identity.contentEquals(Files.readAllBytes(binding)))
        val counts = IntArray(CALL_SITE_STRING_PROPERTY_COUNT) { int() }
        require(counts.all { it in 0..strings && it <= calls })
        val postings = int()
        require(postings > 0)
        require(input.readLong().also(checksum::updateLong) > 0)
        val ints = counts.sumOf { 2L * it + calls }
        val longs = strings.toLong() + postings
        val size = CALL_SITE_STRING_INDEX_HEADER_BYTES + ints * Int.SIZE_BYTES + (longs + 1) * Long.SIZE_BYTES
        require(size == Files.size(path))
        var remaining = ints
        while (remaining-- > 0) int()
        remaining = longs
        while (remaining-- > 0) checksum.updateLong(input.readLong())
        require(input.readLong() == checksum.value && input.read() == -1)
    }
}
