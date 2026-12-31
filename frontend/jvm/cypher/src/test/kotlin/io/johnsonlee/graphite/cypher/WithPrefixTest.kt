package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import org.junit.Test

class WithPrefixTest {
    private val match = "MATCH (b)<-[r]-(a) "
    private val query = match + "WITH a, b LIMIT 256 RETURN count(*) AS n, sum(id(a)) AS sources, sum(id(b)) AS targets"
    private val ring = DefaultGraph.Builder().apply {
        repeat(512) { addNode(IntConstant(NodeId(it), it)) }
        repeat(512) { addEdge(DataFlowEdge(NodeId(it), NodeId((it + 1) % 512), DataFlowKind.ASSIGN)) }
    }.build()

    private fun assertAggregate(result: CypherResult) {
        val row = result.rows.single()
        assertEquals(256L, row["n"])
        val targets = ring.nodes(Node::class.java).take(256).map { it.id.value.toLong() }.toList()
        assertEquals(targets.sumOf { (it + 511) % 512 }.toDouble(), row["sources"])
        assertEquals(targets.sum().toDouble(), row["targets"])
    }

    @Test
    fun `the output cap leaves the intermediate limit intact`() {
        val executor = CypherExecutor(ring)
        assertAggregate(executor.execute(query, 32))
        assertAggregate(executor.execute(query + " LIMIT 1", 32))
        val rows = executor.execute(match + "WITH a, b LIMIT 256 RETURN id(a) AS src", 32).rows
        val expected = ring.nodes(Node::class.java).take(32).map { (it.id.value + 511) % 512 }.toList()
        assertEquals(expected, rows.map { (it["src"] as Number).toInt() })
    }

    @Test
    fun `a pure projection stops after the requested complete matches`() {
        var incoming = 0
        val counted = object : Graph by ring {
            override fun incoming(id: NodeId): Sequence<Edge> = ring.incoming(id).onEach { incoming++ }
        }
        assertAggregate(CypherExecutor(counted, CypherExecutionBudget(1000000)).execute(query))
        assertEquals(256, incoming)
    }

    @Test
    fun `only complete matches count and parallel kinds retain their order`() {
        val target = ring.nodes(Node::class.java).drop(10).first().id
        val source = NodeId(501)
        val kinds = listOf(DataFlowKind.PARAMETER_PASS, DataFlowKind.ASSIGN)
        var visits = 0
        val sparse = object : Graph by ring {
            override fun incoming(id: NodeId): Sequence<Edge> {
                visits++
                return if (id == target) kinds.asSequence().map { DataFlowEdge(source, target, it) } else emptySequence()
            }
        }
        val result = CypherExecutor(sparse).execute(
            match + "WITH a AS x, b, r LIMIT 2 RETURN id(x) AS src, id(b) AS dst, r.kind AS kind"
        )
        assertEquals(kinds.map { it.name }, result.rows.map { it["kind"] })
        assertEquals(List(2) { source.value }, result.rows.map { (it["src"] as Number).toInt() })
        assertEquals(List(2) { target.value }, result.rows.map { (it["dst"] as Number).toInt() })
        assertEquals(11, visits)
    }

    @Test
    fun `the complete prefix is charged and cancellation interrupts traversal`() {
        val context = CypherExecutionContext(CypherExecutionBudget(768))
        assertAggregate(CypherExecutor(ring, context).execute(query, 32))
        assertEquals(768L, context.diagnostics.workUnitsConsumed)
        assertFailsWith<CypherBudgetExceededException> {
            CypherExecutor(ring, CypherExecutionBudget(767)).execute(query, 32)
        }
        val interrupted = CypherExecutionContext(CypherExecutionBudget(768))
        var seen = 0
        val cancelling = object : Graph by ring {
            override fun incoming(id: NodeId): Sequence<Edge> = ring.incoming(id).onEach {
                if (++seen == 10) interrupted.cancellationSignal.cancel()
            }
        }
        assertFailsWith<CypherQueryCancelledException> { CypherExecutor(cancelling, interrupted).execute(query, 32) }
        assertEquals(10, seen)
    }

    @Test
    fun `prefix does not cross filters sorting distinct or calculated expressions`() {
        listOf(
            "WITH DISTINCT a", "WITH a WHERE id(a) > 5", "WITH a ORDER BY id(a)", "WITH a SKIP 10",
            "WITH id(a) AS x", "WITH count(*) AS n"
        ).forEach { projection ->
            assertEquals(null, projectedMatchPrefix(CypherDslAdapter.parse(match + projection + " LIMIT 1 RETURN 1")), projection)
        }
        listOf(
            "OPTIONAL MATCH (b)<-[r]-(a)", "MATCH p=(b)<-[r]-(a)", "MATCH (b)<-[r*1..2]-(a)",
            "MATCH (b)<-[r]-(a), (c)", "MATCH (b)<-[r]-(a {value: 2})", "MATCH (b)<-[r]-(a) WHERE id(b) > 1"
        ).forEach { pattern ->
            assertEquals(null, projectedMatchPrefix(CypherDslAdapter.parse("$pattern WITH a LIMIT 1 RETURN a")), pattern)
        }
        val executor = CypherExecutor(ring)
        val result = executor.execute(match + "WITH a LIMIT 1 MATCH (c) RETURN count(*) AS n", 32)
        assertEquals(512L, result.rows.single()["n"])
        val union = executor.execute(query + " UNION ALL " + query, 32)
        assertEquals(listOf(256L, 256L), union.rows.map { it["n"] })
    }
}
