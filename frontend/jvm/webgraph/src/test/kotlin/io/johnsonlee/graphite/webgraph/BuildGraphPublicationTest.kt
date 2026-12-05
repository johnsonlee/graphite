package io.johnsonlee.graphite.webgraph

import com.google.common.jimfs.Configuration
import com.google.common.jimfs.Jimfs
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.RecordRef
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class BuildGraphPublicationTest {
    @Test
    fun missingVerifiedEntryPreventsWritingPublicationManifest() = atTarget { target ->
        Files.createDirectories(target)
        val entry = Files.writeString(target.resolve("verified"), "data")
        val seal = factSeal(entry)
        Files.delete(entry)
        val failure = assertFailsWith<IllegalArgumentException> {
            GraphManifest.writeVerified(target, mapOf("verified" to GraphManifest.Entry(seal.bytes, seal.sha256)))
        }
        assertEquals("A verified graph file is missing from the publication stage", failure.message)
        assertTrue(Files.notExists(target.resolve(GraphManifest.FILE_NAME)))
    }

    private fun physical(path: Path): Path = DirectoryGeneration.read(path)?.locate(path) ?: path

    private fun atTarget(block: (Path) -> Unit) {
        val temp = Files.createTempDirectory("test-build-generation")
        try { block(temp.resolve("graph")) } finally { temp.toFile().deleteRecursively() }
    }

    private fun graph(value: Int) = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), value)) }.build()

    @Test
    fun verificationCopyUsesOutputFilesystemAndCannotModifyTheOriginal() {
        Jimfs.newFileSystem(Configuration.unix()).use { fs ->
            val path = Files.createDirectories(fs.getPath("/outputs/graph"))
            val payload = Files.writeString(path.resolve("graph.nodedata"), "original")
            Files.createDirectory(path.resolve("META-INF"))
            Files.writeString(path.resolve("META-INF/graphite.manifest"), "manifest")
            var observed: Path? = null
            val failure = assertFails {
                withBuildVerificationCopy(path, setOf("graph.nodedata", "META-INF/graphite.manifest"), setOf("META-INF")) { view ->
                    observed = view
                    assertEquals(path.fileSystem, view.fileSystem)
                    assertEquals(path.parent, view.parent)
                    assertEquals("manifest", Files.readString(view.resolve("META-INF/graphite.manifest")))
                    val copy = view.resolve("graph.nodedata")
                    assertEquals("original", Files.readString(copy))
                    assertTrue(!Files.isSameFile(payload, copy))
                    Files.writeString(copy, "validator rewrote an index")
                    error("validation rejected")
                }
            }
            assertEquals("validation rejected", failure.message)
            assertEquals("original", Files.readString(payload))
            assertTrue(Files.notExists(requireNotNull(observed)))
        }
    }

    @Test
    fun freshPublicationRechecksBaseAfterProducerCallbacks() = atTarget { path ->
        GraphStore.newFactSession().use { session ->
            val producer = object : FactBuildSession by session {
                override fun finish(binding: String): FactDataset {
                    val facts = session.finish(binding)
                    return object : FactDataset by facts {
                        override fun qualificationItems() = sequence {
                            val stage = Files.list(path.parent).use { dirs ->
                                dirs.toList().single { it.fileName.toString().startsWith(".graphite-publish-") }
                            }.resolve("graph")
                            val nodes = stage.resolve(GraphStore.NODE_DATA_FILE)
                            val bytes = Files.readAllBytes(nodes)
                            bytes[bytes.lastIndex] = (bytes.last().toInt() xor 1).toByte()
                            Files.write(nodes, bytes)
                            yieldAll(facts.qualificationItems())
                        }
                    }
                }
            }
            val failure = assertFailsWith<IllegalArgumentException> {
                GraphStore.saveBuild(graph(7), producer, path, null)
            }
            assertEquals("Fact catalogue belongs to a different base", failure.message)
        }
        assertTrue(Files.notExists(path))
        assertTrue(Files.list(path.parent).use { it.toList().isEmpty() })

        GraphStore.newFactSession().use { session ->
            val producer = object : FactBuildSession by session {
                override fun finish(binding: String): FactDataset {
                    val facts = session.finish(binding)
                    return object : FactDataset by facts {
                        override fun qualificationItems() = sequence {
                            val stage = Files.list(path.parent).use { dirs ->
                                dirs.toList().single { it.fileName.toString().startsWith(".graphite-publish-") }
                            }.resolve("graph")
                            Files.writeString(stage.resolve(FOLD_REPORT_FILE), "producer report")
                            yieldAll(facts.qualificationItems())
                        }
                    }
                }
            }
            GraphStore.saveBuild(graph(7), producer, path, "fold")
        }
        assertTrue(GraphStore.verify(path).isEmpty())
        assertEquals("fold", Files.readString(path.resolve(FOLD_REPORT_FILE)))
        GraphStore.openDataset(path).use { snapshot ->
            assertEquals(7, (snapshot.graph.node(NodeId(0)) as IntConstant).value)
        }
    }

    @Test
    fun freshPublicationRejectsAChangedFactPayloadBeforeSealingTheManifest() = atTarget { path ->
        GraphStore.newFactSession().use { session ->
            val family = DefinitionId("test", "record", "1")
            session.declare(FactDefinition(family, "Fact sealed before the last producer callback", emptyMap()))
            session.expect(family, 1u)
            session.emit(FactRecord(RecordRef(session.scope, family, "r"), emptyMap()))
            val producer = object : FactBuildSession by session {
                override fun finish(binding: String): FactDataset {
                    val facts = session.finish(binding)
                    return object : FactDataset by facts {
                        override fun qualificationItems() = sequence {
                            val stage = Files.list(path.parent).use { dirs ->
                                dirs.toList().single { it.fileName.toString().startsWith(".graphite-publish-") }
                            }.resolve("graph")
                            val payload = stage.resolve("graph.facts.00000000")
                            val bytes = Files.readAllBytes(payload)
                            val body = bytes.decodeToString(Int.SIZE_BYTES).replace(""" "id":"r" """.trim(), """ "id":"s" """.trim())
                            val changed = bytes.copyOfRange(0, Int.SIZE_BYTES) + body.toByteArray()
                            assertEquals(bytes.size, changed.size)
                            assertTrue(!changed.contentEquals(bytes))
                            Files.write(payload, changed)
                            yieldAll(facts.qualificationItems())
                        }
                    }
                }
            }
            val failure = assertFailsWith<IllegalArgumentException> {
                GraphStore.saveBuild(graph(7), producer, path, null)
            }
            assertEquals("Fact payload digest, length or count mismatch", failure.message)
        }
        assertTrue(Files.notExists(path))
        assertTrue(Files.list(path.parent).use { it.toList().isEmpty() })
    }

    @Test
    fun failedPreviousGenerationValidationPreservesEveryOriginalByte() = atTarget { path ->
        GraphStore.newFactSession().use { GraphStore.saveBuild(graph(1), it, path, null) }
        Files.writeString(physical(path).resolve("graph.facts.catalog.sha256"), "wrong digest")
        val before = Files.walk(path).use { entries -> entries.filter(Files::isRegularFile).toList() }
            .associate { path.relativize(it) to Files.readAllBytes(it) }
        val siblings = Files.list(path.parent).use { it.toList().toSet() }
        val failure = assertFails { GraphStore.newFactSession().use { GraphStore.saveBuild(graph(2), it, path, null) } }
        assertEquals("Fact catalogue digest mismatch", failure.message)
        val after = Files.walk(path).use { entries -> entries.filter(Files::isRegularFile).toList() }
            .map(path::relativize).toSet()
        assertEquals(before.keys, after)
        before.forEach { (name, bytes) -> assertContentEquals(bytes, Files.readAllBytes(path.resolve(name))) }
        assertEquals(siblings, Files.list(path.parent).use { it.toList().toSet() })
    }

    @Test
    fun independentSourceCanReplaceAStaleDestinationSealButReadersStillRejectIt() = atTarget { path ->
        GraphStore.save(graph(1), path)
        val destination = physical(path)
        Files.writeString(destination.resolve(FOLD_REPORT_FILE), "old report")
        GraphManifest.write(destination)
        Files.writeString(destination.resolve(FOLD_REPORT_FILE), "changed destination report")
        for (mode in GraphStore.LoadMode.entries) {
            assertFailsWith<GraphIntegrityException> { GraphStore.openDataset(path, mode).close() }
        }
        GraphStore.save(graph(2), path)
        assertTrue(GraphStore.verify(path).isEmpty())
        GraphStore.openDataset(path).use { assertEquals(2, (it.graph.node(NodeId(0)) as IntConstant).value) }
    }

    @Test
    fun staleNewGenerationSealCannotReplaceAnIntactDestination() = atTarget { path ->
        GraphStore.save(graph(1), path)
        val source = path.resolveSibling("source")
        GraphStore.save(graph(2), source)
        val before = Files.walk(path).use { entries -> entries.filter(Files::isRegularFile).toList() }
            .associate { path.relativize(it) to Files.readAllBytes(it) }
        val selection = DirectoryGeneration.read(path)
        assertFailsWith<GraphIntegrityException> {
            publishBuildGraph(path) { stage ->
                copyGraphEntries(source, stage)
                Files.writeString(stage.resolve(FOLD_REPORT_FILE), "original report")
                GraphManifest.write(stage)
                Files.writeString(stage.resolve(FOLD_REPORT_FILE), "changed new-generation report")
            }
        }
        assertEquals(selection, DirectoryGeneration.read(path))
        before.forEach { (name, bytes) -> assertContentEquals(bytes, Files.readAllBytes(path.resolve(name))) }
        assertTrue(GraphStore.verify(path).isEmpty())
        GraphStore.openDataset(path).use { assertEquals(1, (it.graph.node(NodeId(0)) as IntConstant).value) }
    }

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
    fun privateCopyRetainsFactsAndReaderAfterSourceReplacement() = atTarget { path ->
        GraphStore.newFactSession().use { GraphStore.saveBuild(graph(11), it, path, "first") }
        val temp = Files.createDirectory(path.resolveSibling("temp"))
        val key = Files.readAttributes(path, BasicFileAttributes::class.java).fileKey()
        // An ordinary file cannot host a lease directory. This exercises the actual allocation failure.
        val retained = ReaderGeneration.captureAt(path, key, temp, path.resolve("forward.graph"))
        val pinned = GraphFactSnapshots.loadCaptured(path, key, retained) { GraphStore.loadGeneration(it, GraphStore.LoadMode.MAPPED) }
        try {
            assertTrue(retained.copied)
            val original = GraphFactSnapshots.facts(pinned)!!.snapshot
            GraphStore.save(pinned, path)
            GraphStore.newFactSession().use { GraphStore.saveBuild(graph(22), it, path, "next") }
            assertEquals(11, (pinned.node(NodeId(0)) as IntConstant).value)
            assertEquals(original, GraphFactSnapshots.facts(pinned)!!.snapshot)
            assertFails { GraphStore.save(pinned, path) }
            val fresh = path.resolveSibling("saved")
            GraphStore.save(pinned, fresh)
            GraphStore.openDataset(fresh).use { saved ->
                assertEquals(original, saved.snapshot)
                assertEquals(11, (saved.graph.node(NodeId(0)) as IntConstant).value)
            }
            assertEquals("first", Files.readString(fresh.resolve("graph.folds.json")))
        } finally {
            (pinned as AutoCloseable).close()
            GraphFactSnapshots.release(pinned)
        }
        assertTrue(Files.notExists(retained.root))
    }

    @Test
    fun copyChecksOriginalCopiedAndFinalSeals() = atTarget { path ->
        Files.createDirectory(path)
        val entry = Files.writeString(path.resolve("entry"), "first")
        val temporary = Files.createDirectory(path.resolveSibling("temp"))
        val retained = ReaderGeneration.captureAt(path, null, temporary, null)
        try {
            assertEquals("first", Files.readString(retained.generation.resolve("entry")))
            assertTrue(!Files.isSameFile(entry, retained.generation.resolve("entry")))
            val dest = Files.createDirectory(path.resolveSibling("after-change"))
            assertFails {
                verifiedGenerationCopy(path, dest) { original, copy ->
                    Files.copy(original, copy)
                    Files.writeString(original, "later")
                }
            }
            assertEquals("first", Files.readString(dest.resolve("entry")))
            val corrupt = Files.createDirectory(path.resolveSibling("bad-copy"))
            assertFails { verifiedGenerationCopy(path, corrupt) { _, copy -> Files.writeString(copy, "wrong") } }
            assertEquals("later", Files.readString(entry))
            assertFails { retained.verifySource(path) }
        } finally {
            GraphLeaseRoots.remove(retained.root)
        }
    }

    @Test
    fun publishesBuildAndReportTogetherAndKeepsPreviousReaderPinned() = atTarget { path ->
        GraphStore.newFactSession().use { GraphStore.saveBuild(graph(1), it, path, "first report") }
        assertEquals("first report", Files.readString(path.resolve("graph.folds.json")))
        val directoryIdentity = DirectoryWriterLock.fileKey(path, true)
        val manifest = Files.createDirectories(path.resolve("META-INF")).resolve("graphite.manifest")
        Files.writeString(manifest, "old physical manifest")
        GraphStore.openDataset(path).use { prior ->
            GraphStore.newFactSession().use { GraphStore.saveBuild(graph(2), it, path, null) }
            // Live publication replaces only the carrier, never the output directory itself.
            assertEquals(directoryIdentity, DirectoryWriterLock.fileKey(path, true))
            assertEquals(1, (prior.graph.node(NodeId(0)) as IntConstant).value)
            assertTrue(Files.notExists(physical(path).resolve("graph.folds.json")))
            assertTrue(Files.notExists(physical(path).resolve("META-INF/graphite.manifest")))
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
        Files.writeString(physical(path).resolve("graph.facts.catalog.sha256"), "wrong digest")
        assertFails { GraphStore.newFactSession().use { GraphStore.saveBuild(graph(2), it, path, null) } }
        assertEquals("wrong digest", Files.readString(physical(path).resolve("graph.facts.catalog.sha256")))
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
                assertTrue(Files.isSameFile(physical(path).resolve("forward.graph"), pinned.resolve("forward.graph")))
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
            Files.writeString(physical(path).resolve(FOLD_REPORT_FILE), expected)
            GraphStore.openDataset(path, mode).use { old ->
                val copy = path.resolveSibling("copy-$mode")
                GraphStore.save(old.graph, path)
                assertEquals(expected, Files.readString(physical(path).resolve(FOLD_REPORT_FILE)))
                GraphStore.save(graph(2), path)
                assertTrue(Files.notExists(physical(path).resolve(FOLD_REPORT_FILE)))
                Files.writeString(physical(path).resolve(FOLD_REPORT_FILE), "report from another generation")
                GraphStore.save(old.graph, copy)
                assertEquals(expected, Files.readString(physical(copy).resolve(FOLD_REPORT_FILE)))
                Files.writeString(physical(copy).resolve(FOLD_REPORT_FILE), "unrelated destination report")
                GraphStore.save(old.graph, copy)
                assertEquals(expected, Files.readString(physical(copy).resolve(FOLD_REPORT_FILE)))
                GraphStore.newFactSession().use { GraphStore.saveBuild(graph(3), it, copy, null) }
                assertTrue(Files.notExists(physical(copy).resolve(FOLD_REPORT_FILE)))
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
        val key = Files.readAttributes(path, BasicFileAttributes::class.java).fileKey()
        GraphStore.openDataset(path).use { snapshot ->
            repeat(2) { GraphStore.save(snapshot.graph, path) }
            assertEquals(key, Files.readAttributes(path, BasicFileAttributes::class.java).fileKey())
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
    fun lateUserFilesAndAChangedPublicSlotSurviveFailedPublication() {
        for (changeSlot in listOf(false, true)) atTarget { path ->
            GraphStore.save(graph(1), path)
            val staged = path.resolveSibling("source")
            GraphStore.save(graph(2), staged)
            val original = Files.readAllBytes(path.resolve(GraphStore.NODE_DATA_FILE))
            val changed = original.clone().apply { this[lastIndex] = (last() + 1).toByte() }
            assertFails {
                publishBuildGraph(path) { next ->
                    copyGraphEntries(staged, next)
                    if (changeSlot) Files.write(path.resolve(GraphStore.NODE_DATA_FILE), changed)
                    else Files.writeString(path.resolve("late-note"), "retain")
                }
            }
            assertContentEquals(if (changeSlot) changed else original, Files.readAllBytes(path.resolve(GraphStore.NODE_DATA_FILE)))
            if (!changeSlot) assertEquals("retain", Files.readString(path.resolve("late-note")))
        }
    }
}
