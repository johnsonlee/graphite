package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertFailsWith

class IndexOutputContractTest {
    @Test
    fun positionalIndexesKeepWireBytesForHolesDuplicatesAndInterleavedTags() {
        val tags = nodeTagEntries()
        val first = tags.first()
        val last = tags.last()
        val counts = IntArray(UByte.MAX_VALUE.toInt() + 1).apply { this[first] = 2; this[last] = 1 }
        val expectedOffsets = bytes {
            writeInt(NodeSerializer.MAGIC_NODEOFFSETS or NodeSerializer.FORMAT_VERSION)
            writeInt(4)
            listOf(101L, 0L, 0L, 42L).forEach(::writeLong)
        }
        val expectedTypes = bytes {
            writeInt(NodeSerializer.MAGIC_TYPEINDEX or NodeSerializer.FORMAT_VERSION)
            writeInt(tags.size)
            var position = 8L + tags.size * 13L
            for (tag in tags) {
                writeByte(tag)
                writeInt(counts[tag])
                writeLong(position)
                position += counts[tag] * 4L
            }
            listOf(3, 0, 3).forEach(::writeInt)
        }
        val temp = Files.createTempDirectory("index-wire")
        try {
            // Running the mapped control on Windows would itself retain mappings in this directory.
            for (positional in if (Platform.isWindows()) listOf(true) else listOf(true, false)) {
                val offsets = temp.resolve(NODE_OFFSETS_FILE)
                val types = temp.resolve(TYPE_INDEX_FILE)
                Files.write(offsets, ByteArray(expectedOffsets.size + 8) { -1 })
                Files.write(types, ByteArray(expectedTypes.size + 8) { -1 })
                NodeOffsetIndexWriter(offsets, 4, positional).use { writer ->
                    writer.write(3, 7)
                    writer.write(0, 100)
                    writer.write(3, 41)
                    assertFailsWith<IllegalArgumentException> { writer.write(4, 0) }
                    assertFailsWith<IllegalArgumentException> { writer.write(0, Long.MAX_VALUE) }
                }
                TypeIndexWriter(types, counts, positional).use { writer ->
                    writer.write(first, 3)
                    writer.write(last, 3)
                    writer.write(first, 0)
                    assertFailsWith<IllegalArgumentException> { writer.write(last, 0) }
                }
                assertContentEquals(expectedOffsets, Files.readAllBytes(offsets))
                assertContentEquals(expectedTypes, Files.readAllBytes(types))
            }
        } finally {
            deleteFactDirectory(temp)
        }
    }

    private fun bytes(write: DataOutputStream.() -> Unit): ByteArray {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use(write)
        return buffer.toByteArray()
    }
}
