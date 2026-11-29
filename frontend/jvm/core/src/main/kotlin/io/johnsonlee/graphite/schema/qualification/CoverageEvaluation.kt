package io.johnsonlee.graphite.schema.qualification

import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage

internal class CoverageEvaluation(private val q: Qualification, private val work: Work) {
    private val nearest = mutableListOf<Pair<Key, FactCoverage>>()
    private var nearestDepth = 0
    private val exceptions = mutableListOf<Key>()
    private val overlaps = mutableListOf<Key>()

    fun evaluate(family: DefinitionId, domain: String, conditions: Map<String, String>): EffectiveCoverage {
        if (domain in q.domains) {
            val query = lineage(domain)
            for ((_, claim) in q.claims) {
                work.tick()
                if (claim.definition == family && claim.conditions == conditions) consider(claim, query)
            }
        }
        val gaps = sortedSetOf(wireOrder)
        val kinds = nearest.map { (_, state) ->
            if (state is FactCoverage.Partial) state.gaps.forEach { work.tick(); gaps += it }
            state.javaClass
        }.toSet()
        val applicable = nearest.map { it.first }
        val conflicts = if (kinds.size > 1) applicable else emptyList()
        val state = when {
            kinds.size != 1 -> FactCoverage.Unknown
            nearest.first().second is FactCoverage.Partial -> FactCoverage.Partial(gaps.toList())
            nearest.first().second == FactCoverage.Complete && (exceptions.isNotEmpty() || overlaps.isNotEmpty()) ->
                FactCoverage.Partial(listOf("qualification domain exceptions"))
            else -> nearest.first().second
        }
        return EffectiveCoverage(state, applicable, conflicts, exceptions, overlaps)
    }
    private fun consider(c: Item.Claim, query: List<String>) {
        val other = lineage(c.domain)
        var common = 0
        while (common < minOf(query.size, other.size)) {
            work.tick()
            if (query[common] != other[common]) break
            common++
        }
        val overlap = common < query.size && common < other.size
        if (overlap && disjoint(query[common], other[common])) return
        val key = q.local(c.id)
        val state = if (c.legacyIndex != null || Evidence(q, work).claim(key) == Support.GROUNDED) c.coverage else FactCoverage.Unknown
        if (common == other.size) {
            if (other.size > nearestDepth) { nearest.clear(); nearestDepth = other.size }
            if (other.size == nearestDepth) nearest += key to state
        } else if (state != FactCoverage.Complete) {
            if (overlap) overlaps += key else exceptions += key
        }
    }
    private fun disjoint(left: String, right: String): Boolean {
        val a = q.domains.getValue(left).split
        val b = q.domains.getValue(right).split
        return a != null && b != null && a.dimension == b.dimension && a.branch != b.branch
    }
    private fun lineage(id: String): List<String> {
        val path = mutableListOf<String>()
        var current: String? = id
        while (current != null) {
            work.tick()
            path += current
            current = q.domains.getValue(current).parent
        }
        path.reverse()
        return path
    }
}
