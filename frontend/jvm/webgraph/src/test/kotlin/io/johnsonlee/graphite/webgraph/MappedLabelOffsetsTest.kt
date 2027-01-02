package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.fastutil.io.BinIO
import it.unimi.dsi.webgraph.ImmutableGraph
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class MappedLabelOffsetsTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val dir get() = folder.root.toPath()

    private val file get() = dir.resolve(LABEL_PREFIX_FILE)

    private fun source(values: IntArray) = GraphStore.PrecomputedImmutableGraph(
        GraphStore.PrecomputedAdjacency(values.lastIndex, intArrayOf(), values))

    @Test
    fun `constant runs crossing blocks retain arbitrary interior offsets and survive replacement`() {
        val original = IntArray(16389) { 12 }
        original[0] = 0
        original[4095] = 1
        original[8192] = Int.MAX_VALUE
        original[8193] = Int.MIN_VALUE
        original[original.lastIndex] = 90000
        BinIO.storeInts(original, file.toFile())
        val forward = source(IntArray(original.size).also { it[it.lastIndex] = original.last() })
        val offsets = loadMappedLabelOffsets(dir, forward)
        val replacement = dir.resolve("replacement")
        BinIO.storeInts(IntArray(original.size), replacement.toFile())
        Files.move(replacement, file, StandardCopyOption.REPLACE_EXISTING)
        original.indices.forEach { assertEquals(original[it], offsets[it]) }
        assertFailsWith<IndexOutOfBoundsException> { offsets[-1] }
        assertFailsWith<IndexOutOfBoundsException> { offsets[original.size] }
    }

    @Test
    fun `missing short and stale prefixes rebuild from outdegrees including high fanout and partial tail`() {
        val expected = IntArray(12291) { if (it < 4096) 0 else 90000 }
        expected[expected.lastIndex]++
        val forward = source(expected)
        fun verify() {
            val offsets = loadMappedLabelOffsets(dir, forward)
            expected.indices.forEach { assertEquals(expected[it], offsets[it]) }
        }
        verify()
        BinIO.storeInts(intArrayOf(0, 90001), file.toFile())
        verify()
        BinIO.storeInts(IntArray(expected.size), file.toFile())
        verify()
    }

    @Test
    fun `empty graph has one sentinel and cumulative overflow is rejected`() {
        val empty = source(intArrayOf(0))
        assertEquals(0, loadMappedLabelOffsets(dir, empty)[0])
        BinIO.storeInts(intArrayOf(0), file.toFile())
        assertEquals(0, loadMappedLabelOffsets(dir, empty)[0])
        val overflow = object : ImmutableGraph() {
            override fun numNodes() = 2
            override fun numArcs() = Int.MAX_VALUE.toLong() + 1
            override fun randomAccess() = true
            override fun outdegree(x: Int) = if (x == 0) Int.MAX_VALUE else 1
            override fun copy(): ImmutableGraph = this
        }
        assertFailsWith<IllegalArgumentException> { loadMappedLabelOffsets(dir, overflow) }
    }
}
