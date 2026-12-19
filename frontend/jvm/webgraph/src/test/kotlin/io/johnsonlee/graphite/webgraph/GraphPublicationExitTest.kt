package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class GraphPublicationExitTest {
    @Test
    fun `a new file in the displaced generation prevents cleanup after exchange`() {
        val root = Files.createTempDirectory("graph-exchange-displaced")
        try {
            val target = root.resolve("published")
            val stage = root.resolve("stage")
            save(target, 11)
            save(stage, 42)
            val previous = GraphDirectoryContents.inspect(target)
            val oldSeal = Files.readString(target.resolve(GraphManifest.FILE_NAME))
            val newSeal = Files.readString(stage.resolve(GraphManifest.FILE_NAME))
            GraphDirectoryPublication.swap(stage, target)
            val sentinel = Files.writeString(stage.resolve("notes.txt"), "private")
            assertFailsWith<IllegalArgumentException> { previous.removeFrom(stage) }
            assertEquals("private", Files.readString(sentinel))
            assertGeneration(stage, 11, oldSeal)
            assertGeneration(target, 42, newSeal)
        } finally {
            Files.walk(root).use { paths -> paths.sorted(Comparator.reverseOrder()).forEach(Files::delete) }
        }
    }

    @Test
    fun `a reader sees a complete generation before and after abrupt writer exit`() {
        for (after in listOf(false, true)) {
            val root = Files.createTempDirectory("graph-publication-exit")
            try {
                val target = root.resolve("published-한글")
                val staged = root.resolve("staged")
                save(target, 11)
                save(staged, 42)
                val expected = if (after) 42 else 11
                val seal = Files.readString((if (after) staged else target).resolve("graph.manifest"))
                checkWriterExit(root, after) { assertGeneration(target, expected, seal) }
            } finally {
                root.toFile().deleteRecursively()
            }
        }
    }

    private fun checkWriterExit(root: Path, after: Boolean, read: () -> Unit) {
        val writer = ProcessBuilder(
            Path.of(System.getProperty("java.home"), "bin", "java").toString(), "-Xmx256m", "-Djna.encoding=US-ASCII",
            "-cp", System.getProperty("java.class.path"), Writer::class.java.name, root.toString(), after.toString()
        ).redirectError(ProcessBuilder.Redirect.INHERIT).start()
        try {
            val signal = java.util.concurrent.CompletableFuture.supplyAsync { writer.inputStream.bufferedReader().readLine() }
            assertEquals("paused", signal.get(30, TimeUnit.SECONDS))
            read()
            writer.outputStream.close()
            assertTrue(writer.waitFor(30, TimeUnit.SECONDS))
            assertEquals(23, writer.exitValue())
            read()
        } finally {
            writer.outputStream.close()
            if (!writer.waitFor(30, TimeUnit.SECONDS)) writer.destroyForcibly()
        }
    }

    @Test
    fun `platform bindings request exchange and fail closed when unavailable`() {
        val old = Path.of("old").toAbsolutePath()
        val stage = Path.of("stage").toAbsolutePath()
        DirectoryExchange.exchange(old, stage, Platform.MAC) { name, args ->
            assertEquals("renamex_np", name)
            assertEquals(listOf(old.toString(), stage.toString(), 2), args.toList())
            0
        }
        DirectoryExchange.exchange(old, stage, Platform.LINUX) { name, args ->
            assertEquals("renameat2", name)
            assertEquals(listOf(-100, old.toString(), -100, stage.toString(), 2), args.toList())
            0
        }
        assertFailsWith<IOException> {
            DirectoryExchange.exchange(old, stage, Platform.WINDOWS) { _, _ -> error("no exchange available") }
        }
        val missing = assertFailsWith<IOException> {
            DirectoryExchange.exchange(old, stage, Platform.LINUX) { _, _ -> throw UnsatisfiedLinkError("missing renameat2") }
        }
        assertTrue(missing.cause is UnsatisfiedLinkError)
    }

    @Test
    fun `archive paths cannot name unrelated native directories`() {
        val root = Files.createTempDirectory("graph-exchange-archive")
        try {
            java.nio.file.FileSystems.newFileSystem(root.resolve("fixture.zip"), mapOf("create" to "true")).use { zip ->
                assertFailsWith<IllegalArgumentException> {
                    DirectoryExchange.exchange(zip.getPath("/published"), zip.getPath("/staged"), Platform.MAC) { _, _ ->
                        error("archive paths must never reach the operating system")
                    }
                }
            }
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun `a late output or changed generation is never exchanged or recursively cleared`() {
        val root = Files.createTempDirectory("graph-exchange-change")
        try {
            val target = root.resolve("output")
            val outside = Files.createDirectory(root.resolve("outside"))
            val sentinel = Files.writeString(outside.resolve("notes.txt"), "private")
            val link = target.resolve("graph.backup")
            assertFailsWith<IllegalArgumentException> {
                GraphDirectoryPublication.publish(target) { Files.createDirectory(target) }
            }
            assertTrue(Files.isDirectory(target))
            save(target, 11)
            val seal = Files.readString(target.resolve("graph.manifest"))
            assertFailsWith<IllegalArgumentException> {
                GraphDirectoryPublication.publish(target) { Files.createSymbolicLink(link, outside) }
            }
            assertEquals(outside, Files.readSymbolicLink(link))
            Files.delete(link)
            assertEquals("private", Files.readString(sentinel))
            assertGeneration(target, 11, seal)
            assertFailsWith<IOException> {
                GraphDirectoryPublication.publish(target) { stage ->
                    Files.createSymbolicLink(stage.resolve("child"), outside)
                    throw IOException("failed while writing")
                }
            }
            assertEquals("private", Files.readString(sentinel))
            assertGeneration(target, 11, seal)
        } finally {
            Files.walk(root).use { paths -> paths.sorted(Comparator.reverseOrder()).forEach(Files::delete) }
        }
    }

    @Test
    fun `unpacked metadata moves with the displaced graph`() {
        val root = Files.createTempDirectory("graph-exchange-meta")
        try {
            val target = root.resolve("output")
            save(target, 11)
            val meta = Files.createDirectory(target.resolve("META-INF"))
            val manifest = target.resolve(GraphManifest.FILE_NAME)
            val container = Files.copy(manifest, meta.resolve("graphite.manifest"))
            assertFailsWith<IllegalArgumentException> { save(target, 42) }
            assertEquals(Files.readString(manifest), Files.readString(container))
            assertEquals(IntConstant(NodeId(1), 11), GraphStore.load(target).node(NodeId(1)))
            val lines = Files.readAllLines(manifest).filterNot { it.startsWith("@") }
            val entry = GraphManifest.describe(manifest)
            Files.write(container, lines + "${entry.sha256}  ${entry.size}  ${GraphManifest.FILE_NAME}")
            save(target, 42)
            assertTrue(Files.notExists(meta))
            assertEquals(IntConstant(NodeId(1), 42), GraphStore.load(target).node(NodeId(1)))
            assertEquals(listOf(target), Files.list(root).use { it.toList() })
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private fun save(path: Path, value: Int) {
        val builder = DefaultGraph.Builder()
        builder.addNode(IntConstant(NodeId(1), value))
        GraphStore.save(builder.build(), path)
    }

    private fun assertGeneration(target: Path, value: Int, seal: String) {
        assertTrue(Files.isDirectory(target), "the published path disappeared")
        assertEquals(seal, Files.readString(target.resolve("graph.manifest")))
        assertEquals(emptyList(), GraphStore.verify(target))
        assertEquals(IntConstant(NodeId(1), value), GraphStore.load(target).node(NodeId(1)))
    }

    object Writer {
        @JvmStatic
        fun main(args: Array<String>) {
            val root = Path.of(args[0])
            GraphDirectoryPublication.swap(root.resolve("staged"), root.resolve("published-한글")) { from, to ->
                if (args[1].toBoolean()) DirectoryExchange.exchange(from, to)
                println("paused")
                System.`in`.read()
                Runtime.getRuntime().halt(23)
            }
        }
    }
}
