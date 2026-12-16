package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.graph.DefaultGraph
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * A graph names the newest node format among the kinds it holds, and a reader refuses what it does not know: a newer format, and nodes
 * of a tag it has no kind for. Before, the type index's unknown tags were skipped and their nodes vanished from every scan and count.
 */
class NodeFormatBoundaryTest {
    private val typeIndexEntryBytes = 13

    private fun saved(block: (Path) -> Unit) {
        val builder = DefaultGraph.Builder()
        builder.addNode(IntConstant(NodeId(1), 7))
        builder.addNode(StringConstant(NodeId(2), "seven"))
        val dir = Files.createTempDirectory("webgraph-node-format")
        try {
            GraphStore.save(builder.build(), dir)
            // Stand in for another writer: the directory reads as an unsealed one.
            unsealGraph(dir)
            block(dir)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    private fun rewrite(file: Path, offset: Int, value: Int) {
        val bytes = Files.readAllBytes(file)
        bytes[offset] = value.toByte()
        Files.write(file, bytes)
    }

    private fun typeIndexEntry(tag: Int) = 2 * Int.SIZE_BYTES + tag * typeIndexEntryBytes

    @Test
    fun `the format of a graph is the newest among the kinds it holds`() {
        // Format 3 is what every released reader accepts; the kinds they know keep it.
        assertEquals(3, BASE_NODE_FORMAT)
        val counts = IntArray(UByte.MAX_VALUE.toInt() + 1)
        assertEquals(BASE_NODE_FORMAT, nodeFormatOf(counts))
        for (tag in GRAPH_NODE_CLASSES.indices) {
            counts.fill(0)
            counts[tag] = 1
            assertTrue(nodeFormatOf(counts) in BASE_NODE_FORMAT..NEWEST_NODE_FORMAT, "tag $tag")
        }
        counts.fill(1, 0, GRAPH_NODE_CLASSES.size)
        assertEquals(NEWEST_NODE_FORMAT, nodeFormatOf(counts))
        saved { dir ->
            val header = Files.readAllBytes(dir.resolve(GraphStore.NODE_DATA_FILE))
            assertEquals(BASE_NODE_FORMAT, header[3].toInt(), "a graph of the first kinds")
        }
    }

    @Test
    fun `a node format newer than this build knows is refused by both loaders`() = saved { dir ->
        rewrite(dir.resolve(GraphStore.NODE_DATA_FILE), 3, NEWEST_NODE_FORMAT + 1)
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val refused = assertFailsWith<IllegalArgumentException> { GraphStore.load(dir, mode) }
            assertEquals(
                "Unsupported GraphStore format version ${NEWEST_NODE_FORMAT + 1} for 0x47524e00. " +
                    "This build supports versions 1 to $NEWEST_NODE_FORMAT.",
                refused.message)
        }
    }

    @Test
    fun `every tag has its model class and a tag beyond them has none`() {
        assertEquals(
            listOf(
                "IntConstant", "StringConstant", "LongConstant", "FloatConstant", "DoubleConstant", "BooleanConstant", "NullConstant",
                "EnumConstant", "LocalVariable", "FieldNode", "ParameterNode", "ReturnNode", "CallSiteNode", "AnnotationNode",
                "ResourceValueNode", "ResourceFileNode", "ClassConstant"),
            GRAPH_NODE_CLASSES.map { it.simpleName })
        assertEquals(GRAPH_NODE_CLASSES.indices.toList(), nodeTagEntries().toList())
        assertNull(nodeClassForTag(GRAPH_NODE_CLASSES.size))
        assertNull(nodeClassForTag(-1))
    }

    @Test
    fun `an empty list of an unknown tag takes nothing away`() = saved { dir ->
        // A newer writer lists every kind it knows; one this graph holds no node of is no node.
        rewrite(dir.resolve(TYPE_INDEX_FILE), typeIndexEntry(NodeSerializer.TAG_LONG_CONSTANT), 200)
        val graph = GraphStore.loadMapped(dir)
        try {
            assertEquals(listOf(1, 2), graph.nodes(Node::class.java).map { it.id.value }.toList())
            assertEquals(7, graph.nodes(IntConstant::class.java).single().value)
        } finally {
            (graph as AutoCloseable).close()
        }
    }

    @Test
    fun `nodes of a tag this build has no kind for are refused, not skipped`() = saved { dir ->
        val index = dir.resolve(TYPE_INDEX_FILE)
        rewrite(index, typeIndexEntry(NodeSerializer.TAG_INT_CONSTANT), 200)
        val refused = assertFailsWith<GraphIntegrityException> { GraphStore.loadMapped(dir) }
        assertEquals(
            "$index: lists 1 nodes of tag 200, a kind this reader does not know; the graph was written by a newer producer",
            refused.message)
    }
}
