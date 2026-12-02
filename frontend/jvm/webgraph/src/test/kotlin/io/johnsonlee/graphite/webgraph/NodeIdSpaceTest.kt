package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse

/**
 * The bound on a saved graph's id space: what keeps every per-id index proportional to the node count, whoever numbered the nodes.
 */
class NodeIdSpaceTest {
    @Test
    fun `a graph may span four times its node count, or its node count and a fixed slack`() {
        // A small graph: the slack. A build that took ids after a million others still saves.
        assertEquals(3L + (1L shl 20), NodeIdSpace.limit(3))
        assertEquals(1L shl 20, NodeIdSpace.limit(0))
        // A large graph: the factor, so the indexes are at most four times what its nodes need.
        assertEquals(4_000_000L, NodeIdSpace.limit(1_000_000))
        // Where the two meet.
        assertEquals(1_398_104L, NodeIdSpace.limit(349_526))
        assertEquals(1_398_101L, NodeIdSpace.limit(349_525))

        NodeIdSpace.requireBounded(nodeCount = 1_000_000, maxNodeId = 3_999_999)
        NodeIdSpace.requireBounded(nodeCount = 3, maxNodeId = (1 shl 20) + 2)
        NodeIdSpace.requireBounded(nodeCount = 0, maxNodeId = 0)
        val refused = assertFailsWith<IllegalArgumentException> {
            NodeIdSpace.requireBounded(nodeCount = 1_000_000, maxNodeId = 4_000_000)
        }
        assertEquals(
            "Node ids reach 4000000 for 1000000 nodes: every per-id index of the saved graph would be sized for 4000001 ids, " +
                "past the 4000000 a graph of this size may span. Number the build's nodes from a counter of its own " +
                "(NodeId.numbered), as JavaProjectLoader does",
            refused.message)
        assertFailsWith<IllegalArgumentException> { NodeIdSpace.requireBounded(nodeCount = 3, maxNodeId = (1 shl 20) + 3) }
    }

    @Test
    fun `a save past the bound is refused and leaves the directory as it was`() {
        // Two nodes and an id two million ids away: a 16 MB offset index for two records, before this bound.
        val builder = DefaultGraph.Builder()
        listOf(1, 2_000_000).forEach { builder.addNode(IntConstant(NodeId(it), it)) }
        val parent = Files.createTempDirectory("node-id-space")
        val dir = parent.resolve("graph")
        try {
            val refused = assertFailsWith<IllegalArgumentException> { GraphStore.save(builder.build(), dir) }
            assertEquals(true, refused.message?.startsWith("Node ids reach 2000000 for 2 nodes"))
            assertFalse(Files.exists(dir), "nothing was published")
            assertEquals(emptyList(), Files.list(parent).use { it.map { path -> path.fileName.toString() }.toList() })
        } finally {
            parent.toFile().deleteRecursively()
        }
    }
}
