package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import it.unimi.dsi.webgraph.ImmutableGraph
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class ConcurrentAdjacencyTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val edges = buildList<Edge> {
        for (source in 0 until 64) {
            for (step in 1..(source % 9)) {
                val from = NodeId(source)
                val to = NodeId(source + step)
                add(DataFlowEdge(from, to, DataFlowKind.PARAMETER_PASS))
                if (step == 1) add(CallEdge(from, to, isVirtual = true, isDynamic = false))
            }
        }
    }

    @Test
    fun `eager readers retain exact labels and endpoints across concurrent accesses`() = checkReaders(GraphStore.LoadMode.EAGER)

    @Test
    fun `mapped readers retain exact labels and endpoints across concurrent accesses`() = checkReaders(GraphStore.LoadMode.MAPPED)

    @Test
    fun `a lazy consumer keeps only its own neighbors when the graph reuses scratch storage`() {
        val graph = object : ImmutableGraph() {
            private val shared = intArrayOf(0, 0, 0)
            override fun numNodes() = 3
            override fun randomAccess() = true
            override fun copy(): ImmutableGraph = this
            override fun outdegree(node: Int) = 2 - node
            override fun successorArray(node: Int): IntArray = shared.apply {
                this[0] = node
                this[1] = 2
            }
        }
        val first = graph.snapshotSuccessors(0)
        assertContentEquals(intArrayOf(1), graph.snapshotSuccessors(1))
        assertContentEquals(intArrayOf(), graph.snapshotSuccessors(2))
        assertContentEquals(intArrayOf(0, 2), first)
    }

    @Test
    fun `lazy edge views survive alternating large lists on eager and mapped graphs`() {
        val builder = DefaultGraph.Builder()
        for (id in 0..2050) builder.addNode(IntConstant(NodeId(id), id))
        val even = (2..2048 step 2).map {
            DataFlowEdge(NodeId(0), NodeId(it), DataFlowKind.PARAMETER_PASS)
        }
        val odd = (3..2049 step 2).map {
            DataFlowEdge(NodeId(1), NodeId(it), DataFlowKind.RETURN_VALUE)
        }
        val extra = CallEdge(NodeId(0), NodeId(2), isVirtual = true, isDynamic = false)
        (even + odd + extra).forEach(builder::addEdge)
        val dir = folder.root.toPath().resolve("alternating")
        GraphStore.save(builder.build(), dir)
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val graph = GraphStore.load(dir, mode)
            try {
                val before = graph.outgoing(NodeId(0))
                val incoming = graph.incoming(NodeId(2))
                val it = incoming.iterator()
                assertEquals(even.first(), it.next())
                assertEquals(listOf(odd.last()), graph.incoming(NodeId(2049)).toList())
                assertEquals(listOf(extra), it.asSequence().toList())
                assertEquals(listOf(even.first(), extra), incoming.toList())
                assertEquals(listOf(odd.first()), graph.incoming(NodeId(3)).toList())
                assertEquals(listOf(even.first(), extra) + even.drop(1), before.toList())
                assertEquals(odd, graph.outgoing(NodeId(1)).toList())
            } finally {
                (graph as? AutoCloseable)?.close()
            }
        }
    }

    private fun checkReaders(mode: GraphStore.LoadMode) {
        val dir = folder.root.toPath().resolve("graph")
        val builder = DefaultGraph.Builder()
        for (id in 0..71) builder.addNode(IntConstant(NodeId(id), id))
        edges.forEach { builder.addEdge(it) }
        GraphStore.save(builder.build(), dir)
        val graph = GraphStore.load(dir, mode)
        val pool = Executors.newFixedThreadPool(4)
        val start = CyclicBarrier(4)
        try {
            val readers = (0 until 4).map { lane ->
                pool.submit {
                    start.await(10, TimeUnit.SECONDS)
                    repeat(512) { i ->
                        val id = NodeId(if (i % 2 == 0) 17 else (i + lane * 7) % 64)
                        checkRows(graph, id)
                    }
                }
            }
            readers.forEach { it.get(30, TimeUnit.SECONDS) }
        } finally {
            pool.shutdownNow()
            pool.awaitTermination(30, TimeUnit.SECONDS)
            (graph as? AutoCloseable)?.close()
        }
    }

    private fun checkRows(graph: Graph, id: NodeId) {
        val outgoing = graph.outgoing(id)
        val incoming = graph.incoming(id)
        graph.outgoing(NodeId(35)).toList()
        graph.incoming(NodeId(16)).toList()
        assertEquals(edges.filter { it.from == id }, outgoing.toList())
        assertEquals(edges.filter { it.to == id }, incoming.toList())
        assertEquals(edges.filter { it.from == id }, outgoing.toList())
    }
}
