package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import java.util.HexFormat
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertContains
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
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

    private fun saveFixture(graph: io.johnsonlee.graphite.graph.Graph, dir: Path, sections: List<GraphExtension>) {
        GraphStore.save(graph, dir)
        addFixtureSections(dir, sections)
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
        saveFixture(graph(true), dir, listOf(extension(), extension(id, 1, byteArrayOf())))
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
            GraphStore.save(mapped, copy)
        } finally {
            (mapped as AutoCloseable).close()
        }
        assertEquals(manifest(dir).sections, manifest(copy).sections)
        assertEquals(Int.MAX_VALUE, GraphManifest.readExtension(copy, sectionId)?.version)
        assertContentEquals(payload, Files.readAllBytes(copy.resolve(file)))
    }

    @Test
    fun `an incomplete or unsupported section directory fails even with a valid seal`() = inDirectory { dir ->
        saveFixture(graph(true), dir, listOf(extension()))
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
        saveFixture(graph(), dir, listOf(extension()))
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
    fun `a skipped same-size change cannot be read verified copied replaced or removed`() = inDirectory { dir ->
        saveFixture(graph(), dir, listOf(extension()))
        val original = manifest(dir).digest
        val damaged = payload.reversedArray()
        Files.write(dir.resolve(file), damaged)
        val copy = dir.resolveSibling("copy")
        for (mode in GraphStore.LoadMode.entries) {
            val loaded = GraphStore.load(dir, mode)
            try {
                assertEquals(listOf(pass), loaded.outgoing(NodeId(0)).toList())
                assertFailsWith<GraphIntegrityException> { GraphStore.save(loaded, copy) }
                assertFailsWith<IllegalArgumentException> { GraphStore.save(loaded, dir) }
            } finally {
                (loaded as? AutoCloseable)?.close()
            }
        }
        assertFailsWith<GraphIntegrityException> { GraphManifest.readExtension(dir, sectionId) }
        assertContains(GraphStore.verify(dir).single(), file)
        assertFalse(Files.exists(copy))
        assertEquals(original, manifest(dir).digest)
        assertContentEquals(damaged, Files.readAllBytes(dir.resolve(file)))
    }

    @Test
    fun `strict loading verifies both unused sections and native files`() = inDirectory { dir ->
        saveFixture(graph(), dir, listOf(extension()))
        Files.write(dir.resolve(file), payload.reversedArray())
        val native = dir.resolveSibling("native")
        GraphStore.save(graph(), native)
        val labels = native.resolve(GraphStore.LABELS_FILE)
        Files.write(labels, Files.readAllBytes(labels).also { it[0] = it[0].inc() })
        val check = ProcessBuilder(
            Path.of(System.getProperty("java.home"), "bin", "java").toString(), "-Xmx256m",
            "-cp", System.getProperty("java.class.path"), StrictReader::class.java.name, dir.toString(), file, native.toString()
        ).inheritIO()
        check.environment()["GRAPHITE_VERIFY_GRAPHS"] = "1"
        val reader = check.start()
        try {
            assertTrue(reader.waitFor(30, TimeUnit.SECONDS))
            assertEquals(0, reader.exitValue())
        } finally {
            if (reader.isAlive) reader.destroyForcibly()
        }
    }

    object StrictReader {
        @JvmStatic
        fun main(args: Array<String>) {
            val failure = assertFailsWith<GraphIntegrityException> { GraphStore.load(Path.of(args[0])) }
            assertContains(failure.message.orEmpty(), args[1])
            val native = assertFailsWith<GraphIntegrityException> { GraphStore.loadMapped(Path.of(args[2])) }
            assertContains(native.message.orEmpty(), GraphStore.LABELS_FILE)
        }
    }

    @Test
    fun `extension truncation absence and symlinks fail before load and cannot be republished`() = inDirectory { dir ->
        saveFixture(graph(), dir, listOf(extension()))
        val loaded = GraphStore.load(dir)
        val originalSeal = manifest(dir).digest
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
        Files.write(sidecar, payload.copyOf(payload.size - 1))
        checkDamage()
        Files.delete(sidecar)
        checkDamage()
        val refused = assertFailsWith<IllegalArgumentException> { GraphStore.save(loaded, dir) }
        assertContains(refused.message.orEmpty(), "Missing or unknown graph file: $file")
        assertEquals(originalSeal, manifest(dir).digest)
        assertTrue(Files.notExists(sidecar))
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
    fun `the public manifest writer cannot add change or drop a sealed opaque section`() = inDirectory { dir ->
        GraphStore.save(graph(), dir)
        val original = manifest(dir).digest
        Files.write(dir.resolve(file), payload)
        assertFailsWith<GraphIntegrityException> { GraphManifest.write(dir, mapOf(declaration to "optional 1")) }
        assertEquals(original, manifest(dir).digest)
        GraphManifest.seal(dir, mapOf(declaration to "optional 1"))
        val sealed = manifest(dir)
        assertFailsWith<GraphIntegrityException> { GraphManifest.write(dir, sealed.attributes + (declaration to "optional 2")) }
        Files.delete(dir.resolve(file))
        assertFailsWith<GraphIntegrityException> { GraphManifest.write(dir) }
        assertEquals(sealed.digest, manifest(dir).digest)
    }

    @Test
    fun `an extension published after rebuild preflight still prevents replacement`() = inDirectory { dir ->
        GraphStore.save(graph(), dir)
        checkGraphRebuildTarget(dir)
        saveFixture(graph(), dir, listOf(extension()))
        val sealed = manifest(dir).digest
        assertFailsWith<IllegalArgumentException> { checkGraphRebuildTarget(dir) }
        assertFailsWith<IllegalArgumentException> { GraphStore.save(graph(), dir) }
        assertEquals(sealed, manifest(dir).digest)
        assertContentEquals(payload, Files.readAllBytes(dir.resolve(file)))
        assertTrue(GraphStore.verify(dir).isEmpty())
    }

    @Test
    fun `equal extension bytes cannot authorize a rebuild or a save from another directory`() = inDirectory { dir ->
        saveFixture(graph(), dir, listOf(extension()))
        val old = manifest(dir).digest
        val copy = Files.createDirectory(dir.resolveSibling("copy"))
        Files.list(dir).use { files -> files.forEach { Files.copy(it, copy.resolve(it.fileName)) } }
        assertEquals(old, manifest(copy).digest)
        assertFailsWith<IllegalArgumentException> { GraphStore.save(GraphStore.load(copy), dir) }
        assertFailsWith<IllegalArgumentException> { GraphStore.save(graph(), dir) }
        assertEquals(old, manifest(dir).digest)
        assertTrue(GraphStore.verify(dir).isEmpty())
    }
}

// Simulate input sealed by a different writer. Production saves only preserve these sections.
internal fun addFixtureSections(dir: Path, sections: List<GraphExtension>) {
    val attributes = checkNotNull(GraphManifest.read(dir)).attributes.toMutableMap()
    attributes.remove(GraphManifest.STORAGE_FORMAT)
    for (section in sections) {
        val name = GraphSections.EXTENSION + section.id
        section.openStream().use { Files.copy(it, dir.resolve(name)) }
        attributes[GraphSections.ATTRIBUTE + name] = "optional ${section.version}"
    }
    GraphManifest.seal(dir, attributes)
}
