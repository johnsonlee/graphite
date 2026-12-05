package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.cypher.CypherExecutor
import io.johnsonlee.graphite.graph.MmapGraph
import io.johnsonlee.graphite.graph.MmapGraphBuilder
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals

class MappedRelationshipTargetAliasTest {
    @Test
    fun `negative target posting search cannot discard a later source pointing to a historical alias`() {
        val root = Files.createTempDirectory("historical-target-alias")
        try {
            val source = root.resolve("graph")
            val builder = MmapGraphBuilder(Files.createDirectory(root.resolve("builder")))
            builder.addNode(IntConstant(NodeId(0), 10))
            builder.addNode(IntConstant(NodeId(1), 20))
            builder.addNode(StringConstant(NodeId(2), "needle"))
            builder.addNode(StringConstant(NodeId(2), "miss"))
            builder.addNode(BooleanConstant(NodeId(6), true))
            builder.addEdge(DataFlowEdge(NodeId(1), NodeId(5), DataFlowKind.ASSIGN))
            (builder.build() as MmapGraph).use { GraphStore.save(it, source) }
            pointAliasAtFirstString(source)

            GraphStore.openDataset(source, GraphStore.LoadMode.MAPPED).use { snapshot ->
                val graph = snapshot.graph
                assertEquals(StringConstant(NodeId(2), "needle"), graph.node(NodeId(5)))
                assertEquals(StringConstant(NodeId(2), "miss"), graph.node(NodeId(2)))
                assertEquals(listOf("miss", "miss"), graph.nodes(StringConstant::class.java).map { it.value }.toList())
                val executor = CypherExecutor(graph)
                val where = "WHERE b.value CONTAINS 'needle' RETURN b.value AS v LIMIT 1"
                assertEquals(emptyList(), executor.execute("MATCH (b:StringConstant) $where").rows)
                val result = executor.execute("MATCH (a:IntConstant)-[:DATAFLOW]->(b:StringConstant) $where")
                assertEquals(listOf("needle"), result.rows.map { it["v"] })
            }
        } finally { root.toFile().deleteRecursively() }
    }

    private fun pointAliasAtFirstString(dir: Path) {
        val strings = mutableListOf<Long>()
        RandomAccessFile(dir.resolve(NODE_INDEX_FILE).toFile(), "r").use { index ->
            index.seek(Int.SIZE_BYTES.toLong())
            repeat(index.readInt()) {
                val id = index.readInt()
                val tag = index.readUnsignedByte()
                val start = index.readLong()
                if (id == 2 && tag == LegacyNodeTags.TAG_STRING_CONSTANT) strings.add(start)
            }
        }
        assertEquals(2, strings.size)
        RandomAccessFile(dir.resolve(NODE_OFFSETS_FILE).toFile(), "rw").use { offsets ->
            offsets.seek(NODE_OFFSET_DATA_START + 2L * Long.SIZE_BYTES)
            assertEquals(strings.last() + 1, offsets.readLong())
            offsets.seek(NODE_OFFSET_DATA_START + 5L * Long.SIZE_BYTES)
            offsets.writeLong(strings.first() + 1)
        }
    }
}
