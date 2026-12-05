// Generated from schema/legacy-edges.json by schema/generate_legacy_nodes.py.
package io.johnsonlee.graphite.core

enum class DataFlowKind {
    ASSIGN, // Direct assignment
    PARAMETER_PASS, // Argument passed to parameter
    RETURN_VALUE, // Value returned from method
    FIELD_STORE, // Value stored to field
    FIELD_LOAD, // Value loaded from field
    ARRAY_STORE, // Value stored to array
    ARRAY_LOAD, // Value loaded from array
    CAST, // Type cast
    PHI // SSA phi node merge
}

enum class TypeRelation {
    EXTENDS,
    IMPLEMENTS
}

enum class ControlFlowKind {
    SEQUENTIAL,
    BRANCH_TRUE,
    BRANCH_FALSE,
    SWITCH_CASE,
    SWITCH_DEFAULT,
    EXCEPTION,
    RETURN
}

enum class ResourceRelation {
    OPENS, // Resource file to opening call site
    LOADS, // Resource file to loader or parser call site
    BUNDLE_CANDIDATE, // ResourceBundle candidate resolution
    LOOKUP, // Resource file lookup by a call site or field
    ENUMERATES // Key enumeration by a call site
}

enum class ComparisonOp {
    EQ,
    NE,
    LT,
    GE,
    GT,
    LE
}

@Suppress("StringLiteralDuplication") // Strings are generated from the same relationship catalogue.
object LegacyEdgeVocabulary {
    const val TAG_EDGE_DATAFLOW = 0
    const val TAG_EDGE_CALL = 1
    const val TAG_EDGE_TYPE = 2
    const val TAG_EDGE_CONTROL_FLOW = 3
    const val TAG_EDGE_RESOURCE = 4

    fun relationshipType(edge: Edge): String = when (edge) {
        is DataFlowEdge -> "DATAFLOW"
        is CallEdge -> "CALL"
        is TypeEdge -> "TYPE"
        is ControlFlowEdge -> "CONTROL_FLOW"
        is ResourceEdge -> when (edge.kind) {
            ResourceRelation.OPENS -> "RESOURCE_OPEN"
            ResourceRelation.LOADS -> "RESOURCE_LOAD"
            ResourceRelation.BUNDLE_CANDIDATE -> "RESOURCE_BUNDLE_CANDIDATE"
            ResourceRelation.LOOKUP -> "RESOURCE_LOOKUP"
            ResourceRelation.ENUMERATES -> "RESOURCE_KEYS"
        }
    }

    fun matches(edge: Edge, requested: String): Boolean = when (edge) {
        is DataFlowEdge ->
            requested.equals("DATAFLOW", ignoreCase = true) ||
                requested.equals("DATA_FLOW", ignoreCase = true)
        is CallEdge ->
            requested.equals("CALL", ignoreCase = true)
        is TypeEdge ->
            requested.equals("TYPE", ignoreCase = true)
        is ControlFlowEdge ->
            requested.equals("CONTROL_FLOW", ignoreCase = true) ||
                requested.equals("CONTROLFLOW", ignoreCase = true)
        is ResourceEdge ->
            requested.equals("RESOURCE", ignoreCase = true) ||
                requested.equals(relationshipType(edge), ignoreCase = true)
    }

    fun resolve(type: String): Class<out Edge>? = when (type.uppercase()) {
        "DATAFLOW",
        "DATA_FLOW" -> DataFlowEdge::class.java
        "CALL" -> CallEdge::class.java
        "TYPE" -> TypeEdge::class.java
        "CONTROL_FLOW",
        "CONTROLFLOW" -> ControlFlowEdge::class.java
        "RESOURCE",
        "RESOURCE_OPEN",
        "RESOURCE_LOAD",
        "RESOURCE_BUNDLE_CANDIDATE",
        "RESOURCE_LOOKUP",
        "RESOURCE_KEYS" -> ResourceEdge::class.java
        else -> null
    }
}
