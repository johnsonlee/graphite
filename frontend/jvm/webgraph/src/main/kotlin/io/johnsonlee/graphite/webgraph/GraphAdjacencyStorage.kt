package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.checkThreadInterrupted
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.MmapGraph
import it.unimi.dsi.webgraph.ImmutableGraph
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.util.Arrays
import java.util.concurrent.CancellationException

/**
 * Build forward adjacency, labels, and comparisons in 2 sequential passes.
 *
 * Pass 1: count unique outdegree per node. Pass 2: fill sorted targets + encode labels + extract comparisons.
 */
internal fun buildForwardGraphData(
    graph: Graph,
    numNodes: Int,
    comparisonMap: MutableMap<Long, BranchComparison>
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
        val written = scratch.emitSortedEdges(node, offsets[node], targets, labels, comparisonMap)
        check(written == outdeg[node]) { "Forward adjacency mismatch for node $node: wrote $written edges, expected ${outdeg[node]}" }
    }

    return GraphStore.PrecomputedAdjacency(numNodes, targets, offsets) to labels
}

internal fun buildForwardGraphData(
    graph: MmapGraph,
    numNodes: Int,
    comparisonMap: MutableMap<Long, BranchComparison>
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
        val written = scratch.emitSortedEdges(node, offsets[node], targets, labels, comparisonMap)
        check(written == outdeg[node]) { "Forward adjacency mismatch for node $node: wrote $written edges, expected ${outdeg[node]}" }
    }

    return GraphStore.PrecomputedAdjacency(numNodes, targets, offsets) to labels
}

private const val ADJACENCY_POLL_MASK = 1023

internal fun checkAdjacencyInterrupted() {
    checkThreadInterrupted { CancellationException("Adjacency traversal interrupted") }
}

/** Optional cache failures can fall back to the forward graph. Cancellation must reach the caller. */
internal inline fun <T> optionalBackwardCache(operation: () -> T): T? = try {
    operation()
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (interrupted: InterruptedException) {
    Thread.currentThread().interrupt()
    throw CancellationException("Adjacency traversal interrupted").apply { initCause(interrupted) }
} catch (_: Exception) {
    checkAdjacencyInterrupted()
    null
}

/** Forward defines the inverse even when an older reader has published a backward BVGraph. */
internal fun loadBackwardGraph(
    dir: Path, forward: ImmutableGraph, identity: String? = GraphManifest.identity(dir)
): ImmutableGraph {
    checkAdjacencyInterrupted()
    val expected = buildBackwardGraphFromForward(forward)
    val files = listOf(BACKWARD_DATA, BACKWARD_OFFSETS, BACKWARD_PROPERTIES).map(dir::resolve)
    val compressed = when {
        files.all { Files.notExists(it, NOFOLLOW_LINKS) } ->
            persistAndLoadBackwardGraph(dir, expected, identity) ?: compressAndLoadTransientBackwardGraph(expected)
        files.all { Files.isRegularFile(it, NOFOLLOW_LINKS) } -> optionalBackwardCache {
            loadPersistedBackwardGraph(dir, identity)?.takeIf { sameAdjacency(expected, it) }
        }
        else -> null
    }
    checkAdjacencyInterrupted()
    return compressed ?: expected
}

private fun sameAdjacency(expected: ImmutableGraph, persisted: ImmutableGraph): Boolean {
    if (persisted.numNodes() != expected.numNodes() || persisted.numArcs() != expected.numArcs()) return false
    return (0 until expected.numNodes()).all { node ->
        if ((node and ADJACENCY_POLL_MASK) == 0) checkAdjacencyInterrupted()
        val degree = expected.outdegree(node)
        degree == persisted.outdegree(node) && Arrays.equals(
            expected.successorArray(node), 0, degree, persisted.successorArray(node), 0, degree)
    }
}

internal fun ByteArray.forwardLabel(start: Int, position: Int, from: Int, to: Int): Int {
    if (position < 0) throw GraphIntegrityException("Inverse edge $from -> $to has no forward arc")
    val index = start + position
    if (index !in indices) throw GraphIntegrityException("Missing edge label at $index for $from -> $to")
    return this[index].toInt() and BYTE_MASK
}

/**
 * Build backward (transpose) adjacency from forward BVGraph. Two passes over the compressed forward graph -- no intermediate
 * collections. Memory: IntArray(totalEdges) + IntArray(numNodes+1) + IntArray(numNodes) work array.
 */
internal fun buildBackwardGraphFromForward(forward: ImmutableGraph): GraphStore.PrecomputedImmutableGraph {
    val numNodes = forward.numNodes()

    // Pass 1: count indegree
    val backwardDeg = IntArray(numNodes)
    for (node in 0 until numNodes) {
        if ((node and ADJACENCY_POLL_MASK) == 0) checkAdjacencyInterrupted()
        val succs = forward.successorArray(node)
        val outdeg = forward.outdegree(node)
        for (i in 0 until outdeg) {
            if (i != 0 && (i and ADJACENCY_POLL_MASK) == 0) checkAdjacencyInterrupted()
            backwardDeg[succs[i]]++
        }
    }

    // Build offsets
    val offsets = IntArray(numNodes + 1)
    for (i in 0 until numNodes) {
        if ((i and ADJACENCY_POLL_MASK) == 0) checkAdjacencyInterrupted()
        val next = offsets[i].toLong() + backwardDeg[i].toLong()
        require(next <= Int.MAX_VALUE) { "Graph has too many edges for in-memory transpose: $next" }
        offsets[i + 1] = next.toInt()
    }

    // Pass 2: fill targets
    val targets = IntArray(offsets[numNodes])
    val fillPos = IntArray(numNodes)
    for (node in 0 until numNodes) {
        if ((node and ADJACENCY_POLL_MASK) == 0) checkAdjacencyInterrupted()
        val succs = forward.successorArray(node)
        val outdeg = forward.outdegree(node)
        for (i in 0 until outdeg) {
            if (i != 0 && (i and ADJACENCY_POLL_MASK) == 0) checkAdjacencyInterrupted()
            val to = succs[i]
            targets[offsets[to] + fillPos[to]] = node
            fillPos[to]++
        }
    }

    // Sort each node's predecessors
    for (node in 0 until numNodes) {
        if ((node and ADJACENCY_POLL_MASK) == 0) checkAdjacencyInterrupted()
        val start = offsets[node]
        val end = offsets[node + 1]
        java.util.Arrays.sort(targets, start, end)
    }

    return GraphStore.PrecomputedImmutableGraph(GraphStore.PrecomputedAdjacency(numNodes, targets, offsets))
}
