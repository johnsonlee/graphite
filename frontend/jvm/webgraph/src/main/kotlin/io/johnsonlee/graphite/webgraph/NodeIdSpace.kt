package io.johnsonlee.graphite.webgraph

/**
 * The id space a saved graph may span for the nodes it holds.
 *
 * Every per-id structure of a saved graph is sized by its largest id: the offset index holds eight bytes per id, the adjacency
 * file an entry per id, and both engines keep arrays and bit sets per id in memory. A dense numbering is what makes them
 * proportional to the node count. The loader numbers each build from 1 and the JSON importer refuses a gap; a graph built by hand
 * numbers its nodes as it likes, and one that kept taking ids from the process-wide counter grew its indexes with every build the
 * process had made before. The writer therefore bounds the span: ids up to [DENSITY_FACTOR] times the node count, or the node
 * count and [SLACK_IDS] more for a small graph, whichever is larger. Past that a save is refused, as the importer refuses,
 * instead of writing indexes many times the size of the nodes they index; the remedy is to number the build
 * (`NodeId.numbered`).
 */
internal object NodeIdSpace {
    const val DENSITY_FACTOR = 4L
    const val SLACK_IDS = 1L shl 20

    /** The most ids, from zero, a graph of [nodeCount] nodes may span. */
    fun limit(nodeCount: Int): Long = maxOf(DENSITY_FACTOR * nodeCount, nodeCount + SLACK_IDS)

    fun requireBounded(nodeCount: Int, maxNodeId: Int) {
        val span = maxNodeId + 1L
        require(span <= limit(nodeCount)) {
            "Node ids reach $maxNodeId for $nodeCount nodes: every per-id index of the saved graph would be sized for $span ids, " +
                "past the ${limit(nodeCount)} a graph of this size may span. Number the build's nodes from a counter of its own " +
                "(NodeId.numbered), as JavaProjectLoader does"
        }
    }
}
