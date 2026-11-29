package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import java.io.Closeable
import java.lang.ref.Reference
import java.nio.MappedByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import org.junit.Assume.assumeTrue
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertSame
import kotlin.test.assertTrue

/**
 * The contract of [ClosedGraphMappings]: closed graphs are counted until the collector releases them; the collector is asked when
 * graphs closed earlier exceed the budget, at most once per budget closed, and never while another mapped graph is open; and asking is
 * what unmaps the files of graphs nothing holds any more.
 */
class ClosedGraphMappingsTest {

    private class Requests : () -> Unit {
        var count = 0

        override fun invoke() {
            count++
        }
    }

    /** One graph's life: opened, then closed with [bytes] mapped. */
    private fun ClosedGraphMappings.openAndClose(owner: Any, bytes: Long) {
        opened()
        closed(owner, bytes)
    }

    @Test
    fun `graphs closed earlier within the budget ask for no collection`() {
        val requests = Requests()
        val mappings = ClosedGraphMappings(budgetBytes = 100, collect = requests)
        val owners = List(5) { Any() }
        owners.forEach { mappings.openAndClose(it, 25) }
        assertEquals(125, mappings.unreleasedBytes())
        assertEquals(0, requests.count, "the four closed before the fifth hold exactly the budget, which is within it")
        Reference.reachabilityFence(owners)
    }

    @Test
    fun `the collector is asked once the graphs closed earlier pass the budget`() {
        val requests = Requests()
        val mappings = ClosedGraphMappings(budgetBytes = 100, collect = requests)
        val owners = List(6) { Any() }
        owners.take(4).forEach { mappings.openAndClose(it, 25) }
        mappings.openAndClose(owners[4], 1)
        assertEquals(0, requests.count)
        mappings.openAndClose(owners[5], 1)
        assertEquals(1, requests.count, "101 bytes were closed before this graph")
        assertEquals(102, mappings.unreleasedBytes(), "asking uncounts nothing: only a release does")
        Reference.reachabilityFence(owners)
    }

    @Test
    fun `the graph being closed is no reason to ask, however large`() {
        val requests = Requests()
        val mappings = ClosedGraphMappings(budgetBytes = 100, collect = requests)
        val owner = Any()
        // Its caller still holds it, so no collection now could release it: a process that opens one graph and closes it is not asked.
        mappings.openAndClose(owner, 1_000_000)
        assertEquals(1_000_000, mappings.unreleasedBytes())
        assertEquals(0, requests.count)
        Reference.reachabilityFence(owner)
    }

    @Test
    fun `a process with another graph open is never asked, and is asked when its last graph closes`() {
        val requests = Requests()
        val mappings = ClosedGraphMappings(budgetBytes = 100, collect = requests)
        val owners = List(8) { Any() }
        // A graph that stays open, as one a server is answering requests from.
        mappings.opened()
        owners.take(6).forEach { mappings.openAndClose(it, 150) }
        assertEquals(1, mappings.openGraphs())
        assertEquals(900, mappings.unreleasedBytes(), "the closed graphs are counted all the same")
        assertEquals(0, requests.count, "a collection here would be a pause in every request the open graph is serving")
        mappings.closed(owners[6], 150)
        assertEquals(0, mappings.openGraphs())
        assertEquals(1, requests.count, "nothing is open any more: the request is made, not lost")
        Reference.reachabilityFence(owners)
    }

    @Test
    fun `no graph becomes open while a collection is being requested, whatever other threads do`() {
        val requests = AtomicInteger()
        val openDuringRequest = AtomicInteger()
        lateinit var mappings: ClosedGraphMappings
        mappings =
            ClosedGraphMappings(budgetBytes = 0) {
                requests.incrementAndGet()
                // A request takes time: give the other threads every chance to open a graph before it ends.
                if (mappings.openGraphs() != 0) openDuringRequest.incrementAndGet()
                repeat(YIELDS_PER_REQUEST) { Thread.yield() }
                if (mappings.openGraphs() != 0) openDuringRequest.incrementAndGet()
            }
        // One owner for every close, held to the end: nothing is released, so every last close asks.
        val owner = Any()
        val start = CountDownLatch(1)
        val workers =
            List(WORKERS) {
                thread {
                    start.await()
                    repeat(LIVES_PER_WORKER) {
                        mappings.opened()
                        mappings.closed(owner, 1)
                    }
                }
            }
        start.countDown()
        workers.forEach(Thread::join)
        assertEquals(0, mappings.openGraphs())
        assertEquals(WORKERS.toLong() * LIVES_PER_WORKER, mappings.unreleasedBytes())
        assertTrue(requests.get() > WORKERS, "the race was exercised: ${requests.get()} requests")
        assertEquals(0, openDuringRequest.get(), "of ${requests.get()} requests")
        Reference.reachabilityFence(owner)
    }

    @Test
    fun `graphs that stay reachable cost one request per budget closed, never one per close`() {
        val requests = Requests()
        val mappings = ClosedGraphMappings(budgetBytes = 100, collect = requests)
        // Every owner stays reachable, as when a caller keeps the graphs it closed: nothing is ever released.
        val owners = List(40) { Any() }
        val askingCloses = mutableListOf<Int>()
        owners.forEachIndexed { index, owner ->
            val before = requests.count
            mappings.openAndClose(owner, 10)
            if (requests.count > before) askingCloses += index + 1
        }
        assertEquals(400, mappings.unreleasedBytes())
        // The 12th close finds 110 bytes closed before it; after that every 11th close has closed more than a budget again.
        assertEquals(listOf(12, 23, 34), askingCloses)
        Reference.reachabilityFence(owners)
    }

    @Test
    fun `a released graph leaves the count and its bytes are free to be closed again`() {
        val requests = Requests()
        val mappings = ClosedGraphMappings(budgetBytes = 100, collect = requests)
        val owners = List(4) { Any() }
        mappings.openAndClose(owners[0], 90)
        ClosedGraphMappings.Released(mappings, 90).run()
        assertEquals(0, mappings.unreleasedBytes())
        mappings.openAndClose(owners[1], 90)
        mappings.openAndClose(owners[2], 10)
        mappings.openAndClose(owners[3], 10)
        assertEquals(110, mappings.unreleasedBytes())
        assertEquals(0, requests.count, "200 bytes were closed, but never more than the budget stood closed before a close")
        Reference.reachabilityFence(owners)
    }

    @Test
    fun `a graph that maps nothing is closed without being counted`() {
        val requests = Requests()
        val mappings = ClosedGraphMappings(budgetBytes = 0, collect = requests)
        mappings.openAndClose(Any(), 0)
        mappings.openAndClose(Any(), -1)
        assertEquals(0, mappings.unreleasedBytes())
        assertEquals(0, mappings.openGraphs())
        assertEquals(0, requests.count)
    }

    @Test
    fun `the collector releasing a closed owner uncounts it`() {
        val mappings = ClosedGraphMappings(budgetBytes = Long.MAX_VALUE, collect = {})
        val kept = Any()
        mappings.openAndClose(kept, 7)
        mappings.openAndClose(Any(), 1_000)
        awaitCollected("the unreachable owner's bytes to leave the count") { mappings.unreleasedBytes() == 7L }
        assertEquals(7, mappings.unreleasedBytes(), "the owner still held stays counted")
        Reference.reachabilityFence(kept)
    }

    @Test
    fun `the bound of what a graph maps is the size of its files`() = inTemp { root ->
        Files.write(root.resolve("graph.a"), ByteArray(3))
        Files.write(root.resolve("graph.b"), ByteArray(5))
        Files.write(Files.createDirectory(root.resolve("META-INF")).resolve("ignored"), ByteArray(11))
        assertEquals(8, ClosedGraphMappings.mappableBytes(root))
    }

    @Test
    fun `a mapped load counts against the process budget unless told otherwise`() = inTemp { root ->
        assertEquals(256L * 1024 * 1024, ClosedGraphMappings.PROCESS_BUDGET_BYTES)
        val dir = saved(root.resolve("g"), 3)
        val graph = GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph
        try {
            assertSame(ClosedGraphMappings.process, graph.context.closedMappings)
            assertEquals(ClosedGraphMappings.mappableBytes(dir), graph.context.mappedBytes)
            assertTrue(ClosedGraphMappings.process.openGraphs() >= 1)
        } finally {
            graph.close()
        }
    }

    @Test
    fun `a mapped graph is counted by its files when it closes, and once however often it closes`() = inTemp { root ->
        val dir = saved(root.resolve("g"), 3)
        val requests = Requests()
        val mappings = ClosedGraphMappings(budgetBytes = Long.MAX_VALUE, collect = requests)
        val graph = loadMappedGraph(dir, false, persistentCallSiteStringIndex = false, closedMappings = mappings)
        assertEquals(4, graph.nodes(Node::class.java).count())
        assertEquals(0, mappings.unreleasedBytes(), "an open graph is not counted as closed")
        assertEquals(1, mappings.openGraphs())
        (graph as Closeable).close()
        val bytes = ClosedGraphMappings.mappableBytes(dir)
        assertTrue(bytes > 0)
        assertEquals(bytes, mappings.unreleasedBytes())
        assertEquals(0, mappings.openGraphs())
        graph.close()
        assertEquals(bytes, mappings.unreleasedBytes(), "the second close counts nothing")
        assertEquals(0, mappings.openGraphs(), "and closes nothing a second time")
        assertEquals(0, requests.count)
        // What is counted is the graph itself: while it is held, collections release a closed owner beside it and not its bytes.
        mappings.openAndClose(Any(), 1)
        awaitCollected("the unreachable owner to be released") { mappings.unreleasedBytes() <= bytes }
        System.gc()
        Thread.sleep(SETTLE_MILLIS)
        assertEquals(bytes, mappings.unreleasedBytes(), "a closed graph that is still held stays counted")
        Reference.reachabilityFence(graph)
    }

    @Test
    fun `a closed graph stays counted for as long as its node data is mapped, whoever holds it`() = inTemp { root ->
        val dir = saved(root.resolve("g"), 3)
        val mappings = ClosedGraphMappings(budgetBytes = Long.MAX_VALUE, collect = {})
        // Only the buffer outlives the call, as when a collection promotes it and frees the graph around it.
        val nodeData = nodeDataOfClosedGraph(dir, mappings)
        val bytes = ClosedGraphMappings.mappableBytes(dir)
        mappings.openAndClose(Any(), 1)
        awaitCollected("the unreachable owner to be released") { mappings.unreleasedBytes() <= bytes }
        System.gc()
        Thread.sleep(SETTLE_MILLIS)
        assertEquals(bytes, mappings.unreleasedBytes(), "the file is still mapped, so the graph is still counted")
        Reference.reachabilityFence(nodeData)
    }

    @Test
    fun `closing mapped graphs past the budget unmaps the files of those nothing holds`() = inTemp { root ->
        assumeTrue("needs /proc/self/maps", Files.isReadable(MAPS))
        val dirs = (0 until GRAPHS).map { index -> saved(root.resolve("g$index"), 200 + index) }
        val requests = Requests()
        // A budget below any graph: every close after the first asks, and what it asks for is a real collection.
        val mappings =
            ClosedGraphMappings(budgetBytes = 1) {
                requests()
                System.gc()
            }
        var closedBefore: Graph? = null
        for (dir in dirs) {
            val graph = loadMappedGraph(dir, false, persistentCallSiteStringIndex = false, closedMappings = mappings)
            assertTrue(graph.nodes(Node::class.java).count() > 200)
            assertTrue(mappedFilesOf(dir).isNotEmpty(), "an open graph maps its files")
            (graph as Closeable).close()
            // The graph closed before this one is held until here, so this close found it counted and asked. Left to the
            // collector, a collection of its own between two closes releases it first and the close has nothing to ask for:
            // the count below was 4 of 5 once, on a busy host.
            Reference.reachabilityFence(closedBefore)
            closedBefore = graph
        }
        assertEquals(GRAPHS - 1, requests.count)
        // A graph was let go one close after its own, so every graph but the last two was unreachable when a later close
        // asked. This test asks for no collection of its own: the requests made by the closes are what unmaps the files,
        // once the collector's cleaner thread has run.
        awaitWithoutCollecting("the closed graphs' files to be unmapped") { dirs.dropLast(2).all { mappedFilesOf(it).isEmpty() } }
        Reference.reachabilityFence(closedBefore)
    }

    /** A function of its own: once it returns, no frame holds the graph it closed. */
    private fun nodeDataOfClosedGraph(dir: Path, mappings: ClosedGraphMappings): MappedByteBuffer {
        val graph = loadMappedGraph(dir, false, persistentCallSiteStringIndex = false, closedMappings = mappings)
        (graph as MappedWebGraphBackedGraph).close()
        return graph.context.mappedNodeData
    }

    private fun saved(dir: Path, constants: Int): Path {
        GraphStore.save(chain(constants), dir)
        return dir
    }

    private fun chain(constants: Int): Graph {
        val builder = DefaultGraph.Builder()
        val method = MethodDescriptor(TypeDescriptor("com.example.Chain"), "run", emptyList(), TypeDescriptor("void"))
        builder.addMethod(method)
        val local = LocalVariable(NodeId.next(), "x", TypeDescriptor("int"), method)
        builder.addNode(local)
        repeat(constants) { value ->
            val constant = IntConstant(NodeId.next(), value)
            builder.addNode(constant)
            builder.addEdge(DataFlowEdge(constant.id, local.id, DataFlowKind.ASSIGN))
        }
        return builder.build()
    }

    private fun mappedFilesOf(dir: Path): List<String> {
        val prefix = dir.toRealPath().toString() + "/"
        return Files.readAllLines(MAPS).filter { line -> prefix in line }
    }

    /** The collector's cleaner runs on its own thread: wait for its effect, with a deadline. */
    private fun awaitWithoutCollecting(what: String, done: () -> Boolean) {
        val deadline = System.nanoTime() + DEADLINE_NANOS
        while (!done()) {
            check(System.nanoTime() < deadline) { "Timed out waiting for $what" }
            Thread.sleep(POLL_MILLIS)
        }
    }

    private fun awaitCollected(what: String, done: () -> Boolean) =
        awaitWithoutCollecting(what) {
            System.gc()
            done()
        }

    private inline fun inTemp(block: (Path) -> Unit) {
        val root = Files.createTempDirectory("closed-graph-mappings")
        try {
            block(root)
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private companion object {
        const val GRAPHS = 6
        const val DEADLINE_NANOS = 30_000_000_000L
        const val POLL_MILLIS = 20L
        const val SETTLE_MILLIS = 200L
        const val WORKERS = 4
        const val LIVES_PER_WORKER = 5_000
        const val YIELDS_PER_REQUEST = 20
        val MAPS: Path = Path.of("/proc/self/maps")
    }
}
