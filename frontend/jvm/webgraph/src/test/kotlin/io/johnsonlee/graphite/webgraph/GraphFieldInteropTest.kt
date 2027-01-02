package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.nodes
import java.nio.file.Files
import java.nio.file.Path
import kotlin.io.path.listDirectoryEntries
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** The fixtures in backend/storage/fixtures are outputs of the actual Rust and JVM writers. */
class GraphFieldInteropTest {
    private val root = Files.createTempDirectory("graph-field-interop")
    private val column = GraphFieldKey(1, 12, 65536)
    private val endColumn = GraphFieldKey(1, 12, 65537)
    private val flow = GraphFieldKey(2, 0, 65536)
    private val metadata = GraphFieldKey(3, 0, 65536)
    private val type = GraphFieldKey(4, 0, 65536)
    private val index = GraphFieldKey(5, 0, 65536)

    @AfterTest
    fun cleanup() { root.toFile().deleteRecursively() }

    private fun copyFixture(name: String): Path {
        val source = Path.of(assertNotNull(javaClass.getResource("/$name/graph.manifest")).toURI()).parent
        val dir = Files.createTempDirectory(root, "copy")
        source.listDirectoryEntries().forEach { Files.copy(it, dir.resolve(it.fileName)) }
        return dir
    }

    private fun read(dir: Path, mode: GraphStore.LoadMode, check: (Graph) -> Unit) {
        assertTrue(GraphStore.verify(dir).isEmpty())
        val graph = GraphStore.load(dir, mode)
        try {
            check(graph)
        } finally {
            (graph as? AutoCloseable)?.close()
        }
    }

    private fun assertFields(graph: Graph, first: Int) {
        fun field(key: GraphFieldKey) = assertNotNull(GraphStore.field(graph, key))
        fun bytes(key: GraphFieldKey) = field(key).openStream().use { it.readBytes() }
        assertEquals(listOf("hello 🌍"), graph.nodes<StringConstant>().map { it.value }.toList())
        assertEquals(listOf(17, 18), graph.nodes<CallSiteNode>().mapNotNull { it.lineNumber }.sorted().toList())
        assertEquals(first, field(column).value(3))
        assertEquals(5, field(column).value(10))
        assertNull(field(endColumn).value(3))
        assertEquals(17, field(endColumn).value(10))
        assertEquals(42, field(flow).value(3))
        assertContentEquals("graph".toByteArray(), bytes(metadata))
        assertContentEquals(byteArrayOf(), bytes(type))
        assertEquals(99, field(index).wire)
        assertContentEquals(byteArrayOf(0, -1, 3), bytes(index))
        assertNull(GraphStore.field(graph, GraphFieldKey(3, 0, 65537)))
    }

    @Test
    fun `both writers preserve an unknown encoding across a one column edit`() {
        for (writer in listOf("rust", "jvm")) {
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                checkEdit(writer, mode)
            }
        }
    }

    private fun checkEdit(writer: String, mode: GraphStore.LoadMode) {
        val source = copyFixture("fields-$writer")
        val target = root.resolve("$writer-$mode")
        val manifest = assertNotNull(GraphManifest.read(source))
        assertTrue(assertNotNull(manifest.producer).startsWith("graphite-$writer "))
        read(source, mode) { graph ->
            assertFields(graph, 0)
            GraphStore.saveWithFields(graph, target, listOf(GraphField.sparse(column, mapOf(3L to 7, 10L to 5))), 1, false)
        }
        read(target, mode) { assertFields(it, 7) }
        assertTrue(assertNotNull(GraphManifest.read(target)).entries.keys.none { it.startsWith("graph.ext.") })
    }

    private fun fixtureFields() = listOf(
        GraphField.sparse(column, mapOf(3L to 0, 10L to 5)),
        GraphField.sparse(endColumn, mapOf(10L to 17)),
        GraphField.sparse(flow, mapOf(3L to 42)),
        GraphField.bytes(metadata, 2, "graph".toByteArray()),
        GraphField.bytes(type, 2, byteArrayOf()),
        GraphField.bytes(index, 99, byteArrayOf(0, -1, 3))
    )

    @Test
    fun `adding one optional field at a time keeps the first directory format and file set`() {
        val dir = root.resolve("incremental")
        val fields = fixtureFields()
        read(copyFixture("importer-graph"), GraphStore.LoadMode.EAGER) { graph ->
            GraphStore.saveWithFields(graph, dir, fields.take(1), 1, false)
        }
        val first = assertNotNull(GraphManifest.read(dir))
        val nodeFile = dir.resolve(GraphStore.NODE_DATA_FILE)
        val header = Files.readAllBytes(nodeFile).take(4)
        assertEquals("3", first.attributes[GraphManifest.STORAGE_FORMAT])
        assertEquals(2, first.sections.getValue(GraphStore.NODE_DATA_FILE).version)
        for (field in fields.drop(1)) {
            // Rewriting a mapped graph can itself reorder records. Compare both saves of the same graph.
            val control = root.resolve("control-${field.key.family}")
            read(dir, GraphStore.LoadMode.MAPPED) { graph ->
                assertNull(GraphStore.field(graph, field.key))
                GraphStore.save(graph, control, 1, false)
                GraphStore.saveWithFields(graph, dir, listOf(field), 1, false)
            }
            val next = assertNotNull(GraphManifest.read(dir))
            assertEquals(first.entries.keys, next.entries.keys)
            assertEquals("3", next.attributes[GraphManifest.STORAGE_FORMAT])
            assertEquals(2, next.sections.getValue(GraphStore.NODE_DATA_FILE).version)
            assertEquals(header, Files.readAllBytes(nodeFile).take(4))
            assertSameCore(control, dir)
        }
        read(dir, GraphStore.LoadMode.EAGER) { assertFields(it, 0) }
    }

    private fun assertSameCore(control: Path, dir: Path) {
        val first = assertNotNull(GraphManifest.read(control)?.fields)
        val second = assertNotNull(GraphManifest.read(dir)?.fields)
        assertEquals(first.coreEnd, second.coreEnd)
        fun core(path: Path) = Files.readAllBytes(path.resolve(GraphStore.NODE_DATA_FILE)).copyOf(first.coreEnd.toInt())
        fun offsets(path: Path) = Files.readAllBytes(path.resolve("graph.nodeoffsets"))
        assertContentEquals(core(control), core(dir))
        assertContentEquals(offsets(control), offsets(dir))
    }

    @Test
    fun `the live writer matches the shared golden file without adding a member or moving core records`() {
        val fields = fixtureFields()
        val legacy = root.resolve("legacy")
        val target = root.resolve("written")
        read(copyFixture("importer-graph"), GraphStore.LoadMode.EAGER) { graph ->
            assertNull(GraphStore.field(graph, column))
            GraphStore.save(graph, legacy, 1, false)
            GraphStore.saveWithFields(graph, target, fields, 1, false)
        }
        fun data(dir: Path) = Files.readAllBytes(dir.resolve("graph.nodedata"))
        val original = data(legacy)
        val updated = data(target)
        assertContentEquals(data(copyFixture("fields-jvm")), updated)
        assertContentEquals(original.copyOfRange(4, original.size), updated.copyOfRange(4, original.size))
        fun offsets(dir: Path) = Files.readAllBytes(dir.resolve("graph.nodeoffsets"))
        assertContentEquals(offsets(legacy), offsets(target))
        assertEquals(assertNotNull(GraphManifest.read(legacy)).entries.keys, assertNotNull(GraphManifest.read(target)).entries.keys)
    }
}
