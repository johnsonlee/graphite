package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.MethodPattern
import it.unimi.dsi.webgraph.ImmutableGraph

internal fun MappedGraphContext.stringPropertyNodeOrder(node: Node): Long = nodeOffsets.offset(node.id.value)

internal fun MappedGraphContext.edgeCount(): Long = edgeCount

internal fun MappedGraphContext.outgoing(id: NodeId): Sequence<Edge> {
    val nodeIdx = id.value
    if (nodeIdx >= forward.numNodes()) return emptySequence()
    return adjacentEdges(nodeIdx, forward, cumulativeOutdeg[nodeIdx])
}

internal fun MappedGraphContext.incoming(id: NodeId): Sequence<Edge> {
    val nodeIdx = id.value
    val backwardGraph = backward.value
    if (nodeIdx >= backwardGraph.numNodes()) return emptySequence()
    return adjacentEdges(nodeIdx, backwardGraph, null)
}

// Outgoing arcs have contiguous labels. Incoming arcs resolve each label on the forward graph.
// Keep iterator state private and decode only the next requested relationship.
private fun MappedGraphContext.adjacentEdges(
    node: Int,
    adjacency: ImmutableGraph,
    labelStart: Int?
): Sequence<Edge> = Sequence {
    // A sequence can be iterated concurrently. Never share BVGraph's mutable read position.
    val reader = adjacency.copy()
    val degree = reader.outdegree(node)
    val neighbors = reader.successors(node)
    val reverseIndex = if (labelStart == null) ForwardArcIndex(forward, cumulativeOutdeg) else null
    object : Iterator<Edge> {
        private var position = 0
        private var group: Iterator<Edge>? = null
        private var pending: Edge? = null
        private var failed = false

        override fun hasNext(): Boolean {
            check(!failed) { "Iterator has failed." }
            if (pending == null) {
                // A decode error must leave the cursor failed, even for a direct next() retry.
                failed = true
                pending = readNext()
                failed = false
            }
            return pending != null
        }

        override fun next(): Edge {
            if (!hasNext()) throw NoSuchElementException()
            val edge = checkNotNull(pending)
            pending = null
            return edge
        }

        private fun readNext(): Edge? {
            val remaining = group
            return when {
                remaining != null && remaining.hasNext() -> remaining.next()
                position == degree -> null
                else -> {
                    val i = position++
                    val neighbor = neighbors.nextInt()
                    check(neighbor >= 0) { "Missing neighbor $i of $degree for node $node" }
                    if (reverseIndex != null) {
                        readArc(neighbor, node, reverseIndex.find(neighbor, node))
                    } else {
                        readArc(node, neighbor, checkNotNull(labelStart) + i)
                    }
                }
            }
        }

        private fun readArc(from: Int, to: Int, index: Int): Edge {
            val label = forwardLabels[index].toInt() and BYTE_MASK
            val comparison = comparisonForEdge(label, from, to, nodeDataVersion, comparisonLookup)
            val primary = NodeSerializer.decodeEdge(label, NodeId(from), NodeId(to), comparison, nodeDataVersion)
            val expanded = parallel.expandIfParallel(index, primary)?.iterator()
            group = expanded
            return expanded?.next() ?: primary
        }
    }
}

internal fun MappedGraphContext.lookupForwardLabel(from: Int, to: Int): Int {
    val index = ForwardArcIndex(forward, cumulativeOutdeg).find(from, to)
    return if (index >= 0) forwardLabels[index].toInt() and BYTE_MASK else 0
}

@Suppress("UNCHECKED_CAST")
internal fun <T : Edge> MappedGraphContext.outgoing(id: NodeId, type: Class<T>): Sequence<T> =
    outgoing(id).filter { type.isInstance(it) } as Sequence<T>

@Suppress("UNCHECKED_CAST")
internal fun <T : Edge> MappedGraphContext.incoming(id: NodeId, type: Class<T>): Sequence<T> =
    incoming(id).filter { type.isInstance(it) } as Sequence<T>

internal fun MappedGraphContext.callSites(methodPattern: MethodPattern): Sequence<CallSiteNode> =
    nodes(CallSiteNode::class.java).filter { methodPattern.matches(it.callee) }
