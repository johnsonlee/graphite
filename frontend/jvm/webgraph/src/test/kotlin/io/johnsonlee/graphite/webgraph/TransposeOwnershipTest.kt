package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.Node
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class TransposeOwnershipTest : GraphStoreTestFixture() {
    private val files = listOf("backward.graph", "backward.offsets", BACKWARD_PROPERTIES)
    private val expected = buildTestGraph()

    private fun withGraph(sealed: Boolean, test: (Path) -> Unit) {
        val root = Files.createTempDirectory("transpose-ownership")
        try {
            val dir = root.resolve("graph")
            GraphStore.save(expected, dir)
            if (!sealed) Files.delete(dir.resolve(GraphManifest.FILE_NAME))
            test(dir)
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private fun derive(dir: Path) {
        val graph = GraphStore.load(dir, GraphStore.LoadMode.MAPPED)
        try {
            for (node in expected.nodes(Node::class.java)) {
                assertEquals(expected.incoming(node.id).toSet(), graph.incoming(node.id).toSet())
            }
        } finally {
            (graph as AutoCloseable).close()
        }
        assertTrue(files.all { Files.isRegularFile(dir.resolve(it)) })
    }

    private fun refuse(dir: Path) {
        fun snapshot() = dir.toFile().listFiles()!!.associate { it.name to it.readBytes().toList() }
        val before = snapshot()
        val outcome = runCatching { GraphStore.save(buildTestGraph(), dir) }
        assertEquals(before, snapshot())
        assertFailsWith<IllegalArgumentException> { outcome.getOrThrow() }
    }

    @Test
    fun `unsealed graph cannot claim three private files by name`() = withGraph(false) { dir ->
        for (file in files) Files.writeString(dir.resolve(file), "preserve")
        refuse(dir)
    }

    @Test
    fun `a matching generation does not own private adjacency bytes`() = withGraph(true) { dir ->
        derive(dir)
        Files.writeString(dir.resolve("backward.graph"), "preserve")
        refuse(dir)
    }

    @Test
    fun `genuine transposes can be replaced with and without a generation`() {
        for (sealed in listOf(false, true)) withGraph(sealed) { dir ->
            derive(dir)
            if (!sealed) Files.delete(dir.resolve(LABEL_PREFIX_FILE))
            GraphStore.save(buildTestGraph(), dir)
            assertTrue(files.none { Files.exists(dir.resolve(it)) })
            assertTrue(GraphStore.verify(dir).isEmpty())
        }
    }

    @Test
    fun `incomplete or altered transposes are preserved byte for byte`() {
        for (sealed in listOf(false, true)) withGraph(sealed) { dir ->
            derive(dir)
            for (name in files) {
                val path = dir.resolve(name)
                val bytes = Files.readAllBytes(path)
                Files.move(path, dir.parent.resolve(name))
                refuse(dir)
                Files.write(path, ByteArray(bytes.size) { 42 })
                refuse(dir)
                Files.write(path, bytes.copyOf(bytes.size / 2))
                refuse(dir)
                Files.write(path, bytes + 0.toByte())
                refuse(dir)
                Files.write(path, bytes.copyOf().also { it[0] = (it[0].toInt() xor 1).toByte() })
                refuse(dir)
                Files.write(path, bytes)
            }
        }
    }
}
