package io.johnsonlee.graphite.schema.qualification

import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.frozenValue
import java.util.Collections

/** Producer collection implementations can be mutable even when their Kotlin type is read-only. */
private fun <T> List<T>.frozen(): List<T> = Collections.unmodifiableList(ArrayList(this))
private fun <K, V> Map<K, V>.frozen(): Map<K, V> = Collections.unmodifiableMap(LinkedHashMap(this))

internal fun Inputs.snapshot(): Inputs = copy(
    runs = runs.map { it.snapshot() }.frozen(),
    coverage = coverage.map { it.copy(conditions = it.conditions.frozen(), coverage = it.coverage.snapshot()) }.frozen()
)
private fun RunProvenance.snapshot() = copy(inputs = inputs?.frozen(), options = options?.frozen())
private fun FactCoverage.snapshot(): FactCoverage = if (this is FactCoverage.Partial) copy(gaps = gaps.frozen()) else this
private fun TypedRoles.snapshot() = copy(roles = roles.mapValues { it.value.frozenValue() }.frozen())
internal fun Item.snapshot(): Item = when (this) {
    is Item.Run -> if (source is RunSource.Inline) copy(source = RunSource.Inline(source.provenance.snapshot())) else this
    is Item.Evidence -> copy(source = when (val s = source) {
        is Basis.Direct -> s.copy(locator = s.locator?.copy(details = s.locator.details.snapshot()))
        is Basis.Derived -> s.copy(premises = s.premises.frozen(), context = s.context.snapshot())
    })
    is Item.Batch, is Item.BatchMember -> this
    is Item.Assignment -> copy(bases = bases.frozen())
    is Item.Domain -> if (key is DomainKey.Named) copy(key = DomainKey.Named(key.key.snapshot())) else this
    is Item.Claim -> copy(conditions = conditions.frozen(), coverage = coverage.snapshot(), bases = bases.frozen())
}
