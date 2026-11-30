package io.johnsonlee.graphite.cli

import com.google.gson.JsonParser
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.webgraph.GraphStore
import java.io.Closeable
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse

internal class ExploreNodeIntegrityTest : ExploreCommandTestSupport() {
    @Test
    fun `selected malformed call is an integrity response even when filters row caps or a UNION could hide it`() {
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
                        "MATCH (n:CallSiteNode) WHERE n.callee_name = 'absent' RETURN DISTINCT n.caller_name",
                        "UNWIND [1,2,3] AS value RETURN value UNION ALL MATCH (n:CallSiteNode) RETURN n.caller_name AS value")) {
                        val (code, body) = post(port, "/api/cypher?limit=1", gson.toJson(mapOf("query" to query)))
                        assertEquals(500, code, body)
                        val result = JsonParser.parseString(body).asJsonObject
                        assertEquals("cypher_integrity_failed", result["code"].asString)
                        assertFalse(result.has("rows"))
                    }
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
    fun `fanout shares the integrity cap and rejects an exhausted request without partial rows`() {
        val root = Files.createTempDirectory("integrity-cap")
        try {
            saveConstantGraph(root, "one", 11)
            saveConstantGraph(root, "two", 22)
            val registry = GraphRegistry(root, GraphStore.LoadMode.EAGER)
            withRegistryApp(registry) { port ->
                registry.load("one", java.nio.file.Path.of("one"))
                registry.load("two", java.nio.file.Path.of("two"))
                val query = "MATCH (n:IntConstant) RETURN n.value"
                val body = """{"allGraphs":true,"mode":"fanout","query":"$query"}"""
                val limited = post(port, "/api/cypher/graphs?maxIntegrityChecks=1", body)
                assertEquals(429, limited.first, limited.second)
                val error = JsonParser.parseString(limited.second).asJsonObject
                assertEquals("cypher_integrity_budget_exceeded", error["code"].asString)
                assertEquals(1, error["maxIntegrityChecks"].asInt)
                assertFalse(error.has("rows"))
                val success = post(port, "/api/cypher/graphs?maxIntegrityChecks=1", body.dropLast(1) + ""","maxIntegrityChecks":100}""")
                assertEquals(200, success.first, success.second)
                val rows = JsonParser.parseString(success.second).asJsonObject["rows"].asJsonArray
                assertEquals(setOf(11, 22), rows.map { it.asJsonObject["n.value"].asInt }.toSet())
                for (bad in listOf("0", "100000001", "false", "[]")) {
                    val response = post(port, "/api/cypher/graphs", body.dropLast(1) + ""","maxIntegrityChecks":$bad}""")
                    assertEquals(400, response.first, response.second)
                }
            }
        } finally {
            root.toFile().deleteRecursively()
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
