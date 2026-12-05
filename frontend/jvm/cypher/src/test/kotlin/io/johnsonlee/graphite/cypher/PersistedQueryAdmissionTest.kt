package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.GraphWorkConsumer
import io.johnsonlee.graphite.graph.NodeIdCandidateLookup
import io.johnsonlee.graphite.graph.RelationshipEndpoint
import io.johnsonlee.graphite.graph.RelationshipEndpointSource
import io.johnsonlee.graphite.graph.PersistedNodeIntegrity
import io.johnsonlee.graphite.graph.StringMatchMode
import io.johnsonlee.graphite.graph.StringPropertyDisjunctionProjection
import io.johnsonlee.graphite.graph.StringPropertyPredicate
import io.johnsonlee.graphite.graph.StringPropertyProjectionRow
import java.util.function.IntPredicate
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.test.assertSame

class PersistedQueryAdmissionTest : QueryPipelineTestFixture() {
    private open class Reader(val backing: Graph) : Graph by backing, PersistedNodeIntegrity {
        val nodes = mutableListOf<Set<Class<out Node>>?>()
        val ids = mutableListOf<NodeId>()
        var beforeLookup: () -> Unit = {}
        var lookedUp = 0
        var beforeValidation: () -> Unit = {}

        override fun validateNodeMembers(type: Class<out Node>, check: () -> Unit) = check()

        override fun checkedNodes(
        type: Class<out Node>, posting: IntPredicate?, inspected: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<Node> =
            backing.nodes(type).filter { node ->
                inspected?.consume()
                posting?.test(node.id.value) != false
            }.onEach { beforeValidation(); check() }

        override fun checkedNodeCount(type: Class<out Node>, check: () -> Unit): Long {
            check()
            return backing.nodes(type).count().toLong()
        }

        override fun checkedNode(id: NodeId, check: () -> Unit): Node? {
            lookedUp++
            ids.add(id)
            beforeLookup()
            check()
            return backing.node(id)
        }

        override fun validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit) {
            nodes.add(types)
            beforeValidation()
            check()
        }
    }

    private open class IdReader(graph: Graph) : Reader(graph), NodeIdCandidateLookup {
        override fun <T : Node> nodesMatchingId(
            type: Class<T>, predicate: IntPredicate, workConsumer: GraphWorkConsumer?
        ): Sequence<T>? = null
    }

    private class EndpointReader(graph: Graph) : IdReader(graph), RelationshipEndpointSource {
        var frames = 0
        var values = 0

        override fun endpoint(id: NodeId, check: () -> Unit): RelationshipEndpoint? {
            check()
            return backing.node(id)?.let { node ->
                object : RelationshipEndpoint {
                    override val id = node.id
                    override val type = node.javaClass
                    override fun checkFrame() {
                        frames++
                    }

                    override fun read(): Node {
                        values++
                        return node
                    }
                }
            }
        }

        override fun endpoints(
            type: Class<out Node>, posting: IntPredicate?, inspected: GraphWorkConsumer?, check: () -> Unit
        ): Sequence<RelationshipEndpoint> = backing.nodes(type).mapNotNull { node ->
            inspected?.consume()
            if (posting?.test(node.id.value) == false) null else endpoint(node.id, check)
        }
    }

    @Test
    fun `endpoint enumeration and qualified lookups check frames without decoding identity projections`() {
        val graph = DefaultGraph.Builder().addNode(IntConstant(NodeId(1), 42))
            .addEdge(CallEdge(NodeId(1), NodeId(9), isVirtual = false)).build()
        val reader = EndpointReader(graph)
        val legacy = IdReader(graph)
        val budget = CypherExecutionBudget(maxWorkUnits = 1000)
        val local = CypherExecutor(reader, budget)
        val cross = CrossGraphCypherExecutor(listOf(CypherGraph("app", reader), CypherGraph("old", legacy)), budget)
        assertEquals(1, local.execute("MATCH (n:IntConstant) RETURN id(n) AS id").rows.single()["id"])
        val contains = "MATCH (n) WHERE n.qualifiedId CONTAINS ':1' RETURN n.qualifiedId AS id LIMIT 5"
        assertEquals(listOf("app:1", "old:1"), cross.execute(contains).rows.map { it["id"] })
        val exact = "MATCH (n) WHERE elementId(n) = 'app:1' RETURN n.id AS id"
        assertEquals(1, cross.execute(exact).rows.single()["id"])
        assertEquals(0, reader.values)
        assertTrue(reader.frames >= 3)
        assertFailsWith<GraphIntegrityException> { local.execute("MATCH (n:IntConstant)-[:CALL]->(t) RETURN id(t)") }
    }

    @Test
    fun `limited counts report the graphs of bound nodes and preserve unbounded metadata counts`() {
        val sources = listOf(
            CypherGraph("app", Reader(graph)), CypherGraph("empty", Reader(DefaultGraph.Builder().build())),
            CypherGraph("lib", Reader(graph))
        )
        val executor = CrossGraphCypherExecutor(sources)
        val anonymous = "MATCH (:CallSite) RETURN count(*) AS total"
        val named = "MATCH (c:CallSite) RETURN count(*) AS total"
        fun row(ids: List<String>) = mapOf("total" to 4L, RESULT_METADATA_KEY to mapOf(RESULT_GRAPH_IDS_KEY to ids))
        val contributors = listOf("app", "lib")
        assertEquals(row(emptyList()), executor.execute(anonymous, maxRows = 2).rows.single())
        assertEquals(row(emptyList()), executor.execute("$anonymous LIMIT 1").rows.single())
        assertEquals(row(contributors), executor.execute(named, maxRows = 2).rows.single())
        assertEquals(row(contributors), executor.execute(anonymous).rows.single())
    }

    @Test
    fun `limited persisted count charges occurrences even when no row is returned`() {
        val reader = Reader(graph)
        reader.beforeValidation = { error("Counting must not read node payloads") }
        val query = "MATCH (n:IntConstant) RETURN count(n) AS total LIMIT "
        val context = CypherExecutionContext(CypherExecutionBudget(2))
        val empty = CypherExecutor(reader, context).execute(query + "0")
        assertEquals(listOf("total"), empty.columns)
        assertEquals(emptyList(), empty.rows)
        assertEquals(2L, context.diagnostics.workUnitsConsumed)
        assertFailsWith<CypherBudgetExceededException> { CypherExecutor(reader, context).execute(query + "1") }
        assertEquals(2L, CypherExecutor(reader).execute(query + "1").rows.single()["total"])
    }

    @Test
    fun `persisted predicate reads propagate the selected lookup failure and cancellation`() {
        val failure = GraphIntegrityException("Missing StringConstant lookup")
        val context = CypherExecutionContext(CypherExecutionBudget(100))
        val cancelled = CypherQueryCancelledException("Cancelled during typed candidate search")
        val reader = object : Reader(graph) {
            override fun <T : Node> checkedStringNodes(
                type: Class<T>, predicate: StringPropertyPredicate, limit: Int, work: GraphWorkConsumer?, check: () -> Unit
            ): Sequence<T>? {
                assertEquals<Class<out Node>>(StringConstant::class.java, type)
                assertEquals(StringPropertyPredicate("value", null, StringMatchMode.CONTAINS, "ell"), predicate)
                check()
                throw failure
            }

            override fun <T : Node> checkedStringNodes(
                type: Class<T>, predicates: List<StringPropertyPredicate>, limit: Int, work: GraphWorkConsumer?, check: () -> Unit
            ): Sequence<T>? {
                assertEquals<Class<out Node>>(CallSiteNode::class.java, type)
                assertEquals(listOf(StringPropertyPredicate("callee_name", null, StringMatchMode.CONTAINS, "sav")), predicates)
                context.cancellationSignal.cancel(cancelled)
                check()
                error("Cancellation checkpoint returned")
            }
        }
        val ex = CypherExecutor(reader, context)
        assertSame(failure, assertFailsWith<GraphIntegrityException> {
            ex.execute("MATCH (n:StringConstant) WHERE n.value CONTAINS 'ell' RETURN n.value AS value LIMIT 1")
        })
        assertSame(cancelled, assertFailsWith<CypherQueryCancelledException> {
            ex.execute("MATCH (n:CallSiteNode) WHERE n.callee_name CONTAINS 'sav' RETURN n.line AS line LIMIT 1")
        })
    }

    @Test
    fun `single and leading source projections use checked rows and retain source provenance`() {
        val reader = object : Reader(graph), StringPropertyDisjunctionProjection {
            override fun projectStringPropertyDisjunction(
                type: Class<out Node>, predicates: List<StringPropertyPredicate>, projectedProperties: List<String>,
                limit: Int, workConsumer: GraphWorkConsumer?
            ): List<StringPropertyProjectionRow>? = error("Persisted projections require the checked reader")

            override fun checkedStringRows(
                type: Class<out Node>, predicates: List<StringPropertyPredicate>, properties: List<String>, limit: Int,
                work: GraphWorkConsumer?, check: () -> Unit
            ): List<StringPropertyProjectionRow> {
                check()
                assertEquals<Class<out Node>>(CallSiteNode::class.java, type)
                assertEquals(listOf("caller_name"), properties)
                assertEquals(listOf(StringPropertyPredicate("callee_name", null, StringMatchMode.CONTAINS, "sav")), predicates)
                val call = backing.node(callSite1) as CallSiteNode
                return listOf(StringPropertyProjectionRow(listOf(call.caller.name)))
            }
        }
        val query = "MATCH (n:CallSiteNode) WHERE n.callee_name CONTAINS 'sav' RETURN n.caller_name AS caller LIMIT 1"
        assertEquals(listOf("process"), CypherExecutor(reader).execute(query).rows.map { it["caller"] })
        val sources = List(40) { CypherGraph("source-$it", reader) }
        val row = CrossGraphCypherExecutor(sources).execute(query).rows.single()
        assertEquals("process", row["caller"])
        assertEquals(mapOf(RESULT_GRAPH_IDS_KEY to listOf("source-0")), row[RESULT_METADATA_KEY])
    }

    @Test
    fun `only endpoints consumed in the pattern direction are looked up`() {
        val reader = Reader(graph)
        val executor = CypherExecutor(reader)
        val rel = "MATCH (a:IntConstant)-[:DATA_FLOW]->(b:ParameterNode) RETURN a.value AS v"
        assertEquals(listOf(42), executor.execute("$rel LIMIT 1").rows.map { it["v"] })
        assertEquals(listOf(param1), reader.ids)
        reader.ids.clear()
        assertEquals(emptyList(), executor.execute(rel.replace("-[:DATA_FLOW]->", "<-[:DATA_FLOW]-") + " LIMIT 1").rows)
        assertEquals(emptyList(), reader.ids)
        assertEquals(emptyList(), executor.execute(rel.replace("DATA_FLOW", "UNKNOWN_EDGE") + " LIMIT 1").rows)
        assertEquals(emptyList(), reader.ids)
        assertEquals(emptyList(), executor.execute("$rel LIMIT 0").rows)
        assertEquals(emptyList(), reader.ids)
    }

    @Test
    fun `relationship checks preserve work units and cancellation before an inline property rejects`() {
        val reader = Reader(graph)
        val query = "MATCH (a:IntConstant)-[:DATA_FLOW {kind:'ASSIGN'}]->(b) RETURN a.value AS v LIMIT 1"
        val control = CypherExecutionContext(CypherExecutionBudget(1000))
        assertEquals(emptyList(), CypherExecutor(graph, control).execute(query).rows)
        val units = control.diagnostics.workUnitsConsumed
        kotlin.test.assertTrue(units > 1)
        val exact = CypherExecutionContext(CypherExecutionBudget(units))
        assertEquals(emptyList(), CypherExecutor(reader, exact).execute(query).rows)
        assertEquals(units, exact.diagnostics.workUnitsConsumed)
        assertEquals(listOf(param1), reader.ids)
        assertFailsWith<CypherBudgetExceededException> {
            CypherExecutor(reader, CypherExecutionContext(CypherExecutionBudget(units - 1))).execute(query)
        }
        val cancelled = CypherQueryCancelledException("cancelled during relationship target read")
        val context = CypherExecutionContext(CypherExecutionBudget(1000))
        reader.beforeLookup = { context.cancellationSignal.cancel(cancelled) }
        assertSame(cancelled, assertFailsWith<CypherQueryCancelledException> { CypherExecutor(reader, context).execute(query) })
    }

    @Test
    fun `zero result filtered UNION branch does not consume the node family`() {
        val reader = Reader(graph)
        reader.beforeValidation = { error("Unexpected node access") }
        val query = "RETURN 1 AS x UNION ALL MATCH (n:IntConstant) WHERE false RETURN n.value AS x LIMIT 0"
        assertEquals(1, CypherExecutor(reader).execute(query).rows.size)
        assertEquals(emptyList(), reader.nodes)
    }

    @Test
    fun `cancellation during checked enumeration reaches the caller with its original reason`() {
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
