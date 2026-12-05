package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.fastutil.io.BinIO
import it.unimi.dsi.fastutil.longs.AbstractLongBigList
import it.unimi.dsi.fastutil.longs.LongArrayList
import it.unimi.dsi.io.OutputBitStream
import it.unimi.dsi.sux4j.util.EliasFanoMonotoneLongBigList
import it.unimi.dsi.webgraph.BVGraph
import it.unimi.dsi.webgraph.ImmutableGraph
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.FileTime
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith
import kotlin.test.assertSame
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class ForwardOffsetCursorTest {
    @get:Rule val temporary = TemporaryFolder()
    private val offsetsField = BVGraph::class.java.getDeclaredField("offsets").apply { isAccessible = true }

    private fun saved(nodes: Int = 5): String {
        val path = temporary.newFolder().toPath().resolve("forward").toString()
        val adjacency = if (nodes == 0) GraphStore.PrecomputedAdjacency(0, intArrayOf(), intArrayOf(0))
        else GraphStore.PrecomputedAdjacency(5, intArrayOf(1, 4, 3, 4), intArrayOf(0, 2, 2, 3, 4, 4))
        BVGraph.store(GraphStore.PrecomputedImmutableGraph(adjacency), path)
        return path
    }

    private fun monotone(vararg values: Long) = EliasFanoMonotoneLongBigList(LongArrayList(values))

    @Test
    fun prefixPreservesDegreesSuccessorsAndCopyWithoutRetainingTheCursor() {
        val path = saved()
        val expected = BVGraph.load(path)
        val actual = BVGraph.load(path)
        val original = offsetsField.get(actual)
        assertContentEquals(intArrayOf(0, 2, 2, 3, 4, 4), buildCumulativeOutdeg(actual, path))
        assertSame(original, offsetsField.get(actual))
        val copy = actual.copy()
        assertSame(original, offsetsField.get(copy))
        for (node in listOf(4, 0, 3, 1, 2, 0)) {
            for (graph in listOf(actual, copy)) {
                assertEquals(expected.outdegree(node), graph.outdegree(node))
                assertContentEquals(expected.successorArray(node), graph.successorArray(node))
            }
        }
    }

    @Test
    fun cachedOffsetsIncludingStaleCachesKeepTheOriginalLoader() {
        for (stale in listOf(false, true)) {
            val path = saved()
            val cached = Path.of(path + BVGraph.OFFSETS_BIG_LIST_EXTENSION)
            BinIO.storeObject(offsetsField.get(BVGraph.load(path)), cached.toFile())
            if (stale) Files.setLastModifiedTime(cached, FileTime.fromMillis(0))
            val actual = BVGraph.load(path)
            assertEquals<Class<*>>(BVGraph::class.java, actual.javaClass)
            assertContentEquals(intArrayOf(0, 2, 2, 3, 4, 4), buildCumulativeOutdeg(actual, path))
        }
    }

    @Test
    fun emptyGraphDoesNotReadOffsets() {
        val untouched = object : AbstractLongBigList() {
            override fun size64(): Long = error("No offset access for an empty graph")
            override fun getLong(index: Long): Long = error("No offset access for an empty graph")
        }
        val path = saved(0)
        val graph = BVGraph.load(path)
        offsetsField.set(graph, untouched)
        assertContentEquals(intArrayOf(0), buildCumulativeOutdeg(graph, path))
        assertSame(untouched, offsetsField.get(graph))
    }

    @Test
    fun failedDegreeReadRestoresOffsetsAndPreservesDecoderFailure() {
        val path = saved()
        val original = monotone(0, 1_000_000, 1_000_001, 1_000_002, 1_000_003, 1_000_004)
        val reference = BVGraph.load(path)
        val actual = BVGraph.load(path)
        offsetsField.set(reference, original)
        offsetsField.set(actual, original)
        val expected = assertFails { buildCumulativeOutdeg(reference) }
        val failure = assertFails { buildCumulativeOutdeg(actual, path) }
        assertEquals(expected.javaClass, failure.javaClass)
        assertEquals(expected.message, failure.message)
        assertSame(original, offsetsField.get(actual))
        assertSame(original, offsetsField.get(actual.copy()))
    }

    @Test
    fun persistedUnreadSuccessorCorruptionRemainsLazy() {
        val path = saved()
        // Four zero degrees (gamma 0 = 1), then degree one (gamma 1 = 010).
        // The last zero bit begins an unterminated successor encoding. All degree
        // headers and their offsets are valid; decoding that last arc must fail.
        Files.write(Path.of(path + BVGraph.GRAPH_EXTENSION), byteArrayOf(0xf4.toByte()))
        OutputBitStream(Path.of(path + BVGraph.OFFSETS_EXTENSION).toFile()).use { stream ->
            for (delta in longArrayOf(0, 1, 1, 1, 1, 3)) stream.writeLongGamma(delta)
        }
        val expected = BVGraph.load(path)
        val actual = BVGraph.load(path)
        assertContentEquals(intArrayOf(0, 0, 0, 0, 0, 1), buildCumulativeOutdeg(expected))
        assertContentEquals(buildCumulativeOutdeg(expected), buildCumulativeOutdeg(actual, path))
        assertContentEquals(intArrayOf(), actual.successorArray(0))
        val referenceFailure = assertFails { expected.successorArray(4) }
        val failure = assertFails { actual.successorArray(4) }
        assertEquals(referenceFailure.javaClass, failure.javaClass)
        assertEquals(referenceFailure.message, failure.message)
    }

    @Test
    fun prefixRetainsOverflowGuard() {
        val graph = object : ImmutableGraph() {
            override fun numNodes() = 2
            override fun randomAccess() = true
            override fun outdegree(node: Int) = Int.MAX_VALUE
            override fun copy(): ImmutableGraph = this
        }
        assertEquals("Graph has too many edges for byte-addressed labels: 4294967294",
            assertFailsWith<IllegalArgumentException> { buildCumulativeOutdeg(graph) }.message)
    }
}
