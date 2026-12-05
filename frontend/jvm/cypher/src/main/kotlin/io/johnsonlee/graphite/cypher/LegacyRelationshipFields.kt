// Generated from schema/legacy-edges.json by schema/generate_legacy_nodes.py.
package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.TypeEdge

internal fun relationshipField(edge: Edge, key: String): Any? = when (key) {
    "kind" -> when (edge) {
        is DataFlowEdge -> edge.kind.name
        is TypeEdge -> edge.kind.name
        is ControlFlowEdge -> edge.kind.name
        is ResourceEdge -> edge.kind.name
        else -> null
    }
    "virtual" -> when (edge) {
        is CallEdge -> edge.isVirtual
        else -> null
    }
    "dynamic" -> when (edge) {
        is CallEdge -> edge.isDynamic
        else -> null
    }
    else -> null
}
