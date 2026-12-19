package io.johnsonlee.graphite.webgraph

import java.io.IOException
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class GraphSaveProtectionTest : GraphStoreTestFixture() {
    private fun fixture(block: (Path) -> Unit) {
        val root = Files.createTempDirectory("graphite-replacement-probe-")
        try {
            val dir = root.resolve("current")
            GraphStore.save(buildTestGraph(), dir)
            block(dir)
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun `ordinary parent traversal still saves to the requested graph`() = fixture { dir ->
        val local = Files.createDirectory(dir.parent.resolve("ordinary"))
        val valid = local.resolve(".").resolve("..").resolve(dir.fileName)
        val before = Files.readAllBytes(dir.resolve(GraphManifest.FILE_NAME))
        GraphStore.save(buildTestGraph(), valid)
        assertTrue(GraphStore.verify(dir).isEmpty())
        assertTrue(!Files.readAllBytes(dir.resolve(GraphManifest.FILE_NAME)).contentEquals(before))
    }

    @Test
    fun `successful writing cannot publish a substituted directory`() = fixture { dir ->
        val seal = Files.readAllBytes(dir.resolve(GraphManifest.FILE_NAME))
        lateinit var file: Path
        assertFailsWith<IllegalArgumentException> {
            GraphDirectoryPublication.publish(dir) { stage ->
                Files.move(stage, dir.parent.resolve("original"))
                Files.createDirectory(stage)
                file = Files.writeString(stage.resolve("notes.txt"), "preserve")
            }
        }
        assertEquals("preserve", Files.readString(file))
        assertTrue(seal.contentEquals(Files.readAllBytes(dir.resolve(GraphManifest.FILE_NAME))))
    }

    private fun assertProtected(dir: Path, file: Path, bytes: ByteArray) {
        Files.write(file, bytes)
        val outcome = runCatching { GraphStore.save(buildTestGraph(), dir) }
        val kept = Files.isRegularFile(file) && Files.readAllBytes(file).contentEquals(bytes)
        assertTrue(kept && outcome.isFailure, "${file.fileName} preserved=$kept, save=$outcome")
    }

    @Test
    fun `derived index integrity requires both exact length and checksum`() = fixture { dir ->
        val indexed = dir.parent.resolve("indexed")
        GraphStore.save(buildTestGraph(), indexed, prepareCallSiteStringIndex = true)
        Files.delete(indexed.resolve(GraphManifest.FILE_NAME))
        val file = indexed.resolve(GraphStore.CALL_SITE_STRING_INDEX_FILE)
        val original = Files.readAllBytes(file)
        assertProtected(indexed, file, original.copyOf(original.size - 1))
        assertProtected(indexed, file, original.copyOf().also { it[it.lastIndex] = (it.last().toInt() xor 1).toByte() })
        Files.write(file, original)
        GraphStore.save(buildTestGraph(), indexed)
        assertTrue(GraphStore.verify(indexed).isEmpty())
    }

    @Test
    fun `the seal rejects same size private labels`() = fixture { dir ->
        val file = dir.resolve("graph.labels")
        val size = Files.size(file).toInt()
        require(size > 0)
        assertProtected(dir, file, ByteArray(size) { 42 })
    }

    @Test
    fun `legacy ownership requires forward properties without a prefix`() = fixture { dir ->
        Files.delete(dir.resolve(GraphManifest.FILE_NAME))
        Files.deleteIfExists(dir.resolve(LABEL_PREFIX_FILE))
        assertProtected(dir, dir.resolve("forward.properties"), "personal records".toByteArray())
    }

    @Test
    fun `index header alone cannot authorize replacement`() = fixture { dir ->
        val file = dir.resolve(GraphStore.CALL_SITE_STRING_INDEX_FILE)
        val data = ByteBuffer.allocate(CALL_SITE_STRING_INDEX_HEADER_BYTES + 1)
        data.putInt(CALL_SITE_STRING_INDEX_MAGIC).putInt(CALL_SITE_STRING_INDEX_VERSION)
        data.put("personal records".toByteArray())
        assertProtected(dir, file, data.array())
    }

    @Test
    fun `a symbolic parent followed by traversal cannot redirect a save`() = fixture { dir ->
        val other = Files.createDirectory(dir.parent.resolve("other"))
        val child = Files.createDirectory(other.resolve("sub"))
        val link = Files.createSymbolicLink(dir.parent.resolve("link"), child)
        val intended = link.resolve("..").resolve(dir.fileName)
        val before = Files.readAllBytes(dir.resolve(GraphManifest.FILE_NAME))
        val outcome = runCatching { GraphStore.save(buildTestGraph(), intended) }
        val preserved = Files.readAllBytes(dir.resolve(GraphManifest.FILE_NAME)).contentEquals(before)
        assertTrue(preserved && (outcome.isFailure || Files.exists(other.resolve(dir.fileName))),
            "unrelated graph unchanged=$preserved, target exists=${Files.exists(other.resolve(dir.fileName))}, save=$outcome")
    }

    @Test
    fun `failed writing cannot clean up a substituted directory`() = fixture { dir ->
        lateinit var file: Path
        val outcome = runCatching {
            GraphDirectoryPublication.publish(dir) { stage ->
                Files.move(stage, dir.parent.resolve("original"))
                Files.createDirectory(stage)
                file = Files.writeString(stage.resolve("notes.txt"), "preserve")
                throw IOException("write failed")
            }
        }
        assertTrue(outcome.exceptionOrNull() is IOException && Files.isRegularFile(file) && Files.readString(file) == "preserve",
            "notes.txt preserved=${Files.isRegularFile(file)}, save=$outcome")
    }
}
