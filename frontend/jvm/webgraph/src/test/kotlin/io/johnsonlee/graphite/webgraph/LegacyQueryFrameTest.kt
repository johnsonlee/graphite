package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.fastutil.io.FastBufferedInputStream

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.LegacyValueTags
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.PersistedNodeIntegrity
import io.johnsonlee.graphite.graph.UnsupportedGraphEncodingException
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull

class LegacyQueryFrameTest {
    @Test
    fun `rewind after a skip crossing a buffer boundary reads the original bytes`() {
        val boundary = FastBufferedInputStream.DEFAULT_BUFFER_SIZE
        val bytes = ByteArray(2 * boundary) { (it % 251).toByte() }
        val path = Files.createTempFile("legacy-node-reader", ".bin")
        try {
            Files.write(path, bytes)
            LegacyNodeFile(path).use { reader ->
                assertEquals(0, reader.readUnsignedByte())
                reader.seek(boundary - 2L)
                assertEquals(4, reader.skipBytes(4))
                reader.seek(boundary - 1L)
                assertEquals((boundary - 1) % 251, reader.readUnsignedByte())
                reader.seek(bytes.size - 3L)
                assertEquals(3, reader.skipBytes(4))
                assertEquals(0, reader.skipBytes(1))
            }
        } finally {
            Files.deleteIfExists(path)
        }
    }

    @Test
    fun `eager loading materializes long constants across buffered validation boundaries`() {
        val dir = Files.createTempDirectory("legacy-eager-buffer-boundary")
        try {
            val builder = DefaultGraph.Builder()
            val values = List(640) { LongConstant(NodeId(it), Long.MIN_VALUE + it * 71L) }
            values.forEach { builder.addNode(it) }
            GraphStore.save(builder.build(), dir)
            val graph = GraphStore.load(dir, GraphStore.LoadMode.EAGER)
            (graph as AutoCloseable).use {
                values.forEach { node -> assertEquals(node, graph.node(node.id)) }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `Kotlin range and repeat counts preserve empty encodings while a list size must be nonnegative`() {
        frame(LegacyNodeTags.TAG_CALL_SITE_NODE) {
            repeat(2) { writeInt(0); writeInt(0); writeInt(-3); writeInt(0) }
            writeInt(-1)
            writeInt(-1)
            writeInt(-4)
        }
        frame(LegacyNodeTags.TAG_ENUM_CONSTANT) { writeInt(0); writeInt(0); writeInt(-3) }
        frame(LegacyNodeTags.TAG_ANNOTATION_NODE) { repeat(3) { writeInt(0) }; writeInt(-7) }
        assertFailsWith<GraphIntegrityException> {
            enumValue { writeByte(LegacyValueTags.VAL_LIST); writeInt(-1) }
        }
        assertFailsWith<GraphIntegrityException> {
            enumValue { writeByte(LegacyValueTags.VAL_LIST); writeInt(Int.MAX_VALUE) }
        }
        enumValue { writeByte(255); writeInt(0) }
        assertFailsWith<GraphIntegrityException> { enumValue { writeByte(255); writeInt(1) } }
        assertFailsWith<UnsupportedGraphEncodingException> { frame(127) {} }
        assertFailsWith<UnsupportedGraphEncodingException> {
            enumValue(version = 1) { writeByte(LegacyValueTags.VAL_LIST); writeInt(0) }
        }
    }

    @Test
    fun `selected frames stop at next physical start even when a later record could supply the requested bytes`() = saved { dir ->
        changeCall(dir, 45, 1)
        val graph = GraphStore.load(dir, GraphStore.LoadMode.MAPPED) as MappedWebGraphBackedGraph
        graph.use {
            assertNull(graph.node(NodeId(2)))
            assertEquals(IntConstant(NodeId(9), 42), graph.node(NodeId(9)))
            val reader: PersistedNodeIntegrity = graph
            reader.validateNodeRecords(setOf(IntConstant::class.java)) {}
            assertFailsWith<GraphIntegrityException> { graph.node(NodeId(3)) }
            assertFailsWith<GraphIntegrityException> { reader.validateNodeRecords(setOf(CallSiteNode::class.java)) {} }
        }
        assertFailsWith<GraphIntegrityException> { GraphStore.load(dir, GraphStore.LoadMode.EAGER) }
        Files.delete(dir.graphFile(NODE_INDEX_FILE))
        assertFailsWith<GraphIntegrityException> { ensureGraphNodeIndex(dir.graphFiles()) }
        assertFalse(Files.exists(dir.graphFile(NODE_INDEX_FILE)))
    }

    @Test
    fun `checked access distinguishes aliases holes and embedded dangling or malformed references`() = saved { dir ->
        val offsets = dir.graphFile(NODE_OFFSETS_FILE)
        RandomAccessFile(offsets.toFile(), "rw").use { file ->
            file.seek(NODE_OFFSET_DATA_START + 3L * Long.SIZE_BYTES)
            val original = file.readLong()
            file.seek(NODE_OFFSET_DATA_START + 2L * Long.SIZE_BYTES)
            file.writeLong(original)
        }
        (GraphStore.load(dir, GraphStore.LoadMode.MAPPED) as MappedWebGraphBackedGraph).use {
            val aliased = assertNotNull(it.endpoint(NodeId(2)) {})
            val materialized = assertNotNull(it.checkedNode(NodeId(2)) {})
            assertEquals(NodeId(3), aliased.id)
            aliased.checkFrame()
            assertEquals(materialized, aliased.read())
            assertEquals(materialized.toString(), aliased.toString())
            assertNull(it.node(NodeId(1)))
        }
        changeCall(dir, 41, 3)
        (GraphStore.load(dir, GraphStore.LoadMode.MAPPED) as MappedWebGraphBackedGraph).use {
            assertNotNull(it.node(NodeId(3)), "a self reference terminates after checking the target frame")
        }
        changeCall(dir, 41, 8)
        assertFailsWith<GraphIntegrityException> { GraphStore.load(dir, GraphStore.LoadMode.EAGER) }
        changeCall(dir, 41, -1)
        changeCall(dir, 17, Int.MAX_VALUE)
        (GraphStore.load(dir, GraphStore.LoadMode.MAPPED) as MappedWebGraphBackedGraph).use {
            assertFailsWith<GraphIntegrityException> { it.node(NodeId(3)) }
        }
    }

    @Test
    fun `historical repeated ID retains occurrence boundaries and a query reads the final replacement`() {
        val dir = Files.createTempDirectory("repeated-node-record")
        try {
            val builder = io.johnsonlee.graphite.graph.MmapGraphBuilder(Files.createDirectory(dir.resolve("builder")))
            val id = NodeId(3)
            val method = MethodDescriptor(TypeDescriptor("Owner"), "run", emptyList(), TypeDescriptor("void"))
            builder.addNode(CallSiteNode(id, method, method, null, null, emptyList()))
            builder.addNode(IntConstant(NodeId(7), 11))
            builder.addNode(IntConstant(id, 42))
            val stored = dir.resolve("stored")
            (builder.build() as io.johnsonlee.graphite.graph.MmapGraph).use { GraphStore.save(it, stored) }
            val index = stored.graphFile(NODE_INDEX_FILE)
            val original = Files.readAllBytes(index)
            Files.delete(index)
            ensureGraphNodeIndex(stored.graphFiles())
            kotlin.test.assertContentEquals(original, Files.readAllBytes(index))
            RandomAccessFile(stored.graphFile(GraphStore.NODE_DATA_FILE).toFile(), "rw").use {
                it.seek(NODE_OFFSET_DATA_START + Int.SIZE_BYTES.toLong())
                assertEquals(LegacyNodeTags.TAG_CALL_SITE_NODE, it.readUnsignedByte())
                it.seek(NODE_OFFSET_DATA_START + 45L)
                it.writeInt(Int.MAX_VALUE)
            }
            for (mode in GraphStore.LoadMode.values()) {
                val graph = GraphStore.load(stored, mode)
                (graph as java.io.Closeable).use {
                    assertEquals(IntConstant(id, 42), graph.node(id))
                    (graph as PersistedNodeIntegrity).validateNodeRecords(setOf(CallSiteNode::class.java)) {}
                }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `physical directory keeps historical lookup order and honors an authoritative offset index`() = saved { dir ->
        val entries = listOf(3 to 18L, 7 to 13L, 3 to 8L)
        val index = dir.graphFile(NODE_INDEX_FILE)
        DataOutputStream(Files.newOutputStream(index)).use { output ->
            NodeSerializer.writeHeader(output, NodeSerializer.MAGIC_NODEINDEX)
            output.writeInt(entries.size)
            for ((id, start) in entries) {
                output.writeInt(id)
                output.writeByte(LegacyNodeTags.TAG_INT_CONSTANT)
                output.writeLong(start)
            }
        }
        fun inventory(offsets: NodeOffsetIndex?) =
            LegacyPhysicalFrames.inventory(index.parent, 23L, NodeSerializer.FORMAT_VERSION, entries.size, offsets, {}) {
                error("The persisted physical directory supplies every boundary")
            }
        val historical = inventory(null)
        assertEquals(listOf(8L, 13L, 18L), historical.starts.toList())
        assertEquals(8L, historical.offset(3))
        assertFalse(historical.isCurrentStart(18L))
        val offsets = IntNodeOffsetIndex(8).apply {
            set(3, 18L)
            set(7, 13L)
        }
        val current = inventory(offsets)
        assertEquals(historical.starts.toList(), current.starts.toList())
        assertEquals(18L, current.offset(3))
        assertFalse(current.isCurrentStart(8L))
    }

    @Test
    fun `only complete selected domains publish and cached checks preserve cancellation`() = saved { dir ->
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { mapped ->
            val integers = setOf<Class<out io.johnsonlee.graphite.core.Node>>(IntConstant::class.java)
            val reason = java.util.concurrent.CancellationException("stop during integer proof")
            var partial = 0
            val interrupted = assertFailsWith<java.util.concurrent.CancellationException> {
                mapped.validateNodeRecords(integers) { if (++partial == 2) throw reason }
            }
            kotlin.test.assertSame(reason, interrupted)
            var cold = 0
            mapped.validateNodeRecords(integers) { cold++ }
            kotlin.test.assertTrue(cold > partial)
            var hot = 0
            mapped.validateNodeRecords(integers) { hot++ }
            assertEquals(1, hot)
            kotlin.test.assertSame(reason, assertFailsWith<java.util.concurrent.CancellationException> {
                mapped.validateNodeRecords(integers) { throw reason }
            })
            var other = 0
            mapped.validateNodeRecords(setOf(CallSiteNode::class.java)) { other++ }
            kotlin.test.assertTrue(other > hot)
            var all = 0
            mapped.validateNodeRecords(null) { all++ }
            kotlin.test.assertTrue(all > hot)
            assertEquals(IntConstant(NodeId(9), 42), mapped.node(NodeId(9)))
        }
    }

    @Test
    fun `an out of order occurrence index keeps IDs and tags attached to physical starts`() = saved { dir ->
        val path = dir.graphFile(NODE_INDEX_FILE)
        val bytes = Files.readAllBytes(path)
        val header = NODE_OFFSET_DATA_START
        val width = Int.SIZE_BYTES + 1 + Long.SIZE_BYTES
        val entries = ByteBuffer.wrap(bytes).getInt(Int.SIZE_BYTES)
        kotlin.test.assertTrue(entries >= 2)
        val last = header + (entries - 1) * width
        val firstEntry = bytes.copyOfRange(header, header + width)
        bytes.copyInto(bytes, header, last, last + width)
        firstEntry.copyInto(bytes, last)
        Files.write(path, bytes)
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
            graph.validateNodeRecords(null) {}
            assertEquals(IntConstant(NodeId(9), 42), graph.node(NodeId(9)))
            assertEquals(NodeId(3), assertNotNull(graph.node(NodeId(3))).id)
        }
    }

    @Test
    fun `index rebuild rejects an impossible occurrence count and checked reads reject an offset before the data header`() = saved { dir ->
        val index = dir.graphFile(NODE_INDEX_FILE)
        val original = Files.readAllBytes(index)
        RandomAccessFile(index.toFile(), "rw").use {
            it.seek(Int.SIZE_BYTES.toLong())
            it.writeInt(Int.MAX_VALUE)
        }
        val countFailure = assertFailsWith<GraphIntegrityException> { readLegacyNodeIndexStats(index) }
        assertEquals("Invalid node index entry count ${Int.MAX_VALUE}", countFailure.message)
        Files.write(index, original)
        RandomAccessFile(index.toFile(), "rw").use {
            it.seek(NODE_OFFSET_DATA_START + Int.SIZE_BYTES + 1L)
            it.writeLong(1)
        }
        val graph = GraphStore.loadMapped(dir)
        (graph as java.io.Closeable).use {
            val error = assertFailsWith<GraphIntegrityException> { graph.node(NodeId(3)) }
            kotlin.test.assertTrue(error.message.orEmpty().contains("at 1"), error.message)
        }
    }

    @Test
    fun `legacy value traversal accepts large encodings and empty list chains without a portable budget`() {
        enumValue {
            repeat(2048) { writeByte(LegacyValueTags.VAL_LIST); writeInt(1) }
            writeByte(LegacyValueTags.VAL_LIST)
            writeInt(0)
        }
        enumValue {
            val count = 4 * 1024 * 1024 + 1
            writeByte(LegacyValueTags.VAL_LIST)
            writeInt(count)
            write(ByteArray(count) { LegacyValueTags.VAL_NULL.toByte() })
        }
    }

    @Test
    fun `materializer reconstructs deep legacy lists and preserves sibling order and empty lists`() {
        val dir = Files.createTempDirectory("decode-deep-legacy-list")
        try {
            val strings = StringTable.build(listOf("leaf"), dir)
            val output = ByteArrayOutputStream()
            DataOutputStream(output).use { data ->
                data.writeByte(LegacyValueTags.VAL_LIST)
                data.writeInt(3)
                repeat(2048) { data.writeByte(LegacyValueTags.VAL_LIST); data.writeInt(1) }
                data.writeByte(LegacyValueTags.VAL_STRING)
                data.writeInt(strings.indexOf("leaf"))
                data.writeByte(LegacyValueTags.VAL_LIST)
                data.writeInt(0)
                data.writeByte(LegacyValueTags.VAL_NULL)
            }
            val input = DataInputStream(ByteArrayInputStream(output.toByteArray()))
            val roots = readGraphValue(input, strings, 3) as List<*>
            var branch = roots[0]
            repeat(2048) { branch = (branch as List<*>).single() }
            assertEquals("leaf", branch)
            assertEquals(emptyList<Any?>(), roots[1])
            assertNull(roots[2])
            assertEquals(-1, input.read())
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `deep values survive graph save reopen and resave preserving order duplicates and enum identity`() {
        val root = Files.createTempDirectory("deep-legacy-roundtrip")
        try {
            val leaf = EnumValueReference("Example", "A")
            val shared = listOf(leaf, "", null)
            var branch: List<*> = shared
            repeat(2048) { branch = listOf(branch) }
            val values = listOf(branch, "last", shared)
            val strings = linkedSetOf<String>()
            collectGraphValueStrings(values, strings)
            assertEquals(listOf("Example", "A", "", "last"), strings.toList())
            val first = root.resolve("first")
            val second = root.resolve("second")
            val node = EnumConstant(NodeId(3), TypeDescriptor("Container"), "B", values)
            GraphStore.save(DefaultGraph.Builder().addNode(node).build(), first)
            (GraphStore.load(first, GraphStore.LoadMode.EAGER) as WebGraphBackedGraph).use { GraphStore.save(it, second) }
            (GraphStore.load(second, GraphStore.LoadMode.MAPPED) as MappedWebGraphBackedGraph).use {
                val decoded = (it.node(NodeId(3)) as EnumConstant).constructorArgs
                var child = decoded.first()
                repeat(2048) { child = (child as List<*>).single() }
                assertEquals(shared, child)
                assertEquals(listOf("last", shared), decoded.drop(1))
            }
            val cycle = mutableListOf<Any?>()
            cycle.add(cycle)
            assertFailsWith<IllegalArgumentException> { collectGraphValueStrings(cycle, strings) }
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun `direct writer rejects cycles and writes repeated acyclic branches in declaration order`() {
        val dir = Files.createTempDirectory("legacy-value-writer")
        try {
            val strings = StringTable.build(listOf("leaf"), dir)
            val shared = listOf("leaf", null)
            val value = listOf(shared, emptyList<Any?>(), shared)
            val output = ByteArrayOutputStream()
            DataOutputStream(output).use { writeGraphValue(it, value, strings) }
            val input = DataInputStream(ByteArrayInputStream(output.toByteArray()))
            assertEquals(value, readGraphValue(input, strings, 3))
            assertEquals(-1, input.read())

            val first = mutableListOf<Any?>()
            val second = mutableListOf<Any?>(first)
            first.add(second)
            assertFailsWith<IllegalArgumentException> {
                DataOutputStream(ByteArrayOutputStream()).use { writeGraphValue(it, first, strings) }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `control failure during a domain check leaves future reads independent`() = saved { dir ->
        (GraphStore.load(dir, GraphStore.LoadMode.MAPPED) as MappedWebGraphBackedGraph).use { graph ->
            val stop = IllegalStateException("cancelled")
            var checkpoints = 0
            val thrown = assertFailsWith<IllegalStateException> {
                graph.validateNodeRecords(null) { if (++checkpoints == 4) throw stop }
            }
            kotlin.test.assertSame(stop, thrown)
            graph.validateNodeRecords(null) {}
            assertEquals(NodeId(3), assertNotNull(graph.node(NodeId(3))).id)
        }
    }

    private fun enumValue(version: Int = 3, literal: DataOutputStream.() -> Unit) = frame(LegacyNodeTags.TAG_ENUM_CONSTANT, version) {
        writeInt(0)
        writeInt(0)
        writeInt(1)
        literal()
    }

    private fun frame(tag: Int, version: Int = 3, body: DataOutputStream.() -> Unit) {
        val output = ByteArrayOutputStream()
        DataOutputStream(output).use { it.writeInt(44); it.writeByte(tag); it.body() }
        val bytes = output.toByteArray()
        val frame = LegacyQueryFrame(DataInputStream(ByteArrayInputStream(bytes)), 0, bytes.size.toLong(), version, 1, { it == 44 })
        assertEquals(44 to tag, frame.read())
        assertEquals(bytes.size.toLong(), frame.position)
    }

    private fun changeCall(dir: Path, field: Int, value: Int) {
        val offsets = ByteBuffer.wrap(Files.readAllBytes(dir.graphFile(NODE_OFFSETS_FILE)))
        val offset = offsets.getLong(NODE_OFFSET_DATA_START + 3 * Long.SIZE_BYTES) - 1
        RandomAccessFile(dir.graphFile(GraphStore.NODE_DATA_FILE).toFile(), "rw").use { file ->
            file.seek(offset + field)
            file.writeInt(value)
        }
    }

    private fun saved(test: (Path) -> Unit) {
        val dir = Files.createTempDirectory("legacy-query-integrity")
        try {
            val method = MethodDescriptor(TypeDescriptor("example.Owner"), "run", emptyList(), TypeDescriptor("void"))
            val call = CallSiteNode(NodeId(3), method, method, null, null, emptyList())
            GraphStore.save(DefaultGraph.Builder().addNode(call).addNode(IntConstant(NodeId(9), 42)).build(), dir)
            test(dir)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }
}
