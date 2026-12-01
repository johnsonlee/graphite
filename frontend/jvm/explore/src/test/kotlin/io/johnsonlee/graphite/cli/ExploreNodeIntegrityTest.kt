package io.johnsonlee.graphite.cli

import com.google.gson.JsonParser
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.cypher.CrossGraphCypherExecutor
import io.johnsonlee.graphite.cypher.CypherExecutor
import io.johnsonlee.graphite.cypher.CypherGraph
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.webgraph.GraphStore
import java.io.Closeable
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class ExploreNodeIntegrityTest : ExploreCommandTestSupport() {
    @Test
    fun `a prefix and count do not decode the next string but a consumed suffix fails`() {
        val dir = Files.createTempDirectory("checked-node-prefix")
        try {
            val data = DefaultGraph.Builder().apply {
                addNode(StringConstant(NodeId(0), "first"))
                addNode(StringConstant(NodeId(1), "second"))
            }.build()
            GraphStore.save(data, dir)
            val offsets = ByteBuffer.wrap(Files.readAllBytes(dir.resolve("graph.nodeoffsets")))
            val second = offsets.getLong(8 + Long.SIZE_BYTES) - 1
            RandomAccessFile(dir.resolve("graph.nodedata").toFile(), "rw").use {
                it.seek(second + Int.SIZE_BYTES + 1)
                it.writeInt(Int.MAX_VALUE)
            }
            val loaded = GraphStore.load(dir, GraphStore.LoadMode.MAPPED)
            (loaded as Closeable).use {
                val executor = CypherExecutor(loaded)
                val rows = "MATCH (n:StringConstant) RETURN n.value AS value"
                assertEquals(listOf("first"), executor.execute("$rows LIMIT 1").rows.map { row -> row["value"] })
                assertEquals(2L, executor.execute("MATCH (n:StringConstant) RETURN count(n) AS n").rows.single()["n"])
                assertFailsWith<GraphIntegrityException> { executor.execute("$rows LIMIT 2") }
                val filtered = "MATCH (n:StringConstant) WHERE n.value STARTS WITH 'fir' RETURN n.value AS value LIMIT 1"
                assertEquals("first", executor.execute(filtered).rows.single()["value"])
                assertFailsWith<GraphIntegrityException> { executor.execute(filtered.replace("'fir'", "'missing'")) }
                val scoped = CrossGraphCypherExecutor(listOf(CypherGraph("source", loaded)))
                val ids = "MATCH (n:StringConstant) WHERE n.qualifiedId CONTAINS ':0' RETURN n.value AS value"
                assertEquals("first", scoped.execute(ids).rows.single()["value"])
                assertFailsWith<GraphIntegrityException> { scoped.execute(ids.replace("':0'", "':1'")) }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `a missing posting cannot become a successful count but literal elementId still uses current lookup`() {
        val dir = Files.createTempDirectory("checked-node-postings")
        try {
            GraphStore.save(DefaultGraph.Builder().apply {
                addNode(IntConstant(NodeId(0), 11))
                addNode(IntConstant(NodeId(1), 22))
            }.build(), dir)
            RandomAccessFile(dir.resolve("graph.typeindex").toFile(), "rw").use { index ->
                index.seek(Int.SIZE_BYTES.toLong())
                val classes = index.readInt()
                var changed = false
                repeat(classes) {
                    val tag = index.readUnsignedByte()
                    val count = index.readInt()
                    val start = index.readLong()
                    if (tag == LegacyNodeTags.TAG_INT_CONSTANT) {
                        val table = index.filePointer
                        assertEquals(2, count)
                        index.seek(start)
                        val first = index.readInt()
                        index.writeInt(first)
                        index.seek(table)
                        changed = true
                    }
                }
                assertTrue(changed)
            }
            val loaded = GraphStore.load(dir, GraphStore.LoadMode.MAPPED)
            (loaded as Closeable).use {
                val executor = CypherExecutor(loaded)
                assertEquals(22, executor.execute("MATCH (n:IntConstant) WHERE elementId(n) = '1' RETURN n.value AS v")
                    .rows.single()["v"])
                assertFailsWith<GraphIntegrityException> { executor.execute("MATCH (n:IntConstant) RETURN count(n)") }
                assertFailsWith<GraphIntegrityException> { executor.execute("MATCH (n:IntConstant) RETURN n.value") }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `selected malformed call fails when read and a capped UNION can stop before that branch`() {
        val dir = Files.createTempDirectory("explore-invalid-call")
        try {
            val call = CallSiteNode(NodeId(3), bazMethod, bazMethod, null, null, emptyList())
            GraphStore.save(DefaultGraph.Builder().addNode(IntConstant(NodeId(0), 42)).addNode(call).build(), dir)
            val offsets = ByteBuffer.wrap(Files.readAllBytes(dir.resolve("graph.nodeoffsets")))
            val start = offsets.getLong(8 + 3 * Long.SIZE_BYTES) - 1
            RandomAccessFile(dir.resolve("graph.nodedata").toFile(), "rw").use {
                // Two parameterless descriptors, line number, receiver, then argc.
                it.seek(start + 45)
                assertEquals(0, it.readInt())
                it.seek(start + 45)
                it.writeInt(Int.MAX_VALUE)
            }
            val graph = GraphStore.load(dir, GraphStore.LoadMode.MAPPED)
            (graph as Closeable).use {
                withExploreApp(graph) { port ->
                    val direct = get(port, "/api/graphs/$STANDALONE_GRAPH_ID/node/3")
                    assertEquals(500, direct.first, direct.second)
                    assertEquals("cypher_integrity_failed", JsonParser.parseString(direct.second).asJsonObject["code"].asString)
                    val valid = post(port, "/api/cypher", """{"query":"MATCH (n:IntConstant) RETURN n.value"}""")
                    assertEquals(200, valid.first, valid.second)
                    assertEquals(42.0, singleCypherValue(valid.second))
                    for (query in listOf(
                        "MATCH (n:CallSiteNode) RETURN n.caller_class, n.caller_name, n.callee_class, n.callee_name LIMIT 1",
                        "MATCH (n:CallSiteNode) WHERE n.callee_name = 'absent' RETURN DISTINCT n.caller_name")) {
                        val (code, body) = post(port, "/api/cypher?limit=1", gson.toJson(mapOf("query" to query)))
                        assertEquals(500, code, body)
                        val result = JsonParser.parseString(body).asJsonObject
                        assertEquals("cypher_integrity_failed", result["code"].asString)
                        assertFalse(result.has("rows"))
                    }
                    val capped = "UNWIND [1,2,3] AS value RETURN value UNION ALL MATCH (n:CallSiteNode) RETURN n.caller_name AS value"
                    val (status, body) = post(port, "/api/cypher?limit=1", gson.toJson(mapOf("query" to capped)))
                    assertEquals(200, status, body)
                    assertEquals(1.0, singleCypherValue(body))
                }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `a missing lookup stays absent while following a stored edge to the same ID fails`() {
        val dir = Files.createTempDirectory("explore-dangling-edge")
        try {
            GraphStore.save(DefaultGraph.Builder()
                .addNode(IntConstant(NodeId(0), 42))
                .addNode(StringConstant(NodeId(2), "target"))
                .addEdge(CallEdge(NodeId(1), NodeId(2), isVirtual = false))
                .addEdge(DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN)).build(), dir)
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                val graph = GraphStore.load(dir, mode)
                (graph as Closeable).use {
                    assertEquals(NodeId(1), graph.outgoing(NodeId(0)).single().to)
                    withExploreApp(graph) { port ->
                        assertEquals(404, get(port, "/api/graphs/$STANDALONE_GRAPH_ID/node/1").first)
                        for (step in listOf("-[:DATA_FLOW]->", "<-[:DATA_FLOW]-", "-[:DATA_FLOW]-", "-[:DATA_FLOW*1..2]->")) {
                            val query = "MATCH (a:IntConstant)${step}(b:IntConstant) WHERE false RETURN count(b) LIMIT 0"
                            val (status, body) = post(port, "/api/cypher", gson.toJson(mapOf("query" to query)))
                            assertEquals(500, status, "$query: $body")
                            assertEquals("cypher_integrity_failed", JsonParser.parseString(body).asJsonObject["code"].asString)
                        }
                        val incoming = "MATCH (a:ResourceFileNode)-[:CALL]->(b:StringConstant) WHERE false RETURN count(b)"
                        val anchored = post(port, "/api/cypher", gson.toJson(mapOf("query" to incoming)))
                        assertEquals(500, anchored.first, anchored.second)
                        assertEquals("cypher_integrity_failed", JsonParser.parseString(anchored.second).asJsonObject["code"].asString)
                        for (step in listOf("-[:CALL]->", "-[:UNKNOWN]->", "-[*0]->")) {
                            val query = "MATCH (a:IntConstant)${step}(b:IntConstant) RETURN a.value LIMIT 0"
                            val (status, body) = post(port, "/api/cypher", gson.toJson(mapOf("query" to query)))
                            assertEquals(200, status, "$query: $body")
                            assertEquals(0, JsonParser.parseString(body).asJsonObject["rows"].asJsonArray.size())
                        }
                    }
                }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `unsupported encoding of a selected node yields a typed response`() {
        val dir = Files.createTempDirectory("explore-unsupported-node")
        try {
            val node = EnumConstant(NodeId(0), TypeDescriptor("Example"), "A", listOf(listOf("nested")))
            GraphStore.save(DefaultGraph.Builder().addNode(node).build(), dir)
            RandomAccessFile(dir.resolve("graph.nodedata").toFile(), "rw").use {
                it.seek(3)
                it.writeByte(1)
            }
            val graph = GraphStore.load(dir, GraphStore.LoadMode.MAPPED)
            (graph as Closeable).use {
                withExploreApp(graph) { port ->
                    val direct = get(port, "/api/graphs/$STANDALONE_GRAPH_ID/node/0")
                    assertEquals(422, direct.first, direct.second)
                    assertEquals("cypher_unsupported", JsonParser.parseString(direct.second).asJsonObject["code"].asString)
                    val (code, body) = post(port, "/api/cypher", """{"query":"MATCH (n:EnumConstant) RETURN n.id LIMIT 0"}""")
                    assertEquals(422, code, body)
                    assertEquals("cypher_unsupported", JsonParser.parseString(body).asJsonObject["code"].asString)
                }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }
}
