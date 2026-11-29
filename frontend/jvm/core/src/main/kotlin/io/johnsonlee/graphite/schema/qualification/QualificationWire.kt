package io.johnsonlee.graphite.schema.qualification

import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.MAX_ELEMENTS
import io.johnsonlee.graphite.schema.FactWire

/** JSON-compatible seven-item capability, to be encoded as compact UTF-8 frames by the transport. */
object QualificationWire {
    private fun tagged(kind: String, vararg fields: Pair<String, Any?>) = mapOf("kind" to kind, *fields)
    private fun key(k: Key) = mapOf(SCOPE to k.scope, "id" to k.id)
    private fun node(n: FactValue.NodeRef) = mapOf(SCOPE to n.scope, "id" to n.id.toLong())
    private fun typed(t: TypedRoles, depth: Int): Map<String, Any?> {
        val encoder = FactWire.ValueEncoder()
        return mapOf(DEFINITION to FactWire.id(t.definition), "roles" to t.roles.mapValues { encoder.value(it.value, 1, depth) })
    }
    private fun subject(s: Subject) = when (s) {
        is Subject.RunInput -> tagged("run_input", "index" to s.index.toLong())
        is Subject.Node -> tagged("node", REFERENCE to node(s.reference))
        is Subject.Record -> tagged(RECORD, REFERENCE to FactWire.reference(s.reference))
    }
    private fun premise(p: Premise) = when (p) {
        is Premise.Coverage -> tagged("coverage", REFERENCE to key(p.reference))
        is Premise.Record -> tagged(RECORD, REFERENCE to FactWire.reference(p.reference))
    }
    private fun <T, R> List<T>.boundedMap(convert: (T) -> R): List<R> {
        require(size <= MAX_ELEMENTS) { "Qualification item element limit exceeded" }
        return map(convert)
    }
    private fun basis(b: Basis) = when (b) {
        is Basis.Direct -> tagged("direct", "run" to key(b.run), "locator" to b.locator?.let {
            mapOf("subject" to subject(it.subject), "details" to typed(it.details, LOCATOR_DEPTH))
        })
        is Basis.Derived -> tagged("derived", "rule" to FactWire.id(b.rule), "premises" to b.premises.boundedMap(::premise),
            "context" to typed(b.context, CONTEXT_DEPTH), "run" to b.run?.let(::key))
    }
    private fun target(t: Target) = when (t) {
        Target.Scope -> tagged(SCOPE)
        is Target.Record -> tagged(RECORD, REFERENCE to FactWire.reference(t.reference))
        is Target.Batch -> tagged("batch", "id" to t.id)
        is Target.Family -> tagged("family", DEFINITION to FactWire.id(t.definition))
    }
    private fun domain(k: DomainKey) = when (k) {
        DomainKey.Scope -> tagged(SCOPE)
        is DomainKey.Named -> tagged("named", "key" to typed(k.key, CONTEXT_DEPTH))
        is DomainKey.Record -> tagged(RECORD, REFERENCE to FactWire.reference(k.reference))
        is DomainKey.Node -> tagged("node", REFERENCE to node(k.reference))
    }
    private fun coverage(c: FactCoverage) = when (c) {
        FactCoverage.Complete -> tagged("complete")
        FactCoverage.Unknown -> tagged("unknown")
        is FactCoverage.Partial -> tagged("partial", "gaps" to c.gaps)
    }
    fun item(i: Item): Map<String, Any?> = when (i) {
        is Item.Run -> tagged("run", "id" to i.id, "source" to when (val r = i.source) {
            is RunSource.Inline -> tagged("inline", "provenance" to FactWire.provenance(r.provenance))
            is RunSource.LegacyIndex -> tagged("legacy_index", "index" to r.index.toLong())
        })
        is Item.Evidence -> tagged("basis", "id" to i.id, "source" to basis(i.source))
        is Item.Batch -> tagged("batch", "id" to i.id, "family" to FactWire.id(i.family))
        is Item.BatchMember -> tagged("batch_member", RECORD to FactWire.reference(i.record), "batch_id" to i.batchId)
        is Item.Assignment -> tagged("assignment", "target" to target(i.target), "mode" to i.mode.name.lowercase(),
            "bases" to i.bases.boundedMap(::key))
        is Item.Domain -> tagged("domain", "id" to i.id, "key" to domain(i.key), "parent" to i.parent, "split" to i.split?.let {
            mapOf("dimension" to FactWire.id(it.dimension), "branch" to it.branch)
        })
        is Item.Claim -> tagged("claim", "id" to i.id, DEFINITION to FactWire.id(i.definition), "domain" to i.domain,
            "conditions" to i.conditions, "coverage" to coverage(i.coverage), "bases" to i.bases.boundedMap(::key),
            "legacy_index" to i.legacyIndex?.toLong(), "legacy_domain" to i.legacyDomain)
    }.also(::validateFrame)
    private const val SCOPE = "scope"
    private const val RECORD = "record"
    private const val REFERENCE = "reference"
    private const val DEFINITION = "definition"
    private const val CONTEXT_DEPTH = 5
    private const val LOCATOR_DEPTH = 6
}
