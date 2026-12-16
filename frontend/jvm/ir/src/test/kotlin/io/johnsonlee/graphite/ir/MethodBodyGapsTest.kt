package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.ClassEvidence
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MethodEvidence
import io.johnsonlee.graphite.graph.MethodMetadataScanConsumer
import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactType
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * `graphite:method-body-gap@1`: the known method-body gaps of the domain a graph's producer statement names. The family
 * exists only where the statement is answered, lists only the gaps whose membership of the domain is shown, classifies
 * each by its recorded status and no further, and claims nothing of a class outside the domain or of callers. The Rust
 * reader's test of the same name (`facts_tests.rs`) holds its reader to the same.
 */
class MethodBodyGapsTest {
    private fun method(owner: String, name: String, returns: String = "void") =
        MethodDescriptor(TypeDescriptor(owner), name, emptyList(), TypeDescriptor(returns))

    private val read = method("app.Service", "read")
    private val gaps =
        linkedMapOf(
            method("app.Service", "now") to AnalysisStatus.NATIVE,
            method("app.Service", "big") to AnalysisStatus.ANALYZED_WITHOUT_CONTROL_FLOW,
            method("app.Service", "broken") to AnalysisStatus.RESOLUTION_FAILED,
            method("app.Service", "heavy") to AnalysisStatus.INCOMPLETE,
            method("app.Shape", "area") to AnalysisStatus.ABSTRACT,
            method("app.Hollow", "stub") to AnalysisStatus.NO_BODY)

    /** Listed, and outside the domain: a class that failed, one the scope excluded, and a method the graph does not hold. */
    private val failed = method("app.Failed", "kept")
    private val dropped = method("other.Dropped", "gone")
    private val unheld = method("app.Service", "unconvertible")

    private val classes =
        mapOf(
            "app.Service" to AnalysisStatus.ANALYZED,
            "app.Shape" to AnalysisStatus.ANALYZED,
            "app.Hollow" to AnalysisStatus.ANALYZED,
            "app.Failed" to AnalysisStatus.RESOLUTION_FAILED,
            "other.Dropped" to AnalysisStatus.EXCLUDED_BY_SCOPE)

    private fun graph(
        listed: Map<MethodDescriptor, AnalysisStatus>,
        attested: Boolean = true,
        held: List<MethodDescriptor> = listOf(read) + gaps.keys + failed
    ): Graph {
        val builder = DefaultGraph.Builder()
        held.forEach(builder::addMethod)
        builder.setAnalysisCompleteness(
            AnalysisCompleteness(
                scope = AnalysisIdentity(includePackages = listOf("app")),
                artifacts = emptyMap(),
                classes = classes.mapValues { (_, status) -> ClassEvidence(null, status) },
                methods = listed.entries.associate { (method, status) -> method.identity to MethodEvidence(status) }))
        if (attested) builder.setFactInventory(MethodGapEnumeration.attested(null, "ab".repeat(32)))
        return builder.build()
    }

    private val outside =
        mapOf(failed to AnalysisStatus.NO_BODY, dropped to AnalysisStatus.NATIVE, unheld to AnalysisStatus.RESOLUTION_FAILED)

    @Test
    fun `the gaps of the attested domain are listed with their status, a stated reason and the statement they stand under`() {
        val family = FactInventories.derivedFamily(graph(gaps + outside), METHOD_BODY_GAP_IDENTITY)!!
        // The statement's coverage: within the domain the list is every method whose status is not ANALYZED.
        assertEquals(FactCoverage.FACT_COVERAGE_COMPLETE, family.coverage)
        assertEquals(listOf(METHOD_GAP_ENUMERATION_IDENTITY), family.dependenciesList)
        assertEquals(METHOD_BODY_GAP_ROLES, family.rolesList)
        val reference = family.getRoles(family.rolesCount - 1)
        assertEquals(
            listOf("enumeration", FactType.FACT_TYPE_RECORD_REF, true),
            listOf(reference.name, reference.type, reference.isRequired))
        assertEquals(METHOD_GAP_ENUMERATION_IDENTITY, reference.target)
        val statement =
            mapOf(
                "target" to mapOf("namespace" to "graphite", "name" to "method-gap-enumeration", "version" to 1L),
                "key" to mapOf("domain" to MethodGapEnumeration.DOMAIN))
        // In identity order. Each reason is what the status is defined to mean and no more: three statuses have no
        // bytecode of their own to read, one body was not read, one was read in part, one lacks only its branch scopes.
        assertEquals(
            listOf(
                listOf("app.Hollow.stub()V", "NO_BODY", "no-analyzable-bytecode"),
                listOf("app.Service.big()V", "ANALYZED_WITHOUT_CONTROL_FLOW", "control-flow-omitted"),
                listOf("app.Service.broken()V", "RESOLUTION_FAILED", "body-not-read"),
                listOf("app.Service.heavy()V", "INCOMPLETE", "body-partly-read"),
                listOf("app.Service.now()V", "NATIVE", "no-analyzable-bytecode"),
                listOf("app.Shape.area()V", "ABSTRACT", "no-analyzable-bytecode")),
            FactInventories.rows(family, "g").map { listOf(it["method"], it["status"], it["reason"]) })
        assertTrue(FactInventories.rows(family, "g").all { it["enumeration"] == statement && it.keys.size == family.rolesCount })
        // A listed method of a failed or excluded class, and one the graph does not hold, are outside the claim: they
        // stay in the recorded list, where nothing bounds them.
        val recorded = FactInventories.rows(FactInventories.derivedFamily(graph(gaps + outside), METHOD_ANALYSIS_GAP_IDENTITY)!!, "g")
        assertEquals(gaps.size + outside.size, recorded.size)
        assertEquals(listOf("method", "status"), recorded.first().keys.toList())
        // Every status a method record can carry but ANALYZED has a reason, and no reason calls a body complete.
        val carried = AnalysisStatus.entries.filter { runCatching { MethodEvidence(it) }.isSuccess } - AnalysisStatus.ANALYZED
        assertEquals(carried.map { it.name }.toSet(), METHOD_BODY_GAP_REASON.keys)
        assertTrue(METHOD_BODY_GAP_REASON.values.none { "complete" in it })
    }

    @Test
    fun `an analyzed method listed as a gap contradicts the producer statement`() {
        val contradictory = graph(mapOf(read to AnalysisStatus.ANALYZED))
        val failure = assertFailsWith<FactInventoryException> {
            FactInventories.derivedFamily(contradictory, METHOD_BODY_GAP_IDENTITY)
        }
        assertEquals(
            "Method ${read.identity} has status ANALYZED, which graphite:method-body-gap@1 does not classify",
            failure.message)
    }

    @Test
    fun `a graph that answers the statement and lists no gap in the domain holds the family with no record`() {
        for (listed in listOf(emptyMap(), outside)) {
            val family = FactInventories.derivedFamily(graph(listed), METHOD_BODY_GAP_IDENTITY)!!
            assertEquals(FactCoverage.FACT_COVERAGE_COMPLETE, family.coverage)
            assertEquals(0, family.recordsCount)
        }
        // What is charged before the family is built is an upper bound: the listed methods.
        assertEquals(outside.size, FactInventories.derivedRecordCount(graph(outside), METHOD_BODY_GAP_IDENTITY))
    }

    @Test
    fun `a graph that does not answer the statement does not hold the family, whatever its evidence lists`() {
        val unattested = graph(gaps, attested = false)
        assertNull(FactInventories.derivedFamily(unattested, METHOD_BODY_GAP_IDENTITY))
        assertTrue(FactInventories.families(unattested).none { it.identity == METHOD_BODY_GAP_IDENTITY })
        // Its recorded gaps are still there to read, under unknown coverage, as before.
        val recorded = FactInventories.derivedFamily(unattested, METHOD_ANALYSIS_GAP_IDENTITY)!!
        assertEquals(gaps.size, recorded.recordsCount)
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, recorded.coverage)
        // A graph without evidence at all, and the definition itself, which is stated whether or not a graph holds it.
        assertNull(FactInventories.derivedFamily(DefaultGraph.Builder().build(), METHOD_BODY_GAP_IDENTITY))
        assertEquals(0, FactInventories.derivedRecordCount(DefaultGraph.Builder().build(), METHOD_BODY_GAP_IDENTITY))
        assertEquals(
            FactDefinition(METHOD_BODY_GAP_ROLES, listOf(METHOD_GAP_ENUMERATION_IDENTITY)),
            FactDefinitions.of(unattested, METHOD_BODY_GAP_IDENTITY))
        assertTrue(METHOD_BODY_GAP_IDENTITY in DERIVED_IDENTITIES)
    }

    @Test
    fun `the method inventory is read in one cancellable pass, and not at all without a candidate`() {
        var polled = 0
        val counting = MethodMetadataScanConsumer { polled++ }
        // No listed method of an analysed class: nothing is asked of the inventory.
        FactInventories.derivedFamily(graph(outside - unheld), METHOD_BODY_GAP_IDENTITY, counting)
        assertEquals(0, polled)
        // One pass, however many classes the candidates are of, ended when the last candidate is found.
        val held = listOf(read) + gaps.keys + failed
        val family = FactInventories.derivedFamily(graph(gaps, held = held), METHOD_BODY_GAP_IDENTITY, counting)!!
        assertEquals(gaps.size, family.recordsCount)
        assertTrue(polled in 1..held.size, "$polled")
        // A candidate the inventory does not hold is looked for to the end, once.
        polled = 0
        val absent = graph(gaps + (unheld to AnalysisStatus.NATIVE))
        assertEquals(gaps.size, FactInventories.derivedFamily(absent, METHOD_BODY_GAP_IDENTITY, counting)!!.recordsCount)
        assertEquals(held.size, polled)
        // A cancelled caller ends the pass where it stands.
        var allowed = 2
        val cancelled = MethodMetadataScanConsumer { if (allowed-- == 0) throw InterruptedException("cancelled") }
        assertFailsWith<InterruptedException> { FactInventories.derivedFamily(graph(gaps), METHOD_BODY_GAP_IDENTITY, cancelled) }
    }
}
