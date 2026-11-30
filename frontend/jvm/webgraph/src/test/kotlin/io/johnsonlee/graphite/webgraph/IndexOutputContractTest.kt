package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertSame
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

    @Test
    fun invalidSizePreservesExistingIndexBeforeOpeningIt() {
        val path = Files.createTempFile("index-size", ".bin")
        val original = byteArrayOf(4, 3, 2, 1)
        try {
            Files.write(path, original)
            for (positional in listOf(true, false)) {
                for (invalid in listOf(0L, -1L, Int.MAX_VALUE.toLong() + 1)) {
                    assertFailsWith<IllegalArgumentException> {
                        openIndexOutput(path, invalid, positional) { error("Invalid size reached header") }.close()
                    }
                    assertContentEquals(original, Files.readAllBytes(path))
                }
            }
        } finally {
            Files.delete(path)
        }
    }

    @Test
    fun headerFailurePropagatesTheOriginalErrorAndReleasesTheChannel() {
        val path = Files.createTempFile("index-header", ".bin")
        val failure = IllegalStateException("incomplete header")
        try {
            val actual = assertFailsWith<IllegalStateException> {
                openIndexOutput(path, Long.SIZE_BYTES.toLong(), positional = true) {
                    putInt(0, 42)
                    throw failure
                }
            }
            assertSame(failure, actual)
        } finally {
            Files.delete(path)
        }
    }

    @Test
    fun rejectedWritesKeepEveryByteInsideTheDeclaredExtent() {
        val path = Files.createTempFile("index-bounds", ".bin")
        val expected = byteArrayOf(1, 2, 3, 4, 5, 6, 7, 8)
        try {
            for (positional in if (Platform.isWindows()) listOf(true) else listOf(true, false)) {
                Files.write(path, ByteArray(12) { -1 })
                openIndexOutput(path, expected.size.toLong(), positional) {
                    putLong(0, 0x0102030405060708L)
                }.use { writer ->
                    assertFailsWith<IndexOutOfBoundsException> { writer.put(-1, 0) }
                    assertFailsWith<IndexOutOfBoundsException> { writer.put(8, 0) }
                    assertFailsWith<IndexOutOfBoundsException> { writer.putInt(5, 0) }
                    assertFailsWith<IndexOutOfBoundsException> { writer.putLong(1, 0L) }
                    assertFailsWith<IndexOutOfBoundsException> { writer.putLong(Int.MAX_VALUE, 0L) }
                }
                assertEquals(expected.size.toLong(), Files.size(path))
                assertContentEquals(expected, Files.readAllBytes(path))
            }
        } finally {
            Files.delete(path)
        }
    }

    private fun bytes(write: DataOutputStream.() -> Unit): ByteArray {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use(write)
        return buffer.toByteArray()
    }
}
