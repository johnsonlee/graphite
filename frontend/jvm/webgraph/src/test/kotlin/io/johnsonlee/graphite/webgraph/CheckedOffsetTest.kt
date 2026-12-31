package io.johnsonlee.graphite.webgraph

import java.io.DataOutputStream
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class CheckedOffsetTest {
    @get:Rule val folder = TemporaryFolder()

    private fun write(path: Path, shift: Long) {
        DataOutputStream(Files.newOutputStream(path).buffered()).use { out ->
            NodeSerializer.writeHeader(out, NodeSerializer.MAGIC_NODEOFFSETS)
            out.writeInt(8193)
            repeat(8193) { out.writeLong(if (it == 0) 0L else shift + it + 1) }
        }
    }

    @Test
    fun `replacement during the scan cannot redirect the tail or the retained mapping`() {
        val path = folder.newFile().toPath()
        write(path, 8)
        var seen = 0
        val offsets = MappedNodeOffsetIndex.loadChecked(path) { id, offset ->
            assertEquals(seen++, id)
            assertEquals(if (id == 0) -1L else id + 8L, offset)
            if (id == 1) {
                Files.move(path, path.resolveSibling("original"))
                write(path, 16)
            }
        }
        assertEquals(8193, seen)
        assertEquals(-1L, offsets.offset(0))
        assertEquals(9L, offsets.offset(1))
        assertEquals(8200L, offsets.offset(8192))
        assertEquals(8208L, MappedNodeOffsetIndex.load(path).offset(8192))
    }

    @Test
    fun `a partial final record or changed file size cannot publish a mapping`() {
        for ((at, delta) in listOf(0 to -1, 8192 to -1, 8192 to 1)) {
            val path = folder.newFile().toPath()
            write(path, 8)
            assertFailsWith<GraphIntegrityException> {
                MappedNodeOffsetIndex.loadChecked(path) { id, _ ->
                    if (id == at) RandomAccessFile(path.toFile(), "rw").use { it.setLength(it.length() + delta) }
                }
            }
        }
    }

    @Test
    fun `nested and concurrent scans cannot overwrite unread offsets`() {
        val outer = folder.newFile().toPath()
        val inner = folder.newFile().toPath()
        write(outer, 8)
        write(inner, 16)
        fun scanInner(): Long = MappedNodeOffsetIndex.loadChecked(inner) { id, offset ->
            assertEquals(if (id == 0) -1L else id + 16L, offset)
        }.offset(8192)

        val offsets = MappedNodeOffsetIndex.loadChecked(outer) { id, offset ->
            if (id == 1) assertEquals(8208L, scanInner())
            if (id == 2) {
                val task = FutureTask { scanInner() }
                Thread(task).start()
                assertEquals(8208L, task.get(10, TimeUnit.SECONDS))
            }
            assertEquals(if (id == 0) -1L else id + 8L, offset)
        }
        assertEquals(8200L, offsets.offset(8192))
    }

    @Test
    fun `aborted scan leaves the next validation at the first row`() {
        val path = folder.newFile().toPath()
        write(path, 8)
        assertFailsWith<GraphIntegrityException> {
            MappedNodeOffsetIndex.loadChecked(path) { id, _ ->
                if (id == 4095) throw GraphIntegrityException("invalid offset")
            }
        }
        var seen = 0
        MappedNodeOffsetIndex.loadChecked(path) { id, offset ->
            assertEquals(seen++, id)
            assertEquals(if (id == 0) -1L else id + 8L, offset)
        }
        assertEquals(8193, seen)
    }
}
