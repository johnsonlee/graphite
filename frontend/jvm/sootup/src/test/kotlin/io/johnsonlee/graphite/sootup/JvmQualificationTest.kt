package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.qualification.Basis
import io.johnsonlee.graphite.schema.qualification.DomainKey
import io.johnsonlee.graphite.schema.qualification.Inputs
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.Premise
import io.johnsonlee.graphite.schema.qualification.Qualification
import io.johnsonlee.graphite.schema.qualification.Resolver
import io.johnsonlee.graphite.schema.qualification.RunSource
import io.johnsonlee.graphite.schema.qualification.Support
import io.johnsonlee.graphite.schema.qualification.Target
import io.johnsonlee.graphite.schema.qualification.Work
import io.johnsonlee.graphite.sootup.testfixture.minimalAndroidSdk
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

internal class JvmQualificationTest {
    private val foreign = FactDefinition(DefinitionId("fixture.other", "Observation", "1"), "Unrelated extension observation", emptyMap())

    @Test fun realJarAndApkBindTheActualProducerRunWithoutQualifyingOtherObservers() {
        val keep = System.getenv("GRAPHITE_SOOTUP_QUALIFICATION_FIXTURES")?.let(Path::of)
        val root = if (keep == null) Files.createTempDirectory("jvm-qualification") else Files.createTempDirectory(keep, "capture-")
        val sdk = minimalAndroidSdk("qualified-sdk")
        try {
            for ((format, property) in listOf("jvm-classfile" to "java", "dex" to "android")) {
                val artifact = Path.of(requireNotNull(System.getProperty("frontend.correctness.$property")))
                val graph = root.resolve(property)
                val loader = JavaProjectLoader(LoaderConfig(includePackages = listOf("fixture.frontend.$property"), androidSdk = sdk))
                GraphStore.newFactSession().use { session ->
                    session.addRun(RunProvenance(producer = "other-analyzer"))
                    session.declare(foreign)
                    session.expect(foreign.id, 1u)
                    session.emit(FactRecord(RecordRef(session.scope, foreign.id, "prior"), emptyMap()))
                    session.claim(CoverageClaim(session.scope, foreign.id, "other analyzer", emptyMap(), FactCoverage.Unknown))
                    GraphStore.save(loader.loadFacts(artifact, session, "test-build"), session, graph)
                }
                GraphStore.openDataset(graph).use { snapshot -> verify(assertNotNull(snapshot.facts), format) }
            }
        } finally {
            sdk.toFile().deleteRecursively()
            if (keep == null) root.toFile().deleteRecursively()
        }
    }

    private fun verify(data: FactDataset, format: String) {
        val records = data.inventory.flatMap { data.records(it.definition.id).toList() }
        val refs = records.map { it.reference }.toSet()
        val resolver = object : Resolver {
            override fun hasRecord(reference: RecordRef) = reference in refs
            override fun hasNode(scope: String, id: UInt) = false
        }
        val inventory = assertNotNull(data.qualification)
        val items = data.qualificationItems().toList()
        assertEquals(inventory.counts.total(), items.size.toULong())
        val q = Qualification.compile(Inputs(data.scope, FactRegistry(data.inventory.map { it.definition }),
            data.runs, data.coverage.toList(), resolver), items.asSequence(), Work())
        val run = items.filterIsInstance<Item.Run>().single()
        assertEquals(RunSource.LegacyIndex(1u), run.source)
        assertEquals("graphite-sootup", data.runs[1].producer)
        val evidence = items.filterIsInstance<Item.Evidence>().associateBy { it.id }
        val families = items.filterIsInstance<Item.Assignment>()
        assertTrue(families.all { it.target is Target.Family })
        val context = records.single { it.reference.definition == jvmResolutionContextId }
        val inputs = (context.roles.getValue("inputs") as FactValue.ListValue).values.map { (it as FactValue.Ref).reference }
        val effective = q.qualifyRecord(context.reference, Work())
        assertEquals(Support.GROUNDED, effective.support)
        val ordered = evidence.getValue(effective.bases.single().id).source as Basis.Derived
        assertEquals("ordered-resolution-inputs", ordered.rule.name)
        assertEquals(inputs.map(Premise::Record), ordered.premises.filterIsInstance<Premise.Record>())
        val anchor = assertNotNull(q.domainId(DomainKey.Record(context.reference)))
        for (claim in items.filterIsInstance<Item.Claim>()) {
            val historical = data.coverage.elementAt(assertNotNull(claim.legacyIndex).toInt())
            assertEquals(historical.domain, claim.legacyDomain)
            assertEquals(historical.definition, claim.definition)
            assertEquals(historical.coverage, q.effectiveCoverage(claim.definition, anchor, claim.conditions, Work()).state)
        }
        assertTrue(records.any { it.roles["header_format"] == FactValue.Text(format) })
        for (d in listOf(JvmDeclarations.input, JvmDeclarations.clazz, JvmDeclarations.method)) {
            val first = records.first { it.reference.definition == d.id }.reference
            val direct = evidence.getValue(q.qualifyRecord(first, Work()).bases.single().id).source as Basis.Direct
            assertEquals(run.id, direct.run.id)
        }
        assertEquals(Support.UNKNOWN, q.qualifyRecord(RecordRef(data.scope, foreign.id, "prior"), Work()).support)
    }
}
