package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.DefaultGraph
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertTrue
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class RecordedResourcePreservationTest {
    @get:Rule val temporary = TemporaryFolder()

    private fun file(dir: Path) = dir.graphFile("graph.resources")

    private fun encoded(vararg entries: Triple<String, String, ByteArray>): ByteArray = ByteArrayOutputStream().also { buffer ->
        DataOutputStream(buffer).use { out ->
            out.writeInt(0x47525201)
            out.writeInt(entries.size)
            for ((path, source, content) in entries) {
                for (field in listOf(path.toByteArray(), source.toByteArray(), content)) {
                    out.writeInt(field.size)
                    out.write(field)
                }
            }
        }
    }.toByteArray()

    @Test
    fun resavesPreserveEveryOccurrenceFromTheRetainedGeneration() {
        val original = encoded(
            Triple("model.bin", "lib-à", byteArrayOf(0, -1, 4)),
            Triple("same.txt", "first", byteArrayOf(1)),
            Triple("same.txt", "second", byteArrayOf(2))
        )
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val source = temporary.newFolder(mode.name).toPath()
            val empty = DefaultGraph.Builder().build()
            GraphStore.save(empty, source)
            Files.write(file(source), original)
            // Seal the assembled valid resource inventory before taking a reader snapshot.
            GraphManifest.write(source.graphFiles())
            GraphStore.openDataset(source, mode).use { snapshot ->
                // The legacy query projection resolves by path; raw persistence retains both occurrences.
                assertEquals("second", snapshot.graph.resources.list("same.txt").single().source)
                GraphStore.save(snapshot.graph, source)
                assertContentEquals(original, Files.readAllBytes(file(source)))
                GraphStore.save(empty, source)
                val copy = source.resolveSibling("copy-$mode")
                GraphStore.save(snapshot.graph, copy)
                assertContentEquals(original, Files.readAllBytes(file(copy)))
                assertContentEquals(encoded(), Files.readAllBytes(file(source)))
            }
        }
    }

    @Test
    fun aReleasedGenerationCannotBeResavedAsMissingResources() {
        val source = temporary.newFolder("released").toPath()
        val destination = source.resolveSibling("copy")
        GraphStore.save(DefaultGraph.Builder().build(), source)
        val snapshot = GraphStore.openDataset(source, GraphStore.LoadMode.EAGER)
        snapshot.close()
        assertFails { GraphStore.save(snapshot.graph, destination) }
        assertTrue(Files.notExists(destination))
    }

    @Test
    fun malformedRetainedResourcesDoNotPublishOrReplace() {
        val source = temporary.newFolder("source").toPath()
        val destination = temporary.root.toPath().resolve("copy")
        GraphStore.save(DefaultGraph.Builder().build(), source)
        val valid = encoded(Triple("x", "", byteArrayOf(1)))
        GraphStore.openDataset(source, GraphStore.LoadMode.MAPPED).use { snapshot ->
            for (bad in listOf(
                valid.copyOf(valid.size - 1), valid + 0,
                valid.clone().apply { this[12] = -1 },
                valid.clone().apply { this[4] = -1 },
                valid.clone().apply { this[8] = -1 }
            )) {
                Files.write(file(source), bad)
                assertFails { GraphStore.save(snapshot.graph, destination) }
                assertTrue(Files.notExists(destination))
                assertFails { GraphStore.save(snapshot.graph, source) }
                assertContentEquals(bad, Files.readAllBytes(file(source)))
            }
        }
    }
}
