package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.webgraph.BVGraph
import it.unimi.dsi.webgraph.Transform
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption

/**
 * A generation stamp identifies the source, but cannot authenticate the three derived files.
 * Reproduce the writer's encoding from forward adjacency. Offline loading never opens a serialized offset cache.
 */
internal fun checkTransposeOwnership(dir: Path, digest: String?) {
    require(backwardGraphIdentity(dir) == digest) { "Stale transpose in $dir" }
    val nodes = requireNotNull(ForwardProperties.read(dir, "nodes")).toInt()
    val arcs = Files.size(dir.resolve(GraphStore.LABELS_FILE))
    require(nodes >= 0 && arcs <= Int.MAX_VALUE)
    NodeIdSpace.requireBounded(readGraphNodeDataHeader(dir).second, nodes - 1)
    require(Files.size(dir.resolve(NODE_OFFSETS_FILE)) == NODE_OFFSET_DATA_START + nodes.toLong() * Long.SIZE_BYTES)
    val scratch = Files.createTempDirectory("graph-transpose-check")
    try {
        val forward = BVGraph.loadOffline(dir.resolve(GraphStore.FORWARD_GRAPH).toString())
        require(forward.numNodes() == nodes && forward.numArcs() == arcs)
        storeBackwardGraph(scratch, Transform.transpose(forward))
        if (digest != null) {
            Files.writeString(scratch.resolve(BACKWARD_PROPERTIES), "$BACKWARD_IDENTITY_KEY=$digest\n", StandardOpenOption.APPEND)
        }
        for (name in listOf("backward.graph", "backward.offsets", BACKWARD_PROPERTIES)) {
            require(Files.mismatch(dir.resolve(name), scratch.resolve(name)) == -1L) { "Unrecognized $name in $dir" }
        }
    } finally {
        scratch.toFile().deleteRecursively()
    }
}
