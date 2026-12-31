package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import java.io.EOFException
import java.nio.ByteBuffer
import java.nio.file.Files
import java.security.MessageDigest
import java.util.HexFormat
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContains
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class GraphFieldsTest {
    private val root = Files.createTempDirectory("graph-fields")
    private val dir = root.resolve("graph")
    private val data = dir.resolve(GraphStore.NODE_DATA_FILE)
    private val seal = dir.resolve(GraphManifest.FILE_NAME)
    private val graph = DefaultGraph.Builder().apply {
        addNode(IntConstant(NodeId(0), 7))
        addNode(IntConstant(NodeId(2), 11))
        addEdge(DataFlowEdge(NodeId(0), NodeId(2), DataFlowKind.PARAMETER_PASS))
    }.build()
    private val node = GraphFieldKey(GraphFieldIds.NODE, GraphFieldIds.NODE_INT_CONSTANT, GraphFieldIds.FIRST_EXTENSION)
    private val index = GraphFieldKey(GraphFieldIds.INDEX, GraphFieldIds.INDEX_NODE, Int.MAX_VALUE)
    private val absent = GraphFieldKey(GraphFieldIds.METADATA, GraphFieldIds.METADATA_GRAPH, GraphFieldIds.FIRST_EXTENSION)
    private val scores = GraphField.sparse(node, mapOf(2L to -1, 0L to 0))
    private val bytes = byteArrayOf(0, 1, -1, 3)
    private val future = GraphField.bytes(index, 255, bytes)

    @AfterTest
    fun close() {
        root.toFile().deleteRecursively()
    }

    private fun save() = GraphStore.saveWithFields(graph, dir, listOf(future, scores))
    private fun manifest() = assertNotNull(GraphManifest.read(dir))
    private fun sha(bytes: ByteArray) = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes))

    @Test
    fun `empty field sets are byte identical to an unmarked save`() {
        GraphStore.save(graph, dir)
        val before = Files.readAllBytes(data)
        GraphStore.saveWithFields(graph, dir, emptyList())
        assertContentEquals(before, Files.readAllBytes(data))
        assertEquals("1", manifest().attributes[GraphManifest.STORAGE_FORMAT])
        assertNull(manifest().attributes[FIELD_DIRECTORY])
        val offsets = readMappedNodeIndex(dir).nodeOffsets
        assertEquals(8L, offsets.offset(0))
        assertEquals(-1L, offsets.offset(1))
        assertTrue(GraphStore.fieldKeys(graph).isEmpty())
        assertNull(GraphStore.field(GraphStore.load(dir), node))
    }

    @Test
    fun `every loader reuses verified sparse rows and retains unknown bytes across in-place saves`() {
        save()
        val original = manifest()
        assertEquals("3", original.attributes[GraphManifest.STORAGE_FORMAT])
        assertEquals(2, original.sections.getValue(GraphStore.NODE_DATA_FILE).version)
        assertEquals("required 1", original.attributes["section.graph.metadata"])
        assertEquals(sha(Files.readAllBytes(data)), ForwardProperties.read(dir, ForwardProperties.NODE_LAYOUT_KEY))
        assertFailsWith<IllegalArgumentException> { GraphStore.save(graph, dir) }
        for (mode in GraphStore.LoadMode.entries) {
            val loaded = GraphStore.load(dir, mode)
            try {
                assertEquals(listOf(node, index), GraphStore.fieldKeys(loaded).toList())
                val values = assertNotNull(GraphStore.field(loaded, node))
                assertSame(values, GraphStore.field(loaded, node))
                assertNull(GraphStore.field(loaded, absent))
                assertEquals(24L, values.size)
                assertEquals(0, values.value(0))
                assertEquals(-1, values.value(2))
                assertNull(values.value(1))
                assertNull(values.value(Long.MAX_VALUE))
                val raw = assertNotNull(GraphStore.field(loaded, index))
                assertEquals(255, raw.wire)
                assertFailsWith<IllegalArgumentException> { raw.value(0) }
                assertContentEquals(bytes, raw.openStream().use { it.readBytes() })
                GraphStore.save(loaded, dir)
                assertEquals(0, values.value(0))
            } finally {
                (loaded as? AutoCloseable)?.close()
            }
            assertEquals(original.attributes[FIELD_DIRECTORY], manifest().attributes[FIELD_DIRECTORY])
            assertTrue(GraphStore.verify(dir).isEmpty())
        }
    }

    @Test
    fun `field and file extension updates preserve each other but refuse stale sources`() {
        save()
        val old = GraphStore.load(dir)
        val extension = object : GraphExtension {
            override val id = "other"
            override val version = 1
            override fun openStream() = bytes.inputStream()
        }
        GraphStore.saveWithExtensions(old, dir, listOf(extension))
        assertFailsWith<GraphIntegrityException> { GraphStore.field(old, index) }
        assertFailsWith<GraphIntegrityException> { GraphStore.save(old, root.resolve("stale")) }
        val next = GraphStore.load(dir)
        GraphStore.saveWithFields(next, dir, listOf(GraphField.sparse(node, mapOf(2L to Int.MIN_VALUE))))
        assertContentEquals(bytes, assertNotNull(GraphManifest.readExtension(dir, "other")).openStream().use { it.readBytes() })
        GraphStore.updateExtensions(GraphStore.load(dir), emptyList(), setOf("other"))
        assertNull(GraphManifest.readExtension(dir, "other"))
        assertEquals("3", manifest().attributes[GraphManifest.STORAGE_FORMAT])
        val current = GraphStore.load(dir)
        assertEquals(Int.MIN_VALUE, assertNotNull(GraphStore.field(current, node)).value(2))
        assertContentEquals(bytes, assertNotNull(GraphStore.field(current, index)).openStream().use { it.readBytes() })
    }

    @Test
    fun `bad row references and encoding changes cannot replace a saved graph`() {
        save()
        val before = manifest().digest
        val loaded = GraphStore.load(dir)
        val wrongKind = GraphFieldKey(GraphFieldIds.NODE, GraphFieldIds.NODE_CALL_SITE, GraphFieldIds.NODE_CALL_SITE_COLUMN)
        assertFailsWith<IllegalArgumentException> { GraphField.bytes(wrongKind, GraphFieldIds.OPAQUE, bytes) }
        assertFailsWith<IllegalArgumentException> { GraphStore.saveWithFields(loaded, dir, listOf(future, future)) }
        assertFailsWith<IllegalArgumentException> { GraphStore.saveWithFields(loaded, dir, listOf(GraphField.bytes(index, 2, bytes))) }
        for ((kind, row) in listOf(node to 1L, node to Long.MAX_VALUE, wrongKind to 0L)) {
            assertFailsWith<GraphIntegrityException> {
                GraphStore.saveWithFields(loaded, dir, listOf(GraphField.sparse(kind, mapOf(row to 1))))
            }
            assertEquals(before, manifest().digest)
            assertTrue(GraphStore.verify(dir).isEmpty())
        }
    }

    @Test
    fun `caller bytes are snapshotted and reserved addresses or malformed sparse columns are refused`() {
        // A known kind can acquire a new optional encoding at a fresh address.
        val newKey = GraphFieldKey(GraphFieldIds.NODE, GraphFieldIds.NODE_CALL_SITE, Int.MAX_VALUE)
        val newColumn = GraphField.bytes(newKey, 99, bytes)
        assertEquals(99, newColumn.wire)
        assertContentEquals(bytes, newColumn.openStream().use { it.readBytes() })
        val original = bytes.copyOf()
        bytes.fill(42)
        assertContentEquals(original, future.openStream().use { it.readBytes() })
        assertFailsWith<IllegalArgumentException> { node.copy(family = 0) }
        assertFailsWith<IllegalArgumentException> { node.copy(kind = -1) }
        assertFailsWith<IllegalArgumentException> { node.copy(id = 65535) }
        assertFailsWith<IllegalArgumentException> { GraphField.bytes(node, 256, bytes) }
        assertFailsWith<GraphIntegrityException> { GraphField.sparse(node, mapOf(-1L to 1)) }
        assertFailsWith<GraphIntegrityException> { GraphField.bytes(node, 1, bytes) }
        assertFailsWith<GraphIntegrityException> { GraphField.bytes(node, 1, ByteArray(24)) }
    }

    @Test
    fun `the field capability requires a matching header section and directory seal`() {
        save()
        val original = manifest()
        val without = original.attributes - FIELD_DIRECTORY +
            mapOf("section.graph.nodedata" to "required 1", GraphManifest.STORAGE_FORMAT to "1")
        for (attributes in listOf(
            without,
            original.attributes + ("section.graph.nodedata" to "required 1"),
            original.attributes + (FIELD_DIRECTORY to "zzzz"),
            original.attributes + (FIELD_DIRECTORY to "0".repeat(64)),
            original.attributes + (GraphManifest.STORAGE_FORMAT to "1")
        )) {
            Files.writeString(seal, GraphManifest.render(attributes, original.entries))
            assertFailsWith<GraphIntegrityException> { GraphStore.load(dir) }
            assertTrue(GraphStore.verify(dir).isNotEmpty())
        }
        Files.delete(seal)
        assertFailsWith<GraphIntegrityException> { GraphStore.load(dir) }
        assertFailsWith<GraphIntegrityException> { GraphManifest.write(dir) }
        Files.writeString(seal, GraphManifest.render(original.attributes, original.entries))
        Files.write(data, Files.readAllBytes(data).apply { this[3] = 3 })
        assertFailsWith<GraphIntegrityException> { GraphStore.load(dir) }
    }

    @Test
    fun `same size corruption is checked on first access verification and preservation`() {
        save()
        val core = assertNotNull(manifest().fields).coreEnd.toInt()
        Files.write(data, Files.readAllBytes(data).apply { this[core + 8] = 1 })
        val loaded = GraphStore.load(dir)
        assertNotNull(GraphStore.field(loaded, index))
        assertFailsWith<GraphIntegrityException> { GraphStore.field(loaded, node) }
        assertContains(GraphStore.verify(dir).single(), "Field digest mismatch")
        val target = root.resolve("copy")
        assertFailsWith<GraphIntegrityException> { GraphStore.save(loaded, target) }
        assertFalse(Files.exists(target))
    }

    @Test
    fun `resealed but malformed directories and unsupported requirements fail before decoding`() {
        save()
        val original = manifest()
        val file = Files.readAllBytes(data)
        val footer = file.size - 24
        val first = footer - 128
        fun reject(change: ByteBuffer.() -> Unit) {
            val corrupt = file.copyOf()
            ByteBuffer.wrap(corrupt).change()
            Files.write(data, corrupt)
            val sealHash = sha(corrupt.copyOfRange(first, file.size))
            val attributes = original.attributes + (FIELD_DIRECTORY to sealHash)
            val entries = original.entries + (GraphStore.NODE_DATA_FILE to GraphManifest.describe(data))
            Files.writeString(seal, GraphManifest.render(attributes, entries))
            assertFailsWith<GraphIntegrityException> { GraphStore.load(dir) }
            assertTrue(GraphStore.verify(dir).isNotEmpty())
        }
        reject { putInt(footer, 0) }
        reject { putInt(footer + 4, 65536) }
        reject { putLong(footer + 8, 7) }
        reject { putLong(footer + 16, Long.MAX_VALUE) }
        reject { put(first, 0) }
        reject { put(first + 1, 0) }
        reject { put(first + 2, 1) }
        reject { put(first + 3, 1) }
        reject { putInt(first + 4, -1) }
        reject { putInt(first + 8, 65535) }
        reject { putInt(first + 12, 1) }
        reject { putLong(first + 16, 8L) }
        reject { putLong(first + 24, Long.MAX_VALUE) }
        reject { putLong(first + 64 + 24, 1L) }
        reject { file.copyInto(array(), first + 64, first, first + 12) }
        Files.write(data, file.copyOf(30))
        assertFailsWith<GraphIntegrityException> { GraphStore.load(dir) }
    }

    @Test
    fun `eager decoding and index rebuild never consume fields as records`() {
        save()
        val indexPath = dir.resolve(NODE_INDEX_FILE)
        val initial = Files.readAllBytes(indexPath)
        Files.delete(indexPath)
        GraphStore.ensureNodeIndex(dir)
        assertContentEquals(initial, Files.readAllBytes(indexPath))
        Files.write(data, Files.readAllBytes(data).apply { ByteBuffer.wrap(this).putInt(4, 3) })
        assertFailsWith<EOFException> { GraphStore.load(dir, GraphStore.LoadMode.EAGER) }
        Files.delete(indexPath)
        assertFailsWith<EOFException> { GraphStore.ensureNodeIndex(dir) }
        assertFalse(Files.exists(indexPath))
    }

    @Test
    fun `a same-size edit to another graph member cannot rebind fields on reseal or copy`() {
        save()
        val first = manifest()
        val original = GraphManifest.write(dir, first.attributes)
        val loaded = GraphStore.load(dir, GraphStore.LoadMode.EAGER)
        val strings = dir.resolve("graph.strings")
        val initial = Files.readAllBytes(strings)
        Files.write(strings, initial.copyOf().apply { this[lastIndex] = (last().toInt() xor 1).toByte() })
        assertContains(assertFailsWith<GraphIntegrityException> { GraphManifest.write(dir, original.attributes) }.message!!, "rebind")
        assertEquals(original.digest, manifest().digest)
        val copy = root.resolve("fresh")
        assertContains(assertFailsWith<GraphIntegrityException> { GraphStore.save(loaded, copy) }.message!!, "graph.strings")
        assertFalse(Files.exists(copy))
        Files.write(strings, initial)
        GraphStore.save(loaded, copy)
        assertTrue(GraphStore.verify(copy).isEmpty())
    }

    @Test
    fun `a partial last record cannot read the first bytes of a field even through a mapped buffer`() {
        save()
        val original = manifest()
        val content = Files.readAllBytes(data)
        val first = content.size - 24 - 128
        val core = assertNotNull(original.fields).coreEnd
        ByteBuffer.wrap(content).apply {
            putLong(content.size - 16, core - 1)
            putLong(first + 16, core - 1)
            putLong(first + 24, scores.size + 1)
        }
        Files.write(data, content)
        val hash = sha(content.copyOfRange(first, content.size))
        val attributes = original.attributes + (FIELD_DIRECTORY to hash)
        val entries = original.entries + (GraphStore.NODE_DATA_FILE to GraphManifest.describe(data))
        Files.writeString(seal, GraphManifest.render(attributes, entries))
        assertFailsWith<EOFException> { GraphStore.load(dir, GraphStore.LoadMode.EAGER) }
        val loaded = GraphStore.loadMapped(dir)
        try {
            assertFailsWith<EOFException> { loaded.node(NodeId(2)) }
        } finally {
            (loaded as AutoCloseable).close()
        }
    }

    @Test
    fun `an invalid node offset header cannot pass full verification`() {
        save()
        val offsets = dir.resolve(NODE_OFFSETS_FILE)
        val content = Files.readAllBytes(offsets)
        Files.write(offsets, content.copyOf().apply { ByteBuffer.wrap(this).putInt(4, -1) })
        assertContains(GraphStore.verify(dir).single(), "Invalid")
        assertTrue(assertFailsWith<GraphIntegrityException> { GraphStore.load(dir) }.cause is IllegalArgumentException)
        Files.write(offsets, content.copyOf().apply { ByteBuffer.wrap(this).putInt(4, 0) })
        assertContains(GraphStore.verify(dir).single(), "Bad offset count")
    }

    @Test
    fun `changing a mapped field during a save cannot silently reseal it`() {
        save()
        val loaded = GraphStore.load(dir)
        val position = assertNotNull(manifest().fields).coreEnd + scores.size
        val changes = Iterable {
            java.io.RandomAccessFile(data.toFile(), "rw").use {
                it.seek(position)
                it.writeByte(42)
            }
            emptyList<GraphField>().iterator()
        }
        val copy = root.resolve("copy")
        assertFailsWith<GraphIntegrityException> { GraphStore.saveWithFields(loaded, copy, changes) }
        assertFalse(Files.exists(copy))
    }

    @Test
    fun `mapped offsets cannot point inside a column`() {
        save()
        val core = assertNotNull(manifest().fields).coreEnd
        val offsets = dir.resolve(NODE_OFFSETS_FILE)
        Files.write(offsets, Files.readAllBytes(offsets).apply { ByteBuffer.wrap(this).putLong(8, core + 1) })
        assertContains(assertFailsWith<GraphIntegrityException> { GraphStore.loadMapped(dir) }.message.orEmpty(), "outside core")
        assertContains(GraphStore.verify(dir).single(), "outside core")
    }

    @Test
    fun `the last unreferenced slot is checked on initial load and repeated verification`() {
        save()
        val fields = assertNotNull(manifest().fields)
        val path = dir.resolve(NODE_OFFSETS_FILE)
        val initial = Files.readAllBytes(path)
        val count = 8193
        val expanded = initial.copyOf(8 + count * Long.SIZE_BYTES)
        ByteBuffer.wrap(expanded).putInt(4, count)
        Files.write(path, expanded)
        fields.checkOffsets()
        assertEquals(-1L, fields.nodeOffsets.offset(count - 1))
        for (bad in listOf(-1L, Long.MIN_VALUE, 1L, fields.coreEnd + 1)) {
            java.io.RandomAccessFile(path.toFile(), "rw").use {
                it.seek(expanded.size.toLong() - Long.SIZE_BYTES)
                it.writeLong(bad)
            }
            for (table in listOf(fields, assertNotNull(manifest().fields))) {
                val failure = assertFailsWith<GraphIntegrityException> { table.checkOffsets() }
                assertContains(failure.message.orEmpty(), "outside core for 8192")
            }
        }
    }

    private val edge = GraphFieldKey(GraphFieldIds.EDGE, GraphFieldIds.EDGE_DATA_FLOW, 65538)

    private fun largeColumn(): ByteArray {
        val payload = ByteBuffer.allocate(8193 * 12)
        repeat(8193) { id -> payload.putLong(id * 2L).putInt(-id) }
        return payload.array()
    }

    @Test
    fun `first sparse lookup checks all chunks before exposing any row or caching a handle`() {
        val payload = largeColumn()
        GraphStore.saveWithFields(graph, dir, listOf(GraphField.bytes(edge, 1, payload), future))
        val original = Files.readAllBytes(data)
        val start = assertNotNull(manifest().fields).coreEnd.toInt()
        val loaded = GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph
        try {
            val changed = original.copyOf()
            ByteBuffer.wrap(changed).putLong(start + 4096 * 12, 8190L)
            changed[start + payload.lastIndex] = 1
            java.io.RandomAccessFile(data.toFile(), "rw").use { it.write(changed) }
            val failure = assertFailsWith<GraphIntegrityException> { GraphStore.field(loaded, edge) }
            assertContains(failure.message.orEmpty(), "Field digest mismatch")
            java.io.RandomAccessFile(data.toFile(), "rw").use { it.write(original) }
            val handle = assertNotNull(GraphStore.field(loaded, edge))
            assertSame(handle, GraphStore.field(loaded, edge))
            assertEquals(0, handle.value(0))
            assertEquals(-4095, handle.value(8190))
            assertEquals(-4096, handle.value(8192))
            assertNull(handle.value(8193))
            assertEquals(-8192, handle.value(16384))
            assertNull(handle.value(16386))
            assertContentEquals(payload, handle.openStream().use { it.readBytes() })
            assertContentEquals(bytes, assertNotNull(GraphStore.field(loaded, index)).openStream().use { it.readBytes() })
        } finally {
            loaded.close()
        }
    }

    @Test
    fun `a matching digest never admits duplicate decreasing or negative keys across chunks`() {
        val payload = largeColumn()
        GraphStore.saveWithFields(graph, dir, listOf(GraphField.bytes(edge, 1, payload)))
        val file = Files.readAllBytes(data)
        val start = assertNotNull(manifest().fields).coreEnd.toInt()
        val entry = start + payload.size
        for (bad in listOf(8190L, 8189L, -1L)) {
            ByteBuffer.wrap(file).putLong(start + 4096 * 12, bad)
            val hash = MessageDigest.getInstance("SHA-256").digest(file.copyOfRange(start, entry))
            hash.copyInto(file, entry + 32)
            java.io.RandomAccessFile(data.toFile(), "rw").use { it.write(file) }
            val directory = GraphFieldDirectory.read(dir, sha(file.copyOfRange(entry, file.size)))
            directory.checkOffsets()
            val failure = assertFailsWith<GraphIntegrityException> { directory.read(edge) }
            assertContains(failure.message.orEmpty(), "Invalid or unsorted row $bad")
        }
    }

    @Test
    fun `large edge reads on an uninitialized directory still validate the node offsets`() {
        GraphStore.saveWithFields(graph, dir, listOf(GraphField.bytes(edge, 1, largeColumn())))
        val fields = assertNotNull(manifest().fields)
        val offsets = dir.resolve(NODE_OFFSETS_FILE)
        val original = Files.readAllBytes(offsets)
        Files.write(offsets, original.copyOf().apply { ByteBuffer.wrap(this).putLong(8, fields.coreEnd) })
        val failure = assertFailsWith<GraphIntegrityException> { fields.read(edge) }
        assertContains(failure.message.orEmpty(), "outside core")
        Files.write(offsets, original)
        assertEquals(-8192, fields.read(edge).value(16384))
    }

    @Test
    fun `streamed rows and the returned column share the checked open file`() {
        val payload = largeColumn()
        val prefix = byteArrayOf(4, 6, 8)
        val suffix = byteArrayOf(1, 2)
        val file = root.resolve("column")
        Files.write(file, prefix + payload + suffix)
        val digest = MessageDigest.getInstance("SHA-256").digest(payload)
        val entry = FieldEntry(edge, GraphFieldIds.SPARSE_I32, prefix.size.toLong(), payload.size.toLong(), digest)
        val handle = java.nio.channels.FileChannel.open(file).use { channel ->
            channel.position(1)
            Files.move(file, root.resolve("first"))
            Files.write(file, prefix + ByteArray(payload.size) + suffix)
            entry.readSparse(channel).also { assertEquals(1L, channel.position()) }
        }
        assertContentEquals(payload, handle.openStream().use { it.readBytes() })
        assertEquals(-8192, handle.value(16384L))
        java.nio.channels.FileChannel.open(file).use { channel ->
            val failure = assertFailsWith<GraphIntegrityException> { entry.readSparse(channel) }
            assertContains(failure.message.orEmpty(), "Field digest mismatch")
        }
        Files.write(file, prefix + payload.copyOf(payload.size - 1))
        java.nio.channels.FileChannel.open(file).use { channel ->
            val failure = assertFailsWith<GraphIntegrityException> { entry.readSparse(channel) }
            assertContains(failure.message.orEmpty(), "Truncated sparse field")
        }
    }

    private fun saveLargeNodes() {
        val count = 8193
        val source = DefaultGraph.Builder().apply {
            repeat(count) { addNode(IntConstant(NodeId(it * 2), it)) }
        }.build()
        GraphStore.saveWithFields(source, dir, listOf(GraphField.bytes(node, 1, largeColumn())))
    }

    @Test
    fun `large node lookup keeps checking the mapped generation after path replacement`() {
        saveLargeNodes()
        val fields = assertNotNull(manifest().fields)
        val core = fields.mappedCore
        val last = fields.nodeOffsets.offset(16384)
        assertEquals(16384, core.getInt(last.toInt()))
        val original = Files.move(data, root.resolve("original"))
        Files.copy(original, data)
        java.io.RandomAccessFile(original.toFile(), "rw").use {
            it.seek(last)
            it.writeInt(16383)
        }
        val failure = assertFailsWith<GraphIntegrityException> { fields.read(node) }
        assertContains(failure.message.orEmpty(), "Wrong or absent node 16384")
        assertEquals(-8192, assertNotNull(manifest().fields).read(node).value(16384))
    }

    @Test
    fun `large node lookup does not assume physical order follows the column`() {
        saveLargeNodes()
        val fields = assertNotNull(manifest().fields)
        val first = fields.nodeOffsets.offset(0)
        val last = fields.nodeOffsets.offset(16384)
        java.io.RandomAccessFile(data.toFile(), "rw").use {
            it.seek(first)
            it.writeInt(16384)
            it.seek(last)
            it.writeInt(0)
        }
        java.io.RandomAccessFile(dir.resolve(NODE_OFFSETS_FILE).toFile(), "rw").use {
            it.seek(8)
            it.writeLong(last + 1)
            it.seek(8L + 16384L * Long.SIZE_BYTES)
            it.writeLong(first + 1)
        }
        assertEquals(0, fields.mappedCore.getInt(last.toInt()))
        val column = fields.read(node)
        assertEquals(0, column.value(0))
        assertEquals(-8192, column.value(16384))
        java.io.RandomAccessFile(data.toFile(), "rw").use {
            it.seek(first)
            it.writeInt(16383)
        }
        val failure = assertFailsWith<GraphIntegrityException> { fields.read(node) }
        assertContains(failure.message.orEmpty(), "Wrong or absent node 16384")
    }

    @Test
    fun `large node field verifies the final physical id and type before the first point`() {
        saveLargeNodes()
        val fields = assertNotNull(manifest().fields)
        val last = fields.nodeOffsets.offset(16384)
        val loaded = GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph
        try {
            java.io.RandomAccessFile(data.toFile(), "rw").use { file ->
                file.seek(last)
                val id = file.readInt()
                val tag = file.readByte().toInt()
                assertEquals(16384, id)
                assertEquals(node.kind, tag)
                file.seek(last)
                file.writeInt(id - 1)
                // A bad column checksum still takes precedence over the invalid physical key.
                val finalByte = fields.coreEnd + largeColumn().size - 1
                file.seek(finalByte)
                val value = file.readUnsignedByte()
                file.seek(finalByte)
                file.writeByte(value xor 1)
                val invalidDigest = assertFailsWith<GraphIntegrityException> { GraphStore.field(loaded, node) }
                assertContains(invalidDigest.message.orEmpty(), "Field digest mismatch")
                file.seek(finalByte)
                file.writeByte(value)
                val invalidId = assertFailsWith<GraphIntegrityException> { GraphStore.field(loaded, node) }
                assertContains(invalidId.message.orEmpty(), "Wrong or absent node 16384")
                file.seek(last)
                file.writeInt(id)
                file.writeByte(tag + 1)
                val invalidTag = assertFailsWith<GraphIntegrityException> { GraphStore.field(loaded, node) }
                assertContains(invalidTag.message.orEmpty(), "Wrong or absent node 16384")
                file.seek(last + Int.SIZE_BYTES)
                file.writeByte(tag)
            }
            val column = assertNotNull(GraphStore.field(loaded, node))
            assertEquals(0, column.value(0))
            assertEquals(-4096, column.value(8192))
            assertEquals(-8192, column.value(16384))
            assertNull(column.value(16383))
        } finally {
            loaded.close()
        }
    }
}
