package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.cypher.CypherExecutor
import io.johnsonlee.graphite.cypher.NodePropertyAccessor
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.CallSiteGap
import io.johnsonlee.graphite.graph.MethodEvidence
import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.graph.DeclaredType
import io.johnsonlee.graphite.graph.DeclaredTypeTable
import io.johnsonlee.graphite.graph.MemberTypeKey
import io.johnsonlee.graphite.graph.MethodTypes
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.PreferredMappedStringIndexViewGraphWorkBatchConsumer
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CancellationException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertSame

class QueryUsedDependenciesTest {
    @Test
    fun `selective properties agree with generated public bindings for every historical codec kind`() {
        val root = Files.createTempDirectory("query-property-conformance")
        try {
            val nodes = NodeRecordSchemaTest().samples
            val builder = DefaultGraph.Builder()
            nodes.forEach(builder::addNode)
            GraphStore.save(builder.build(), root)
            (GraphStore.loadMapped(root) as MappedWebGraphBackedGraph).use { graph ->
                val executor = CypherExecutor(graph)
                nodes.forEach { node -> assertPublicProperties(node, graph, executor) }
            }
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun `grouping and predicates ignore unselected call fields but full nodes still reject them`() {
        val queries = listOf(
            "MATCH (n:CallSite) RETURN n.caller_class AS owner, count(*) AS count",
            "MATCH (n:CallSite) WHERE n.caller_class CONTAINS 'Owner' RETURN n.caller_class AS owner",
            "MATCH (n:CallSite) WHERE n.caller_class CONTAINS 'Missing' RETURN n.caller_class AS owner"
        )
        val expected = listOf(listOf(mapOf("owner" to "example.Owner", "count" to 1L)),
            listOf(mapOf("owner" to "example.Owner")), emptyList())
        // A no-parameter method occupies four ints; callee name, receiver and first argument are independent siblings.
        for (field in listOf(5 + 5 * Int.SIZE_BYTES, 5 + 9 * Int.SIZE_BYTES, 5 + 11 * Int.SIZE_BYTES)) {
            saved(call()) { dir ->
                assertEquals(expected, queries.map { query(dir, it) })
                corrupt(dir, field)
                assertEquals(expected, queries.map { query(dir, it) })
                assertFailsWith<GraphIntegrityException> { query(dir, "MATCH (n:CallSite) RETURN n") }
            }
        }
    }

    @Test
    fun `consumed selected string corruption remains typed for grouping and scanned no match`() = saved(call()) { dir ->
        corrupt(dir, 5)
        for (text in listOf(
            "MATCH (n:CallSite) RETURN n.caller_class AS owner, count(*) AS count",
            "MATCH (n:CallSite) WHERE n.caller_class CONTAINS 'Owner' RETURN n.caller_class AS owner",
            "MATCH (n:CallSite) WHERE n.caller_class CONTAINS 'Nope' RETURN n.caller_class AS owner"
        )) {
            val failure = assertFailsWith<GraphIntegrityException> { query(dir, text) }
            assertTrue(failure.message.orEmpty().contains("String reference"), failure.message)
        }
    }

    @Test
    fun `annotation contextual absence depends on keys not unrelated values`() = saved(
        AnnotationNode(NodeId(0), "example.Marker", "example.Owner", "run", linkedMapOf("used" to "ok", "other" to "bad"))
    ) { dir ->
        val absent = "MATCH (n:Annotation) RETURN n.missing AS value"
        val selected = "MATCH (n:Annotation) RETURN n.used AS value"
        assertEquals(listOf(mapOf("value" to null)), query(dir, absent))
        assertEquals(listOf(mapOf("value" to "ok")), query(dir, selected))
        // Header + three metadata SIDs + count + first key/tag/SID + second key/tag.
        corrupt(dir, 5 + 4 * Int.SIZE_BYTES + 2 * (Int.SIZE_BYTES + 1) + Int.SIZE_BYTES)
        assertEquals(listOf(mapOf("value" to null)), query(dir, absent))
        assertEquals(listOf(mapOf("value" to "ok")), query(dir, selected))
        assertFailsWith<GraphIntegrityException> { query(dir, "MATCH (n:Annotation) RETURN n.other AS value") }
        assertFailsWith<GraphIntegrityException> { query(dir, "MATCH (n:Annotation) RETURN properties(n) AS value") }
        val keys = "MATCH (n:Annotation) RETURN keys(n) AS value"
        assertEquals(listOf(mapOf("value" to listOf("id", "name", "class", "member", "used", "other"))), query(dir, keys))
        // A damaged key prevents establishing absence even though its value was not selected.
        corrupt(dir, 5 + 4 * Int.SIZE_BYTES)
        assertFailsWith<GraphIntegrityException> { query(dir, absent) }
        assertFailsWith<GraphIntegrityException> { query(dir, keys) }
    }

    @Test
    fun `annotation scalar selection uses the last duplicate key without decoding superseded values`() = saved(
        AnnotationNode(NodeId(0), "example.Marker", "example.Owner", "run", linkedMapOf("used" to "ok", "other" to "bad"))
    ) { dir ->
        val offsets = ByteBuffer.wrap(Files.readAllBytes(dir.graphFile(NODE_OFFSETS_FILE)))
        val start = offsets.getLong(NODE_OFFSET_DATA_START) - 1
        RandomAccessFile(dir.graphFile(GraphStore.NODE_DATA_FILE).toFile(), "rw").use {
            it.seek(start + 5 + 4 * Int.SIZE_BYTES)
            val key = it.readInt()
            it.seek(start + 5 + 6 * Int.SIZE_BYTES + 1)
            it.writeInt(key)
        }
        val selected = "MATCH (n:Annotation) RETURN n.used AS value"
        assertEquals(listOf(mapOf("value" to "bad")), query(dir, selected))
        corrupt(dir, 5 + 5 * Int.SIZE_BYTES + 1)
        assertEquals(listOf(mapOf("value" to "bad")), query(dir, selected))
        assertFailsWith<GraphIntegrityException> { query(dir, "MATCH (n:Annotation) RETURN n.values AS value") }
    }

    @Test
    fun `dictionary absence certifies selected references instead of hiding their corruption`() {
        val nodes = List(MIN_CALL_SITE_STRING_PREFLIGHT_NODES.toInt()) { index ->
            call().copy(id = NodeId(index), receiver = null, arguments = emptyList())
        }
        val text = "MATCH (n:CallSite) WHERE n.caller_class CONTAINS 'not-present-anywhere-in-dictionary' RETURN count(*) AS count"
        for (field in listOf(5, 5 + 5 * Int.SIZE_BYTES)) {
            saved(nodes) { dir ->
                (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
                    assertEquals(listOf(mapOf("count" to 0L)), CypherExecutor(graph).execute(text).rows)
                    assertTrue(graph.context.callSiteStringPreflightCount.get() > 0)
                }
                corrupt(dir, field)
                (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
                    if (field == 5) {
                        assertFailsWith<GraphIntegrityException> { CypherExecutor(graph).execute(text).rows }
                    } else {
                        assertEquals(listOf(mapOf("count" to 0L)), CypherExecutor(graph).execute(text).rows)
                    }
                    assertTrue(graph.context.callSiteStringPreflightCount.get() > 0)
                }
            }
        }
    }

    @Test
    fun `stale retained index cannot prove absence after selected or sibling data changes`() {
        val text = "MATCH (n:CallSite) WHERE n.caller_class CONTAINS 'Missing' RETURN n.caller_class AS owner"
        for (field in listOf(5, 5 + 5 * Int.SIZE_BYTES)) {
            saved(listOf(call(), IntConstant(NodeId(1), 1)), prepareIndex = true) { dir ->
                val identity = Files.readAllBytes(dir.graphFile(CALL_SITE_STRING_CONTENT_IDENTITY_FILE))
                (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
                    assertNotNull(graph.context.loadPersistedCallSiteStringIndex(1, null)).close()
                    assertEquals(emptyList(), CypherExecutor(graph).execute(text).rows)
                }
                corrupt(dir, field)
                assertTrue(identity.contentEquals(Files.readAllBytes(dir.graphFile(CALL_SITE_STRING_CONTENT_IDENTITY_FILE))))
                (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
                    assertNull(graph.context.loadPersistedCallSiteStringIndex(1, null))
                    if (field == 5) assertFailsWith<GraphIntegrityException> { CypherExecutor(graph).execute(text).rows }
                    else assertEquals(emptyList(), CypherExecutor(graph).execute(text).rows)
                }
            }
        }
    }

    @Test
    fun `analysis status consumes callee only with evidence and dispatch gap consumes node identity`() {
        val status = "MATCH (n:CallSite) RETURN analysisStatus(n) AS value"
        val gap = "MATCH (n:CallSite) RETURN dispatchGap(n) AS value"
        val evidence = AnalysisCompleteness(
            AnalysisIdentity(), emptyMap(), emptyMap(), mapOf(call().callee.identity to MethodEvidence(AnalysisStatus.NATIVE)),
            callSiteGaps = mapOf(0 to CallSiteGap.DISPATCH_UNRESOLVED)
        )
        for (field in listOf(5, 5 + 5 * Int.SIZE_BYTES, 5 + 9 * Int.SIZE_BYTES)) {
            for (completeness in listOf(null, evidence)) {
                saved(listOf(call(), IntConstant(NodeId(1), 1)), completeness = completeness) { dir ->
                    corrupt(dir, field)
                    if (completeness != null && field == 5 + 5 * Int.SIZE_BYTES) {
                        assertFailsWith<GraphIntegrityException> { query(dir, status) }
                    } else {
                        assertEquals(listOf(mapOf("value" to if (completeness == null) null else "NATIVE")), query(dir, status))
                    }
                    assertEquals(listOf(mapOf("value" to if (completeness == null) null else "DISPATCH_UNRESOLVED")), query(dir, gap))
                }
            }
        }
    }

    @Test
    fun `retained call index declines a historical posting whose current target has another kind`() =
        saved(listOf(call(), IntConstant(NodeId(1), 1)), prepareIndex = true) { dir ->
            RandomAccessFile(dir.graphFile(NODE_OFFSETS_FILE).toFile(), "rw").use { offsets ->
                offsets.seek(NODE_OFFSET_DATA_START + Long.SIZE_BYTES.toLong())
                val replacement = offsets.readLong()
                offsets.seek(NODE_OFFSET_DATA_START.toLong())
                offsets.writeLong(replacement)
            }
            (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
                val work = object : PreferredMappedStringIndexViewGraphWorkBatchConsumer {
                    override val segmentWorkerCount = 1
                    override fun consume(workUnits: Long) = error("Do not open an index for a replacement of another kind")
                }
                assertNull(graph.context.mappedCallSiteStringIndexView(work))
                assertTrue(graph.context.mappedCallSiteStringIndexViewUnavailable)
                assertNull(graph.context.loadPersistedCallSiteStringIndex(1, null))
                assertNull(graph.context.callSiteStringIndex(CallSiteNode::class.java))
                assertEquals(IntConstant(NodeId(1), 1), assertNotNull(graph.endpoint(NodeId(0)) {}).read())
                assertEquals(listOf(mapOf("owner" to null)),
                    CypherExecutor(graph).execute("MATCH (n:CallSite) RETURN n.caller_class AS owner").rows)
            }
        }

    @Test
    fun `raw selected column framing preserves thread cancellation`() = saved(call()) { dir ->
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
            val reads = listOf<() -> Unit>(
                { graph.context.withRawCallSiteStringIds(0) { _, _, _, _ -> error("Cancelled read must not emit") } },
                { graph.context.rawStringPropertyIndex(0, CallSiteNode::class.java, "caller_class") }
            )
            for (read in reads) {
                try {
                    Thread.currentThread().interrupt()
                    val failure = assertFailsWith<CancellationException> { read() }
                    assertEquals(MAPPED_STRING_PROPERTY_SCAN_INTERRUPTED, failure.message)
                } finally {
                    Thread.interrupted()
                }
            }
        }
    }

    @Test
    fun `declaration presence consumes its key but not an unrelated erased parameter type`() {
        val string = TypeDescriptor("java.lang.String")
        val method = MethodDescriptor(TypeDescriptor("example.Owner"), "run", listOf(string), string)
        val node = ParameterNode(NodeId(0), 0, string, method)
        val present = DeclaredTypeTable(
            listOf(DeclaredType("class", string.className)), emptyMap(),
            mapOf(MemberTypeKey("example.Owner", "run", method.descriptor) to MethodTypes(listOf(0), 0)), emptyMap()
        )
        for (table in listOf(DeclaredTypeTable.EMPTY, present)) {
            saved(listOf(node), declaredTypes = table) { dir ->
                corrupt(dir, 5 + Int.SIZE_BYTES)
                for (property in listOf("generic_type", "type_info")) {
                    val text = "MATCH (n:Parameter) RETURN n.$property IS NULL AS absent"
                    assertEquals(listOf(mapOf("absent" to table.types.isEmpty())), query(dir, text))
                }
                assertFailsWith<GraphIntegrityException> { query(dir, "MATCH (n:Parameter) RETURN n.type AS value") }
            }
        }
    }

    private fun assertPublicProperties(node: Node, graph: MappedWebGraphBackedGraph, executor: CypherExecutor) {
        val keys = NodePropertyAccessor.getAllProperties(node).keys.toList()
        val prefix = "MATCH (n) WHERE id(n) = ${node.id.value} RETURN "
        assertEquals(listOf(mapOf("value" to keys)), executor.execute(prefix + "keys(n) AS value").rows)
        val properties = keys + listOf("type", "generic_type", "type_info", "missing")
        for (property in properties.distinct()) {
            val expected = NodePropertyAccessor.getProperty(node, property, graph)
            assertEquals(listOf(mapOf("value" to expected)), executor.execute(prefix + "n.$property AS value").rows,
                "${node.javaClass.simpleName}.${property} (${node.id})")
        }
        if (node !is AnnotationNode) {
            val extension = Any()
            val endpoint = assertNotNull(graph.endpoint(node.id) {})
            assertSame(extension, endpoint.property("extension_property") { extension })
            if (node is CallSiteNode) {
                assertSame(extension, endpoint.property("caller_extension") { extension })
            }
        }
    }

    private fun call(): CallSiteNode {
        val method = MethodDescriptor(TypeDescriptor("example.Owner"), "run", emptyList(), TypeDescriptor("void"))
        return CallSiteNode(NodeId(0), method, method, 7, NodeId(1), listOf(NodeId(1)))
    }

    private fun saved(node: Node, action: (Path) -> Unit) = saved(listOf(node, IntConstant(NodeId(1), 1)), action = action)

    private fun saved(
        nodes: List<Node>, prepareIndex: Boolean = false, completeness: AnalysisCompleteness? = null,
        declaredTypes: DeclaredTypeTable = DeclaredTypeTable.EMPTY, action: (Path) -> Unit
    ) {
        val root = Files.createTempDirectory("query-used-dependencies")
        try {
            val builder = DefaultGraph.Builder()
            nodes.forEach(builder::addNode)
            completeness?.let(builder::setAnalysisCompleteness)
            builder.setDeclaredTypes(declaredTypes)
            nodes.filterIsInstance<ParameterNode>().forEach { builder.addMethod(it.method) }
            GraphStore.save(builder.build(), root, prepareCallSiteStringIndex = prepareIndex)
            // This explicit legacy-admission fixture isolates query dependencies; sealed admission tests remain separate.
            Files.delete(root.graphFile(GraphManifest.FILE_NAME))
            action(root)
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private fun corrupt(dir: Path, relativeOffset: Int) {
        val offsets = ByteBuffer.wrap(Files.readAllBytes(dir.graphFile(NODE_OFFSETS_FILE)))
        val start = offsets.getLong(NODE_OFFSET_DATA_START) - 1
        RandomAccessFile(dir.graphFile(GraphStore.NODE_DATA_FILE).toFile(), "rw").use {
            it.seek(start + relativeOffset)
            it.writeInt(Int.MAX_VALUE)
        }
    }

    private fun query(dir: Path, text: String): List<Map<String, Any?>> =
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { CypherExecutor(it).execute(text).rows }
}
