package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class GraphSidecarOwnershipTest : GraphStoreTestFixture() {
    private fun edgeGraph(parallel: Boolean = true): Graph {
        val builder = DefaultGraph.Builder()
        for (i in 0..1) builder.addNode(IntConstant(NodeId(i), i))
        builder.addEdge(DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN))
        if (parallel) builder.addEdge(DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.PARAMETER_PASS))
        return builder.build()
    }

    @Test
    fun `an ordinal binding cannot claim nonempty private content`() = inTemp { root ->
        val method = MethodDescriptor(TypeDescriptor("example.App"), "run", emptyList(), TypeDescriptor("void"))
        val graph = DefaultGraph.Builder().apply {
            addNode(CallSiteNode(NodeId(0), method, method, 1, null, emptyList(), ordinal = 1))
        }.build()
        val dir = root.resolve("graph")
        GraphStore.save(graph, dir)
        Files.delete(dir.resolve(GraphManifest.FILE_NAME))
        val file = dir.resolve(GraphStore.CALL_SITE_ORDINALS_FILE)
        val original = Files.readAllBytes(file)
        val privateBytes = ByteArray(original.size) { 42 }
        Files.write(file, privateBytes)
        assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
        assertTrue(privateBytes.contentEquals(Files.readAllBytes(file)))
        Files.write(file, original)
        GraphStore.save(edgeGraph(parallel = false), dir)
        assertFalse(Files.exists(file))
        assertTrue(GraphStore.verify(dir).isEmpty())
    }

    @Test
    fun `an empty ordinal file with no binding is preserved`() = inTemp { root ->
        val dir = root.resolve("graph")
        GraphStore.save(edgeGraph(parallel = false), dir)
        Files.delete(dir.resolve(GraphManifest.FILE_NAME))
        val file = Files.createFile(dir.resolve(GraphStore.CALL_SITE_ORDINALS_FILE))
        assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
        assertEquals(0L, Files.size(file))
    }

    @Test
    fun `legacy declared and ordinal names cannot claim private data`() {
        for (name in listOf(DeclaredKeySummaryBuilder.FILE_NAME, DeclaredPresence.FILE_NAME, GraphStore.CALL_SITE_ORDINALS_FILE)) {
            inTemp { root ->
                val dir = root.resolve("graph")
                GraphStore.save(buildTestGraph(), dir)
                Files.delete(dir.resolve(GraphManifest.FILE_NAME))
                val path = Files.writeString(dir.resolve(name), "private data")
                assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
                assertEquals("private data", Files.readString(path))
            }
        }
    }

    @Test
    fun `unsealed call site index rejects same length private content`() = inTemp { root ->
        val dir = root.resolve("graph")
        GraphStore.save(buildTestGraph(), dir, prepareCallSiteStringIndex = true)
        Files.delete(dir.resolve(GraphManifest.FILE_NAME))
        val path = dir.resolve(GraphStore.CALL_SITE_STRING_INDEX_FILE)
        val bytes = ByteArray(Files.size(path).toInt()) { 42 }
        Files.write(path, bytes)
        assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
        assertTrue(bytes.contentEquals(Files.readAllBytes(path)))
    }

    @Test
    fun `legacy identity files must agree with each other and the call sites`() {
        for (name in listOf(StringTable.CONTENT_IDENTITY_FILE_NAME, CALL_SITE_STRING_CONTENT_IDENTITY_FILE)) inTemp { root ->
            val dir = root.resolve("graph")
            GraphStore.save(buildTestGraph(), dir)
            Files.delete(dir.resolve(GraphManifest.FILE_NAME))
            val privateBytes = ByteArray(NodeSerializer.DIGEST_BYTES) { 42 }
            val path = Files.write(dir.resolve(name), privateBytes)
            assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
            assertTrue(privateBytes.contentEquals(Files.readAllBytes(path)))
        }
    }

    @Test
    fun `legacy optional files cut after their header are never removed`() {
        val names = listOf(
            "graph.resources", "graph.classoverview", GraphStore.COMPARISONS_FILE, GraphStore.BRANCH_DEFINITIONS_FILE,
            NODE_INDEX_FILE, GraphStore.CALL_SITE_STRING_INDEX_FILE)
        for (name in names) inTemp { root ->
            val dir = root.resolve("graph")
            GraphStore.save(buildTestGraph(), dir, prepareCallSiteStringIndex = true)
            Files.delete(dir.resolve(GraphManifest.FILE_NAME))
            val path = dir.resolve(name)
            val prefix = Files.readAllBytes(path).copyOf(if (name == GraphStore.CALL_SITE_STRING_INDEX_FILE) 8 else 4)
            Files.write(path, prefix)
            assertFailsWith<IllegalArgumentException>(name) { GraphStore.save(buildTestGraph(), dir) }
            assertTrue(prefix.contentEquals(Files.readAllBytes(path)))
        }
    }

    @Test
    fun `legacy resources must be framed exactly and replaced only when intact`() = inTemp { root ->
        val dir = root.resolve("graph")
        GraphStore.save(buildTestGraph(), dir)
        Files.delete(dir.resolve(GraphManifest.FILE_NAME))
        val path = dir.resolve("graph.resources")
        val valid = Files.readAllBytes(path).copyOfRange(0, Int.SIZE_BYTES) +
            byteArrayOf(0, 0, 0, 1, 0, 0, 0, 1, 65, 0, 0, 0, 1, 66, 0, 0, 0, 1, 67)
        for (bytes in listOf(valid + 1.toByte(), valid.copyOf(valid.size - 1))) {
            Files.write(path, bytes)
            assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
            assertTrue(bytes.contentEquals(Files.readAllBytes(path)))
        }
        Files.write(path, valid)
        GraphStore.save(buildTestGraph(), dir)
        assertTrue(GraphStore.verify(dir).isEmpty())
    }

    @Test
    fun `a legacy graph cannot claim unrelated type data`() = inTemp { root ->
        val dir = root.resolve("graph")
        GraphStore.save(buildTestGraph(), dir)
        Files.delete(dir.resolve(GraphManifest.FILE_NAME))
        val path = Files.writeString(dir.resolve(DeclaredTypeStore.FILE_NAME), "private data")
        assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
        assertEquals("private data", Files.readString(path))
    }

    @Test
    fun `replacement preserves only the current sealed parallel relationships`() = inTemp { root ->
        val dir = root.resolve("graph")
        for (graph in listOf(edgeGraph(), edgeGraph(), edgeGraph(parallel = false), edgeGraph())) {
            GraphStore.save(graph, dir)
            val loaded = GraphStore.load(dir, GraphStore.LoadMode.EAGER)
            assertEquals(graph.edgeCount(), loaded.edgeCount())
            for (node in graph.nodes(Node::class.java)) {
                assertEquals(graph.outgoing(node.id).toList(), loaded.outgoing(node.id).toList())
                assertEquals(graph.incoming(node.id).toList(), loaded.incoming(node.id).toList())
            }
            assertEquals(graph.edgeCount() == 2L, Files.exists(dir.resolve(PARALLEL_FILE)))
            assertTrue(GraphStore.verify(dir).isEmpty())
        }
    }

    @Test
    fun `same size private parallel content does not belong to the sealed graph`() = inTemp { root ->
        val dir = root.resolve("graph")
        GraphStore.save(edgeGraph(), dir)
        val path = dir.resolve(PARALLEL_FILE)
        val bytes = ByteArray(Files.size(path).toInt()) { 42 }
        Files.write(path, bytes)
        assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
        assertTrue(bytes.contentEquals(Files.readAllBytes(path)))
    }

    @Test
    fun `unsealed optional files cannot claim private data`() {
        for (name in listOf("graph.resources", "graph.completeness", PARALLEL_FILE)) inTemp { root ->
            val dir = root.resolve("graph")
            GraphStore.save(buildTestGraph(), dir)
            Files.delete(dir.resolve(GraphManifest.FILE_NAME))
            val path = Files.writeString(dir.resolve(name), "preserve")
            assertFailsWith<IllegalArgumentException> { GraphStore.save(buildTestGraph(), dir) }
            assertEquals("preserve", Files.readString(path))
        }
    }

    private inline fun inTemp(block: (Path) -> Unit) {
        val root = Files.createTempDirectory("graph-dir-safety-root")
        try {
            block(root)
        } finally {
            root.toFile().deleteRecursively()
        }
    }
}
