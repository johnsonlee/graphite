package io.johnsonlee.graphite.schema.qualification

import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.checkName
import io.johnsonlee.graphite.schema.checkReference
import io.johnsonlee.graphite.schema.normalized

/** Compiles the complete local inventory before resolving forward references. */
class Qualification private constructor(internal val inputs: Inputs) {
    internal val runs = mutableMapOf<String, Item.Run>()
    internal val bases = mutableMapOf<String, Item.Evidence>()
    internal val batches = mutableMapOf<String, Item.Batch>()
    internal val members = mutableMapOf<RecordRef, String>()
    internal val assignments = mutableMapOf<Target, Item.Assignment>()
    internal val domains = mutableMapOf<String, Item.Domain>()
    internal val claims = sortedMapOf<String, Item.Claim>(wireOrder)
    private val anchors = mutableMapOf<Any, String>()

    private fun reserve(item: Item) {
        val previous = when (item) {
            is Item.Run -> runs.put(item.id, item)
            is Item.Evidence -> bases.put(item.id, item)
            is Item.Batch -> batches.put(item.id, item)
            is Item.BatchMember -> members.put(item.record, item.batchId)
            is Item.Assignment -> assignments.put(item.target, item)
            is Item.Domain -> domains.put(item.id, item)
            is Item.Claim -> claims.put(item.id, item)
        }
        require(previous == null) { "Duplicate qualification identity or assignment target" }
    }

    private fun canonical(key: DomainKey): Any {
        if (key !is DomainKey.Named) return key
        val t = key.key
        typed(t)
        val types = inputs.registry[t.definition].roles
        return t.definition to t.roles.mapValues { (k, v) -> normalized(v, types.getValue(k).valueType) }
    }
    fun domainId(key: DomainKey): String? = anchors[canonical(key)]
    fun run(key: Key): RunProvenance? {
        if (key.scope != inputs.scope) return inputs.resolver.externalRun(key)
        return when (val source = runs[key.id]?.source) {
            null -> null
            is RunSource.Inline -> source.provenance
            is RunSource.LegacyIndex -> inputs.runs.getOrNull(source.index.toInt())
        }
    }
    internal fun local(id: String) = Key(inputs.scope, id)
    internal fun record(reference: RecordRef) {
        checkReference(reference)
        require(inputs.resolver.hasRecord(reference)) { "Missing scoped record" }
    }
    internal fun typed(t: TypedRoles) = inputs.registry.validateRoles(t.definition, t.roles, inputs.resolver)
    internal fun node(n: FactValue.NodeRef) {
        checkName(n.scope)
        require(inputs.resolver.hasNode(n.scope, n.id)) { "Missing scoped node" }
    }

    fun qualifyRecord(record: RecordRef, work: Work): EffectiveEvidence = Evidence(this, work).record(record)
    fun basisSupport(id: String, work: Work): Support? = if (id in bases) Evidence(this, work).basis(local(id)) else null
    fun claimSupport(id: String, work: Work): Support? = if (id in claims) Evidence(this, work).claim(local(id)) else null
    fun effectiveCoverage(family: DefinitionId, domain: String, conditions: Map<String, String>, work: Work): EffectiveCoverage =
        CoverageEvaluation(this, work).evaluate(family, domain, conditions)

    companion object {
        fun compile(inputs: Inputs, items: Sequence<Item>, work: Work): Qualification {
            checkName(inputs.scope)
            val result = Qualification(inputs.snapshot())
            val inventory = mutableListOf<Item>()
            for (item in items) {
                work.tick()
                QualificationWire.item(item)
                val snapshot = item.snapshot()
                inventory += snapshot
                result.reserve(snapshot)
            }
            val checks = Checks(result, work)
            inventory.forEach { work.tick(); checks.item(it) }
            checks.domainPaths()
            for ((id, domain) in result.domains) {
                work.tick()
                require(result.anchors.put(result.canonical(domain.key), id) == null) { "Duplicate domain anchor" }
            }
            return result
        }
    }
}

/** Rust orders Unicode scalar strings lexicographically by UTF-8. */
internal val wireOrder = Comparator<String> { a, b ->
    var ai = 0
    var bi = 0
    var result = 0
    while (ai < a.length && bi < b.length && result == 0) {
        val x = a.codePointAt(ai)
        val y = b.codePointAt(bi)
        result = x.compareTo(y)
        ai += Character.charCount(x)
        bi += Character.charCount(y)
    }
    if (result == 0) (a.length - ai).compareTo(b.length - bi) else result
}
