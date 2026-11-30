package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.EnumValueIndexSource
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphPreservation
import java.nio.file.Files
import java.nio.file.Path

/** No registry entry retains this handle: holding it keeps the source graph alive through a save. */
internal class RetainedGraphPreservation(val source: Graph, private val readerView: Path) : GraphPreservation {
    override fun preservedGraph(view: Graph): Graph {
        require(Files.isDirectory(readerView)) { "Graph generation has been released" }
        if (view === source) return source
        require(view.resources === source.resources) { "Changed resource access cannot preserve the source generation" }
        val scratch = Files.createTempDirectory("graphite-preservation-check-")
        try {
            val baseline = scratch.resolve("source")
            val candidate = scratch.resolve("view")
            serialize(source, baseline)
            serialize(withEnumInventory(view), candidate)
            require(factBaseBinding(baseline) == factBaseBinding(candidate)) {
                "Graph view changes its persisted projection; cannot preserve its retained dataset"
            }
        } finally {
            deleteFactDirectory(scratch)
        }
        require(Files.isDirectory(readerView)) { "Graph generation has been released" }
        return source
    }

    private fun withEnumInventory(view: Graph): Graph {
        if (view is EnumValueIndexSource) return view
        // A Graph-delegating wrapper still forwards enum point lookups, but Kotlin does
        // not forward optional interfaces. Query the retained inventory through the view;
        // never substitute the source's values for overridden wrapper values.
        val keys = (source as? EnumValueIndexSource)?.enumValueIndex()?.keys.orEmpty()
        return object : Graph by view, EnumValueIndexSource {
            override fun enumValueIndex(): Map<String, List<Any?>> = keys.mapNotNull { key ->
                val split = key.lastIndexOf('#')
                view.enumValues(key.substring(0, split), key.substring(split + 1))?.let { key to it }
            }.toMap()
        }
    }

    private fun serialize(graph: Graph, output: Path) {
        saveGraphFiles(graph, output, 1, false, GraphStore.CURRENT_DECLARED_TYPE_VERSION)
    }
}
