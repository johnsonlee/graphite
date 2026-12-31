package io.johnsonlee.graphite.cli

import io.javalin.Javalin
import io.javalin.json.JavalinGson
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.cypher.CypherExecutionContext
import io.johnsonlee.graphite.cypher.CypherExecutor
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import java.nio.file.Path

/** Test-only projection. No extension is exposed as a production Cypher property. */
object FieldProjectionServer {
    @JvmStatic
    fun main(args: Array<String>) {
        require(Runtime.getRuntime().maxMemory() == (4L shl 30))
        val root = Path.of(args[0]).toRealPath()
        val state = args[2]
        require(state in setOf("S0", "S1", "S2"))
        // Only keys enter the server. Expected values stay in the independent client.
        val keys = Files.readAllLines(Path.of(args[1])).associate { line ->
            val (id, call, edge) = line.split('\t')
            id to Selection(call.toInt(), edge.toLong())
        }
        require(keys.size == 64)
        GraphRegistry(root, GraphStore.LoadMode.MAPPED).use { registry ->
            keys.keys.forEach { id ->
                val base = if (args.size == 4 && id == keys.keys.first()) Path.of(args[3]).toRealPath() else root
                val path = base.resolve(id).toRealPath()
                require(path.parent == base && path.fileName.toString() == id)
                registry.load(id, path)
            }
            check(registry.ids() == keys.keys.toList())
            TopologyService(registry, TopologyQuerySource.load(null)).use { topology ->
                topology.rebuild()
                val routes = ExploreRoutes()
                val app = Javalin.create { it.jsonMapper(JavalinGson(GRAPHITE_GSON)) }
                try {
                    routes.register(app, registry, topology)
                    app.get("/test/projection") { ctx ->
                        routes.executeCypherAsync(
                            ctx,
                            acquire = { registry.acquireAll() },
                            execute = { leases, context ->
                                check(leases.size == 64)
                                val rows = leases.map { keys.getValue(it.id).query(it, context, state == "S2") }
                                mapOf("rows" to rows, "rowCount" to rows.size)
                            },
                            respond = { response, signal -> routes.cypherResponseSerializer.write(ctx, response, signal) }
                        )
                    }
                    app.start("127.0.0.1", 0)
                    println("READY64 ${app.port()}")
                    System.out.flush()
                    System.`in`.read()
                } finally {
                    app.stop()
                }
            }
        }
    }
}

private class Selection(val node: Int, val edge: Long) {
    private val source = (edge ushr 33).toInt()
    private val target = ((edge ushr 4) and 0x1fffffff).toInt()
    private val kind = flowNames[(edge and 15).toInt()]

    fun query(lease: GraphLease, context: CypherExecutionContext, stored: Boolean): Map<String, Any> {
        val graph = lease.graph
        val executor = CypherExecutor(graph, context)
        val nodeRow = executor.execute("MATCH (n:CallSite) WHERE elementId(n) = '$node' RETURN id(n) AS site LIMIT 1", 1).rows.single()
        val site = (nodeRow.getValue("site") as Number).toInt()
        val query = "MATCH (a) WHERE elementId(a) = '$source' WITH a " +
            "MATCH (a)-[r:DATAFLOW]->(b) WHERE id(b) = $target AND r.kind = '$kind' " +
            "RETURN id(a) AS src, id(b) AS dst, r.kind AS flowKind LIMIT 1"
        val row = executor.execute(query, 1).rows.single()
        val src = (row.getValue("src") as Number).toInt()
        val dst = (row.getValue("dst") as Number).toInt()
        val name = row.getValue("flowKind") as String
        val identity = flowKey(src, dst, name)
        check(site == node && identity == edge)
        fun project(family: Int, type: Int, key: Long, native: () -> Int): Map<String, Any> {
            context.cancellationSignal.throwIfCancelled()
            var reads = 0
            var hits = 0
            val value = if (stored) {
                val column = checkNotNull(GraphStore.field(graph, fieldKey(family, type)))
                reads++
                val actual = checkNotNull(column.value(key))
                hits++
                actual
            } else {
                native()
            }
            return mapOf("family" to family, "key" to key, "reads" to reads, "hits" to hits, "value" to value)
        }
        val values = listOf(
            project(1, 12, site.toLong()) { (graph.node(NodeId(site)) as CallSiteNode).arguments.size },
            project(2, 0, identity) {
                graph.outgoing(NodeId(src)).count {
                    context.cancellationSignal.throwIfCancelled()
                    it is DataFlowEdge && it.to.value == dst && it.kind.name == name
                }
            },
            project(3, 0, 0) { Math.toIntExact(checkNotNull(graph.methodCount())) },
            project(4, 1, 0) { graph.declaredTypes().fields.size },
            project(5, 2, 12) { Math.toIntExact(checkNotNull(graph.nodeCount(CallSiteNode::class.java))) }
        )
        return mapOf("graphId" to lease.id, "source" to src, "target" to dst, "kind" to name, "values" to values)
    }
}
