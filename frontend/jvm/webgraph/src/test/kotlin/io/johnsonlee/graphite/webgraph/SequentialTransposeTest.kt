package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.webgraph.ImmutableGraph
import it.unimi.dsi.webgraph.NodeIterator
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class SequentialTransposeTest {
    private class CursorGraph(private val wrongOrder: Boolean = false) : ImmutableGraph() {
        private val rows = arrayOf(intArrayOf(), intArrayOf(0, 4), intArrayOf(), intArrayOf(4, 4), intArrayOf(0, 4))
        var passes = 0
        override fun numNodes() = rows.size
        override fun copy() = CursorGraph(wrongOrder)
        override fun randomAccess() = false
        override fun outdegree(node: Int): Int = error("random read")
        override fun successorArray(node: Int): IntArray = error("random read")

        override fun nodeIterator(): NodeIterator {
            passes++
            return object : NodeIterator() {
                private var node = -1
                private val scratch = IntArray(3) { -1 }
                override fun remove(): Unit = error("read only")
                override fun hasNext() = node + 1 < rows.size
                override fun nextInt(): Int {
                    node++
                    return if (wrongOrder && node == 2) 1 else node
                }
                override fun outdegree() = rows[node].size
                override fun successorArray(): IntArray {
                    check(outdegree() > 0)
                    return rows[node].copyInto(scratch)
                }
            }
        }
    }

    @Test
    fun `transpose consumes two ordered cursors without retaining scratch or reading past degree`() {
        val graph = CursorGraph()
        val result = buildBackwardGraphFromForward(graph)
        assertEquals(2, graph.passes)
        assertEquals(5, result.numNodes())
        assertEquals(6L, result.numArcs())
        assertContentEquals(intArrayOf(1, 4), result.successorArray(0))
        for (i in 1..3) assertContentEquals(intArrayOf(), result.successorArray(i))
        assertContentEquals(intArrayOf(1, 3, 3, 4), result.successorArray(4))
    }

    @Test
    fun `out of order cursors cannot silently relabel sources`() {
        assertFailsWith<IllegalArgumentException> { buildBackwardGraphFromForward(CursorGraph(true)) }
    }
}
