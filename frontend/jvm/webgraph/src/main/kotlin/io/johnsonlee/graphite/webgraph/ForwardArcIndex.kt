package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.webgraph.ImmutableGraph
import java.util.Arrays

/**
 * BVGraph caches the last degree and bit position even for reads. Each reverse iterator needs
 * its own reader for label lookups. WebGraph copies the cursor state and shares the compressed data.
 */
internal class ForwardArcIndex(forward: ImmutableGraph, private val cumulativeOutdeg: IntArray) {
    private val reader = forward.copy()

    fun find(from: Int, to: Int): Int {
        val pos = Arrays.binarySearch(reader.successorArray(from), 0, reader.outdegree(from), to)
        return if (pos >= 0) cumulativeOutdeg[from] + pos else -1
    }
}
