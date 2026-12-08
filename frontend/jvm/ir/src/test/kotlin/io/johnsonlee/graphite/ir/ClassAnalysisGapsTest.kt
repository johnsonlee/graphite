package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.ClassEvidence
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.ir.v1.FactCoverage
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/**
 * `graphite:class-analysis-gap@1`: the classes the completeness evidence records as anything but analysed. A class no
 * call names (a JavaScript artifact that did not parse) is on record nowhere else a query reaches. Three answers are kept
 * apart: no evidence (the definition is not held), evidence without an exception (held, no record), and the exceptions.
 */
class ClassAnalysisGapsTest {
    private fun graph(vararg classes: Pair<String, AnalysisStatus>): Graph {
        val recorded = classes.associate { (name, status) -> name to ClassEvidence(null, status) }
        return DefaultGraph.Builder()
            .setAnalysisCompleteness(AnalysisCompleteness(AnalysisIdentity(), emptyMap(), recorded, emptyMap()))
            .build()
    }

    private fun rows(graph: Graph): List<Pair<String, String>> =
        FactInventories.derivedFamily(graph, CLASS_ANALYSIS_GAP_IDENTITY)!!.recordsList.map {
            it.getFields(0).value.stringValue to it.getFields(1).value.stringValue
        }

    @Test
    fun `the recorded exceptions are listed in class order with the status as recorded, and analysed classes are not`() {
        val graph =
            graph(
                "ok.js" to AnalysisStatus.ANALYZED,
                "lib.Skipped" to AnalysisStatus.EXCLUDED_BY_SCOPE,
                "broken.js" to AnalysisStatus.RESOLUTION_FAILED,
                "lib.Late" to AnalysisStatus.NOT_EXPANDED)
        assertEquals(
            listOf("broken.js" to "RESOLUTION_FAILED", "lib.Late" to "NOT_EXPANDED", "lib.Skipped" to "EXCLUDED_BY_SCOPE"),
            rows(graph))
        val family = FactInventories.derivedFamily(graph, CLASS_ANALYSIS_GAP_IDENTITY)!!
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, family.coverage)
        // The count given before building is the number of recorded classes, each of which is looked at.
        assertEquals(4, FactInventories.derivedRecordCount(graph, CLASS_ANALYSIS_GAP_IDENTITY))
    }

    @Test
    fun `evidence without an exception holds the definition with no record, and a graph without evidence does not hold it`() {
        val analysed = graph("ok.js" to AnalysisStatus.ANALYZED)
        assertEquals(emptyList(), rows(analysed))
        assertEquals(
            FactCoverage.FACT_COVERAGE_UNKNOWN,
            FactInventories.derivedFamily(analysed, CLASS_ANALYSIS_GAP_IDENTITY)!!.coverage)
        val bare = DefaultGraph.Builder().build()
        assertNull(FactInventories.derivedFamily(bare, CLASS_ANALYSIS_GAP_IDENTITY))
        assertEquals(0, FactInventories.derivedRecordCount(bare, CLASS_ANALYSIS_GAP_IDENTITY))
    }

    @Test
    fun `the pass polls the caller once per recorded class and stops when the caller does`() {
        val graph = graph("a" to AnalysisStatus.ANALYZED, "b" to AnalysisStatus.ANALYZED, "c" to AnalysisStatus.RESOLUTION_FAILED)
        var polls = 0
        FactInventories.derivedFamily(graph, CLASS_ANALYSIS_GAP_IDENTITY) { polls++ }
        assertEquals(3, polls)
        val stopped =
            runCatching { FactInventories.derivedFamily(graph, CLASS_ANALYSIS_GAP_IDENTITY) { throw IllegalStateException("cancelled") } }
        assertEquals("cancelled", stopped.exceptionOrNull()?.message)
    }
}
