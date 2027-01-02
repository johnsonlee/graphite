package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.ComparisonOp
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.ControlFlowKind
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.FullGraphBuilder
import io.johnsonlee.graphite.graph.MmapGraphBuilder
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class ParallelRoundTripTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun `a failed primary decode cannot skip a corrupt arc and resume on the next edge`() {
        val dir = folder.newFolder().toPath()
        val builder = DefaultGraph.Builder()
        for (id in 0..2) builder.addNode(IntConstant(NodeId(id), id))
        val first = DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN)
        builder.addEdge(first).addEdge(first.copy(to = NodeId(2))).addEdge(first.copy(from = NodeId(2)))
        GraphStore.save(builder.build(), dir)
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val graph = GraphStore.load(dir, mode)
            try {
                // Inject only after validation, without exposing mutable storage to callers.
                val labels = when (graph) {
                    is MappedWebGraphBackedGraph -> graph.context.forwardLabels
                    is WebGraphBackedGraph -> graph.edgeStorage("forwardLabels") as ByteArray
                    else -> error("Unexpected reader for $mode")
                }
                checkCorruptPrimary(graph.outgoing(first.from), labels, first)
                checkCorruptPrimary(graph.incoming(first.to), labels, first)
            } finally {
                (graph as? AutoCloseable)?.close()
            }
        }
    }

    private fun WebGraphBackedGraph.edgeStorage(name: String): Any =
        javaClass.getDeclaredField(name).apply { isAccessible = true }.get(this)

    private fun checkCorruptPrimary(edges: Sequence<Edge>, labels: ByteArray, first: Edge) {
        val valid = labels[0]
        labels[0] = 0xff.toByte()
        val cursor = edges.iterator()
        assertFailsWith<IllegalArgumentException> { cursor.next() }
        checkFailed(cursor)
        val lookahead = edges.iterator()
        assertFailsWith<IllegalArgumentException> { lookahead.hasNext() }
        checkFailed(lookahead)
        labels[0] = valid
        assertEquals(first, edges.iterator().next())
        checkFailed(cursor)
        checkFailed(lookahead)
    }

    @Test
    fun `eager and mapped iterators preserve lookahead direct next and exhaustion across parallel and ordinary arcs`() {
        val dir = folder.newFolder().toPath()
        val builder = DefaultGraph.Builder()
        for (id in 0..2) builder.addNode(IntConstant(NodeId(id), id))
        val first = DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN)
        val extra = first.copy(kind = DataFlowKind.PARAMETER_PASS)
        val last = first.copy(to = NodeId(2))
        val other = first.copy(from = NodeId(2))
        listOf(first, extra, last, other).forEach { builder.addEdge(it) }
        GraphStore.save(builder.build(), dir)
        for (mode in listOf(GraphStore.LoadMode.MAPPED, GraphStore.LoadMode.EAGER)) {
            val graph = GraphStore.load(dir, mode)
            try {
                checkIteration(graph.outgoing(first.from), listOf(first, extra, last))
                checkIteration(graph.incoming(first.to), listOf(first, extra, other))
                checkIteration(graph.outgoing(first.to), emptyList())
                checkIteration(graph.incoming(first.from), emptyList())
            } finally {
                (graph as? AutoCloseable)?.close()
            }
        }
    }

    private fun checkFailed(cursor: Iterator<Edge>) {
        repeat(2) {
            assertFailsWith<IllegalStateException> { cursor.next() }
            assertFailsWith<IllegalStateException> { cursor.hasNext() }
        }
    }

    private fun checkIteration(edges: Sequence<Edge>, expected: List<Edge>) {
        val cursor = edges.iterator()
        if (expected.isNotEmpty()) {
            // Leave the primary edge buffered and its parallel group open during the other traversal.
            assertTrue(cursor.hasNext())
            val replay = FutureTask { edges.toList() }
            Thread(replay, "edge-replay").start()
            assertEquals(expected, replay.get(20, TimeUnit.SECONDS))
        }
        val direct = edges.iterator()
        for (edge in expected) {
            assertTrue(cursor.hasNext())
            assertTrue(cursor.hasNext())
            assertEquals(edge, direct.next())
            assertEquals(edge, cursor.next())
        }
        assertFalse(cursor.hasNext())
        assertFalse(cursor.hasNext())
        assertFailsWith<NoSuchElementException> { cursor.next() }
        assertFailsWith<NoSuchElementException> { direct.next() }
        assertEquals(expected, edges.toList())
    }

    @Test
    fun `stopping at the primary edge leaves an invalid parallel label unread in both directions`() {
        val dir = folder.newFolder().toPath()
        val edge = DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN)
        val builder = DefaultGraph.Builder()
        for (id in 0..1) builder.addNode(IntConstant(NodeId(id), id))
        GraphStore.save(builder.addEdge(edge).build(), dir)
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val graph = GraphStore.load(dir, mode)
            try {
                val parallel = when (graph) {
                    is MappedWebGraphBackedGraph -> graph.context.parallel
                    is WebGraphBackedGraph -> graph.edgeStorage("parallel") as ParallelEdges
                    else -> error("Unexpected reader for $mode")
                }
                parallel.add(0, 0xff, null)
                checkCorruptParallel(graph.outgoing(edge.from), edge)
                checkCorruptParallel(graph.incoming(edge.to), edge)
            } finally {
                (graph as? AutoCloseable)?.close()
            }
        }
    }

    private fun checkCorruptParallel(edges: Sequence<Edge>, edge: Edge) {
        assertEquals(listOf(edge), edges.take(1).toList())
        val cursor = edges.iterator()
        assertEquals(edge, cursor.next())
        val failure = assertFailsWith<IllegalArgumentException> { cursor.next() }
        assertEquals("Unknown edge family: 7", failure.message)
        checkFailed(cursor)
        val fresh = edges.iterator()
        assertEquals(edge, fresh.next())
        assertFailsWith<IllegalArgumentException> { fresh.hasNext() }
        checkFailed(fresh)
        assertEquals(edge, edges.first())
    }

    @Test
    fun `mapped parallel arcs remain ordered across early exits and interleaved iterators`() {
        val root = folder.newFolder().toPath()
        val builder = DefaultGraph.Builder()
        for (id in 0..3) builder.addNode(IntConstant(NodeId(id), id))
        val first = DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN)
        val second = first.copy(to = NodeId(2))
        val extra = second.copy(kind = DataFlowKind.PARAMETER_PASS)
        val last = first.copy(to = NodeId(3))
        val other = second.copy(from = NodeId(1))
        val expected = listOf(first, second, extra, last)
        (expected + other).forEach { builder.addEdge(it) }
        GraphStore.save(builder.build(), root)
        val loaded = GraphStore.loadMapped(root) as MappedWebGraphBackedGraph
        try {
            val outgoing = loaded.outgoing(NodeId(0))
            val cursor = outgoing.iterator()
            assertEquals(first, cursor.next())
            assertEquals(expected.take(2), outgoing.take(2).toList())
            assertEquals(listOf(second, extra, other), loaded.incoming(NodeId(2)).toList())
            assertEquals(expected.drop(1), cursor.asSequence().toList())
            assertEquals(expected, outgoing.toList())
            assertEquals(emptyList(), loaded.outgoing(NodeId(3)).toList())
        } finally {
            loaded.close()
        }
    }

    @Test
    fun roundTrips() {
        val root = Files.createTempDirectory("parallel-round-trip")
        try {
            checkCases(root)
            checkIntegrity(root)
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private fun checkIntegrity(root: Path) {
        val legacy = root.resolve("graph-false-0")
        val conflict = root.resolve("graph-false-1")
        val extra = conflict.resolve(PARALLEL_FILE)
        val bytes = Files.readAllBytes(extra)
        val manifest = requireNotNull(GraphManifest.read(conflict))
        val unlisted = GraphManifest.render(manifest.attributes, manifest.entries - PARALLEL_FILE)
        assertFailsWith<GraphIntegrityException> { GraphManifest.parse(unlisted.toByteArray(), "missing entry") }
        Files.write(legacy.resolve(PARALLEL_FILE), bytes)
        assertEquals("1", GraphManifest.read(legacy)?.attributes?.get(GraphManifest.STORAGE_FORMAT))
        assertEquals("2", GraphManifest.read(conflict)?.attributes?.get(GraphManifest.STORAGE_FORMAT))
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val loaded = GraphStore.load(legacy, mode)
            try {
                assertEquals(1, loaded.outgoing(NodeId(0)).count())
            } finally {
                (loaded as? AutoCloseable)?.close()
            }
            Files.write(extra, bytes.copyOf().also { it[4] = 1 })
            assertFailsWith<GraphIntegrityException> { GraphStore.load(conflict, mode) }
            Files.write(extra, bytes.copyOf(bytes.size - 1))
            assertFailsWith<GraphIntegrityException> { GraphStore.load(conflict, mode) }
            Files.move(extra, root.resolve("displaced-$mode"))
            assertFailsWith<GraphIntegrityException> { GraphStore.load(conflict, mode) }
        }
    }

    private fun checkCases(root: Path) {
        val pass = DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.PARAMETER_PASS)
        val branch = ControlFlowEdge(NodeId(0), NodeId(1), ControlFlowKind.BRANCH_TRUE, BranchComparison(ComparisonOp.EQ, NodeId(2)))
        val call = CallEdge(NodeId(0), NodeId(1), isVirtual = false, isDynamic = true)
        val cases = listOf(
            listOf(pass, pass),
            listOf(pass, pass.copy(kind = DataFlowKind.ASSIGN), pass),
            listOf(branch, branch.copy(comparison = BranchComparison(ComparisonOp.NE, NodeId(1))), branch.copy(comparison = null)),
            listOf(call, call.copy(isVirtual = true, isDynamic = false)),
            listOf(branch, pass, call)
        )
        for (mapped in listOf(false, true)) for ((i, edges) in (cases + cases.map { it.reversed() }).withIndex()) {
            checkGraph(root.resolve("graph-$mapped-$i"), mapped, edges)
        }
    }

    private fun checkGraph(dir: Path, mapped: Boolean, edges: List<Edge>) {
        val builder: FullGraphBuilder =
            if (mapped) MmapGraphBuilder(Files.createTempDirectory(dir.parent, "source")) else DefaultGraph.Builder()
        for (id in 0..2) builder.addNode(IntConstant(NodeId(id), id))
        edges.forEach { builder.addEdge(it) }
        val graph = builder.build()
        try {
            GraphStore.save(graph, dir)
        } finally {
            (graph as? AutoCloseable)?.close()
        }
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val loaded = GraphStore.load(dir, mode)
            try {
                assertEquals(edges.distinct(), loaded.outgoing(NodeId(0)).toList())
                assertEquals(edges.distinct(), loaded.incoming(NodeId(1)).toList())
                assertEquals(edges.distinct().size.toLong(), loaded.edgeCount())
            } finally {
                (loaded as? AutoCloseable)?.close()
            }
        }
    }
}
