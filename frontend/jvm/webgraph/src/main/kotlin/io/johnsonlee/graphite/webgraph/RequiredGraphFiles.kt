// Generated from backend/storage/schema/graph-files.txt by schema/generate_legacy_nodes.py.
package io.johnsonlee.graphite.webgraph

internal val REQUIRED_GRAPH_FILES: List<String> = listOf(
    "forward.graph",
    "forward.offsets",
    "forward.properties",
    "graph.labels",
    "graph.metadata",
    "graph.nodedata",
    "graph.nodeoffsets",
    "graph.strings",
    "graph.typeindex",
)

internal val FACT_BASE_COMPONENTS: List<Pair<String, Boolean>> = listOf(
    "forward.graph" to true,
    "forward.properties" to true,
    "graph.branchdefs" to false,
    "graph.callsite-ordinals" to false,
    "graph.comparisons" to false,
    "graph.completeness" to false,
    "graph.labels" to true,
    "graph.metadata" to true,
    "graph.nodedata" to true,
    "graph.nodeoffsets" to false,
    "graph.resources" to false,
    "graph.strings" to true,
    "graph.types" to false,
)
