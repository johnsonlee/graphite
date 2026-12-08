package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.ClassEvidence
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.FullGraphBuilder
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MethodEvidence
import io.johnsonlee.graphite.graph.MethodGapAttestationSink
import io.johnsonlee.graphite.graph.MethodGapAttestationSource
import io.johnsonlee.graphite.graph.MethodMetadataScanConsumer
import io.johnsonlee.graphite.graph.MmapGraphBuilder
import io.johnsonlee.graphite.graph.FactInventorySink
import io.johnsonlee.graphite.graph.FactInventorySource
import io.johnsonlee.graphite.graph.analysisStatus
import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.ir.CheckedFactInventorySource
import io.johnsonlee.graphite.ir.FactInventories
import io.johnsonlee.graphite.ir.FactInventoryException
import io.johnsonlee.graphite.ir.MethodGapEnumeration
import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactInventory
import java.io.Closeable
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * `graphite:method-gap-enumeration@1`: the producer's statement about the completeness evidence, written by the save for
 * the evidence it writes and answered by a load only while the graph binds that evidence.
 */
class MethodGapStatementTest {
    private val directories = mutableListOf<Path>()

    @AfterTest
    fun cleanUp() {
        directories.forEach { it.toFile().deleteRecursively() }
    }

    private fun directory(): Path = Files.createTempDirectory("method-gap-statement").also(directories::add)

    private fun method(className: String, name: String) =
        MethodDescriptor(TypeDescriptor(className), name, emptyList(), TypeDescriptor("void"))

    private val analysed = method("app.Service", "value")
    private val native = method("app.Service", "now")
    private val excluded = method("other.Util", "helper")

    private fun evidence(vararg classes: Pair<String, AnalysisStatus>) =
        AnalysisCompleteness(
            scope = AnalysisIdentity(includePackages = listOf("app")),
            artifacts = emptyMap(),
            classes = classes.associate { (name, status) -> name to ClassEvidence(null, status) },
            methods = mapOf(native.identity to MethodEvidence(AnalysisStatus.NATIVE)))

    private val recorded = evidence("app.Service" to AnalysisStatus.ANALYZED, "other.Util" to AnalysisStatus.EXCLUDED_BY_SCOPE)

    private fun build(
        builder: FullGraphBuilder,
        evidence: AnalysisCompleteness? = recorded,
        attested: Boolean = true,
        methods: List<MethodDescriptor> = listOf(analysed, native)
    ): Graph {
        builder.addNode(IntConstant(NodeId(1), 7))
        methods.forEach(builder::addMethod)
        evidence?.let(builder::setAnalysisCompleteness)
        if (attested) (builder as MethodGapAttestationSink).attestMethodGaps()
        return builder.build()
    }

    private fun <T> loaded(dir: Path, action: (Graph) -> T): List<T> =
        listOf(GraphStore.load(dir, GraphStore.LoadMode.EAGER), GraphStore.loadMapped(dir)).map { graph ->
            try {
                action(graph)
            } finally {
                (graph as? Closeable)?.close()
            }
        }

    /** What a loaded graph states: the statement's records, or null when it makes none. */
    private fun statement(graph: Graph): List<Map<String, Any?>>? =
        (graph as CheckedFactInventorySource).checkedFactInventory()?.familiesList
            ?.firstOrNull { it.identity.name == "method-gap-enumeration" }
            ?.let { FactInventories.rows(it, "g") }

    private fun metadataFormat(dir: Path): Int = Files.readAllBytes(dir.resolve(GraphStore.METADATA_FILE))[3].toInt()

    private fun binding(dir: Path): String = ForwardProperties.read(dir, ForwardProperties.COMPLETENESS_KEY)!!

    @Test
    fun `a producer's statement is saved for the evidence the save writes, by both builders, and read by both load modes`() {
        for (builder in listOf<() -> FullGraphBuilder>({ DefaultGraph.Builder() }, { MmapGraphBuilder() })) {
            val graph = build(builder())
            assertTrue((graph as MethodGapAttestationSource).methodGapsEnumerated())
            val dir = directory()
            GraphStore.save(graph, dir)
            (graph as? Closeable)?.close()
            assertEquals(emptyList(), GraphStore.verify(dir))
            // The statement makes the metadata format 4, which a reader that predates the inventory refuses by name.
            assertEquals(NodeSerializer.FACT_INVENTORY_METADATA_VERSION, metadataFormat(dir))
            val expected = listOf(mapOf("domain" to MethodGapEnumeration.DOMAIN, "evidence" to binding(dir)))
            loaded(dir) { loaded ->
                assertEquals(expected, statement(loaded))
                assertTrue((loaded as MethodGapAttestationSource).methodGapsEnumerated())
                // The statuses answer as they did: the statement changes none of them.
                assertEquals(AnalysisStatus.ANALYZED, loaded.analysisStatus(analysed))
                assertEquals(AnalysisStatus.NATIVE, loaded.analysisStatus(native))
                assertEquals(AnalysisStatus.EXCLUDED_BY_SCOPE, loaded.analysisStatus(excluded))
            }
        }
    }

    @Test
    fun `a re-save keeps one statement, bound to the evidence it writes`() {
        val dir = directory()
        GraphStore.save(build(DefaultGraph.Builder()), dir)
        // A re-save writes its own evidence file, whose trailer need not be the one the graph was loaded with: the
        // statement must name the new one.
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val copy = directory()
            val graph = GraphStore.load(dir, mode)
            GraphStore.save(graph, copy)
            (graph as? Closeable)?.close()
            assertEquals(emptyList(), GraphStore.verify(copy))
            loaded(copy) { loaded ->
                val families = (loaded as CheckedFactInventorySource).checkedFactInventory()!!.familiesList
                assertEquals(1, families.count { it.identity.name == "method-gap-enumeration" }, "$mode")
                assertEquals(listOf(mapOf("domain" to MethodGapEnumeration.DOMAIN, "evidence" to binding(copy))), statement(loaded))
            }
        }
    }

    @Test
    fun `no statement is saved without a producer, without evidence, or without a held method of an analysed class`() {
        val cases =
            mapOf(
                "evidence another producer wrote" to build(DefaultGraph.Builder(), attested = false),
                "a statement with no evidence" to build(DefaultGraph.Builder(), evidence = null),
                "only a method of an excluded class" to build(DefaultGraph.Builder(), methods = listOf(excluded)),
                "no analysed class at all" to
                    build(DefaultGraph.Builder(), evidence = evidence("app.Service" to AnalysisStatus.RESOLUTION_FAILED)))
        for ((name, graph) in cases) {
            val dir = directory()
            GraphStore.save(graph, dir)
            // Such a graph is what it was before the statement existed: format 3, no inventory.
            assertEquals(NodeSerializer.ARTIFACT_METADATA_FORMAT_VERSION, metadataFormat(dir), name)
            loaded(dir) { loaded ->
                assertEquals(null, (loaded as CheckedFactInventorySource).checkedFactInventory(), name)
                assertFalse((loaded as MethodGapAttestationSource).methodGapsEnumerated(), name)
            }
        }
        // A built graph without evidence makes no statement, whatever its builder was told.
        assertFalse((cases.getValue("a statement with no evidence") as MethodGapAttestationSource).methodGapsEnumerated())
    }

    @Test
    fun `a graph that no longer binds the evidence keeps its bytes, answers no statement, and is not saved as stated`() {
        val unbound =
            listOf<(Path) -> Unit>(
                // The sidecar is gone.
                { dir -> Files.delete(dir.resolve(AnalysisCompletenessStore.FILE_NAME)) },
                // The directory binds no evidence.
                { dir -> ForwardProperties.write(dir, mapOf(ForwardProperties.COMPLETENESS_KEY to null)) },
                // The directory binds other evidence than the file it holds.
                { dir -> ForwardProperties.write(dir, mapOf(ForwardProperties.COMPLETENESS_KEY to "00".repeat(32))) })
        for ((index, damage) in unbound.withIndex()) {
            val dir = directory()
            GraphStore.save(build(DefaultGraph.Builder()), dir)
            val saved = Files.readAllBytes(dir.resolve(GraphStore.METADATA_FILE))
            unsealGraph(dir)
            damage(dir)
            loaded(dir) { loaded ->
                assertEquals(null, statement(loaded), "case $index")
                assertFalse((loaded as MethodGapAttestationSource).methodGapsEnumerated(), "case $index")
                // The inventory the graph holds is still what the file holds: reading rewrote nothing.
                assertTrue(MethodGapEnumeration.claims((loaded as FactInventorySource).factInventory()), "case $index")
            }
            assertContentEquals(saved, Files.readAllBytes(dir.resolve(GraphStore.METADATA_FILE)), "case $index")
            // A save would have to drop the statement or carry one that no longer holds: it does neither.
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                val copy = directory().resolve("graph")
                val graph = GraphStore.load(dir, mode)
                val refused = assertFailsWith<IllegalStateException>("case $index $mode") { GraphStore.save(graph, copy) }
                (graph as? Closeable)?.close()
                assertTrue("does not bind" in refused.message!!, refused.message)
                assertFalse(Files.exists(copy), "case $index $mode")
            }
        }
    }

    private val bodyGaps = FactIdentity.newBuilder().setNamespace("graphite").setName("method-body-gap").setVersion(1).build()

    /** The known gaps a loaded graph answers under its statement, as method to status and reason; null when it holds none. */
    private fun knownGaps(graph: Graph, scan: MethodMetadataScanConsumer? = null): Map<Any?, List<Any?>>? =
        FactInventories.derivedFamily(graph, bodyGaps, scan)?.let { family ->
            assertEquals(FactCoverage.FACT_COVERAGE_COMPLETE, family.coverage)
            FactInventories.rows(family, "g").associate { row ->
                assertEquals(MethodGapEnumeration.DOMAIN, ((row["enumeration"] as Map<*, *>)["key"] as Map<*, *>)["domain"])
                row["method"] to listOf(row["status"], row["reason"])
            }
        }

    @Test
    fun `a saved graph answers the known gaps of its attested domain in both load modes, and none without its statement`() {
        // Two classes whose methods the graph holds interleaved: one analysed, one that failed after a method was read.
        val kept = method("app.Failed", "kept")
        val held = listOf(analysed, kept, native, method("app.Failed", "later"), method("app.Service", "last"))
        val listed =
            AnalysisCompleteness(
                scope = AnalysisIdentity(includePackages = listOf("app")),
                artifacts = emptyMap(),
                classes =
                    mapOf(
                        "app.Service" to ClassEvidence(null, AnalysisStatus.ANALYZED),
                        "app.Failed" to ClassEvidence(null, AnalysisStatus.RESOLUTION_FAILED),
                        "other.Util" to ClassEvidence(null, AnalysisStatus.EXCLUDED_BY_SCOPE)),
                methods =
                    mapOf(
                        native.identity to MethodEvidence(AnalysisStatus.NATIVE),
                        // Listed and outside the domain: a held method of a failed class, a method of an excluded one.
                        kept.identity to MethodEvidence(AnalysisStatus.NO_BODY),
                        excluded.identity to MethodEvidence(AnalysisStatus.NATIVE)))
        val dir = directory()
        GraphStore.save(build(DefaultGraph.Builder(), listed, methods = held), dir)
        loaded(dir) { graph ->
            assertEquals(mapOf<Any?, List<Any?>>(native.identity to listOf("NATIVE", "no-analyzable-bytecode")), knownGaps(graph))
            // The lookup reads the stored method inventory in a pass the caller's cancellation ends.
            var polled = 0
            knownGaps(graph, MethodMetadataScanConsumer { polled++ })
            assertTrue(polled in 1..held.size, "$polled")
            val cancelled = MethodMetadataScanConsumer { throw InterruptedException("cancelled") }
            assertFailsWith<InterruptedException> { knownGaps(graph, cancelled) }
            // Everything the evidence lists is still read as recorded, and the statuses answer as they did.
            assertEquals(listed.methods.size, FactInventories.derivedRecordCount(graph, bodyGaps))
            assertEquals(AnalysisStatus.ANALYZED, graph.analysisStatus(analysed))
            assertEquals(AnalysisStatus.NO_BODY, graph.analysisStatus(kept))
            // A method's own record answers before its class does, as it always did: the listed method of the
            // excluded class is NATIVE, and an unlisted one of the same class is the class's status.
            assertEquals(AnalysisStatus.NATIVE, graph.analysisStatus(excluded))
            assertEquals(AnalysisStatus.EXCLUDED_BY_SCOPE, graph.analysisStatus(method("other.Util", "unlisted")))
        }
        // The same graph saved without its producer's statement, and with the statement and the evidence gone.
        val plain = directory()
        GraphStore.save(build(DefaultGraph.Builder(), listed, attested = false, methods = held), plain)
        loaded(plain) { graph -> assertNull(knownGaps(graph)) }
        unsealGraph(dir)
        Files.delete(dir.resolve(AnalysisCompletenessStore.FILE_NAME))
        loaded(dir) { graph -> assertNull(knownGaps(graph)) }
        // An attested graph whose evidence lists nothing holds the family with no record.
        val clean = directory()
        GraphStore.save(build(DefaultGraph.Builder(), listed.copy(methods = emptyMap()), methods = held), clean)
        loaded(clean) { graph -> assertEquals(emptyMap(), knownGaps(graph)) }
    }

    @Test
    fun `evidence whose payload no longer hashes authorizes nothing, though its trailer still names the binding`() {
        val dir = directory()
        GraphStore.save(build(DefaultGraph.Builder()), dir)
        unsealGraph(dir)
        // One payload byte changed; the trailer, and so the binding the statement names, is what it was.
        val sidecar = dir.resolve(AnalysisCompletenessStore.FILE_NAME)
        val bytes = Files.readAllBytes(sidecar)
        bytes[bytes.size / 2] = (bytes[bytes.size / 2] + 1).toByte()
        Files.write(sidecar, bytes)
        loaded(dir) { loaded ->
            // The graph opens and answers what does not depend on the evidence.
            assertEquals(7, (loaded.node(NodeId(1)) as IntConstant).value)
            // The statement is not served on the trailer alone: asking for it reads the evidence, which is corrupt.
            val refused = assertFailsWith<IllegalStateException> { statement(loaded) }
            assertTrue("does not match its digest" in refused.message!!, refused.message)
            assertFailsWith<IllegalStateException> { (loaded as MethodGapAttestationSource).methodGapsEnumerated() }
        }
    }

    @Test
    fun `an inventory of a later contract is refused as one, with a stale statement in it or not`() {
        val dir = directory()
        GraphStore.save(build(DefaultGraph.Builder()), dir)
        unsealGraph(dir)
        // The saved inventory, as a later contract version, with its statement now about other evidence.
        val metadata = dir.resolve(GraphStore.METADATA_FILE)
        val bytes = Files.readAllBytes(metadata)
        val graph = GraphStore.load(dir, GraphStore.LoadMode.EAGER)
        val inventory = (graph as FactInventorySource).factInventory()!!
        // 3: this build reads 1 and 2, so 3 is the first contract it does not know.
        val later = FactInventory.parseFrom(inventory).toBuilder().setContractVersion(3).build().toByteArray()
        assertEquals(inventory.size, later.size)
        val at = (0..bytes.size - inventory.size).first { start -> inventory.indices.all { bytes[start + it] == inventory[it] } }
        later.copyInto(bytes, at)
        Files.write(metadata, bytes)
        ForwardProperties.write(dir, mapOf(ForwardProperties.COMPLETENESS_KEY to "00".repeat(32)))
        for (load in listOf<(Path) -> Graph>({ GraphStore.load(it, GraphStore.LoadMode.EAGER) }, GraphStore::loadMapped)) {
            val loaded = load(dir)
            try {
                val refused = assertFailsWith<FactInventoryException> { statement(loaded) }
                assertTrue("contract version 3" in refused.message!!, refused.message)
                val refusedSave = assertFailsWith<FactInventoryException> { GraphStore.save(loaded, directory()) }
                assertTrue("contract version 3" in refusedSave.message!!, refusedSave.message)
            } finally {
                (loaded as? Closeable)?.close()
            }
        }
    }

    @Test
    fun `a statement that arrives in an inventory without its producer is refused before anything is written`() {
        val builder = DefaultGraph.Builder()
        (builder as FactInventorySink).setFactInventory(MethodGapEnumeration.attested(null, "ab".repeat(32)))
        val forged = build(builder, attested = false)
        val dir = directory().resolve("graph")
        val refused = assertFailsWith<IllegalStateException> { GraphStore.save(forged, dir) }
        assertTrue("graphite:method-gap-enumeration@1" in refused.message!!, refused.message)
        assertFalse(Files.exists(dir))
    }
}
