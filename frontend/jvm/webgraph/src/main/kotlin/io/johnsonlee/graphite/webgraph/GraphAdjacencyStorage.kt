package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MmapGraph
import it.unimi.dsi.webgraph.ImmutableGraph
import it.unimi.dsi.webgraph.LazyIntIterators
import java.nio.file.Path

/**
 * Build forward adjacency, labels, and comparisons in 2 sequential passes.
 *
 * Pass 1: count unique outdegree per node. Pass 2: fill sorted targets + encode labels + extract comparisons.
 */
internal fun buildForwardGraphData(
    graph: Graph,
    numNodes: Int,
    comparisonMap: MutableMap<Long, BranchComparison>,
    parallel: ParallelEdges
): Pair<GraphStore.PrecomputedAdjacency, ByteArray> {
    val scratch = ForwardDataScratch()
    val outdeg = IntArray(numNodes)
    for (node in 0 until numNodes) {
        scratch.resetTargets()
        for (edge in graph.outgoing(NodeId(node))) {
            scratch.addTarget(edge.to.value)
        }
        outdeg[node] = scratch.uniqueTargetCount()
    }

    val offsets = IntArray(numNodes + 1)
    for (i in 0 until numNodes) {
        val next = offsets[i].toLong() + outdeg[i].toLong()
        require(next <= Int.MAX_VALUE) { "Graph has too many edges for in-memory adjacency: $next" }
        offsets[i + 1] = next.toInt()
    }
    val totalArcs = offsets[numNodes]
    val targets = IntArray(totalArcs)
    val labels = ByteArray(totalArcs)

    for (node in 0 until numNodes) {
        scratch.resetEdges()
        for (edge in graph.outgoing(NodeId(node))) {
            scratch.addEdge(edge)
        }
        val written = scratch.emitSortedEdges(node, offsets[node], targets, labels, comparisonMap, parallel)
        check(written == outdeg[node]) { "Forward adjacency mismatch for node $node: wrote $written edges, expected ${outdeg[node]}" }
    }

    return GraphStore.PrecomputedAdjacency(numNodes, targets, offsets) to labels
}

internal fun buildForwardGraphData(
    graph: MmapGraph,
    numNodes: Int,
    comparisonMap: MutableMap<Long, BranchComparison>,
    parallel: ParallelEdges
): Pair<GraphStore.PrecomputedAdjacency, ByteArray> {
    val scratch = ForwardDataScratch()
    val outdeg = IntArray(numNodes)
    for (node in 0 until numNodes) {
        scratch.resetTargets()
        graph.forEachOutgoingTarget(node) { target -> scratch.addTarget(target) }
        outdeg[node] = scratch.uniqueTargetCount()
    }

    val offsets = IntArray(numNodes + 1)
    for (i in 0 until numNodes) {
        val next = offsets[i].toLong() + outdeg[i].toLong()
        require(next <= Int.MAX_VALUE) { "Graph has too many edges for in-memory adjacency: $next" }
        offsets[i + 1] = next.toInt()
    }
    val totalArcs = offsets[numNodes]
    val targets = IntArray(totalArcs)
    val labels = ByteArray(totalArcs)

    for (node in 0 until numNodes) {
        scratch.resetEdges()
        graph.forEachOutgoingEdge(node) { edge -> scratch.addEdge(edge) }
        val written = scratch.emitSortedEdges(node, offsets[node], targets, labels, comparisonMap, parallel)
        check(written == outdeg[node]) { "Forward adjacency mismatch for node $node: wrote $written edges, expected ${outdeg[node]}" }
    }

    return GraphStore.PrecomputedAdjacency(numNodes, targets, offsets) to labels
}

/**
 * BVGraph shares a mutable bit stream and cached degree/pointer across random reads. Finish decoding under
 * one monitor and give lazy edge consumers their own exact slice. Never hold the monitor across a yield.
 */
internal fun ImmutableGraph.snapshotSuccessors(node: Int): IntArray = synchronized(this) {
    val result = IntArray(outdegree(node))
    check(LazyIntIterators.unwrap(successors(node), result) == result.size) { "Incomplete adjacency for node $node" }
    result
}

/** A failed decode must terminate this iterator. flatMap advances past the bad arc before decoding it. */
internal fun IntArray.expandEdges(decode: (Int, Int) -> Sequence<Edge>): Sequence<Edge> = sequence {
    for (i in indices) {
        for (edge in decode(i, this@expandEdges[i])) yield(edge)
    }
}

/** Build backward adjacency from forward BVGraph; [identity] is the manifest digest the graph was loaded with. */
internal fun loadBackwardGraph(dir: Path, forward: ImmutableGraph, identity: String?): ImmutableGraph =
    loadPersistedBackwardGraph(dir, identity)
        ?: run {
            // Transposition scans every node twice. Give it an independent BVGraph cursor.
            val backward = buildBackwardGraphFromForward(forward.copy())
            persistAndLoadBackwardGraph(dir, backward, identity) ?: compressAndLoadTransientBackwardGraph(backward) ?: backward
        }

/**
 * Build backward (transpose) adjacency from forward BVGraph. Two passes over the compressed forward graph -- no intermediate
 * collections. Memory: IntArray(totalEdges) + IntArray(numNodes+1) + IntArray(numNodes) work array.
 */
internal fun buildBackwardGraphFromForward(forward: ImmutableGraph): GraphStore.PrecomputedImmutableGraph {
    val numNodes = forward.numNodes()

    // Pass 1: count indegree
    val backwardDeg = IntArray(numNodes)
    forward.forEachOrderedArc { _, to -> backwardDeg[to]++ }

    // Build offsets
    val offsets = IntArray(numNodes + 1)
    for (i in 0 until numNodes) {
        val next = offsets[i].toLong() + backwardDeg[i].toLong()
        require(next <= Int.MAX_VALUE) { "Graph has too many edges for in-memory transpose: $next" }
        offsets[i + 1] = next.toInt()
    }

    // Pass 2: fill targets
    val targets = IntArray(offsets[numNodes])
    val fillPos = IntArray(numNodes)
    // Each predecessor list is already in source order, including self-loops.
    forward.forEachOrderedArc { from, to ->
        targets[offsets[to] + fillPos[to]] = from
        fillPos[to]++
    }

    return GraphStore.PrecomputedImmutableGraph(GraphStore.PrecomputedAdjacency(numNodes, targets, offsets))
}

/** Consume the cursor's scratch array before advancing. Empty slots need no successor lookup. */
private inline fun ImmutableGraph.forEachOrderedArc(accept: (Int, Int) -> Unit) {
    val cursor = nodeIterator()
    for (source in 0 until numNodes()) {
        require(cursor.nextInt() == source) { "Unexpected source order at node $source" }
        val degree = cursor.outdegree()
        if (degree == 0) continue
        val targets = cursor.successorArray()
        for (i in 0 until degree) accept(source, targets[i])
    }
}
