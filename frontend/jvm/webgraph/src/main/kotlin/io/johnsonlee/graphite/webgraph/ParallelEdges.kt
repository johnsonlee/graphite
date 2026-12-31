package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.ComparisonOp
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.NodeId
import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.file.Files
import java.nio.file.Path

internal const val PARALLEL_FILE = "graph.parallel"

internal class ParallelEdges {
    private data class Extra(val label: Int, val comparison: BranchComparison?)
    private val entries = linkedMapOf<Int, MutableList<Extra>>()
    var size = 0
        private set

    fun add(index: Int, label: Int, comparison: BranchComparison?) {
        val extra = Extra(label, comparison)
        val group = entries.getOrPut(index) { mutableListOf() }
        if (extra !in group) {
            require(group.size < UShort.MAX_VALUE.toInt()) { "Too many distinct relationships on arc $index" }
            group.add(extra)
            size++
        }
    }

    fun write(dir: Path) {
        if (size == 0) return
        DataOutputStream(Files.newOutputStream(dir.resolve(PARALLEL_FILE)).buffered()).use { out ->
            out.writeInt(size)
            for ((index, group) in entries) writeGroup(out, index, group)
        }
    }

    private fun writeGroup(out: DataOutputStream, index: Int, group: List<Extra>) {
        for (edge in group) {
            out.writeInt(index)
            out.writeByte(edge.label)
            out.writeByte(edge.comparison?.operator?.ordinal ?: -1)
            edge.comparison?.let { out.writeInt(it.comparandNodeId.value) }
        }
    }

    fun expand(index: Int, primary: Edge): Sequence<Edge> =
        expandIfParallel(index, primary) ?: sequenceOf(primary)

    /** Return the complete ordered group only when this arc has additional relationships. */
    fun expandIfParallel(index: Int, primary: Edge): Sequence<Edge>? {
        val extras = if (size == 0) null else entries[index]
        if (extras == null) return null
        return sequence {
            yield(primary)
            for (edge in extras) yield(NodeSerializer.decodeEdge(edge.label, primary.from, primary.to, edge.comparison))
        }
    }

    companion object {
        fun load(dir: Path, arcs: Int, manifest: GraphManifest.Manifest?): ParallelEdges {
            val edges = ParallelEdges()
            val file = dir.resolve(PARALLEL_FILE)
            val entry = manifest?.entries?.get(PARALLEL_FILE) ?: return edges
            val bytes = Files.readAllBytes(file)
            val digest = java.security.MessageDigest.getInstance("SHA-256").digest(bytes)
            if (entry.sha256 != java.util.HexFormat.of().formatHex(digest)) {
                throw GraphIntegrityException("$PARALLEL_FILE digest mismatch")
            }
            DataInputStream(bytes.inputStream()).use { input ->
                val count = input.readInt()
                require(count > 0)
                var previous = 0
                repeat(count) {
                    val index = input.readInt()
                    require(index in previous until arcs)
                    previous = index
                    val label = input.readUnsignedByte()
                    val op = input.readByte().toInt()
                    val comparison = if (op == -1) null else BranchComparison(ComparisonOp.entries[op], NodeId(input.readInt()))
                    edges.add(index, label, comparison)
                }
                require(input.read() == -1 && edges.size == count)
            }
            return edges
        }
    }
}
