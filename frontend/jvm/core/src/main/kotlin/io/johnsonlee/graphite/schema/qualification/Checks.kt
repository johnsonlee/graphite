package io.johnsonlee.graphite.schema.qualification

import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.MAX_ELEMENTS
import io.johnsonlee.graphite.schema.checkId
import io.johnsonlee.graphite.schema.checkName

internal class Checks(private val q: Qualification, private val work: Work) {
    private val inputs get() = q.inputs
    private val bridges = mutableMapOf<UInt, String>()
    private val branches = mutableSetOf<Pair<String?, Split>>()

    fun item(item: Item) {
        when (item) {
            is Item.Run -> run(item)
            is Item.Evidence -> { checkName(item.id); basis(item.source) }
            is Item.Batch -> { checkName(item.id); inputs.registry[item.family] }
            is Item.BatchMember -> {
                q.record(item.record)
                require(item.record.scope == inputs.scope && q.batches[item.batchId]?.family == item.record.definition)
            }
            is Item.Domain -> domain(item)
            is Item.Claim -> claim(item)
            is Item.Assignment -> { target(item.target); bases(item.bases) }
        }
    }
    private fun run(r: Item.Run) {
        checkName(r.id)
        when (val s = r.source) {
            is RunSource.LegacyIndex -> require(s.index.toLong() < inputs.runs.size)
            is RunSource.Inline -> require(
                (s.provenance.inputs?.size ?: 0) <= MAX_ELEMENTS && (s.provenance.options?.size ?: 0) <= MAX_ELEMENTS
            )
        }
    }
    private fun target(t: Target) {
        when (t) {
            Target.Scope -> Unit
            is Target.Family -> inputs.registry[t.definition]
            is Target.Batch -> require(t.id in q.batches)
            is Target.Record -> { require(t.reference.scope == inputs.scope); q.record(t.reference) }
        }
    }
    private fun key(k: Key) { checkName(k.scope); checkName(k.id) }
    private fun bases(keys: List<Key>) {
        val seen = mutableSetOf<Key>()
        for (k in keys) {
            work.tick()
            key(k)
            require(seen.add(k) && if (k.scope == inputs.scope) k.id in q.bases else inputs.resolver.hasExternalBasis(k))
        }
    }
    private fun basis(b: Basis) {
        when (b) {
            is Basis.Direct -> {
                key(b.run)
                val run = requireNotNull(q.run(b.run)) { "Missing direct run" }
                b.locator?.let { locator ->
                    q.typed(locator.details)
                    when (val s = locator.subject) {
                        is Subject.RunInput -> require(s.index.toLong() < (run.inputs?.size ?: 0))
                        is Subject.Node -> q.node(s.reference)
                        is Subject.Record -> q.record(s.reference)
                    }
                }
            }
            is Basis.Derived -> {
                checkId(b.rule)
                q.typed(b.context)
                b.run?.let { key(it); requireNotNull(q.run(it)) }
                require(b.premises.isNotEmpty())
                val seen = mutableSetOf<Premise>()
                for (p in b.premises) { work.tick(); require(seen.add(p)); premise(p) }
            }
        }
    }
    private fun premise(p: Premise) {
        when (p) {
            is Premise.Record -> q.record(p.reference)
            is Premise.Coverage -> {
                val k = p.reference
                key(k)
                require(if (k.scope == inputs.scope) k.id in q.claims else inputs.resolver.hasExternalClaim(k))
            }
        }
    }
    private fun domain(d: Item.Domain) {
        checkName(d.id)
        require((d.key == DomainKey.Scope) == (d.parent == null))
        when (val k = d.key) {
            DomainKey.Scope -> Unit
            is DomainKey.Named -> q.typed(k.key)
            is DomainKey.Record -> q.record(k.reference)
            is DomainKey.Node -> q.node(k.reference)
        }
        d.parent?.let { require(it in q.domains) }
        d.split?.let { s ->
            checkId(s.dimension)
            checkName(s.branch)
            require(d.parent != null && branches.add(d.parent to s)) { "Ambiguous partition branch" }
        }
    }
    private fun claim(c: Item.Claim) {
        checkName(c.id)
        inputs.registry[c.definition]
        require(c.domain in q.domains)
        require(c.conditions.size <= MAX_ELEMENTS)
        if (c.coverage is FactCoverage.Partial) {
            require(c.coverage.gaps.isNotEmpty() && c.coverage.gaps.size <= MAX_ELEMENTS && c.coverage.gaps.none(String::isBlank))
        }
        bases(c.bases)
        require((c.legacyIndex == null) == (c.legacyDomain == null))
        c.legacyIndex?.let { index ->
            val old = requireNotNull(inputs.coverage.getOrNull(index.toInt()))
            require(bridges.put(index, c.domain)?.let { it == c.domain } != false)
            require(c.legacyDomain == old.domain && old.scope == inputs.scope &&
                old.definition == c.definition && old.conditions == c.conditions && old.coverage == c.coverage)
        }
    }
    fun domainPaths() {
        val checked = mutableSetOf<String>()
        for (domain in q.domains.keys) {
            val path = mutableSetOf<String>()
            var current: String? = domain
            while (current != null) {
                work.tick()
                if (current in checked) break
                require(path.add(current)) { "Cyclic coverage domain" }
                current = q.domains.getValue(current).parent
            }
            checked += path
        }
    }
}
