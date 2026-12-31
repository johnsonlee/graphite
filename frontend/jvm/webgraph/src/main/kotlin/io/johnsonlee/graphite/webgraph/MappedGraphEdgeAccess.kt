package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.MethodPattern

internal fun MappedGraphContext.stringPropertyNodeOrder(node: Node): Long = nodeOffsets.offset(node.id.value)

internal fun MappedGraphContext.edgeCount(): Long = edgeCount

internal fun MappedGraphContext.outgoing(id: NodeId): Sequence<Edge> {
    val nodeIdx = id.value
    if (nodeIdx >= forward.numNodes()) return emptySequence()
    val succs = forward.successorArray(nodeIdx)
    val outdeg = forward.outdegree(nodeIdx)
    val labelStart = cumulativeOutdeg[nodeIdx]
    return adjacentEdges(nodeIdx, succs, outdeg, labelStart)
}

internal fun MappedGraphContext.incoming(id: NodeId): Sequence<Edge> {
    val nodeIdx = id.value
    val backwardGraph = backward.value
    if (nodeIdx >= backwardGraph.numNodes()) return emptySequence()
    val preds = backwardGraph.successorArray(nodeIdx)
    val indeg = backwardGraph.outdegree(nodeIdx)
    return adjacentEdges(nodeIdx, preds, indeg, null)
}

// Outgoing arcs have contiguous labels. Incoming arcs resolve each label on the forward graph.
// Keep iterator state private and decode only the next requested relationship.
private fun MappedGraphContext.adjacentEdges(
    node: Int,
    neighbors: IntArray,
    degree: Int,
    labelStart: Int?
): Sequence<Edge> = Sequence {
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
                    val neighbor = neighbors[i]
                    if (labelStart == null) {
                        readArc(neighbor, node, forwardIndex(neighbor, node))
                    } else {
                        readArc(node, neighbor, labelStart + i)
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
    val index = forwardIndex(from, to)
    return if (index >= 0) forwardLabels[index].toInt() and BYTE_MASK else 0
}

private fun MappedGraphContext.forwardIndex(from: Int, to: Int): Int {
    val pos = java.util.Arrays.binarySearch(forward.successorArray(from), 0, forward.outdegree(from), to)
    return if (pos >= 0) cumulativeOutdeg[from] + pos else -1
}

@Suppress("UNCHECKED_CAST")
internal fun <T : Edge> MappedGraphContext.outgoing(id: NodeId, type: Class<T>): Sequence<T> =
    outgoing(id).filter { type.isInstance(it) } as Sequence<T>

@Suppress("UNCHECKED_CAST")
internal fun <T : Edge> MappedGraphContext.incoming(id: NodeId, type: Class<T>): Sequence<T> =
    incoming(id).filter { type.isInstance(it) } as Sequence<T>

internal fun MappedGraphContext.callSites(methodPattern: MethodPattern): Sequence<CallSiteNode> =
    nodes(CallSiteNode::class.java).filter { methodPattern.matches(it.callee) }
