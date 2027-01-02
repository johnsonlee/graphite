package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.cypher.query
import io.johnsonlee.graphite.graph.DefaultGraph
import java.io.EOFException
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotSame
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class MappedCallSiteOrdinalLoadingTest {
    private val caller = MethodDescriptor(TypeDescriptor("example.Caller"), "run", emptyList(), TypeDescriptor("void"))
    private val callee = MethodDescriptor(TypeDescriptor("example.Flags"), "enabled", emptyList(), TypeDescriptor("boolean"))
    private val integer = IntConstant(NodeId(0), 42)
    private val text = StringConstant(NodeId(2), "ordinal-independent")
    private val ordinary = call(7, 3)
    private val derived = call(9, -1, ordinary.id)
    private val unknown = call(13, null)
    private val nodes: List<Node> = listOf(integer, text, ordinary, derived, unknown)

    @Test
    fun `truncated CallSite headers and payloads fail before publishing a node`() = withStored(nodes) { dir ->
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
            val data = graph.context.mappedNodeData
            val start = graph.context.nodeOffsets.offset(derived.id.value).toInt()
            val limit = data.limit()
            try {
                for (bytes in 0 until NODE_HEADER_BYTES) {
                    data.limit(start + bytes)
                    assertFailsWith<EOFException> { graph.node(derived.id) }
                    assertFalse(graph.isCallSiteOrdinalsInitialized())
                }
                data.limit(start + NODE_HEADER_BYTES)
                assertFailsWith<EOFException> { graph.node(derived.id) }
                assertTrue(graph.isCallSiteOrdinalsInitialized())
            } finally {
                data.limit(limit)
            }
            assertEquals(derived, graph.node(derived.id))
        }
    }

    @Test
    fun `first CallSite read uses the ordinal generation opened by each reader`() {
        for ((before, after) in listOf(3 to 8, null to 8, 3 to null)) {
            withStored(listOf(integer, call(7, before))) { dir ->
                (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { original ->
                    val replacement = DefaultGraph.Builder().apply {
                        addNode(integer)
                        addNode(call(7, after))
                    }.build()
                    GraphStore.save(replacement, dir)
                    (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { current ->
                        assertFalse(original.isCallSiteOrdinalsInitialized())
                        assertFalse(current.isCallSiteOrdinalsInitialized())
                        assertEquals(before, (original.node(ordinary.id) as CallSiteNode).ordinal)
                        assertEquals(after, (current.node(ordinary.id) as CallSiteNode).ordinal)
                    }
                }
            }
        }
    }

    @Test
    fun `non CallSite reads typed scans and queries do not initialize ordinal sidecar`() = withStored(nodes) { dir ->
        assertTrue(Files.exists(dir.resolve(GraphStore.CALL_SITE_ORDINALS_FILE)))
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { mapped ->
            assertFalse(mapped.isCallSiteOrdinalsInitialized())
            assertEquals(integer, mapped.node(integer.id))
            assertEquals(text, mapped.node(text.id))
            assertEquals(listOf(integer), mapped.nodes(IntConstant::class.java).toList())
            assertEquals(listOf(text), mapped.nodes(StringConstant::class.java).toList())
            assertNull(mapped.node(NodeId(-1)))
            assertNull(mapped.node(NodeId(1)))
            assertNull(mapped.node(NodeId(Int.MAX_VALUE)))
            val result = mapped.query("MATCH (n:IntConstant) RETURN n.value AS value")
            assertEquals(listOf("value"), result.columns)
            assertEquals(listOf(42), result.rows.map { (it["value"] as Number).toInt() }.toList())
            assertFalse(mapped.isCallSiteOrdinalsInitialized())
            assertEquals(ordinary, mapped.node(ordinary.id))
            assertTrue(mapped.isCallSiteOrdinalsInitialized())
            assertEquals(derived, mapped.node(derived.id))
        }
    }

    @Test
    fun `first derived CallSite retains ordinal and origin without a preceding ordinary read`() = withStored(nodes) { dir ->
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { mapped ->
            assertFalse(mapped.isCallSiteOrdinalsInitialized())
            assertEquals(derived, mapped.node(derived.id))
            assertTrue(mapped.isCallSiteOrdinalsInitialized())
            assertEquals(unknown, mapped.node(unknown.id))
            assertEquals(ordinary, mapped.node(ordinary.id))
            assertEquals(nodes, mapped.nodes(Node::class.java).sortedBy { it.id.value }.toList())
        }
    }

    @Test
    fun `complete scans and ordinal queries retain all values after reopening`() = withStored(nodes) { dir ->
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { mapped ->
            assertFalse(mapped.isCallSiteOrdinalsInitialized())
            assertEquals(nodes, mapped.nodes(Node::class.java).sortedBy { it.id.value }.toList())
            assertTrue(mapped.isCallSiteOrdinalsInitialized())
        }
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { mapped ->
            assertFalse(mapped.isCallSiteOrdinalsInitialized())
            val result = mapped.query("MATCH (c:CallSite) RETURN id(c) AS nodeId, c.ordinal AS ordinal ORDER BY nodeId")
            assertEquals(listOf("nodeId", "ordinal"), result.columns)
            assertEquals(
                listOf(7 to 3, 9 to -1, 13 to null),
                result.rows.map { row ->
                    (row["nodeId"] as Number).toInt() to (row["ordinal"] as Number?)?.toInt()
                }.toList()
            )
            assertTrue(mapped.isCallSiteOrdinalsInitialized())
            assertEquals(derived, mapped.node(derived.id))
        }
    }

    @Test
    fun `graph without ordinal sidecar keeps non CallSite reads lazy and unknown call intact`() {
        withStored(listOf(integer, unknown)) { dir ->
            assertFalse(Files.exists(dir.resolve(GraphStore.CALL_SITE_ORDINALS_FILE)))
            (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { mapped ->
                assertEquals(integer, mapped.node(integer.id))
                assertFalse(mapped.isCallSiteOrdinalsInitialized())
                assertEquals(unknown, mapped.node(unknown.id))
                assertTrue(mapped.isCallSiteOrdinalsInitialized())
            }
        }
    }

    @Test
    fun `only immutable strings are shared within one mapped CallSite iterator`() = withStored(nodes) { dir ->
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
            val calls = graph.nodes(CallSiteNode::class.java)
            val left = calls.iterator()
            val right = calls.iterator()
            assertFalse(graph.isCallSiteOrdinalsInitialized())
            val first = left.next()
            val other = right.next()
            val second = left.next()
            val expected = listOf(ordinary, derived, unknown).associateBy { it.id }
            assertEquals(expected.getValue(first.id), first)
            assertEquals(first, other)
            assertEquals(expected.getValue(second.id), second)
            assertSame(first.caller.name, second.caller.name)
            assertNotSame(first.caller, second.caller)
            assertNotSame(first.caller.name, other.caller.name)
            first.caller.declarationHandle = 17
            assertEquals(-1, second.caller.declarationHandle)
            assertEquals(-1, other.caller.declarationHandle)
            assertEquals(second, right.next())
            val third = left.next()
            assertEquals(expected.getValue(third.id), third)
            assertEquals(third, right.next())
            assertEquals(expected.keys, setOf(first.id, second.id, third.id))
            assertFalse(left.hasNext())
            assertFalse(right.hasNext())
            assertEquals(listOf(first, second, third), calls.toList())
        }
    }

    @Test
    fun `all node iterators reuse only their own CallSite strings`() {
        val repeated = StringConstant(NodeId(4), text.value)
        val expected = listOf(integer, text, repeated, ordinary, derived, unknown)
        withStored(expected) { dir ->
            (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
                val all = graph.nodes(Node::class.java)
                val first = all.toList()
                val second = all.toList()
                assertEquals(expected, first.sortedBy { it.id.value })
                assertEquals(first, second)
                val calls = first.filterIsInstance<CallSiteNode>()
                assertSame(calls[0].caller.name, calls[1].caller.name)
                assertNotSame(calls[0].caller.name, second.filterIsInstance<CallSiteNode>().first().caller.name)
                val constants = first.filterIsInstance<StringConstant>()
                assertNotSame(constants[0].value, constants[1].value)
                calls[0].caller.declarationHandle = 17
                assertEquals(-1, calls[1].caller.declarationHandle)
                assertEquals(ordinary, graph.node(ordinary.id))
            }
        }
    }

    @Test
    fun `mixed scans share short local strings but never pin long names`() {
        val unusual = "長".repeat(257)
        val local = LocalVariable(NodeId(4), unusual, TypeDescriptor("int"), caller)
        val other = local.copy(id = NodeId(5))
        withStored(listOf(integer, local, other, ordinary)) { dir ->
            (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
                val all = graph.nodes(Node::class.java)
                val locals = all.filterIsInstance<LocalVariable>().toList()
                assertEquals(listOf(local, other), locals.sortedBy { it.id.value })
                assertSame(locals[0].type.className, locals[1].type.className)
                assertSame(locals[0].method.name, locals[1].method.name)
                assertNotSame(locals[0].name, locals[1].name)
                val fresh = all.filterIsInstance<LocalVariable>().first()
                assertNotSame(fresh.method.name, locals[0].method.name)
                locals[0].method.declarationHandle = 23
                assertEquals(-1, locals[1].method.declarationHandle)
                assertEquals(-1, fresh.method.declarationHandle)
            }
        }
    }

    @Test
    fun `a long colliding string neither occupies nor displaces a bounded scan slot`() {
        val dir = Files.createTempDirectory("bounded-scan")
        try {
            val short = "a".repeat(256)
            val long = "z".repeat(257)
            val table = StringTable.build(listOf(short) + (1..255).map { "b$it" } + long, dir).forScan(mixed = true)
            val original = table.get(0)
            assertEquals(short, original)
            val decoded = table.get(256)
            assertEquals(long, decoded)
            assertNotSame(decoded, table.get(256))
            assertSame(original, table.get(0))
            assertFails { table.get(512) }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `a truncated mixed scan header still fails before reading ordinals`() = withStored(listOf(integer, ordinary)) { dir ->
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
            val data = graph.context.mappedNodeData
            val limit = data.limit()
            val offset = graph.context.nodeOffsets.offset(ordinary.id.value).toInt()
            try {
                data.limit(offset + Int.SIZE_BYTES)
                assertFailsWith<EOFException> { graph.nodes(Node::class.java).toList() }
                assertFalse(graph.isCallSiteOrdinalsInitialized())
            } finally {
                data.limit(limit)
            }
            assertEquals(ordinary, graph.nodes(Node::class.java).filterIsInstance<CallSiteNode>().single())
        }
    }

    @Test
    fun `scan slots compare the entire index and never cross tables`() {
        val dir = Files.createTempDirectory("scan-strings")
        try {
            val first = Files.createDirectory(dir.resolve("first"))
            val second = Files.createDirectory(dir.resolve("second"))
            val words = (0..256).map { "entry-" + it.toString().padStart(3, '0') }
            val a = StringTable.build(words, first).forScan()
            val b = StringTable.build(listOf("different"), second).forScan()
            val original = a.get(0)
            assertSame(original, a.get(0))
            assertEquals("different", b.get(0))
            assertEquals(words.last(), a.get(256))
            assertFails { a.get(512) }
            assertFails { a.get(-1) }
            assertEquals(words.last(), a.get(256))
            assertEquals(original, a.get(0))
            assertNotSame(original, a.get(0))
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    private fun call(id: Int, ordinal: Int?, origin: NodeId? = null): CallSiteNode =
        CallSiteNode(NodeId(id), caller, callee, 42, null, listOf(integer.id), ordinal, origin)

    private fun withStored(values: List<Node>, action: (Path) -> Unit) {
        val graph = DefaultGraph.Builder().apply { values.forEach { addNode(it) } }.build()
        val dir = Files.createTempDirectory("mapped-call-site-ordinal-loading")
        try {
            GraphStore.save(graph, dir)
            action(dir)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }
}
