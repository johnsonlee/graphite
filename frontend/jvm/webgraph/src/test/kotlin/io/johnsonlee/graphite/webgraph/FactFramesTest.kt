package io.johnsonlee.graphite.webgraph

import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.security.MessageDigest
import java.util.HexFormat
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class FactFramesTest {
    @Test
    fun framesCrossBufferBoundariesAndKeepExactRawDigest() {
        val values = listOf(65_533, 1, 65_537, FACT_ITEM_BYTES).map { size ->
            ByteArray(size) { (it % 251).toByte() }
        }
        withPayload(frames(values)) { path, seal ->
            val actual = framedItems(path, values.size.toULong(), seal) { it }.toList()
            assertEquals(values.size, actual.size)
            values.zip(actual).forEach { (expected, bytes) -> assertContentEquals(expected, bytes) }
        }
    }

    @Test
    fun countBoundaryDiscardsReadAheadAndReopensAfterYield() {
        val values = List(129) { byteArrayOf(it.toByte()) }
        withPayload(frames(values)) { path, seal ->
            var decoded = 0
            val items = framedItems(path, 129uL, seal) { decoded++; it }.iterator()
            assertContentEquals(values.first(), items.next())
            assertEquals(128, decoded)
            // This byte was eligible for read-ahead in the first 64 KiB buffer.
            val replacement = frames(values.dropLast(1) + listOf(byteArrayOf(42)))
            Files.write(path, replacement)
            repeat(127) { assertContentEquals(values[it + 1], items.next()) }
            assertEquals(128, decoded)
            assertContentEquals(byteArrayOf(42), items.next())
            assertEquals(129, decoded)
            assertFailsWith<IllegalArgumentException> { items.hasNext() }
        }
    }

    @Test
    fun byteBoundaryClosesAndReopensAtConsumedPosition() {
        val values = List(3) { ByteArray(128 * 1024 - Int.SIZE_BYTES) { it.toByte() } }
        withPayload(frames(values)) { path, seal ->
            var decoded = 0
            val items = framedItems(path, 3uL, seal) { decoded++; it }.iterator()
            assertContentEquals(values[0], items.next())
            assertEquals(2, decoded) // Two frames occupy exactly 256 KiB.
            assertContentEquals(values[1], items.next())
            // Removing the path while paused must affect the next reopened batch.
            Files.delete(path)
            Files.write(path, frames(values.take(2)))
            assertFailsWith<EOFException> { items.next() }
            assertEquals(2, decoded)
        }
    }

    @Test
    fun truncationDuringDecodeRejectsTheBatchBeforeYield() {
        val values = listOf(byteArrayOf(7), byteArrayOf(8))
        val complete = frames(values)
        withPayload(complete) { path, seal ->
            val items = framedItems(path, 2uL, seal) { bytes ->
                if (bytes.contentEquals(values.last())) {
                    Files.newByteChannel(path, StandardOpenOption.WRITE).use { channel ->
                        channel.truncate(complete.size.toLong() - 1)
                    }
                }
                bytes
            }.iterator()
            val failure = assertFailsWith<IllegalArgumentException> { items.hasNext() }
            assertEquals("Fact payload length changed during the batch", failure.message)
            Files.write(path, complete)
            assertEquals(values.size, framedItems(path, 2uL, seal) { it }.count())
        }
    }

    @Test
    fun invalidAndTruncatedFramesFailBeforeDecode() {
        val invalid = listOf(-1, 0, FACT_ITEM_BYTES + 1, 2).map {
            ByteBuffer.allocate(5).putInt(it).put(1).array()
        }
        for (raw in invalid) withPayload(raw) { path, seal ->
            assertFailsWith<IllegalArgumentException> {
                framedItems(path, 1uL, seal) { error("Invalid frame was decoded") }.toList()
            }
        }
        for (length in 0..3) withPayload(ByteArray(length)) { path, seal ->
            assertFailsWith<EOFException> {
                framedItems(path, 1uL, seal) { error("Truncated prefix was decoded") }.toList()
            }
        }
    }

    @Test
    fun exactInventoryAndSealAreRequiredIncludingEmptyFamilies() {
        withPayload(frames(listOf(byteArrayOf(7), byteArrayOf(8)))) { path, seal ->
            for (count in listOf(0uL, 1uL)) assertFailsWith<IllegalArgumentException> {
                framedItems(path, count, seal) { it }.toList()
            }
            assertFailsWith<EOFException> { framedItems(path, 3uL, seal) { it }.toList() }
            assertFailsWith<IllegalArgumentException> {
                framedItems(path, 2uL, seal.copy(sha256 = "0".repeat(64))) { it }.toList()
            }
            assertFailsWith<IllegalArgumentException> {
                framedItems(path, 2uL, seal.copy(bytes = seal.bytes + 1)) { it }.toList()
            }
        }
        withPayload(byteArrayOf()) { path, seal ->
            assertFalse(framedItems(path, 0uL, seal) { it }.iterator().hasNext())
        }
    }

    @Test
    fun decodeFailurePropagatesAndFreshReadCanRetry() {
        withPayload(frames(listOf(byteArrayOf(7)))) { path, seal ->
            val failure = IllegalStateException("decoder failure")
            val actual = assertFailsWith<IllegalStateException> {
                framedItems(path, 1uL, seal) { throw failure }.toList()
            }
            assertTrue(actual === failure)
            assertContentEquals(byteArrayOf(7), framedItems(path, 1uL, seal) { it }.single())
        }
    }

    private fun frames(values: List<ByteArray>): ByteArray = ByteArrayOutputStream().also { bytes ->
        DataOutputStream(bytes).use { output ->
            for (value in values) { output.writeInt(value.size); output.write(value) }
        }
    }.toByteArray()

    private fun withPayload(bytes: ByteArray, block: (Path, FactSeal) -> Unit) {
        val path = Files.createTempFile("fact-frames-", ".bin")
        try {
            Files.write(path, bytes)
            val digest = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes))
            block(path, FactSeal(bytes.size.toLong(), digest))
        } finally {
            Files.deleteIfExists(path)
        }
    }
}
