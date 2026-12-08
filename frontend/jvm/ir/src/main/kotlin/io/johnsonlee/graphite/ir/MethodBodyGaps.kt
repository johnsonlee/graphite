package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphWorkBatchConsumer
import io.johnsonlee.graphite.graph.MethodMetadataScanConsumer
import io.johnsonlee.graphite.graph.MethodPattern
import io.johnsonlee.graphite.graph.methods
import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactField
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactRecordRef
import io.johnsonlee.graphite.ir.v1.FactValue

/**
 * The derived family `graphite:method-body-gap@1` (`backend/storage/schema/fact-definitions.txt`): the known method-body
 * gaps of the domain a graph's producer statement names (`graphite:method-gap-enumeration@1`, [MethodGapEnumeration]).
 *
 * Only a graph that answers that statement holds the family: without it the listed method exceptions are the producer's
 * record and bound nothing. A listed method is in the family only when its membership of the domain is shown, by the
 * graph's method inventory holding it and the evidence recording its class as `ANALYZED`; a listed method of an excluded,
 * unexpanded or failed class, or one the graph does not hold, is left to `method-analysis-gap` and stays outside the
 * claim. Coverage is the statement's, and each record refers to the statement's record. Nothing here says which calls or
 * dataflow of a body the graph holds, or anything of callers. The Rust reader derives the same (`graph.rs`, `fact_family`).
 */
internal object MethodBodyGaps {
    /**
     * The family, or null for a graph that does not answer the statement. [scan] is polled as the inventory is read, so
     * the caller's cancellation ends the lookup as it ends any method scan, whichever way the storage answers it; like
     * any method scan it charges no graph work.
     */
    fun of(graph: Graph, scan: MethodMetadataScanConsumer?, work: GraphWorkBatchConsumer?): FactFamily? {
        val evidence = graph.analysisCompleteness()?.takeIf { attested(graph, work) } ?: return null
        val records =
            inDomain(graph, evidence, scan).map { identity ->
                val status = evidence.methods.getValue(identity).status.name
                // A status the definition does not map is an error, never a guess.
                val reason =
                    METHOD_BODY_GAP_REASON[status]
                        ?: throw FactInventoryException(
                            "Method $identity has status $status, which graphite:method-body-gap@1 does not classify")
                FactRecord.newBuilder()
                    .addFields(field(0, string(identity)))
                    .addFields(field(1, string(status)))
                    .addFields(field(2, string(reason)))
                    .addFields(field(METHOD_BODY_GAP_ROLES.lastIndex, STATEMENT))
                    .build()
            }
        return FactFamily.newBuilder()
            .setIdentity(METHOD_BODY_GAP_IDENTITY)
            .setCoverage(FactCoverage.FACT_COVERAGE_COMPLETE)
            .addAllDependencies(FactRecordReferences.dependencies(METHOD_BODY_GAP_ROLES))
            .addAllRoles(METHOD_BODY_GAP_ROLES)
            .addAllRecords(records)
            .build()
    }

    /** No more than the listed methods are built, and fewer when some are outside the domain. */
    fun size(graph: Graph): Int = graph.analysisCompleteness()?.methods.orEmpty().size

    /** Whether [graph] answers its producer's statement, as `facts()` would. */
    private fun attested(graph: Graph, work: GraphWorkBatchConsumer?): Boolean =
        FactInventories.storedFamilies(graph, work).any { it.identity == METHOD_GAP_ENUMERATION_IDENTITY }

    /**
     * The listed methods that are in the statement's domain, in identity order: the evidence records the method's class
     * as analysed, and the graph's method inventory holds the method. The inventory is read in one pass at most, and not
     * at all when no listed method is of an analysed class; a method whose class is not one of theirs costs one lookup, and
     * the pass ends when every candidate is found. An identity is `class.name(descriptor)return`, and a method name holds
     * no `.`.
     */
    private fun inDomain(graph: Graph, evidence: AnalysisCompleteness, scan: MethodMetadataScanConsumer?): Set<String> {
        val candidates = HashMap<String, MutableSet<String>>()
        for (identity in evidence.methods.keys) {
            val owner = identity.substringBefore('(').substringBeforeLast('.', "")
            if (evidence.classStatus(owner) == AnalysisStatus.ANALYZED) candidates.getOrPut(owner, ::HashSet).add(identity)
        }
        val held = sortedSetOf<String>()
        val wanted = candidates.values.sumOf { it.size }
        if (wanted == 0) return held
        val every = MethodPattern()
        for (method in if (scan == null) graph.methods(every) else graph.methods(every, scan)) {
            // The identity is spelled only for a method of a class that has a candidate.
            val identity = candidates[method.declaringClass.className]?.let { listed -> method.identity.takeIf(listed::contains) }
            if (identity != null && held.add(identity) && held.size == wanted) break
        }
        return held
    }

    /** The reference every record holds: the statement's one record, by its key. */
    private val STATEMENT: FactValue =
        FactValue.newBuilder().setRecordRefValue(FactRecordRef.newBuilder().addKey(string(MethodGapEnumeration.DOMAIN))).build()

    private fun string(text: String): FactValue = FactValue.newBuilder().setStringValue(text).build()

    private fun field(role: Int, value: FactValue): FactField = FactField.newBuilder().setRole(role).setValue(value).build()
}
