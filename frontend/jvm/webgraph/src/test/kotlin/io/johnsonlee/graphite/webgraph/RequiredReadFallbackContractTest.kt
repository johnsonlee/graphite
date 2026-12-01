package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.GraphWorkConsumer
import io.johnsonlee.graphite.graph.PersistedNodeIntegrity
import io.johnsonlee.graphite.graph.SerialGraphWorkBatchConsumer
import io.johnsonlee.graphite.graph.SplitGraphWorkBatchConsumer
import io.johnsonlee.graphite.graph.StringMatchMode
import io.johnsonlee.graphite.graph.StringPropertyPredicate
import io.johnsonlee.graphite.graph.UnsupportedGraphEncodingException
import io.johnsonlee.graphite.graph.WorkAwareStringPropertyLookup
import org.junit.Assume.assumeTrue
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes
import java.util.concurrent.CancellationException
import java.util.concurrent.atomic.AtomicLong
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class RequiredReadFallbackContractTest {
    private fun calls(count: Int, block: (Path, List<CallSiteNode>) -> Unit) {
        val root = Files.createTempDirectory("required-read-contract")
        try {
            val dir = root.resolve("graph")
            val method = MethodDescriptor(TypeDescriptor("example.Target"), "match", emptyList(), TypeDescriptor("void"))
            val rows = (0 until count).map { CallSiteNode(NodeId(it), method, method, it, null, emptyList()) }
            GraphStore.save(DefaultGraph.Builder().apply { rows.forEach(::addNode) }.build(), dir)
            block(dir, rows)
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun defaultStringCallbacksRetainRowsOrderProjectionAndWorkCancellation() = calls(4_096) { dir, rows ->
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
            // DefaultGraph's backing map does not promise insertion order. Use the
            // persisted general node traversal as the independent ordered oracle,
            // and verify its complete records against the submitted source first.
            val persisted = graph.nodes(CallSiteNode::class.java).toList()
            assertEquals(rows.size, persisted.size)
            assertEquals(rows.associateBy { it.id }, persisted.associateBy { it.id })
            val expected = persisted.take(2)
            val predicate = StringPropertyPredicate("callee_name", null, StringMatchMode.EQUALS, "match")
            val charged = AtomicLong()
            val plain = GraphWorkConsumer { charged.incrementAndGet() }
            val serial = SerialGraphWorkBatchConsumer { charged.addAndGet(it) }
            val split = object : SplitGraphWorkBatchConsumer {
                override val segmentWorkerCount = 0
                override fun consume(workUnits: Long) { charged.addAndGet(workUnits) }
            }
            val admission = StringPropertyAdmissionKey(StringPropertyKey(CallSiteNode::class.java, "callee_name"),
                null, StringMatchMode.EQUALS, "match", 2)
            // Exercise the existing public capability adapter and internal fallback contracts;
            // omit the optional integrity callback, as old callers do.
            val actual = assertNotNull((graph as WorkAwareStringPropertyLookup).nodesByStringProperty(
                CallSiteNode::class.java, "callee_name", StringMatchMode.EQUALS, "match", 2, plain)).toList()
            assertEquals(expected, actual)
            assertEquals(expected, graph.context.rawStringPropertyScan(CallSiteNode::class.java, admission, plain).toList())
            assertEquals(expected, assertNotNull(graph.context.serialRawCallSiteStringDisjunction(
                CallSiteNode::class.java, listOf(predicate), 2, serial)).toList())
            assertEquals(expected, assertNotNull(graph.context.parallelRawCallSiteStringDisjunction(
                CallSiteNode::class.java, listOf(predicate), 2, split)).toList())
            assertEquals(listOf(listOf("match", "example.Target"), listOf("match", "example.Target")),
                assertNotNull(graph.context.rawCallSiteStringProjection(
                    listOf(predicate), listOf("callee_name", "callee_class"), 2, serial)).map { it.values })
            assertTrue(charged.get() > 0, "Fallback must account for inspected source work")
            val stop = CancellationException("stop legacy work callback")
            assertSame(stop, assertFailsWith<CancellationException> {
                graph.context.rawStringPropertyScan(CallSiteNode::class.java, admission, GraphWorkConsumer { throw stop }).toList()
            })
        }
    }

    @Test
    fun unknownCurrentTagRemainsUnsupportedForAllMembersAndParallelRecordValidation() = calls(4_096) { dir, _ ->
        val offset = MappedNodeOffsetIndex.load(dir.resolve(NODE_OFFSETS_FILE)).offset(0)
        RandomAccessFile(dir.resolve(GraphStore.NODE_DATA_FILE).toFile(), "rw").use {
            it.seek(offset + Int.SIZE_BYTES)
            it.writeByte(255)
        }
        (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
            assertEquals("Unknown persisted node tag 255", assertFailsWith<UnsupportedGraphEncodingException> {
                graph.validateNodeMembers(Node::class.java) {}
            }.message)
            val work = object : SplitGraphWorkBatchConsumer {
                override val segmentWorkerCount = 0
                override fun consume(workUnits: Long) = Unit
            }
            val absent = StringPropertyPredicate("callee_name", null, StringMatchMode.EQUALS, "absent")
            val emitted = mutableListOf<CallSiteNode>()
            assertEquals("Unknown persisted node tag 255", assertFailsWith<UnsupportedGraphEncodingException> {
                assertNotNull(graph.context.parallelRawCallSiteStringDisjunction(
                    CallSiteNode::class.java, listOf(absent), 1, work, check = {})).forEach(emitted::add)
            }.message)
            assertTrue(emitted.isEmpty(), "Unsupported record validation must not become a successful empty scan")
        }
    }

    @Test
    fun interruptedOptionalBackwardReadPreservesCauseFlagAndCanRetryAfterCallerClearsCancellation() {
        assertFalse(Thread.currentThread().isInterrupted)
        val interrupted = InterruptedException("backward read interrupted")
        try {
            val failure = assertFailsWith<CancellationException> { optionalBackwardCache<Int> { throw interrupted } }
            assertSame(interrupted, failure.cause)
            assertEquals("Adjacency traversal interrupted", failure.message)
            assertTrue(Thread.currentThread().isInterrupted)
        } finally { Thread.interrupted() }
        assertEquals(null, optionalBackwardCache<Int> { throw IOException("optional backward bytes unavailable") })
        assertEquals(17, optionalBackwardCache { 17 })
    }

    @Test
    fun eagerMembershipAndCountsUseTheCheckpointAndRetainExactRows() {
        val root = Files.createTempDirectory("eager-member-contract")
        try {
            val dir = root.resolve("graph")
            val rows = listOf(IntConstant(NodeId(0), 17), IntConstant(NodeId(1), 23))
            GraphStore.save(DefaultGraph.Builder().apply { rows.forEach(::addNode) }.build(), dir)
            GraphStore.openDataset(dir, GraphStore.LoadMode.EAGER).use { view ->
                val graph = view.graph as PersistedNodeIntegrity
                var polls = 0
                graph.validateNodeMembers(IntConstant::class.java) { polls++ }
                assertEquals(1, polls)
                assertEquals(2L, graph.checkedNodeCount(IntConstant::class.java) { polls++ })
                assertEquals(2, polls)
                assertEquals(0L, graph.checkedNodeCount(CallSiteNode::class.java) { polls++ })
                assertEquals(rows, graph.checkedNodes(IntConstant::class.java) {}.toList())
                val stop = CancellationException("eager request cancelled")
                assertSame(stop, assertFailsWith<CancellationException> {
                    graph.validateNodeMembers(IntConstant::class.java) { throw stop }
                })
                assertSame(stop, assertFailsWith<CancellationException> {
                    graph.checkedNodeCount(IntConstant::class.java) { throw stop }
                })
            }
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun missingLinuxCacheDestinationRefusesPublicationAndRetainsPrivateAndPreviousGenerationBytes() {
        assumeTrue("The uncached POSIX identity read is the Linux path", Platform.isLinux() && Platform.is64Bit())
        val root = Files.createTempDirectory("cache-source-io")
        val view = Files.createDirectory(root.resolve("view"))
        try {
            val source = Files.createDirectory(root.resolve("source"))
            val key = assertNotNull(Files.readAttributes(source, BasicFileAttributes::class.java).fileKey())
            for (name in listOf(BACKWARD_DATA, BACKWARD_OFFSETS, BACKWARD_PROPERTIES)) {
                Files.writeString(view.resolve(name), "private-$name")
                Files.writeString(source.resolve(name), "previous-$name")
            }
            GraphReaderCaches.register(view, source, key, factBearing = false)
            val previous = Files.move(source, root.resolve("previous"))
            assertFalse(GraphReaderCaches.publishNewBackward(view))
            for (name in listOf(BACKWARD_DATA, BACKWARD_OFFSETS, BACKWARD_PROPERTIES)) {
                assertEquals("private-$name", Files.readString(view.resolve(name)))
                assertEquals("previous-$name", Files.readString(previous.resolve(name)))
            }
            assertTrue(Files.notExists(source))
        } finally {
            GraphReaderCaches.forget(view)
            deleteFactDirectory(root)
        }
    }
}
