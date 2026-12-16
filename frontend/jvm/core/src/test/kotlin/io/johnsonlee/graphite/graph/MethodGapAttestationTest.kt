package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.input.AnalysisIdentity
import java.io.Closeable
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class MethodGapAttestationTest {
    private val evidence = AnalysisCompleteness(AnalysisIdentity(), emptyMap(), emptyMap(), emptyMap())

    private fun built(builder: FullGraphBuilder, attested: Boolean, recorded: Boolean): Boolean {
        if (recorded) builder.setAnalysisCompleteness(evidence)
        if (attested) (builder as MethodGapAttestationSink).attestMethodGaps()
        val graph = builder.build()
        return try {
            (graph as MethodGapAttestationSource).methodGapsEnumerated()
        } finally {
            (graph as? Closeable)?.close()
        }
    }

    @Test
    fun `a built graph makes the statement only when its producer made it about evidence the graph carries`() {
        for (builder in listOf<() -> FullGraphBuilder>({ DefaultGraph.Builder() }, { MmapGraphBuilder() })) {
            assertTrue(built(builder(), attested = true, recorded = true))
            // Evidence alone states nothing: another producer may have written it without applying the rule.
            assertFalse(built(builder(), attested = false, recorded = true))
            // A statement about evidence the graph does not carry is none.
            assertFalse(built(builder(), attested = true, recorded = false))
            assertFalse(built(builder(), attested = false, recorded = false))
        }
    }

    @Test
    fun `the statement survives a copy of the evidence value, which neither holds nor loses it`() {
        val builder = DefaultGraph.Builder()
        builder.setAnalysisCompleteness(evidence.copy(methods = mapOf("a.B.c()V" to MethodEvidence(AnalysisStatus.NATIVE))))
        builder.attestMethodGaps()
        assertTrue((builder.build() as MethodGapAttestationSource).methodGapsEnumerated())
    }
}
