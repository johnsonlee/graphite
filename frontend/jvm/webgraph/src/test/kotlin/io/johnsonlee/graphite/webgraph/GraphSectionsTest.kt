package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import java.util.HexFormat
import kotlin.test.Test
import kotlin.test.assertContains
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class GraphSectionsTest {
    private val sectionId = "future-1"
    private val file = "graph.ext.$sectionId"
    private val declaration = "section.$file"
    private val payload = byteArrayOf(0, 1, -1, 2)

    private fun extension(id: String = sectionId, version: Int = Int.MAX_VALUE, bytes: ByteArray = payload) =
        object : GraphExtension {
            override val id = id
            override val version = version
            override fun openStream(): InputStream = bytes.inputStream()
        }

    private val pass = DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.PARAMETER_PASS)
    private val assign = pass.copy(kind = DataFlowKind.ASSIGN)

    private fun graph(parallel: Boolean = false) = DefaultGraph.Builder().apply {
        addNode(IntConstant(NodeId(0), 7))
        addNode(IntConstant(NodeId(1), 11))
        addEdge(pass)
        if (parallel) addEdge(assign)
    }.build()

    private fun inDirectory(block: (Path) -> Unit) {
        val root = Files.createTempDirectory("graph-sections-")
        try {
            block(root.resolve("saved"))
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private fun manifest(dir: Path) = assertNotNull(GraphManifest.read(dir))

    @Test
    fun `native sections reuse the sealed entries and keep legacy storage versions`() = inDirectory { dir ->
        for (parallel in listOf(false, true)) {
            GraphStore.save(graph(parallel), dir)
            val inventory = manifest(dir)
            val names = listOf(GraphStore.NODE_DATA_FILE, GraphStore.METADATA_FILE) + listOfNotNull(PARALLEL_FILE.takeIf { parallel })
            assertEquals(if (parallel) "2" else "1", inventory.attributes[GraphManifest.STORAGE_FORMAT])
            assertEquals(names.toSet(), inventory.sections.keys)
            for (name in names) {
                val section = inventory.sections.getValue(name)
                assertEquals(GraphManifest.Section(true, 1, inventory.entries.getValue(name)), section)
                assertEquals(0L, section.offset)
            }
            // Existing producers wrote the same bytes without section declarations.
            val legacy = inventory.attributes.filterKeys { !it.startsWith("section.") }
            Files.writeString(dir.resolve(GraphManifest.FILE_NAME), GraphManifest.render(legacy, inventory.entries))
            assertTrue(manifest(dir).sections.isEmpty())
            assertEquals(if (parallel) listOf(pass, assign) else listOf(pass), GraphStore.load(dir).outgoing(NodeId(0)).toList())
        }
    }

    @Test
    fun `opaque and empty sections survive all readers and atomic replacement alongside parallel edges`() = inDirectory { dir ->
        val id = "a".repeat(63)
        GraphStore.saveWithExtensions(graph(true), dir, listOf(extension(), extension(id, 1, byteArrayOf())))
        val original = manifest(dir)
        assertEquals("3", original.attributes[GraphManifest.STORAGE_FORMAT])
        assertEquals("required 1", original.attributes["section.graph.parallel"])
        assertEquals(GraphManifest.Section(false, Int.MAX_VALUE, GraphManifest.describe(dir.resolve(file))),
            original.sections[file])
        assertNull(GraphManifest.readExtension(dir, "absent"))
        assertEquals(0, assertNotNull(GraphManifest.readExtension(dir, id)).openStream().use { it.readBytes().size })
        for (mode in GraphStore.LoadMode.entries) {
            val loaded = GraphStore.load(dir, mode)
            try {
                assertEquals(listOf(pass, assign), loaded.outgoing(NodeId(0)).toList())
                assertEquals(listOf(pass, assign), loaded.incoming(NodeId(1)).toList())
                GraphStore.save(loaded, dir)
            } finally {
                (loaded as? AutoCloseable)?.close()
            }
            assertEquals(original.sections[file], manifest(dir).sections[file])
            val kept = assertNotNull(GraphManifest.readExtension(dir, sectionId))
            assertEquals(sectionId, kept.id)
            assertEquals(Int.MAX_VALUE, kept.version)
            assertContentEquals(payload, kept.openStream().use { it.readBytes() })
            assertTrue(GraphStore.verify(dir).isEmpty())
        }
        val mapped = GraphStore.loadMapped(dir)
        val copy = dir.resolveSibling("copy")
        try {
            GraphStore.saveWithExtensions(mapped, copy, listOf(extension("other", 2)))
        } finally {
            (mapped as AutoCloseable).close()
        }
        assertNotEquals(manifest(dir).digest, manifest(copy).digest)
        assertEquals(2, GraphManifest.readExtension(copy, "other")?.version)
        assertContentEquals(payload, Files.readAllBytes(copy.resolve(file)))
    }

    @Test
    fun `an incomplete or unsupported section directory fails even with a valid seal`() = inDirectory { dir ->
        GraphStore.saveWithExtensions(graph(true), dir, listOf(extension()))
        val original = manifest(dir)
        val attrs = original.attributes
        val entries = original.entries
        fun rejected(attributes: Map<String, String>, files: Map<String, GraphManifest.Entry> = entries) {
            val bytes = GraphManifest.render(attributes, files).toByteArray()
            assertFailsWith<GraphIntegrityException> { GraphManifest.parse(bytes, "test") }
        }
        for (name in original.sections.keys) {
            rejected(attrs - "section.$name")
            rejected(attrs, entries - name)
        }
        rejected(attrs.filterKeys { !it.startsWith("section.") })
        rejected(attrs - declaration, entries - file)
        rejected(attrs + ("section.graph.labels" to "optional 1"))
        for (format in listOf("1", "2", "03", "+3", "3 ", "0", "x")) rejected(attrs + (GraphManifest.STORAGE_FORMAT to format))
        for (name in listOf(GraphStore.NODE_DATA_FILE, GraphStore.METADATA_FILE, PARALLEL_FILE)) {
            rejected(attrs + ("section.$name" to "optional 1"))
            rejected(attrs + ("section.$name" to "required 2"))
        }
        rejected(attrs + (declaration to "required 1"))
        for (version in listOf("", "1 ", " 1", "0", "-1", "+1", "01", "2147483648", "１", "1 extra")) {
            rejected(attrs + (declaration to "optional $version"))
        }
        for (id in listOf("", "1abc", "Caps", "a_b", "a.b", "../out", "a".repeat(64))) {
            val name = "graph.ext.$id"
            rejected(attrs + ("section.$name" to "optional 1"), entries + (name to entries.getValue(file)))
        }
    }

    @Test
    fun `a second declaration or duplicate inventory entry cannot shadow the first`() = inDirectory { dir ->
        GraphStore.saveWithExtensions(graph(), dir, listOf(extension()))
        val body = Files.readString(dir.resolve(GraphManifest.FILE_NAME)).substringBeforeLast("@seal ")
        val entry = body.lines().single { it.endsWith("  $file") }
        for (duplicate in listOf(entry, "@$declaration optional 1", "@storage-format 3")) {
            val modified = "$body$duplicate\n"
            val digest = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(modified.toByteArray()))
            val bytes = "$modified@seal $digest\n".toByteArray()
            val error = assertFailsWith<GraphIntegrityException> { GraphManifest.parse(bytes, "duplicate probe") }
            assertContains(error.message.orEmpty(), "duplicate ")
        }
    }

    @Test
    fun `extension damage cannot be skipped read through a link or republished`() = inDirectory { dir ->
        GraphStore.saveWithExtensions(graph(), dir, listOf(extension()))
        val loaded = GraphStore.load(dir)
        val sidecar = dir.resolve(file)
        val copy = dir.resolveSibling("copy")
        fun checkDamage() {
            for (mode in GraphStore.LoadMode.entries) {
                assertFailsWith<GraphIntegrityException> { GraphStore.load(dir, mode) }
            }
            assertFailsWith<GraphIntegrityException> { GraphManifest.readExtension(dir, sectionId) }
            assertFailsWith<GraphIntegrityException> { GraphStore.save(loaded, copy) }
            assertFalse(Files.exists(copy))
            assertTrue(GraphStore.verify(dir).isNotEmpty())
        }
        Files.write(sidecar, payload.reversedArray())
        checkDamage()
        Files.delete(sidecar)
        checkDamage()
        val outside = Files.write(dir.resolveSibling("outside"), payload)
        Files.createSymbolicLink(sidecar, outside)
        checkDamage()
        assertFailsWith<IllegalArgumentException> { GraphStore.save(loaded, dir) }
        assertContentEquals(payload, Files.readAllBytes(outside))
    }

    @Test
    fun `a prefix does not authorize replacement and an unlisted extension cannot hide behind a missing manifest`() =
        inDirectory { dir ->
            GraphStore.save(graph(), dir)
            val sidecar = Files.write(dir.resolve(file), payload)
            for (legacy in listOf(false, true)) {
                if (legacy) Files.delete(dir.resolve(GraphManifest.FILE_NAME))
                assertFailsWith<GraphIntegrityException> { GraphStore.load(dir) }
                assertFailsWith<IllegalArgumentException> { GraphStore.save(graph(), dir) }
                assertContentEquals(payload, Files.readAllBytes(sidecar))
            }
        }

    @Test
    fun `case folded aliases cannot hide unsealed data`() = inDirectory { dir ->
        GraphStore.save(graph(), dir)
        val sidecar = Files.write(dir.resolve("GRAPH.EXT.Extra"), payload)
        assertFailsWith<GraphIntegrityException> { GraphStore.load(dir) }
        assertFailsWith<IllegalArgumentException> { GraphStore.save(graph(), dir) }
        assertContentEquals(payload, Files.readAllBytes(sidecar))
    }

    @Test
    fun `failed extension writes never publish a partial graph or discard existing opaque files`() = inDirectory { dir ->
        GraphStore.saveWithExtensions(graph(), dir, listOf(extension()))
        val loaded = GraphStore.load(dir)
        val identity = manifest(dir).digest
        assertFailsWith<IllegalArgumentException> { GraphStore.save(graph(), dir) }
        for (value in listOf(extension("../bad"), extension("zero", 0), extension())) {
            assertFailsWith<IllegalArgumentException> { GraphStore.saveWithExtensions(loaded, dir, listOf(value)) }
        }
        val failed = object : GraphExtension by extension("bad") {
            override fun openStream(): InputStream = throw IOException("extension source failed")
        }
        assertFailsWith<IOException> { GraphStore.saveWithExtensions(loaded, dir, listOf(failed)) }
        assertEquals(identity, manifest(dir).digest)
        assertContentEquals(payload, Files.readAllBytes(dir.resolve(file)))
        assertEquals(listOf(dir), Files.list(dir.parent).use { it.toList() })
    }
}
