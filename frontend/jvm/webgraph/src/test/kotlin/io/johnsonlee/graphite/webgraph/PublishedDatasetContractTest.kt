package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FamilyInventory
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.projection.PublishedProjection
import io.johnsonlee.graphite.schema.projection.BindingApplicability
import io.johnsonlee.graphite.schema.projection.ProjectionApplicability
import io.johnsonlee.graphite.schema.qualification.Basis
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.Key
import io.johnsonlee.graphite.schema.qualification.Locator
import io.johnsonlee.graphite.schema.qualification.Premise
import io.johnsonlee.graphite.schema.qualification.QualificationCounts
import io.johnsonlee.graphite.schema.qualification.QualificationInventory
import io.johnsonlee.graphite.schema.qualification.RunSource
import io.johnsonlee.graphite.schema.qualification.Subject
import io.johnsonlee.graphite.schema.qualification.TypedRoles
import java.io.IOException
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class PublishedDatasetContractTest {
    private val base = V3Fixture.dataset()
    private val family = base.inventory.single().definition
    private val details = TypedRoles(family.id, mapOf("text" to FactValue.Text("location")))

    @Test
    fun unknownQualificationVariantsAndAssignmentModesAreExplicitlyRejected() {
        val unknown = """{"kind":"future"}"""
        val direct = """{"kind":"direct","run":{"scope":"s","id":"r"},"locator":{"subject":$unknown}}"""
        val rule = """{"namespace":"n","name":"rule","version":"1"}"""
        val derived = """{"kind":"derived","rule":$rule,"premises":[$unknown]}"""
        for ((type, wire) in listOf("item" to unknown,
            "run" to """{"kind":"run","id":"r","source":$unknown}""",
            "basis" to """{"kind":"basis","id":"b","source":$unknown}""",
            "subject" to """{"kind":"basis","id":"b","source":$direct}""",
            "premise" to """{"kind":"basis","id":"b","source":$derived}""",
            "domain" to """{"kind":"domain","id":"d","key":$unknown}""",
            "target" to """{"kind":"assignment","target":$unknown}""")) {
            val failure = assertFailsWith<IllegalArgumentException> { FactTransportCodec.qualificationItem(wire.toByteArray()) }
            assertEquals("Unknown qualification $type: future", failure.message)
        }
        val assignment = """{"kind":"assignment","target":{"kind":"scope"},"mode":"future","bases":[]}"""
        assertEquals("Unknown qualification assignment mode: future", assertFailsWith<IllegalArgumentException> {
            FactTransportCodec.qualificationItem(assignment.toByteArray())
        }.message)
    }

    @Test
    fun catalogVersionAndApplicabilityDiscriminatorsMustDescribeTheirActualCapabilities() {
        val root = Files.createTempDirectory("catalog-capability")
        try {
            val path = root.resolve("source")
            V3Fixture.write(path)
            val catalog = FactJson.read(Files.readAllBytes(path.resolve(FACT_CATALOG))).asJsonObject
            val spec = catalog.field("spec").asJsonObject
            val status = spec.field(APPLICABILITY).asJsonArray.single().asJsonObject.field("bindings").asJsonObject
                .field("acme-request").asJsonObject
            status.addProperty("status", "unexpected")
            assertEquals("Unknown projection applicability status: unexpected", assertFailsWith<IllegalArgumentException> {
                FactTransportCodec.spec(spec.toString().toByteArray())
            }.message)
            status.addProperty("status", "applicable")
            status.remove("reason")
            assertEquals(BindingApplicability.Applicable,
                FactTransportCodec.spec(spec.toString().toByteArray()).projectionApplicability.single().bindings.values.single())
            catalog.addProperty("version", 2)
            val bytes = catalog.toString().toByteArray()
            Files.write(path.resolve(FACT_CATALOG), bytes)
            Files.writeString(path.resolve(FACT_CATALOG_SEAL), factDigest().digest(bytes).factHex() + "\n")
            // A valid physical seal must not mask the incompatible catalogue capability version.
            GraphManifest.write(path)
            assertTrue(GraphStore.verify(path).isEmpty())
            assertFailsWith<UnsupportedOperationException> { GraphStore.openDataset(path).close() }
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun directAndDerivedBasesResolveOnlyExistingRunsSubjectsAndCoverageInPinnedDependencies() {
        val root = Files.createTempDirectory("external-support")
        try {
            V3Fixture.write(root.resolve("upstream"))
            GraphStore.openDataset(root.resolve("upstream")).use { upstream ->
                val external = requireNotNull(upstream.facts)
                val anchor = FactValue.NodeRef(external.baseBinding, 0u)
                val row = RecordRef(external.scope, family.id, "direct")
                val run = Key(external.scope, "run-a")
                val claim = Key(external.scope, "scope-complete")
                val bases = listOf(Item.Evidence("node", Basis.Direct(run, Locator(Subject.Node(anchor), details))),
                    Item.Evidence("row", Basis.Direct(run, Locator(Subject.Record(row), details))),
                    Item.Evidence("derived", Basis.Derived(family.id, listOf(Premise.Coverage(claim)), details, run)))
                val data = object : FactDataset by base {
                    override val scope = "child"
                    override val inventory = listOf(FamilyInventory(family, 0u))
                    override val projections = emptyList<PublishedProjection>()
                    override val projectionApplicability = emptyList<ProjectionApplicability>()
                    override val qualification = QualificationInventory(1u, QualificationCounts(bases = 3u))
                    override val dependencies = listOf(requireNotNull(upstream.snapshot))
                    override fun records(family: DefinitionId) = emptySequence<FactRecord>()
                    override fun qualificationItems() = bases.asSequence()
                }
                val target = root.resolve("derived")
                GraphStore.save(V3Fixture.graph, data, target, producerNodeScope = data.baseBinding, dependencies = listOf(upstream))
                GraphStore.openDataset(target, dependencies = listOf(upstream)).use { saved ->
                    assertEquals(bases, requireNotNull(saved.facts).qualificationItems().toList())
                }
            }
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun sessionBindsPublishedPlansAndCanonicalizesUnindexedCoverageAcrossProducerOrders() {
        fun build(reverse: Boolean) = GraphStore.newFactSession().use { sink ->
            sink.declare(family)
            val future = base.projections.single()
            val projection = future.copy(bindings = future.bindings.map {
                it.copy(plan = it.plan.copy(parameters = FactValue.NodeRef(sink.nodeScope, 0u)))
            })
            sink.publishProjection(projection)
            val statement = ProjectionApplicability(projection.id, sink.scope,
                projection.bindings.associate { it.id to BindingApplicability.Inapplicable("other frontend") })
            assertFailsWith<IllegalArgumentException> { sink.declareApplicability(statement.copy(scope = "foreign")) }
            sink.declareApplicability(statement)
            val order = if (reverse) listOf("b", "a") else listOf("a", "b")
            order.forEach { sink.claim(CoverageClaim(sink.scope, family.id, it, emptyMap())) }
            val binding = "sha256:" + "01".repeat(32)
            val saved = sink.finish(binding)
            assertEquals(saved.scope, saved.projectionApplicability.single().scope)
            assertEquals(FactValue.NodeRef(binding, 0u), saved.projections.single().bindings.single().plan.parameters)
            saved.scope
        }
        assertEquals(build(true), build(false))
    }

    @Test
    fun aQualificationSpoolWriteFailureAbortsTheSessionAndRemovesItsPrivateOutput() {
        val root = Files.createTempDirectory("failed-qualification-spool")
        SpoolingFactBuildSession(root).use { sink ->
            sink.declareQualification(QualificationInventory(1u, QualificationCounts(runs = 1u)))
            // Inject a closed file descriptor without closing the session, as with an underlying write failure.
            val field = sink.javaClass.getDeclaredField("qualifications").apply { isAccessible = true }
            (field.get(sink) as QualificationSubmission).close()
            val large = RunProvenance(producer = "x".repeat(32 * 1024))
            assertFailsWith<IOException> { sink.qualify(Item.Run("r", RunSource.Inline(large))) }
            assertTrue(Files.notExists(root))
            assertFailsWith<IllegalStateException> { sink.addRun(large) }
        }
    }
}
