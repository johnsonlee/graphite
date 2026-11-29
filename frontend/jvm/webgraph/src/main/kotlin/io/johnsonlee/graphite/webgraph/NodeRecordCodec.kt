package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.Node

/**
 * Collect all unique strings from a list of nodes. The record's codec ([collectNodeStrings], [graphNodeTagOf],
 * [writeGraphNode], [readGraphNode]) is generated from `backend/storage/schema/node-records.txt`: `GeneratedNodeRecords.kt`.
 */
internal fun collectGraphNodeStrings(nodes: Iterable<Node>, dest: MutableSet<String>) {
    for (node in nodes) {
        collectNodeStrings(node, dest)
    }
}
