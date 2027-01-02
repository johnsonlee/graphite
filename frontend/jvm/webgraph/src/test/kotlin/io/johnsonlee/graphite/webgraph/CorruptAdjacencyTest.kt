package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class CorruptAdjacencyTest {
    @get:Rule val folder = TemporaryFolder()

    @Test fun eagerOutgoing() = checkReader(GraphStore.LoadMode.EAGER, incoming = false)

    @Test fun eagerIncoming() = checkReader(GraphStore.LoadMode.EAGER, incoming = true)

    @Test fun mappedOutgoing() = checkReader(GraphStore.LoadMode.MAPPED, incoming = false)

    @Test fun mappedIncoming() = checkReader(GraphStore.LoadMode.MAPPED, incoming = true)

    private fun checkReader(mode: GraphStore.LoadMode, incoming: Boolean) {
        val dir = folder.newFolder().toPath()
        val builder = DefaultGraph.Builder()
        for (id in 0..2) builder.addNode(IntConstant(NodeId(id), id))
        val first = DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN)
        val other = first.copy(from = NodeId(2))
        val last = first.copy(to = NodeId(2))
        builder.addEdge(first).addEdge(last).addEdge(other)
        GraphStore.save(builder.build(), dir)
        val graph = GraphStore.load(dir, mode)
        try {
            val edges = if (incoming) graph.incoming(first.to) else graph.outgoing(first.from)
            // Inject a decoder failure after file validation. Keep storage private in production.
            val labels = when (graph) {
                is MappedWebGraphBackedGraph -> graph.context.forwardLabels
                is WebGraphBackedGraph -> graph.labelsForTest()
                else -> error("Unexpected reader for $mode")
            }
            val saved = labels[0]
            labels[0] = 0xff.toByte()
            val direct = edges.iterator()
            val lookahead = edges.iterator()
            assertFailsWith<IllegalArgumentException> { direct.next() }
            assertFailsWith<IllegalArgumentException> { lookahead.hasNext() }
            checkTerminal(direct)
            checkTerminal(lookahead)
            labels[0] = saved
            assertEquals(listOf(first, if (incoming) other else last), edges.toList())
            checkTerminal(direct)
            checkTerminal(lookahead)
        } finally {
            (graph as? AutoCloseable)?.close()
        }
    }

    private fun WebGraphBackedGraph.labelsForTest(): ByteArray =
        javaClass.getDeclaredField("forwardLabels").apply { isAccessible = true }.get(this) as ByteArray

    private fun checkTerminal(cursor: Iterator<Edge>) {
        repeat(2) {
            assertFailsWith<IllegalStateException> { cursor.next() }
            assertFailsWith<IllegalStateException> { cursor.hasNext() }
        }
    }
}
