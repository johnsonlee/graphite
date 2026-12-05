package io.johnsonlee.graphite.cli

import com.google.gson.JsonParser
import io.johnsonlee.graphite.core.AnnotationNode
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
        val root = Files.createTempDirectory("checked-node-prefix")
        val dir = root.resolve("graph")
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
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun `a missing posting cannot become a successful count but literal elementId still uses current lookup`() {
        val root = Files.createTempDirectory("checked-node-postings")
        val dir = root.resolve("graph")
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
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun `selected malformed call fails when read and a capped UNION can stop before that branch`() {
        val root = Files.createTempDirectory("explore-invalid-call")
        val dir = root.resolve("graph")
        try {
            val call = CallSiteNode(NodeId(3), bazMethod, bazMethod, null, null, emptyList())
            GraphStore.save(DefaultGraph.Builder().apply {
                addNode(IntConstant(NodeId(0), 42))
                addNode(call)
                addEdge(CallEdge(NodeId(0), call.id, isVirtual = false))
            }.build(), dir)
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
                        "MATCH (n:CallSiteNode) RETURN n.__absent_property__ LIMIT 1",
                        "MATCH (n:CallSiteNode) WHERE n.__absent_property__ IS NULL RETURN 1 AS v",
                        "MATCH (n:CallSiteNode) RETURN n.caller_class, n.caller_name, n.callee_class, n.callee_name LIMIT 1",
                        "MATCH (n:CallSiteNode) WHERE n.callee_name = 'absent' RETURN DISTINCT n.caller_name")) {
                        val (code, body) = post(port, "/api/cypher?limit=1", gson.toJson(mapOf("query" to query)))
                        assertEquals(500, code, body)
                        val result = JsonParser.parseString(body).asJsonObject
                        assertEquals("cypher_integrity_failed", result["code"].asString)
                        assertFalse(result.has("rows"))
                    }
                    val noArcs = listOf(
                        "(s:CallSiteNode)-[r]->(t)",
                        "(s:CallSiteNode)<-[:DATA_FLOW]-(t:IntConstant)",
                        "(t:IntConstant)-[:DATA_FLOW]->(s:CallSiteNode)"
                    )
                    for (pattern in noArcs) {
                        val query = "MATCH $pattern RETURN count(*) AS c"
                        val (code, response) = post(port, "/api/cypher", gson.toJson(mapOf("query" to query)))
                        assertEquals(200, code, response)
                        assertEquals(0.0, singleCypherValue(response))
                    }
                    assertFailsWith<GraphIntegrityException> {
                        CypherExecutor(graph).execute("MATCH (s:CallSiteNode)<-[:CALL]-(t) RETURN count(*)")
                    }
                    val capped = "UNWIND [1,2,3] AS value RETURN value UNION ALL MATCH (n:CallSiteNode) RETURN n.caller_name AS value"
                    val (status, body) = post(port, "/api/cypher?limit=1", gson.toJson(mapOf("query" to capped)))
                    assertEquals(200, status, body)
                    assertEquals(1.0, singleCypherValue(body))
                }
            }
        } finally {
            root.toFile().deleteRecursively()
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
                        for (query in listOf(
                            "MATCH (a:IntConstant)-[:DATA_FLOW]->(b) RETURN b.__absent_property__ LIMIT 1",
                            "MATCH (a:IntConstant)-[:DATA_FLOW]->(b:IntConstant) RETURN a.value LIMIT 1",
                            "MATCH (a:IntConstant)-[:DATA_FLOW {kind:'RETURN_VALUE'}]->(b) RETURN b LIMIT 1",
                            "MATCH (a:IntConstant)-[:DATA_FLOW]-(b:IntConstant) RETURN a.value",
                            "MATCH (a:IntConstant)-[:DATA_FLOW*1..2]->(b:IntConstant) RETURN a.value LIMIT 1",
                            "MATCH (a:StringConstant)<-[:CALL]-(b) RETURN b LIMIT 1"
                        )) {
                            val (status, body) = post(port, "/api/cypher", gson.toJson(mapOf("query" to query)))
                            assertEquals(500, status, "$query: $body")
                            val json = JsonParser.parseString(body).asJsonObject
                            assertEquals("cypher_integrity_failed", json["code"].asString)
                            assertFalse(json.has("rows"))
                        }
                        for (query in listOf(
                            "MATCH (a:IntConstant)<-[:DATA_FLOW]-(b) RETURN b LIMIT 1",
                            "MATCH (a:ResourceFileNode)-[:CALL]->(b:StringConstant) RETURN b LIMIT 1",
                            "MATCH (a:IntConstant)-[:DATA_FLOW]->(b) RETURN b LIMIT 0"
                        )) {
                            val (status, body) = post(port, "/api/cypher", gson.toJson(mapOf("query" to query)))
                            assertEquals(200, status, "$query: $body")
                            assertEquals(0, JsonParser.parseString(body).asJsonObject["rows"].asJsonArray.size())
                        }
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
    fun `relationship prefix stops before the missing sibling and checked trail visits its intermediate endpoint`() {
        val dir = Files.createTempDirectory("checked-relationship-prefix")
        try {
            GraphStore.save(DefaultGraph.Builder().apply {
                addNode(IntConstant(NodeId(0), 42))
                addNode(StringConstant(NodeId(1), "first"))
                addNode(StringConstant(NodeId(4), "last"))
                addEdge(DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN))
                addEdge(DataFlowEdge(NodeId(0), NodeId(3), DataFlowKind.ASSIGN))
                addEdge(CallEdge(NodeId(1), NodeId(3), isVirtual = false))
            }.build(), dir)
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                GraphStore.openDataset(dir, mode).use {
                    val executor = CypherExecutor(it.graph)
                    val query = "MATCH (a:IntConstant)-[:DATA_FLOW]->(b:StringConstant) RETURN b.value AS value"
                    assertEquals("first", executor.execute("$query LIMIT 1").rows.single()["value"])
                    assertEquals("first", executor.execute(query, maxRows = 1).rows.single()["value"])
                    assertFailsWith<GraphIntegrityException> { executor.execute(query, maxRows = 2) }
                    val trail = "MATCH (a:IntConstant)-[:DATA_FLOW|CALL*2..2]->(b) RETURN b LIMIT 1"
                    assertFailsWith<GraphIntegrityException> { executor.execute(trail) }
                    val zero = "MATCH (a:IntConstant)-[*0..0]->(b) RETURN b.value AS v LIMIT 1"
                    assertEquals(42, executor.execute(zero).rows.single()["v"])
                }
            }
        } finally { dir.toFile().deleteRecursively() }
    }

    @Test
    fun `relationship traversal validates framing and reads target properties on demand`() {
        val root = Files.createTempDirectory("checked-relationship-payload")
        val dir = root.resolve("graph")
        try {
            GraphStore.save(DefaultGraph.Builder().apply {
                addNode(IntConstant(NodeId(0), 7))
                addNode(StringConstant(NodeId(1), "valid"))
                addNode(StringConstant(NodeId(2), "corrupted"))
                addEdge(DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN))
                addEdge(CallEdge(NodeId(0), NodeId(2), isVirtual = false))
            }.build(), dir)
            val offsets = ByteBuffer.wrap(Files.readAllBytes(dir.resolve("graph.nodeoffsets")))
            val target = offsets.getLong(8 + 2 * Long.SIZE_BYTES) - 1
            RandomAccessFile(dir.resolve("graph.nodedata").toFile(), "rw").use {
                it.seek(target + Int.SIZE_BYTES + 1)
                it.writeInt(Int.MAX_VALUE)
            }
            GraphStore.openDataset(dir, GraphStore.LoadMode.MAPPED).use {
                val executor = CypherExecutor(it.graph)
                val start = "MATCH (s:IntConstant)-"
                val selected = "$start[:DATA_FLOW]->(t:StringConstant) RETURN t.value AS v"
                assertEquals(listOf("valid"), executor.execute(selected).rows.map { row -> row["v"] })
                for (query in listOf(
                    "$start[:CALL {virtual:true}]->(t:IntConstant) RETURN t LIMIT 1",
                    "$start[:CALL {virtual:true}]->(t:IntConstant) RETURN DISTINCT t",
                    "$start[:CALL*1..2 {virtual:true}]->(t:IntConstant) RETURN t LIMIT 1"
                )) assertEquals(emptyList(), executor.execute(query).rows)
                val call = "$start[:CALL]->(t:StringConstant)"
                assertEquals(listOf(2), executor.execute("$call RETURN id(t) AS i").rows.map { row -> row["i"] })
                assertEquals(listOf("StringConstant", "Constant"),
                    executor.execute("$call RETURN labels(t) AS l").rows.single()["l"])
                val path = "MATCH p=(s:IntConstant)-[:CALL]->(t:StringConstant)"
                assertEquals(2, executor.execute("$path RETURN id(nodes(p)[1]) AS i").rows.single()["i"])
                assertEquals(listOf("StringConstant", "Constant"),
                    executor.execute("$path RETURN labels(nodes(p)[1]) AS l").rows.single()["l"])
                assertFailsWith<GraphIntegrityException> { executor.execute("$path RETURN p") }
                val standalone = "MATCH (t:StringConstant) RETURN id(t) AS i"
                assertEquals(listOf(1, 2), executor.execute(standalone).rows.map { row -> row["i"] })
                val rebound = "$call WITH t MATCH (t) RETURN id(t) AS i, labels(t) AS l"
                assertEquals(listOf(mapOf("i" to 2, "l" to listOf("StringConstant", "Constant"))), executor.execute(rebound).rows)
                val cross = CrossGraphCypherExecutor(listOf(CypherGraph("one", it.graph), CypherGraph("two", it.graph)))
                val qualified = cross.execute("$call RETURN elementId(t) AS i ORDER BY i")
                assertEquals(listOf("one:2", "two:2"), qualified.rows.map { row -> row["i"] })
                for (projection in listOf("t.value", "t", "{nested:[t]}", "properties(t)")) {
                    assertFailsWith<GraphIntegrityException> { executor.execute("$call RETURN $projection") }
                }
                assertAbsentPropertyQueries(executor, cross, call)
            }
        } finally { root.toFile().deleteRecursively() }
    }

    private fun assertAbsentPropertyQueries(executor: CypherExecutor, cross: CrossGraphCypherExecutor, call: String) {
        // Absence follows from the fixed kind, even though its unused value SID is corrupt.
        for (match in listOf(call, "MATCH (t:StringConstant) WHERE id(t) = 2", "MATCH (t) WHERE id(t) = 2")) {
            for (property in listOf("caller_class", "generic_type", "type_info")) {
                for (access in listOf("t.$property", "t['$property']")) {
                    assertEquals(listOf(null), executor.execute("$match RETURN $access AS v").rows.map { row -> row["v"] })
                    assertEquals(listOf(null, null), cross.execute("$match RETURN $access AS v").rows.map { row -> row["v"] })
                    assertEquals(0L, executor.execute("$match RETURN count($access) AS c").rows.single()["c"])
                }
                assertEquals(true, executor.execute("$match RETURN t.$property IS NULL AS v").rows.single()["v"])
                assertEquals(listOf(false, false),
                        cross.execute("$match RETURN t.$property IS NOT NULL AS v").rows.map { row -> row["v"] })
            }
        }
        for (match in listOf("MATCH (t)", "MATCH (t:StringConstant)", call)) {
            val predicate = "t.caller_class CONTAINS 'missing' OR t.caller_name CONTAINS 'missing' OR " +
                "t.callee_class CONTAINS 'missing' OR t.callee_name CONTAINS 'missing'"
            assertEquals(emptyList(), executor.execute("$match WHERE $predicate RETURN t.caller_class").rows)
            assertEquals(emptyList(), cross.execute("$match WHERE $predicate RETURN t.caller_class").rows)
            assertEquals(0L, executor.execute("$match WHERE $predicate RETURN count(*) AS c").rows.single()["c"])
        }
    }

    @Test
    fun `dynamic annotation property absence still reads and validates stored keys`() {
        val root = Files.createTempDirectory("checked-annotation-key")
        val dir = root.resolve("graph")
        try {
            GraphStore.save(DefaultGraph.Builder().addNode(
                AnnotationNode(NodeId(0), "Example", "Owner", "member", mapOf("actual" to "value"))
            ).build(), dir)
            val offset = ByteBuffer.wrap(Files.readAllBytes(dir.resolve("graph.nodeoffsets"))).getLong(8) - 1
            RandomAccessFile(dir.resolve("graph.nodedata").toFile(), "rw").use {
                // Header, three scalar SIDs and the attribute count precede the first key SID.
                it.seek(offset + Int.SIZE_BYTES + 1 + 3 * Int.SIZE_BYTES)
                assertEquals(1, it.readInt())
                it.writeInt(Int.MAX_VALUE)
            }
            GraphStore.openDataset(dir, GraphStore.LoadMode.MAPPED).use {
                val executor = CypherExecutor(it.graph)
                val cross = CrossGraphCypherExecutor(listOf(CypherGraph("one", it.graph), CypherGraph("two", it.graph)))
                for (expression in listOf("n.caller_class", "n['caller_class']", "n.generic_type IS NULL", "n.type_info IS NOT NULL")) {
                    val query = "MATCH (n:AnnotationNode) RETURN $expression AS v"
                    assertFailsWith<GraphIntegrityException> { executor.execute(query) }
                    assertFailsWith<GraphIntegrityException> { cross.execute(query) }
                }
            }
        } finally { root.toFile().deleteRecursively() }
    }

    @Test
    fun `undirected single-hop and trail retain their own self-loop multiplicities`() {
        val dir = Files.createTempDirectory("checked-relationship-self-loop")
        try {
            GraphStore.save(DefaultGraph.Builder().addNode(IntConstant(NodeId(0), 7))
                .addEdge(DataFlowEdge(NodeId(0), NodeId(0), DataFlowKind.ASSIGN)).build(), dir)
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                GraphStore.openDataset(dir, mode).use {
                    val ex = CypherExecutor(it.graph)
                    val match = "MATCH (s:IntConstant)-[:DATA_FLOW]-(t) RETURN t.value AS v"
                    assertEquals(listOf(7, 7), ex.execute("$match LIMIT 3").rows.map { row -> row["v"] })
                    assertEquals(listOf(7), ex.execute(match.replace("DATA_FLOW", "DATA_FLOW*1..1")).rows.map { row -> row["v"] })
                }
            }
        } finally { dir.toFile().deleteRecursively() }
    }

    @Test
    fun `typed queries report unsupported encodings only for selected records`() {
        val root = Files.createTempDirectory("explore-unsupported-selected-tag")
        val dir = root.resolve("graph")
        try {
            val data = DefaultGraph.Builder()
                .addNode(IntConstant(NodeId(0), 7))
                .addNode(StringConstant(NodeId(1), "second"))
                .build()
            GraphStore.save(data, dir)
            val offsets = ByteBuffer.wrap(Files.readAllBytes(dir.resolve("graph.nodeoffsets")))
            val second = offsets.getLong(8 + Long.SIZE_BYTES) - 1
            RandomAccessFile(dir.resolve("graph.nodedata").toFile(), "rw").use {
                it.seek(second + Int.SIZE_BYTES)
                it.writeByte(255)
            }
            GraphStore.openDataset(dir, GraphStore.LoadMode.MAPPED).use { snapshot ->
                withExploreApp(snapshot.graph) { port ->
                    val selected = post(port, "/api/cypher",
                        """{"query":"MATCH (n:StringConstant) RETURN n.value AS value"}""")
                    assertEquals(422, selected.first, selected.second)
                    val error = JsonParser.parseString(selected.second).asJsonObject
                    assertEquals("cypher_unsupported", error["code"].asString)
                    assertFalse(error.has("rows"))
                    val unrelated = post(port, "/api/cypher",
                        """{"query":"MATCH (n:IntConstant) RETURN n.value AS value"}""")
                    assertEquals(200, unrelated.first, unrelated.second)
                    val rows = JsonParser.parseString(unrelated.second).asJsonObject["rows"].asJsonArray
                    assertEquals(7, rows.single().asJsonObject["value"].asInt)
                }
            }
        } finally { root.toFile().deleteRecursively() }
    }

    @Test
    fun `unsupported encoding of a selected node yields a typed response`() {
        val root = Files.createTempDirectory("explore-unsupported-node")
        val dir = root.resolve("graph")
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
                    val absent = post(port, "/api/cypher", gson.toJson(mapOf("query" to
                        "MATCH (n:EnumConstant) RETURN n.__absent_property__ AS v")))
                    assertEquals(422, absent.first, absent.second)
                    assertEquals("cypher_unsupported", JsonParser.parseString(absent.second).asJsonObject["code"].asString)
                }
            }
        } finally {
            root.toFile().deleteRecursively()
        }
    }
}
