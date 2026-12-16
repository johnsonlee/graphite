package io.johnsonlee.graphite.graph

/**
 * A graph whose producer states that it applies the rule [AnalysisCompleteness.methods] describes: among the methods the graph
 * holds whose class is [AnalysisStatus.ANALYZED], every one whose status is not is listed there. The statement is the
 * producer's, about the evidence the graph carries; evidence alone does not make it, since another producer may write evidence
 * without applying the rule. It changes no answer of [AnalysisCompleteness.statusOf] or [Graph.analysisStatus].
 *
 * It is a capability beside [Graph], carried by the graph and not by the evidence value, so copying or rebuilding an
 * [AnalysisCompleteness] can neither lose nor forge it.
 */
interface MethodGapAttestationSource {
    /** Whether the producer made the statement for the evidence this graph carries; false for a graph without evidence. */
    fun methodGapsEnumerated(): Boolean
}

/**
 * A graph builder that can keep that statement for the graph it builds. Like [FactInventorySink] it is beside
 * [FullGraphBuilder], not a part of it: a builder written before it existed builds a graph that makes no statement.
 */
interface MethodGapAttestationSink {
    /** Record that the producer applies the rule to the evidence it gives this builder. */
    fun attestMethodGaps()
}
