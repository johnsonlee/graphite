package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.TreeToken
import io.johnsonlee.graphite.schema.projection.PublishedProjection

/** Only the bounded set of references in declarations is retained in memory. */
internal class PublishedProjectionRefs(projections: Collection<PublishedProjection>) {
    val nodes = mutableSetOf<FactValue.NodeRef>()
    val records = mutableSetOf<RecordRef>()

    init {
        projections.forEach { p -> p.bindings.forEach { collect(it.plan.parameters) } }
    }

    private fun collect(value: FactValue) {
        when (value) {
            is FactValue.NodeRef -> nodes.add(value)
            is FactValue.Ref -> records.add(value.reference)
            is FactValue.ListValue -> value.values.forEach(::collect)
            is FactValue.Record -> value.fields.values.forEach(::collect)
            is FactValue.ListTree -> value.tokens.forEach { if (it is TreeToken.Leaf) collect(it.value) }
            else -> Unit
        }
    }
}
