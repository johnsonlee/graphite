package io.johnsonlee.graphite.schema.qualification

import io.johnsonlee.graphite.schema.MAX_TYPE_DEPTH
import io.johnsonlee.graphite.schema.RecordRef

internal class Evidence(private val q: Qualification, private val work: Work) {
    private val path = mutableSetOf<Visit>()
    private val inputs get() = q.inputs
    private sealed interface Visit {
        data class Record(val reference: RecordRef) : Visit
        data class Basis(val key: Key) : Visit
        data class Claim(val key: Key) : Visit
    }
    private fun layers(r: RecordRef): List<Item.Assignment> {
        require(r.scope == inputs.scope) { "Record belongs to another qualification snapshot" }
        q.record(r)
        val targets = mutableListOf(Target.Scope, Target.Family(r.definition))
        q.members[r]?.let { targets += Target.Batch(it) }
        targets += Target.Record(r)
        return targets.mapNotNull { work.tick(); q.assignments[it] }
    }
    private fun effective(layers: List<Item.Assignment>): Set<Key> {
        val keys = sortedSetOf(compareBy<Key, String>(wireOrder) { it.scope }.thenBy(wireOrder) { it.id })
        for (layer in layers) {
            if (layer.mode == Mode.REPLACE) keys.clear()
            for (k in layer.bases) { work.tick(); keys += k }
        }
        return keys
    }
    fun record(r: RecordRef): EffectiveEvidence {
        val layers = layers(r)
        val keys = effective(layers)
        path += Visit.Record(r)
        return EffectiveEvidence(layers, keys, alternatives(keys))
    }
    fun basis(k: Key): Support = trace(Visit.Basis(k))
    fun claim(k: Key): Support = trace(Visit.Claim(k))

    private fun alternatives(keys: Iterable<Key>): Support {
        var support = Support.UNKNOWN
        for (key in keys) when (basis(key)) {
            Support.GROUNDED -> return Support.GROUNDED
            Support.CYCLIC -> support = Support.CYCLIC
            Support.UNKNOWN -> Unit
        }
        return support
    }
    private fun trace(v: Visit): Support {
        work.tick()
        if (v in path) return Support.CYCLIC
        require(path.size < MAX_TYPE_DEPTH) { "Evidence explanation depth exceeded" }
        path += v
        return try { resolve(v) } finally { path -= v }
    }
    private fun resolve(v: Visit): Support = when (v) {
        is Visit.Record -> if (v.reference.scope == inputs.scope) alternatives(effective(layers(v.reference)))
            else work.external { inputs.resolver.externalRecordSupport(v.reference, work) }
        is Visit.Claim -> if (v.key.scope == inputs.scope) alternatives(q.claims.getValue(v.key.id).bases)
            else work.external { inputs.resolver.externalClaimSupport(v.key, work) }
        is Visit.Basis -> if (v.key.scope == inputs.scope) source(q.bases.getValue(v.key.id).source)
            else work.external { inputs.resolver.externalBasisSupport(v.key, work) }
    }
    private fun source(s: Basis): Support {
        if (s is Basis.Direct) return Support.GROUNDED
        var support = Support.GROUNDED
        for (p in (s as Basis.Derived).premises) {
            val premise = when (p) {
                is Premise.Record -> Visit.Record(p.reference)
                is Premise.Coverage -> Visit.Claim(p.reference)
            }
            when (trace(premise)) {
                Support.GROUNDED -> Unit
                Support.CYCLIC -> support = Support.CYCLIC
                Support.UNKNOWN -> if (support == Support.GROUNDED) support = Support.UNKNOWN
            }
        }
        return support
    }
}
