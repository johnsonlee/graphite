// Generated from schema/legacy-edges.json by schema/generate_legacy_nodes.py.
package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.ControlFlowKind
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.LegacyEdgeVocabulary
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.ResourceRelation
import io.johnsonlee.graphite.core.TypeEdge
import io.johnsonlee.graphite.core.TypeRelation

internal const val EDGE_FAMILY_DATAFLOW = LegacyEdgeVocabulary.TAG_EDGE_DATAFLOW
internal const val EDGE_FAMILY_CALL = LegacyEdgeVocabulary.TAG_EDGE_CALL
internal const val EDGE_FAMILY_TYPE = LegacyEdgeVocabulary.TAG_EDGE_TYPE
internal const val EDGE_FAMILY_CONTROL_FLOW = LegacyEdgeVocabulary.TAG_EDGE_CONTROL_FLOW
internal const val EDGE_FAMILY_RESOURCE = LegacyEdgeVocabulary.TAG_EDGE_RESOURCE
internal const val V2_EDGE_FAMILY_MASK = 3
internal const val V2_EDGE_KIND_SHIFT = 2
internal const val V3_EDGE_FAMILY_MASK = 7
internal const val V3_EDGE_KIND_SHIFT = 3
internal const val EDGE_KIND_MASK = 15
internal const val CALL_EDGE_DYNAMIC_SHIFT = 4
internal const val CALL_EDGE_VIRTUAL_SHIFT = 3
internal const val CALL_EDGE_VIRTUAL_SHIFT_V2 = 6
internal const val CALL_EDGE_DYNAMIC_SHIFT_V2 = 7

internal fun encodeLegacyEdge(edge: Edge): Int = when (edge) {
    is DataFlowEdge -> EDGE_FAMILY_DATAFLOW or (edge.kind.ordinal shl V3_EDGE_KIND_SHIFT)
    is CallEdge -> EDGE_FAMILY_CALL or
        ((if (edge.isVirtual) 1 else 0) shl CALL_EDGE_VIRTUAL_SHIFT) or
        ((if (edge.isDynamic) 1 else 0) shl CALL_EDGE_DYNAMIC_SHIFT)
    is TypeEdge -> EDGE_FAMILY_TYPE or (edge.kind.ordinal shl V3_EDGE_KIND_SHIFT)
    is ControlFlowEdge -> EDGE_FAMILY_CONTROL_FLOW or (edge.kind.ordinal shl V3_EDGE_KIND_SHIFT)
    is ResourceEdge -> EDGE_FAMILY_RESOURCE or (edge.kind.ordinal shl V3_EDGE_KIND_SHIFT)
}

internal fun decodeLegacyEdgeV2(label: Int, from: NodeId, to: NodeId, comparison: BranchComparison?): Edge {
    val family = label and V2_EDGE_FAMILY_MASK
    return when (family) {
        EDGE_FAMILY_DATAFLOW ->
            DataFlowEdge(from, to, DataFlowKind.entries[(label shr V2_EDGE_KIND_SHIFT) and EDGE_KIND_MASK])
        EDGE_FAMILY_CALL -> CallEdge(
            from,
            to,
            isVirtual = ((label shr CALL_EDGE_VIRTUAL_SHIFT_V2) and 1) == 1,
            isDynamic = ((label shr CALL_EDGE_DYNAMIC_SHIFT_V2) and 1) == 1
        )
        EDGE_FAMILY_TYPE -> TypeEdge(from, to, TypeRelation.entries[(label shr V2_EDGE_KIND_SHIFT) and EDGE_KIND_MASK])
        else ->
            ControlFlowEdge(from, to, ControlFlowKind.entries[(label shr V2_EDGE_KIND_SHIFT) and EDGE_KIND_MASK], comparison)
    }
}

internal fun decodeLegacyEdgeV3(label: Int, from: NodeId, to: NodeId, comparison: BranchComparison?): Edge {
    val family = label and V3_EDGE_FAMILY_MASK
    return when (family) {
        EDGE_FAMILY_DATAFLOW ->
            DataFlowEdge(from, to, DataFlowKind.entries[(label shr V3_EDGE_KIND_SHIFT) and EDGE_KIND_MASK])
        EDGE_FAMILY_CALL -> CallEdge(
            from,
            to,
            isVirtual = ((label shr CALL_EDGE_VIRTUAL_SHIFT) and 1) == 1,
            isDynamic = ((label shr CALL_EDGE_DYNAMIC_SHIFT) and 1) == 1
        )
        EDGE_FAMILY_TYPE -> TypeEdge(from, to, TypeRelation.entries[(label shr V3_EDGE_KIND_SHIFT) and EDGE_KIND_MASK])
        EDGE_FAMILY_CONTROL_FLOW ->
            ControlFlowEdge(from, to, ControlFlowKind.entries[(label shr V3_EDGE_KIND_SHIFT) and EDGE_KIND_MASK], comparison)
        EDGE_FAMILY_RESOURCE ->
            ResourceEdge(from, to, ResourceRelation.entries[(label shr V3_EDGE_KIND_SHIFT) and EDGE_KIND_MASK])
        else -> throw IllegalArgumentException("Unknown edge family: $family")
    }
}
