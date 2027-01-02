package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.webgraph.ImmutableGraph

/**
 * A reverse walk can revisit the same high-degree source for each destination.
 * Keep at most one 4–64 KiB target array on this graph. Publish the ID and
 * immutable snapshot together so an eviction cannot change a reader's view.
 */
internal class ForwardLookup(private val forward: ImmutableGraph) {
    private class Row(val source: Int, val targets: IntArray)

    @Volatile private var recent: Row? = null

    fun position(from: Int, to: Int): Int {
        val targets = cached(from) ?: synchronized(forward) {
            cached(from) ?: forward.snapshotSuccessors(from).also {
                if (it.size in MIN_TARGETS..MAX_TARGETS) recent = Row(from, it)
            }
        }
        return targets.binarySearch(to)
    }

    private fun cached(from: Int): IntArray? = recent?.takeIf { it.source == from }?.targets

    private companion object {
        const val MIN_TARGETS = 4096 / Int.SIZE_BYTES
        const val MAX_TARGETS = 65536 / Int.SIZE_BYTES
    }
}
