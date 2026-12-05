package io.johnsonlee.graphite.graph

/**
 * A live retained dataset generation, including facts outside the legacy graph API.
 *
 * A view that retains this capability must expose its complete persistence inventory: nodes,
 * outgoing edges, metadata and enumerable enum declarations. Preservation checks that projection,
 * not every query or point lookup implemented by an arbitrary view. A transforming view cannot
 * hide new declarations behind point lookups; it must expose their inventory for serialization.
 * Resource access must still refer to the retained source. Released sources and changed persisted
 * projections are refused before publication rather than copied or stripped of facts.
 *
 * Recompiled Kotlin Graph delegation forwards this capability. Precompiled delegating wrappers and
 * manual proxies must be rebuilt or explicitly forward [Graph.preservation]; their inherited null
 * default cannot discover a hidden source. A caller holding the source may explicitly obtain its
 * capability and pass the view to [preservedGraph] before saving the returned retained graph.
 */
interface GraphPreservation {
    /** Verify the complete writer-visible projection of [view] and return its live retained source. */
    fun preservedGraph(view: Graph): Graph
}
