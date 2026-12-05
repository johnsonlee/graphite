package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.GraphIntegrityException
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class MappedStringDecodeTest {
    @Test
    fun `mapped dictionary reads preserve IDs across slot collisions and graph boundaries`() {
        val root = Files.createTempDirectory("mapped-string-decode")
        try {
            val entries = List(513) { "entry-" + it.toString().padStart(3, '0') }.toMutableList()
            entries[256] += "Ω".repeat(200)
            val first = Files.createDirectory(root.resolve("first"))
            val second = Files.createDirectory(root.resolve("second"))
            StringTable.build(entries, first)
            StringTable.build(entries.map { "other-$it" }, second)
            val a = StringTable.loadMapped(first, verifySerializedDigest = false)
            val b = StringTable.loadMapped(second, verifySerializedDigest = false)
            for (index in listOf(0, 512, 256, 512, 0, 256)) {
                assertEquals(entries[index], a.get(index))
                assertEquals("other-" + entries[index], b.get(index))
            }
            assertFailsWith<GraphIntegrityException> { a.get(-1) }
            assertFailsWith<GraphIntegrityException> { a.get(entries.size) }
        } finally {
            root.toFile().deleteRecursively()
        }
    }
}
