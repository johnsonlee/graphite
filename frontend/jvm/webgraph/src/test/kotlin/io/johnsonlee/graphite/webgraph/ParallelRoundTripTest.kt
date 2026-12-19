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
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class ParallelRoundTripTest {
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
