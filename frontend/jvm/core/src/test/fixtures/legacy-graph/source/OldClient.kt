package preservation.abi

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph

// Compile once against the unchanged, pre-capability core artifact; never recompile for the candidate.
class OldClientGraph(graph: Graph) : Graph by graph
fun oldFreshGraph(): Graph = OldClientGraph(DefaultGraph.Builder().apply {
    addNode(IntConstant(NodeId(0), 17))
}.build())
