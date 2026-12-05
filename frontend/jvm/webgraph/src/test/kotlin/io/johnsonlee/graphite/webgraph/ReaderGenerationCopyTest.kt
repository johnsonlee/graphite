package io.johnsonlee.graphite.webgraph

import com.google.common.jimfs.Configuration
import com.google.common.jimfs.Jimfs
import io.johnsonlee.graphite.graph.DefaultGraph
import java.io.IOException
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertTrue

class ReaderGenerationCopyTest {
    private fun withArchive(block: (Path, Path) -> Unit) {
        val directory = Files.createTempDirectory("reader-copy-provider")
        try {
            FileSystems.newFileSystem(directory.resolve("source.zip"), mapOf("create" to "true")).use { archive ->
                block(directory, Files.createDirectory(archive.getPath("/source")))
            }
        } finally {
            deleteFactDirectory(directory)
        }
    }

    @Test
    fun copyingRejectsASourceNameThatEscapesOnTheDestinationProvider() {
        Jimfs.newFileSystem(Configuration.unix()).use { unix ->
            Jimfs.newFileSystem(Configuration.windows()).use { windows ->
                val source = Files.createDirectory(unix.getPath("/source"))
                val name = "..\\outside"
                val payload = byteArrayOf(7, -1)
                val entry = Files.write(source.resolve(name), payload)
                val target = Files.createDirectory(windows.getPath("C:\\stage"))
                val outside = Files.writeString(target.resolveSibling("outside"), "keep")
                val failure = assertFailsWith<IllegalArgumentException> { copyGraphEntries(source, target) }
                assertEquals("Graph entry name cannot be represented on the lease filesystem: $name", failure.message)
                assertEquals("keep", Files.readString(outside))
                assertContentEquals(payload, Files.readAllBytes(entry))
                assertTrue(Files.list(target).use { it.findAny().isEmpty })
            }
        }
    }

    @Test
    fun copiedQueryViewRetainsIndependentBytesUntilSnapshotClose() = withArchive { _, source ->
        val original = byteArrayOf(0, 1, -1)
        val name = "graph.nodedata"
        val entry = Files.write(source.resolve(name), original)
        val temp = Files.createDirectory(source.resolveSibling("leases"))
        val retained = ReaderGeneration.captureAt(source, null, temp, temp)
        val graph = GraphFactSnapshots.loadCaptured(source, null, retained) { view ->
            assertContentEquals(original, Files.readAllBytes(view.resolve(name)))
            DefaultGraph.Builder().build()
        }
        GraphDatasetSnapshot(graph, null).use {
            assertTrue(retained.copied)
            val copy = retained.generation.resolve(name)
            Files.write(entry, byteArrayOf(2))
            assertContentEquals(original, Files.readAllBytes(copy))
            Files.write(copy, byteArrayOf(3))
            assertContentEquals(original, Files.readAllBytes(retained.view.resolve(name)))
        }
        assertTrue(Files.notExists(retained.root))
        assertContentEquals(byteArrayOf(2), Files.readAllBytes(entry))
    }

    @Test
    fun failedProviderCopyRetainsBothCausesAndLeavesSourceIntact() = withArchive { directory, source ->
        val name = "entrée"
        val payload = byteArrayOf(0, -1)
        val entry = Files.write(source.resolve(name), payload)
        val links = Files.createDirectory(source.resolveSibling("links"))
        val options = mapOf("create" to "true", "encoding" to "US-ASCII")
        FileSystems.newFileSystem(directory.resolve("leases.zip"), options).use { target ->
            val temp = Files.createDirectory(target.getPath("/leases"))
            val encoding = assertFailsWith<IllegalArgumentException> { target.getPath(name) }
            val failure = assertFailsWith<IllegalArgumentException> { ReaderGeneration.captureAt(source, null, temp, links) }
            assertEquals(encoding::class, failure::class)
            assertEquals(encoding.message, failure.message)
            val link = assertIs<IOException>(failure.suppressed.single())
            assertIs<UnsupportedOperationException>(link.cause)
            assertTrue(Files.list(temp).use { it.findAny().isEmpty })
        }
        assertTrue(Files.list(links).use { it.findAny().isEmpty })
        assertEquals(listOf(name), Files.list(source).use { it.map { path -> path.fileName.toString() }.toList() })
        assertContentEquals(payload, Files.readAllBytes(entry))
    }
}
