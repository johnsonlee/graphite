package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.projection.PublishedProjection
import io.johnsonlee.graphite.schema.projection.ProjectionWire
import io.johnsonlee.graphite.schema.TreeToken
import io.johnsonlee.graphite.schema.qualification.Basis
import io.johnsonlee.graphite.schema.qualification.DomainKey
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.Key
import io.johnsonlee.graphite.schema.qualification.Premise
import io.johnsonlee.graphite.schema.qualification.QualificationWire
import io.johnsonlee.graphite.schema.qualification.Subject
import io.johnsonlee.graphite.schema.qualification.Target
import io.johnsonlee.graphite.schema.qualification.TypedRoles

/** Relocate typed references only. Identifiers, inline provenance, textual and opaque values retain their bytes. */
class QualificationReferences(
    private val key: (Key) -> Key,
    private val record: (RecordRef) -> RecordRef,
    private val node: (FactValue.NodeRef) -> FactValue.NodeRef
) {
    fun projection(p: PublishedProjection): PublishedProjection {
        ProjectionWire.declaration(p)
        return p.copy(bindings = p.bindings.map { b -> b.copy(plan = b.plan.copy(parameters = value(b.plan.parameters))) })
    }

    fun item(i: Item): Item {
        QualificationWire.item(i)
        return remap(i)
    }

    private fun remap(i: Item): Item = when (i) {
        is Item.Run, is Item.Batch -> i
        is Item.Evidence -> i.copy(source = source(i.source))
        is Item.BatchMember -> i.copy(record = record(i.record))
        is Item.Assignment -> i.copy(target = when (val t = i.target) {
            is Target.Record -> Target.Record(record(t.reference))
            else -> t
        }, bases = i.bases.map(key))
        is Item.Domain -> i.copy(key = when (val k = i.key) {
            is DomainKey.Node -> DomainKey.Node(node(k.reference))
            is DomainKey.Record -> DomainKey.Record(record(k.reference))
            is DomainKey.Named -> DomainKey.Named(typed(k.key))
            DomainKey.Scope -> k
        })
        is Item.Claim -> i.copy(bases = i.bases.map(key))
    }
    private fun source(b: Basis): Basis = when (b) {
        is Basis.Direct -> b.copy(run = key(b.run), locator = b.locator?.let {
            it.copy(subject = when (val s = it.subject) {
                is Subject.Record -> Subject.Record(record(s.reference))
                is Subject.Node -> Subject.Node(node(s.reference))
                is Subject.RunInput -> s
            }, details = typed(it.details))
        })
        is Basis.Derived -> b.copy(run = b.run?.let(key), premises = b.premises.map {
            when (it) {
                is Premise.Record -> Premise.Record(record(it.reference))
                is Premise.Coverage -> Premise.Coverage(key(it.reference))
            }
        }, context = typed(b.context))
    }
    private fun typed(t: TypedRoles) = t.copy(roles = t.roles.mapValues { value(it.value) })
    private fun value(v: FactValue): FactValue = when (v) {
        is FactValue.Ref -> FactValue.Ref(record(v.reference))
        is FactValue.NodeRef -> node(v)
        is FactValue.ListValue -> v.copy(values = v.values.map(::value))
        is FactValue.Record -> v.copy(fields = v.fields.mapValues { value(it.value) })
        is FactValue.ListTree -> v.copy(tokens = v.tokens.map { if (it is TreeToken.Leaf) it.copy(value = value(it.value)) else it })
        else -> v
    }
}
