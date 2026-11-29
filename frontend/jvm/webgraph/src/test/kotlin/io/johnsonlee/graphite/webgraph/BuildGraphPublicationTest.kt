package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertTrue

class BuildGraphPublicationTest {
    private fun atTarget(block: (Path) -> Unit) {
        val temp = Files.createTempDirectory("test-build-generation")
        try { block(temp.resolve("graph")) } finally { temp.toFile().deleteRecursively() }
    }

    private fun graph(value: Int) = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), value)) }.build()

    @Test
    fun failedRetirementRetainsTheDisplacedFilesAndThePublishedGraph() = atTarget { path ->
        GraphStore.save(graph(3), path)
        val displaced = Files.createDirectory(path.resolveSibling("displaced"))
        val unexpected = Files.writeString(displaced.resolve("late-note"), "keep")
        retireDisplaced(path, displaced, Files::delete)
        retireDisplaced(path, displaced) { require(Files.notExists(it.resolve("late-note"))) { "Directory ownership changed" } }
        assertEquals("keep", Files.readString(unexpected))
        GraphStore.openDataset(path).use { assertEquals(3, (it.graph.node(NodeId(0)) as IntConstant).value) }
    }

    @Test
    fun keylessSnapshotsRejectReplacementEntriesInBothDirections() = atTarget { path ->
        Files.createDirectory(path)
        val retained = Files.createDirectory(path.resolveSibling("retained"))
        val name = "graph.labels"
        Files.writeString(retained.resolve(name), "old")
        Files.writeString(path.resolve(name), "old")
        assertTrue(assertFails { GraphFactSnapshots.verifyPinnedEntries(path, retained) }.message.orEmpty().contains("changed during load"))
        Files.delete(path.resolve(name))
        Files.createDirectory(path.resolve(name))
        val removed = assertFails { GraphFactSnapshots.verifyPinnedEntries(path, retained) }
        assertTrue(removed.message.orEmpty().contains("disappeared during load"))
    }

    @Test
    fun unsupportedStringPropertiesLeaveTheGenericLookupAvailable() {
        for (kind in listOf(LocalVariable::class.java, ResourceFileNode::class.java)) {
            assertEquals(null, rawFixedStringOffset(kind, "unknown"))
            assertEquals(false, supportsRawStringProperty(kind, "unknown"))
        }
    }

    @Test
    fun readOnlyMountStagesPrivateCacheFilesWithReadOnlyLinksToSource() = atTarget { path ->
        GraphStore.save(graph(11), path)
        val view = Files.createDirectory(path.resolveSibling("query"))
        if (path.fileSystem.supportedFileAttributeViews().contains("posix")) {
            assertEquals(Files.getPosixFilePermissions(view), Files.getPosixFilePermissions(path))
        }
        GraphFactSnapshots.pinReaderFiles(path, view, readOnlyMount = true)
        val forward = view.resolve("forward.graph")
        assertTrue(Files.isSymbolicLink(forward))
        assertTrue(Files.isSameFile(path.resolve(forward.fileName), forward))
        GraphStore.loadGeneration(view, GraphStore.LoadMode.MAPPED).let { graph ->
            try { assertEquals(11, (graph.node(NodeId(0)) as IntConstant).value) }
            finally { (graph as AutoCloseable).close() }
        }
    }

    @Test
    fun publishesBuildAndReportTogetherAndKeepsPreviousReaderPinned() = atTarget { path ->
        GraphStore.newFactSession().use { GraphStore.saveBuild(graph(1), it, path, "first report") }
        assertEquals("first report", Files.readString(path.resolve("graph.folds.json")))
        val manifest = Files.createDirectories(path.resolve("META-INF")).resolve("graphite.manifest")
        Files.writeString(manifest, "old physical manifest")
        GraphStore.openDataset(path).use { prior ->
            GraphStore.newFactSession().use { GraphStore.saveBuild(graph(2), it, path, null) }
            assertEquals(1, (prior.graph.node(NodeId(0)) as IntConstant).value)
            assertTrue(Files.notExists(path.resolve("graph.folds.json")))
            assertTrue(Files.notExists(manifest))
            GraphStore.openDataset(path).use { assertEquals(2, (it.graph.node(NodeId(0)) as IntConstant).value) }
        }
    }

    @Test
    fun rejectsNonGraphEntriesLinksMalformedLegacyAndTamperedFactsWithoutTouchingThem() = atTarget { path ->
        Files.createDirectory(path)
        Files.writeString(path.resolve("other"), "keep")
        assertFails { publishBuildGraph(path) { error("unrelated output must be rejected before writing") } }
        assertEquals("keep", Files.readString(path.resolve("other")))
        Files.delete(path.resolve("other"))
        Files.createSymbolicLink(path.resolve("graph.labels"), path.parent)
        assertFails { publishBuildGraph(path) { error("unexpected") } }
        Files.delete(path.resolve("graph.labels"))
        Files.writeString(path.resolve("graph.labels"), "keep")
        assertFails { publishBuildGraph(path) { } }
        assertEquals("keep", Files.readString(path.resolve("graph.labels")))
        Files.delete(path.resolve("graph.labels"))
        GraphStore.newFactSession().use { GraphStore.saveBuild(graph(1), it, path, null) }
        Files.writeString(path.resolve("graph.facts.catalog.sha256"), "wrong digest")
        assertFails { GraphStore.newFactSession().use { GraphStore.saveBuild(graph(2), it, path, null) } }
        assertEquals("wrong digest", Files.readString(path.resolve("graph.facts.catalog.sha256")))
        assertFails { publishBuildGraph(Path.of(".")) { error("unexpected") } }
    }

    @Test
    fun retiredPlainReadersKeepTheirLazyBackwardsGraphAndReleaseThePrivateDirectoryOnClose() = atTarget { path ->
        val original = DefaultGraph.Builder().apply {
            addNode(IntConstant(NodeId(0), 1))
            addNode(IntConstant(NodeId(1), 2))
            addEdge(DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN))
        }.build()
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            GraphStore.save(original, path)
            lateinit var pinned: Path
            val reader = GraphFactSnapshots.load(path) { view -> pinned = view; GraphStore.loadGeneration(view, mode) }
            try {
                assertTrue(Files.isSameFile(path.resolve("forward.graph"), pinned.resolve("forward.graph")))
                GraphStore.save(graph(9), path)
                GraphStore.openDataset(path, mode).use { current ->
                    assertTrue(current.graph.incoming(NodeId(0)).none())
                    assertEquals(1, reader.incoming(NodeId(1)).count())
                }
                assertTrue(Files.exists(pinned.resolve(BACKWARD_DATA)))
            } finally { (reader as AutoCloseable).close() }
            assertTrue(Files.notExists(pinned.parent))
            assertEquals(9, (GraphStore.load(path).node(NodeId(0)) as IntConstant).value)
        }
        lateinit var abandoned: Path
        assertFails { GraphFactSnapshots.load(path) { view -> abandoned = view; error("reader initialization failed") } }
        assertTrue(Files.notExists(abandoned.parent))
    }

    @Test
    fun ordinaryResaveKeepsOnlyTheLoadedGenerationsFoldReport() = atTarget { path ->
        val expected = """{"version":1,"folds":[],"statementsRemoved":0,"methods":[]}"""
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            GraphStore.save(graph(1), path)
            Files.writeString(path.resolve(FOLD_REPORT_FILE), expected)
            GraphStore.openDataset(path, mode).use { old ->
                val copy = path.resolveSibling("copy-$mode")
                GraphStore.save(old.graph, path)
                assertEquals(expected, Files.readString(path.resolve(FOLD_REPORT_FILE)))
                GraphStore.save(graph(2), path)
                assertTrue(Files.notExists(path.resolve(FOLD_REPORT_FILE)))
                Files.writeString(path.resolve(FOLD_REPORT_FILE), "report from another generation")
                GraphStore.save(old.graph, copy)
                assertEquals(expected, Files.readString(copy.resolve(FOLD_REPORT_FILE)))
                Files.writeString(copy.resolve(FOLD_REPORT_FILE), "unrelated destination report")
                GraphStore.save(old.graph, copy)
                assertEquals(expected, Files.readString(copy.resolve(FOLD_REPORT_FILE)))
                GraphStore.newFactSession().use { GraphStore.saveBuild(graph(3), it, copy, null) }
                assertTrue(Files.notExists(copy.resolve(FOLD_REPORT_FILE)))
            }
        }
    }

    @Test
    fun ordinarySaveCanSafelyReadItsMappedSourceWhileSerializingTheReplacement() = atTarget { path ->
        GraphStore.save(graph(7), path)
        val restored = GraphStore.loadMapped(path)
        try {
            GraphStore.save(restored, path)
            GraphStore.openDataset(path).use { current ->
                assertEquals(null, current.facts)
                assertEquals(7, (current.graph.node(NodeId(0)) as IntConstant).value)
            }
            val failure = object : io.johnsonlee.graphite.graph.Graph by restored {
                override fun <T : io.johnsonlee.graphite.core.Node> nodes(type: Class<T>): Sequence<T> = error("serialization failed")
            }
            assertFails { GraphStore.save(failure, path) }
            assertEquals(7, (GraphStore.load(path).node(NodeId(0)) as IntConstant).value)
        } finally { (restored as? AutoCloseable)?.close() }
    }

    @Test
    fun sameSourceFactSaveIsIdempotentAndRejectsUnrelatedChangesOrDifferentTargets() = atTarget { path ->
        GraphStore.newFactSession().use { GraphStore.save(graph(7), it, path) }
        val key = Files.readAttributes(path, java.nio.file.attribute.BasicFileAttributes::class.java).fileKey()
        GraphStore.openDataset(path).use { snapshot ->
            repeat(2) { GraphStore.save(snapshot.graph, path) }
            assertEquals(key, Files.readAttributes(path, java.nio.file.attribute.BasicFileAttributes::class.java).fileKey())
            assertFails { GraphStore.save(graph(9), path) }
            val unrelated = path.resolveSibling("other")
            GraphStore.newFactSession().use { GraphStore.save(graph(8), it, unrelated) }
            assertFails { GraphStore.save(snapshot.graph, unrelated) }
            Files.writeString(path.resolve("my-note"), "keep")
            assertFails { GraphStore.save(snapshot.graph, path) }
            assertEquals("keep", Files.readString(path.resolve("my-note")))
            Files.delete(path.resolve("my-note"))
            val seal = path.resolve(FACT_CATALOG_SEAL)
            val original = Files.readAllBytes(seal)
            Files.writeString(seal, "damaged")
            assertFails { GraphStore.save(snapshot.graph, path) }
            assertEquals("damaged", Files.readString(seal))
            Files.write(seal, original)
            GraphStore.save(snapshot.graph, path)
            assertEquals(7, (snapshot.graph.node(NodeId(0)) as IntConstant).value)
        }
    }

    @Test
    fun lateUnrelatedEntriesAreRestoredOrRetainedDependingOnPublicGenerationOwnership() {
        for (interferes in listOf(false, true)) atTarget { path ->
            Files.createDirectory(path)
            var first = true
            var backup: Path? = null
            val failure = assertFails {
                publishBuildGraph(path, { stage, target ->
                    ExclusiveGraphRename.current().exchange(stage, target)
                    if (first) {
                        first = false
                        backup = stage
                        Files.writeString(stage.resolve("late-note"), "original")
                        if (interferes) Files.writeString(target.resolve("another-writer"), "new")
                    }
                }) { }
            }
            if (interferes) {
                assertEquals("original", Files.readString(requireNotNull(backup).resolve("late-note")))
                assertEquals("new", Files.readString(path.resolve("another-writer")))
                assertTrue(failure.message.orEmpty().contains(requireNotNull(backup).toString()))
            } else {
                assertEquals("original", Files.readString(path.resolve("late-note")))
                assertTrue(Files.notExists(requireNotNull(backup)))
            }
        }
    }
}
