package io.johnsonlee.graphite.webgraph

import java.io.DataOutputStream
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.Path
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
}
