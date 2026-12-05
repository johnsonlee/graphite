package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import it.unimi.dsi.fastutil.io.BinIO
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class ForwardAuthorityTest {
    @get:Rule
    val temporary = TemporaryFolder()
    private val modes = listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)
    private val inverseFiles = listOf(BACKWARD_DATA, BACKWARD_PROPERTIES, BACKWARD_OFFSETS)
    private val first = DataFlowEdge(NodeId(0), NodeId(2), DataFlowKind.ASSIGN)
    private val second = DataFlowEdge(NodeId(1), NodeId(3), DataFlowKind.RETURN_VALUE)

    private fun graph(): Graph = DefaultGraph.Builder().apply {
        for (id in 0..3) addNode(IntConstant(NodeId(id), id))
        addEdge(first)
        addEdge(second)
    }.build()

    private fun assertEdges(graph: Graph) {
        assertEquals(listOf(first), graph.outgoing(first.from).toList())
        assertEquals(listOf(second), graph.outgoing(second.from).toList())
        assertEquals(listOf(first), graph.incoming(first.to).toList())
        assertEquals(listOf(second), graph.incoming(second.to).toList())
    }

    @Test
    fun sameSizedSwappedInverseAndWrongInternalLabelPrefixAreOnlyAdvisory() {
        for (mode in modes) {
            val parent = temporary.newFolder(mode.name).toPath()
            val source = parent.resolve("source")
            GraphStore.newFactSession().use { GraphStore.save(graph(), it, source) }
            // Swapped predecessors 1 -> 2 and 0 -> 3. Both are existing nodes, V and E agree.
            val swapped = GraphStore.PrecomputedAdjacency(4, intArrayOf(1, 0), intArrayOf(0, 0, 0, 1, 2))
            storeAndLoadBackwardGraph(source, GraphStore.PrecomputedImmutableGraph(swapped))
            BinIO.storeInts(intArrayOf(0, 0, 2, 2, 2), source.resolve(LABEL_PREFIX_FILE).toString())
            val entries = (inverseFiles + LABEL_PREFIX_FILE).associateWith { Files.readAllBytes(source.resolve(it)) }
            val copy = parent.resolve("copy")
            GraphStore.openDataset(source, mode).use {
                assertEdges(it.graph)
                GraphStore.save(it.graph, copy)
            }
            GraphStore.openDataset(copy, mode).use { assertEdges(it.graph) }
            for ((name, bytes) in entries) {
                assertContentEquals(bytes, Files.readAllBytes(source.resolve(name)))
                assertContentEquals(bytes, Files.readAllBytes(copy.resolve(name)))
            }
        }
    }

    @Test
    fun partialInverseIsKeptAndTheMissingFilesAreNotPublished() {
        for (mode in modes) {
            val source = temporary.newFolder(mode.name).toPath().resolve("source")
            GraphStore.save(graph(), source)
            val fragment = byteArrayOf(1, 2, 3)
            Files.write(source.resolve(BACKWARD_DATA), fragment)
            GraphStore.openDataset(source, mode).use { assertEdges(it.graph) }
            assertContentEquals(fragment, Files.readAllBytes(source.resolve(BACKWARD_DATA)))
            assertTrue(Files.notExists(source.resolve(BACKWARD_PROPERTIES)))
            assertTrue(Files.notExists(source.resolve(BACKWARD_OFFSETS)))
        }
    }

    @Test
    fun truncatedLabelsFailOnTheConsumedArcAndForwardReadsKeepInverseLazy() {
        for (mode in modes) {
            val source = temporary.newFolder(mode.name).toPath().resolve("source")
            GraphStore.save(graph(), source)
            val labels = source.resolve(GraphStore.LABELS_FILE)
            Files.write(labels, Files.readAllBytes(labels).copyOf(1))
            // Exercise consumed-arc validation on historical input; sealed truncation is rejected at load.
            unsealGraph(source)
            GraphStore.openDataset(source, mode).use { snapshot ->
                val graph = snapshot.graph
                assertEquals(2L, graph.edgeCount())
                assertEquals(listOf(first), graph.outgoing(first.from).toList())
                assertMissingLabel { graph.outgoing(second.from).toList() }
                assertTrue(inverseFiles.all { Files.notExists(source.resolve(it)) })
                assertMissingLabel { graph.incoming(second.to).toList() }
            }
        }
    }

    @Test
    fun existingDestinationWinsBothStagingAndSourcePublication() {
        val staging = temporary.newFolder("stage").toPath()
        val target = temporary.newFolder("target").toPath()
        Files.writeString(staging.resolve(BACKWARD_DATA), "new")
        Files.writeString(target.resolve(BACKWARD_DATA), "original")
        assertFailsWith<java.nio.file.FileAlreadyExistsException> { linkBackwardFiles(staging, target) }
        assertEquals("original", Files.readString(target.resolve(BACKWARD_DATA)))
        assertEquals("new", Files.readString(staging.resolve(BACKWARD_DATA)))

        for (mode in modes) {
            val source = temporary.newFolder(mode.name).toPath().resolve("source")
            GraphStore.save(graph(), source)
            GraphStore.openDataset(source, mode).use {
                // Its private view had no inverse. Another writer supplies this name before first incoming.
                Files.writeString(source.resolve(BACKWARD_DATA), "late original")
                assertEdges(it.graph)
            }
            assertEquals("late original", Files.readString(source.resolve(BACKWARD_DATA)))
        }
    }

    @Test
    fun extraLabelBytesDoNotCreateArcsAndPreservationCopiesThemVerbatim() {
        for (mode in modes) {
            val parent = temporary.newFolder(mode.name).toPath()
            val source = parent.resolve("source")
            GraphStore.save(graph(), source)
            val labels = source.resolve(GraphStore.LABELS_FILE)
            val original = Files.readAllBytes(labels) + byteArrayOf(0)
            Files.write(labels, original)
            // Historical unsealed inputs can carry unused trailing label bytes, which preservation retains.
            unsealGraph(source)
            val binding = factBaseBinding(source)
            GraphStore.newFactSession().use { writeFactDataset(source, it.finish(binding), null, binding) }
            val copy = parent.resolve("copy")
            GraphStore.openDataset(source, mode).use {
                assertEquals(2L, it.graph.edgeCount())
                assertEdges(it.graph)
                GraphStore.save(it.graph, copy)
            }
            assertContentEquals(original, Files.readAllBytes(labels))
            assertContentEquals(original, Files.readAllBytes(copy.resolve(GraphStore.LABELS_FILE)))
        }
    }

    @Test
    fun interruptedFirstInverseCanBeRetriedWithoutConsumingTheInterrupt() {
        for (mode in modes) {
            val source = temporary.newFolder(mode.name).toPath().resolve("source")
            GraphStore.save(graph(), source)
            GraphStore.openDataset(source, mode).use {
                Thread.currentThread().interrupt()
                try {
                    assertFailsWith<java.util.concurrent.CancellationException> { it.graph.incoming(first.to).toList() }
                    assertTrue(Thread.currentThread().isInterrupted)
                } finally { Thread.interrupted() }
                assertTrue(inverseFiles.all { Files.notExists(source.resolve(it)) })
                assertEdges(it.graph)
            }
        }
    }

    private fun assertMissingLabel(read: () -> Unit) {
        assertEquals("Missing edge label at 1 for 1 -> 3", assertFailsWith<GraphIntegrityException> { read() }.message)
    }
}
