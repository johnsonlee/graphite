package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertNull

/**
 * A built graph carries the fact inventory its builder was given, as bytes it owns: neither the array handed to the builder
 * nor an array the graph hands out can change it. The bytes are not read in this module.
 */
class FactInventoryCarrierTest {
    private fun builders(): List<FullGraphBuilder> {
        val spill = Files.createTempDirectory("fact-inventory-carrier").also { it.toFile().deleteOnExit() }
        return listOf(DefaultGraph.Builder(), MmapGraphBuilder(spill))
    }

    @Test
    fun `both builders keep a copy and both graphs hand out copies`() {
        for (builder in builders()) {
            val given = byteArrayOf(1, 2, 3)
            (builder as FactInventorySink).setFactInventory(given)
            given.fill(9)
            val graph = builder.addNode(IntConstant(NodeId(1), 7)).build()
            try {
                val source = graph as FactInventorySource
                assertContentEquals(byteArrayOf(1, 2, 3), source.factInventory())
                source.factInventory()!!.fill(9)
                assertContentEquals(byteArrayOf(1, 2, 3), source.factInventory())
            } finally {
                (graph as? AutoCloseable)?.close()
            }
        }
    }

    @Test
    fun `a graph whose builder was given none holds none`() {
        for (builder in builders()) {
            val graph = builder.addNode(IntConstant(NodeId(1), 7)).build()
            try {
                assertNull((graph as FactInventorySource).factInventory())
            } finally {
                (graph as? AutoCloseable)?.close()
            }
        }
    }
}
