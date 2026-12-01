package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.PersistedNodeIntegrity
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertSame

class PersistedQueryAdmissionTest : QueryPipelineTestFixture() {
    private data class Step(val source: Class<out Node>, val types: Set<String>, val incoming: Boolean)

    private class Reader(val backing: Graph) : Graph by backing, PersistedNodeIntegrity {
        val nodes = mutableListOf<Set<Class<out Node>>?>()
        val steps = mutableListOf<Step>()
        var beforeLookup: () -> Unit = {}
        var lookedUp = 0
        var beforeValidation: () -> Unit = {}

        override fun checkedNode(id: NodeId, check: () -> Unit): Node? {
            lookedUp++
            beforeLookup()
            check()
            return backing.node(id)
        }

        override fun validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit) {
            nodes.add(types)
            beforeValidation()
            check()
        }

        override fun validateRelationshipRecords(
            sourceType: Class<out Node>, edgeTypes: Set<String>, incoming: Boolean, check: () -> Unit
        ) {
            check()
            steps.add(Step(sourceType, edgeTypes, incoming))
        }
    }

    private fun domain(pattern: String): Reader = Reader(graph).also {
        validatePersistedDomains(listOf(CypherGraph("test", it)), CypherDslAdapter.parse("MATCH $pattern RETURN 1")) {}
    }

    @Test
    fun `both endpoint anchors contribute their actual traversal direction`() {
        val integer = IntConstant::class.java
        val string = StringConstant::class.java
        val types = setOf("DATA_FLOW")
        val forward = domain("(a:IntConstant)-[:DATA_FLOW]->(b:StringConstant)")
        val backward = domain("(a:IntConstant)<-[:DATA_FLOW]-(b:StringConstant)")
        assertEquals(setOf<Class<out Node>>(integer, string), forward.nodes.single())
        assertEquals(listOf(Step(integer, types, false), Step(string, types, true)), forward.steps)
        assertEquals(listOf(Step(integer, types, true), Step(string, types, false)), backward.steps)
        assertEquals(forward.steps + backward.steps, domain("(a:IntConstant)-[:DATA_FLOW]-(b:StringConstant)").steps)
    }

    @Test
    fun `multihop includes physical intermediate kinds but zero hops and unknown types read no adjacency`() {
        val steps = listOf(Step(Node::class.java, emptySet(), false), Step(Node::class.java, emptySet(), true))
        for (range in listOf("*1..2", "*")) {
            val reader = domain("(a:IntConstant)-[$range]->(b:StringConstant)")
            assertNull(reader.nodes.single())
            assertEquals(steps, reader.steps)
        }
        assertEquals(emptyList(), domain("(a:IntConstant)-[*0..0]->(b:StringConstant)").steps)
        assertEquals(emptyList(), domain("(a:IntConstant)-[:UNKNOWN_EDGE]->(b:StringConstant)").steps)
        assertEquals(emptyList(), domain("(a:Method)-[:DATA_FLOW]->(b:UnknownKind)").steps)
        assertNull(domain("(a)").nodes.single())
    }

    @Test
    fun `declared corrupt UNION branch is admitted before filtered rows or a zero limit`() {
        val reader = Reader(graph)
        val failure = GraphIntegrityException("Bad integer frame")
        reader.beforeValidation = { if (reader.nodes.last()?.contains(IntConstant::class.java) == true) throw failure }
        val query = "RETURN 1 AS x UNION ALL MATCH (n:IntConstant) WHERE false RETURN n.value AS x LIMIT 0"
        assertSame(failure, assertFailsWith<GraphIntegrityException> { CypherExecutor(reader).execute(query) })
        assertEquals(setOf<Class<out Node>>(IntConstant::class.java), reader.nodes.single())
    }

    @Test
    fun `a cancellation raised during admission reaches the caller with its original reason`() {
        val reader = Reader(graph)
        val context = CypherExecutionContext(CypherExecutionBudget(100))
        val cancellation = CypherQueryCancelledException("Cancelled while checking the domain")
        reader.beforeValidation = { context.cancellationSignal.cancel(cancellation) }
        assertSame(cancellation, assertFailsWith<CypherQueryCancelledException> {
            CypherExecutor(reader, context).execute("MATCH (n:IntConstant) RETURN n.value LIMIT 0")
        })
    }

    @Test
    fun `reader checkpoints preserve the graph work budget across executions`() {
        val reader = Reader(graph)
        val query = "MATCH (n:IntConstant) RETURN n.value LIMIT 0"
        val control = CypherExecutionContext(CypherExecutionBudget(100))
        val expected = CypherExecutor(object : Graph by graph {}, control).execute(query)
        assertEquals(emptyList(), expected.rows)
        val exactWork = control.diagnostics.workUnitsConsumed
        assertEquals(2L, exactWork, "the stored fixture has two integer candidates")
        val context = CypherExecutionContext(CypherExecutionBudget(exactWork))
        assertEquals(expected.rows, CypherExecutor(reader, context).execute(query).rows)
        val original = context.diagnostics
        assertEquals(control.diagnostics, original)
        val exceeded = assertFailsWith<CypherBudgetExceededException> { CypherExecutor(reader, context).execute(query) }
        assertEquals(exactWork, exceeded.maxWorkUnits)
        assertEquals(exactWork, context.diagnostics.workUnitsConsumed)
    }

    @Test
    fun `scoped path expansion shares admission with dynamic endpoint reads in both execution modes`() {
        val selected = Reader(graph)
        val other = Reader(graph)
        val sources = listOf(CypherGraph("one", selected), CypherGraph("two", other))
        val query = "MATCH (n:IntConstant)-[:DATA_FLOW*1..2]->(p:ParameterNode) WHERE graphId(n) = 'one' " +
            "RETURN n.value AS value"
        val untracked = CrossGraphCypherExecutor(sources).execute(query)
        assertEquals(listOf(42), untracked.rows.map { it["value"] })
        kotlin.test.assertTrue(selected.lookedUp > 0)
        assertEquals(0, other.lookedUp)
        val firstLookups = selected.lookedUp
        val context = CypherExecutionContext(CypherExecutionBudget(1000))
        val tracked = CrossGraphCypherExecutor(sources, context).execute(query)
        assertEquals(untracked.rows, tracked.rows)
        kotlin.test.assertTrue(selected.lookedUp > firstLookups)
        assertEquals(0, other.lookedUp)
    }

    @Test
    fun `deadline during a scoped path read preserves the original timeout`() {
        val reader = Reader(graph)
        val context = CypherExecutionContext(CypherExecutionBudget(1000))
        val timeout = CypherQueryTimeoutException(50)
        reader.beforeLookup = { context.cancellationSignal.cancel(timeout) }
        val sources = listOf(CypherGraph("one", reader), CypherGraph("two", Reader(graph)))
        val query = "MATCH (n:IntConstant)-[:DATA_FLOW*1..2]->(p:ParameterNode) WHERE graphId(n) = 'one' " +
            "RETURN n.value AS value"
        assertSame(timeout, assertFailsWith<CypherQueryTimeoutException> { CrossGraphCypherExecutor(sources, context).execute(query) })
    }

    @Test
    fun `only an absent persisted relationship endpoint is an integrity error`() {
        val reader = Reader(graph)
        val missing = NodeId(Int.MAX_VALUE)
        assertNull(readQueryNode(reader, missing, referenced = false, check = {}))
        assertEquals(graph.node(intConst42), readQueryNode(reader, intConst42, referenced = true, check = {}))
        val error = assertFailsWith<GraphIntegrityException> { readQueryNode(reader, missing, referenced = true, check = {}) }
        assertEquals("Stored relationship refers to absent node ${missing.value}", error.message)
    }
}
