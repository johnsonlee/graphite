package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.graph.RelationshipEndpointSource
import io.johnsonlee.graphite.graph.RelationshipEndpoint
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.Graph

/**
 * Finds paths between nodes in the graph with optional edge type filtering and depth limits.
 */
object PathFinder {

    data class Path(val nodes: List<Node>, val edges: List<Edge>)

    internal data class SearchOptions(
        val targets: Set<NodeId>?,
        val edgeType: Class<out Edge>?,
        val minDepth: Int,
        val maxDepth: Int?,
        val direction: Direction,
        val workTracker: CypherWorkTracker? = null,
        val edgePredicate: ((Edge) -> Boolean)? = null,
        val nodePredicate: ((RelationshipEndpoint) -> Boolean)? = null,
        val requestedTypes: List<String> = emptyList()
    )

    private data class TraversedEdge(val edge: Edge, val checkedEndpoint: RelationshipEndpoint?)

    internal class SearchState(
        val node: RelationshipEndpoint,
        val incomingEdge: Edge?,
        val parent: SearchState?,
        val depth: Int
    )

    internal class PathMatch(private val state: SearchState) {
        fun endNode(): RelationshipEndpoint = state.node

        fun materialize(workTracker: CypherWorkTracker?): Path {
            val (nodes, edges) = trail(workTracker)
            return Path(nodes.map(RelationshipEndpoint::read), edges)
        }

        fun trail(workTracker: CypherWorkTracker?): Pair<List<RelationshipEndpoint>, List<Edge>> {
            workTracker?.consume(state.depth.toLong() * 2 + 1)
            val nodes = ArrayList<RelationshipEndpoint>(state.depth + 1)
            val edges = ArrayList<Edge>(state.depth)
            var cursor: SearchState? = state
            while (cursor != null) {
                nodes.add(cursor.node)
                cursor.incomingEdge?.let(edges::add)
                cursor = cursor.parent
            }
            nodes.reverse()
            edges.reverse()
            return nodes to edges
        }
    }

    /**
     * Find all relationship-simple paths from source nodes to target nodes in shortest-first order.
     *
     * @param graph The graph to search
     * @param sources Source node IDs to start from
     * @param targets Optional target node IDs; if null, any reachable node is a valid endpoint
     * @param edgeType Optional edge type filter; if null, all edges are followed
     * @param minDepth Minimum path length (in edges) to include in results
     * @param maxDepth Optional maximum path length (in edges); `null` explores every relationship-simple trail
     * @param direction Edge traversal direction
     * @return List of paths from sources to targets
     */
    fun findPaths(
        graph: Graph,
        sources: Set<NodeId>,
        targets: Set<NodeId>?,
        edgeType: Class<out Edge>?,
        minDepth: Int = 1,
        maxDepth: Int? = null,
        direction: Direction = Direction.OUTGOING
    ): List<Path> {
        val options = SearchOptions(targets, edgeType, minDepth, maxDepth, direction)
        return sources.asSequence().flatMap { source ->
            val startNode = loadNode(graph, source, options)
            if (startNode == null) emptySequence() else breadthFirst(graph, startNode, options)
        }.map { it.materialize(workTracker = null) }.toList()
    }

    internal fun findPathMatches(
        graph: Graph,
        sources: Set<NodeId>,
        options: SearchOptions
    ): Sequence<PathMatch> = sequence {
        for (source in sources) {
            val startNode = loadNode(graph, source, options) ?: continue
            yieldAll(depthFirst(graph, startNode, options))
        }
    }

    /** Preserve the public [findPaths] shortest-first contract. */
    private fun breadthFirst(
        graph: Graph,
        startNode: RelationshipEndpoint,
        options: SearchOptions
    ): Sequence<PathMatch> = sequence {
        val queue = ArrayDeque<SearchState>()
        queue.add(SearchState(startNode, incomingEdge = null, parent = null, depth = 0))

        while (queue.isNotEmpty()) {
            val state = queue.removeFirst()
            if (matchesTarget(state, options)) yield(PathMatch(state))
            if (canExpand(state.depth, options.maxDepth)) {
                for (candidate in edgesForDirection(graph, state.node, options)) {
                    val edge = candidate.edge
                    if (!hasAncestorEdge(state, edge)) {
                        val nextId = nextNodeId(edge, state.node.id, options.direction)
                        loadEndpoint(graph, nextId, options, candidate)?.let { nextNode ->
                            queue.add(SearchState(nextNode, edge, state, state.depth + 1))
                        }
                    }
                }
            }
        }
    }

    /**
     * Traverse one branch at a time so a suspended lazy consumer retains only the active branch,
     * not a complete breadth-first frontier. Nodes may repeat, but an edge already present in the
     * branch is never reused, matching Cypher relationship-simple trail semantics. With no explicit
     * maximum depth, the finite relationship set still guarantees termination.
     *
     * A bounded memo suppresses only suffixes that completed without producing a match or touching
     * an edge from the prefix. Result-producing or prefix-dependent suffixes are always replayed.
     */
    private fun depthFirst(
        graph: Graph,
        startNode: RelationshipEndpoint,
        options: SearchOptions
    ): Sequence<PathMatch> = sequence {
        val deadSuffixMemo = LinkedHashMap<ExpansionKey, Unit>()
        val start = SearchState(startNode, incomingEdge = null, parent = null, depth = 0)
        if (matchesTarget(start, options)) yield(PathMatch(start))
        if (options.maxDepth != null && options.maxDepth <= 0) return@sequence
        if (options.maxDepth == 1) {
            yieldAll(singleHop(graph, start, options))
            return@sequence
        }

        val startEdges = edgesForDirection(graph, startNode, options).iterator()
        if (!startEdges.hasNext()) return@sequence
        val stack = ArrayDeque<SearchFrame>()
        stack.addLast(SearchFrame(start, startEdges))

        while (stack.isNotEmpty()) {
            val frame = stack.last()
            if (!frame.edges.hasNext()) {
                completeFrame(stack, deadSuffixMemo)
            } else {
                val nextState = advanceFrame(graph, frame, options)
                if (nextState != null) {
                    if (matchesTarget(nextState, options)) {
                        frame.foundMatch = true
                        yield(PathMatch(nextState))
                    }
                    if (canExpand(nextState.depth, options.maxDepth)) {
                        expandableFrame(graph, nextState.node.id, nextState, options, deadSuffixMemo)?.let(stack::addLast)
                    }
                }
            }
        }
    }

    private fun completeFrame(stack: ArrayDeque<SearchFrame>, deadSuffixMemo: LinkedHashMap<ExpansionKey, Unit>) {
        val completed = stack.removeLast()
        if (!completed.foundMatch && !completed.prefixEdgeBlocked) {
            rememberBounded(
                deadSuffixMemo,
                ExpansionKey(completed.state.node.id.value, completed.state.depth),
                Unit
            )
        }
        stack.lastOrNull()?.let { parent ->
            parent.foundMatch = parent.foundMatch || completed.foundMatch
            parent.prefixEdgeBlocked = parent.prefixEdgeBlocked || completed.prefixEdgeBlocked
        }
    }

    private fun advanceFrame(graph: Graph, frame: SearchFrame, options: SearchOptions): SearchState? {
        val candidate = frame.edges.next()
        val edge = candidate.edge
        return if (hasAncestorEdge(frame.state, edge)) {
            frame.prefixEdgeBlocked = true
            null
        } else {
            val nextId = nextNodeId(edge, frame.state.node.id, options.direction)
            loadEndpoint(graph, nextId, options, candidate)?.let { node ->
                SearchState(node, edge, frame.state, frame.state.depth + 1)
            }
        }
    }

    private fun canExpand(depth: Int, maxDepth: Int?): Boolean = maxDepth == null || depth < maxDepth

    private fun singleHop(
        graph: Graph,
        start: SearchState,
        options: SearchOptions
    ): Sequence<PathMatch> = sequence {
        for (candidate in edgesForDirection(graph, start.node, options)) {
            val edge = candidate.edge
            val nextId = nextNodeId(edge, start.node.id, options.direction)
            val nextNode = loadEndpoint(graph, nextId, options, candidate) ?: continue
            val nextState = SearchState(nextNode, edge, start, depth = 1)
            if (matchesTarget(nextState, options)) yield(PathMatch(nextState))
        }
    }

    private fun expandableFrame(
        graph: Graph,
        nodeId: NodeId,
        state: SearchState,
        options: SearchOptions,
        deadSuffixMemo: LinkedHashMap<ExpansionKey, Unit>
    ): SearchFrame? {
        if (ExpansionKey(nodeId.value, state.depth) in deadSuffixMemo) return null
        val edges = edgesForDirection(graph, state.node, options).iterator()
        return if (edges.hasNext()) SearchFrame(state, edges) else null
    }

    private fun <K, V> rememberBounded(memo: LinkedHashMap<K, V>, key: K, value: V) {
        if (!memo.containsKey(key) && memo.size >= DEAD_SUFFIX_MEMO_CAPACITY) {
            val eldest = memo.entries.iterator()
            if (eldest.hasNext()) {
                eldest.next()
                eldest.remove()
            }
        }
        memo[key] = value
    }

    private fun hasAncestorEdge(state: SearchState?, edge: Edge): Boolean {
        var cursor = state
        while (cursor != null) {
            if (cursor.incomingEdge == edge) return true
            cursor = cursor.parent
        }
        return false
    }

    private data class SearchFrame(
        val state: SearchState,
        val edges: Iterator<TraversedEdge>,
        var foundMatch: Boolean = false,
        var prefixEdgeBlocked: Boolean = false
    )

    private data class ExpansionKey(
        val nodeId: Int,
        val depth: Int
    )

    private fun matchesTarget(state: SearchState, options: SearchOptions): Boolean =
        state.depth >= options.minDepth &&
            (options.targets == null || state.node.id in options.targets) &&
            (options.nodePredicate?.invoke(state.node) != false)

    private fun edgesForDirection(graph: Graph, source: RelationshipEndpoint, options: SearchOptions): Sequence<TraversedEdge> {
        val nodeId = source.id
        return when (options.direction) {
            Direction.OUTGOING -> filteredEdges(graph, source, graph.outgoing(nodeId), options)
            Direction.INCOMING -> filteredEdges(graph, source, graph.incoming(nodeId), options)
            Direction.BOTH -> sequence {
                yieldAll(filteredEdges(graph, source, graph.outgoing(nodeId), options))
                yieldAll(filteredEdges(graph, source, graph.incoming(nodeId), options)
                    .filterNot { it.edge.from == nodeId && it.edge.to == nodeId })
            }
        }

    }

    private fun nextNodeId(edge: Edge, current: NodeId, direction: Direction): NodeId = when (direction) {
        Direction.OUTGOING -> edge.to
        Direction.INCOMING -> edge.from
        Direction.BOTH -> if (edge.from == current) edge.to else edge.from
    }

    private fun loadNode(graph: Graph, nodeId: NodeId, options: SearchOptions): RelationshipEndpoint? {
        options.workTracker?.consume()
        if (graph is RelationshipEndpointSource) return graph.endpoint(nodeId) { options.workTracker?.checkCancelled() }
        return readQueryNode(graph, nodeId, referenced = false) { options.workTracker?.checkCancelled() }?.asEndpoint()
    }

    private fun loadEndpoint(graph: Graph, id: NodeId, options: SearchOptions, candidate: TraversedEdge): RelationshipEndpoint? {
        options.workTracker?.consume()
        return candidate.checkedEndpoint ?: graph.node(id)?.asEndpoint()
    }

    private fun filteredEdges(
        graph: Graph,
        source: RelationshipEndpoint,
        edges: Sequence<Edge>,
        options: SearchOptions
    ): Sequence<TraversedEdge> = sequence {
        for (edge in edges) {
            options.workTracker?.consume()
            if (options.edgeType?.isInstance(edge) == false || !matchesEdgeTypes(edge, options.requestedTypes)) continue
            source.checkFrame()
            val target = nextNodeId(edge, source.id, options.direction)
            val checked = graph.persistedEndpoint(target, options.workTracker)
            if (options.edgePredicate?.invoke(edge) != false) yield(TraversedEdge(edge, checked))
        }
    }

    enum class Direction { OUTGOING, INCOMING, BOTH }

    private const val DEAD_SUFFIX_MEMO_CAPACITY = 16_384
}
