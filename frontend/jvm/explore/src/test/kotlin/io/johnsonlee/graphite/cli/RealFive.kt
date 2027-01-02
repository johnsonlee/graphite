package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.webgraph.GraphField
import io.johnsonlee.graphite.webgraph.GraphFieldKey
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import java.nio.file.Path

// Private test namespace only. Never assign invented source columns to real call sites.
private const val TEST_FIELD = 65538
internal fun fieldKey(family: Int, kind: Int) = GraphFieldKey(family, kind, TEST_FIELD)
private typealias Rows = Map<Long, Int>
private val logical = GraphFieldKey(2, 0, 65539)
private data class Truth(val rows: Map<GraphFieldKey, Rows>, val semantic: ByteArray)
private fun derive(g: Graph): Truth {
    val bag = FlowBag()
    val calls = mutableMapOf<Long, Int>()
    val flows = mutableMapOf<Long, Int>()
    val counts = mutableMapOf(1L to 0, 8L to 0, 12L to 0)
    for (node in g.nodes(Node::class.java)) {
        val id = node.id.value
        require(id >= 0)
        when (node) {
            is CallSiteNode -> {
                check(calls.put(id.toLong(), node.arguments.size) == null)
                counts[12L] = counts.getValue(12L) + 1
            }
            is LocalVariable -> counts[8L] = counts.getValue(8L) + 1
            is StringConstant -> counts[1L] = counts.getValue(1L) + 1
            else -> Unit
        }
        for (edge in g.outgoing(node.id)) {
            if (edge !is DataFlowEdge) continue
            check(edge.from == node.id && edge.to.value >= 0)
            bag.add(SemanticFlow(id, edge.to.value, edge.kind.name))
            val pair = flowKey(id, edge.to.value, edge.kind.name)
            flows[pair] = Math.incrementExact(flows[pair] ?: 0)
        }
    }
    require(calls.isNotEmpty() && flows.isNotEmpty())
    return Truth(linkedMapOf(
        fieldKey(1, 12) to calls,
        fieldKey(2, 0) to flows,
        fieldKey(3, 0) to mapOf(0L to Math.toIntExact(checkNotNull(g.methodCount()))),
        fieldKey(4, 1) to mapOf(0L to g.declaredTypes().fields.size),
        fieldKey(5, 2) to counts
    ), bag.encode())
}

private fun verify(g: Graph, expected: Truth, additional: Boolean) {
    val decoded = derive(g)
    check(decoded.rows == expected.rows && decoded.semantic.contentEquals(expected.semantic))
    if (!additional) {
        check(GraphStore.fieldKeys(g).isEmpty())
        return
    }
    check(GraphStore.fieldKeys(g) == expected.rows.keys + logical)
    val fieldBytes = checkNotNull(GraphStore.field(g, logical))
    check(fieldBytes.wire == 2 && fieldBytes.size == expected.semantic.size.toLong())
    check(fieldBytes.openStream().use { it.readBytes() }.contentEquals(expected.semantic))
    for ((k, rows) in expected.rows) {
        val field = checkNotNull(GraphStore.field(g, k))
        check(field.wire == 1 && field.size == 12L * rows.size)
        for ((id, v) in rows) check(field.value(id) == v)
        check(field.value(Long.MAX_VALUE) == null)
    }
}

private inline fun <T> loaded(path: Path, mode: GraphStore.LoadMode, run: (Graph) -> T): T {
    val g = GraphStore.load(path, mode)
    return try { run(g) } finally { (g as? AutoCloseable)?.close() }
}

object WriteFive {
    @JvmStatic
    fun main(args: Array<String>) {
        proveOrdering()
        require(Runtime.getRuntime().maxMemory() == (4L shl 30))
        val names = Files.readAllLines(Path.of(args[0]))
        require(names.size == 64 && names.toSet().size == 64)
        val root = Path.of(args[1]).toRealPath()
        val output = Files.createDirectory(Path.of(args[2])).toRealPath()
        for (state in listOf("plain", "added", "preserved", "changed")) Files.createDirectory(output.resolve(state))
        for (name in names) {
            val input = root.resolve(name).toRealPath()
            require(input.parent == root && name == input.fileName.toString())
            val plain = output.resolve("plain").resolve(name)
            val added = output.resolve("added").resolve(name)
            val saved = output.resolve("preserved").resolve(name)
            val columns = loaded(input, GraphStore.LoadMode.MAPPED) { g ->
                check(GraphStore.fieldKeys(g).isEmpty())
                val values = derive(g)
                GraphStore.saveWithFields(g, plain, emptyList(), 2, true)
                GraphStore.saveWithFields(g, added, values.rows.map { GraphField.sparse(it.key, it.value) } +
                    GraphField.bytes(logical, 2, values.semantic), 2, true)
                values
            }
            loaded(added, GraphStore.LoadMode.MAPPED) { g ->
                verify(g, columns, true)
                GraphStore.saveWithFields(g, saved, emptyList(), 2, true)
                if (name == names.first()) {
                    val key = fieldKey(3, 0)
                    val change = mapOf(0L to Math.incrementExact(columns.rows.getValue(key).getValue(0L)))
                    val changed = output.resolve("changed").resolve(name)
                    GraphStore.saveWithFields(g, changed, listOf(GraphField.sparse(key, change)), 2, true)
                    check(GraphStore.verify(changed).isEmpty())
                    loaded(changed, GraphStore.LoadMode.MAPPED) { copy ->
                        check(derive(copy).rows == columns.rows)
                        check(GraphStore.fieldKeys(copy) == columns.rows.keys + logical)
                        for ((id, rows) in columns.rows) {
                            val field = checkNotNull(GraphStore.field(copy, id))
                            val expected = if (id == key) change else rows
                            for ((row, value) in expected) check(field.value(row) == value)
                        }
                    }
                }
            }
            for (path in listOf(plain, added, saved)) {
                check(GraphStore.verify(path).isEmpty())
                for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                    loaded(path, mode) { verify(it, columns, path != plain) }
                }
            }
            println(listOf("verified", name, columns.rows.values.joinToString(",") { it.size.toString() }).joinToString("\t"))
        }
    }
}
