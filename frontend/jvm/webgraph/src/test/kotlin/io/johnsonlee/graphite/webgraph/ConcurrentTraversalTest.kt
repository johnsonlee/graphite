package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class ConcurrentTraversalTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun `mapped readers keep independent forward and reverse positions`() = checkReaders(GraphStore.LoadMode.MAPPED)

    @Test
    fun `eager readers keep independent forward and reverse positions`() = checkReaders(GraphStore.LoadMode.EAGER)

    private fun checkReaders(mode: GraphStore.LoadMode) {
        // Different degrees and targets expose both a stale count and a stale bit position.
        val width = 32
        val builder = DefaultGraph.Builder()
        for (i in 0 until width * 2) builder.addNode(IntConstant(NodeId(i), i))
        val edges = (0 until width).flatMap { from ->
            (0..from).map { to ->
                val kind = if (to == from) DataFlowKind.PARAMETER_PASS else DataFlowKind.ASSIGN
                DataFlowEdge(NodeId(from), NodeId(width + to), kind)
            }
        }
        edges.forEach { builder.addEdge(it) }
        val outgoing = edges.groupBy { it.from }
        val incoming = edges.groupBy { it.to }
        val dir = folder.newFolder().toPath()
        GraphStore.save(builder.build(), dir)
        val graph = GraphStore.load(dir, mode)
        val workers = Executors.newFixedThreadPool(4)
        try {
            val start = CyclicBarrier(4)
            val results = List(4) { worker ->
                workers.submit {
                    start.await(10, TimeUnit.SECONDS)
                    repeat(256) { round ->
                        val i = (round + worker * (width / 4)) % width
                        val from = NodeId(i)
                        val to = NodeId(width + i)
                        assertEquals(outgoing.getValue(from), graph.outgoing(from).toList())
                        assertEquals(incoming.getValue(to), graph.incoming(to).toList())
                    }
                }
            }
            results.forEach { it.get(30, TimeUnit.SECONDS) }
        } finally {
            workers.shutdownNow()
            workers.awaitTermination(10, TimeUnit.SECONDS)
            (graph as? AutoCloseable)?.close()
        }
    }
}
