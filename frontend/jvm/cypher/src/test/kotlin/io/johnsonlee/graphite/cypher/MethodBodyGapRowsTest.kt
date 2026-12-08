package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.ClassEvidence
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MethodEvidence
import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.ir.MethodGapEnumeration
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/**
 * The report a query makes of `graphite:method-body-gap@1`: under a graph's attested scope, each known method-body gap
 * with its recorded status and stated reason, beside what the graph does hold of that method. What the graph holds is an
 * observation; nothing in the report says a body's calls are all there, and a graph that does not answer its producer's
 * statement reports `ABSENT`, never "no gap". The Rust engine answers the same query the same way
 * (`fact_rows_tests.rs`, and `backend/bench/completeness-states-e2e.py` on real bytecode).
 */
class MethodBodyGapRowsTest {
    private val unit = TypeDescriptor("void")

    private fun method(owner: String, name: String) = MethodDescriptor(TypeDescriptor(owner), name, emptyList(), unit)

    private val heavy = method("app.Service", "heavy")
    private val now = method("app.Service", "now")
    private val whole = method("app.Service", "whole")
    private val kept = method("app.Failed", "kept")
    private val target = method("lib.Gateway", "send")

    private fun graph(attested: Boolean, listed: Map<MethodDescriptor, AnalysisStatus>): Graph {
        val builder = DefaultGraph.Builder()
        listOf(heavy, now, whole, kept).forEach(builder::addMethod)
        // The part of `heavy` that was read holds one call; `whole` was read entirely and holds one; `kept` is of a class
        // that failed after it was read.
        builder.addNode(CallSiteNode(NodeId(1), heavy, target, 3, null, emptyList()))
        builder.addNode(CallSiteNode(NodeId(2), whole, target, 9, null, emptyList()))
        builder.addNode(CallSiteNode(NodeId(3), kept, target, 4, null, emptyList()))
        builder.setAnalysisCompleteness(
            AnalysisCompleteness(
                scope = AnalysisIdentity(includePackages = listOf("app")),
                artifacts = emptyMap(),
                classes =
                    mapOf(
                        "app.Service" to ClassEvidence(null, AnalysisStatus.ANALYZED),
                        "app.Failed" to ClassEvidence(null, AnalysisStatus.RESOLUTION_FAILED)),
                methods = listed.entries.associate { (method, status) -> method.identity to MethodEvidence(status) }))
        if (attested) builder.setFactInventory(MethodGapEnumeration.attested(null, "cd".repeat(32)))
        return builder.build()
    }

    private val listed = mapOf(heavy to AnalysisStatus.INCOMPLETE, now to AnalysisStatus.NATIVE, kept to AnalysisStatus.NO_BODY)

    private val state =
        "UNWIND facts('graphite', 'method-body-gap', 1) AS g " +
            "RETURN g.graphId AS graph, g.coverage AS coverage, size(g.records) AS n"

    private val report =
        "UNWIND facts('graphite', 'method-body-gap', 1) AS g UNWIND g.records AS r " +
            "OPTIONAL MATCH (c:CallSite) WHERE c.caller_class + '.' + c.caller_name + c.caller_descriptor = r.method " +
            "RETURN r.method AS method, r.status AS status, r.reason AS reason, r.enumeration.key.domain AS domain, " +
            "r.enumeration.target.name AS statement, count(c) AS observed_calls ORDER BY method"

    @Test
    fun `the report lists each known gap of the attested domain beside what the graph holds of the method`() {
        val executor = CypherExecutor(graph(attested = true, listed))
        assertEquals(listOf("COMPLETE" to 2L), executor.execute(state).rows.map { it["coverage"] to (it["n"] as Number).toLong() })
        val rows = executor.execute(report).rows.map { row -> row.mapValues { (_, value) -> (value as? Number)?.toLong() ?: value } }
        assertEquals(
            listOf(
                // A body read in part: its one call in the graph is an observation, and the method stays a known gap.
                mapOf(
                    "method" to "app.Service.heavy()V",
                    "status" to "INCOMPLETE",
                    "reason" to "body-partly-read",
                    "domain" to MethodGapEnumeration.DOMAIN,
                    "statement" to "method-gap-enumeration",
                    "observed_calls" to 1L),
                mapOf(
                    "method" to "app.Service.now()V",
                    "status" to "NATIVE",
                    "reason" to "no-analyzable-bytecode",
                    "domain" to MethodGapEnumeration.DOMAIN,
                    "statement" to "method-gap-enumeration",
                    "observed_calls" to 0L)),
            rows)
        // The listed method of the failed class is outside the claim, and still in the recorded list; the calls the graph
        // holds answer an ordinary query as they did.
        val recorded = "UNWIND facts('graphite', 'method-analysis-gap', 1) AS g RETURN g.coverage AS coverage, size(g.records) AS n"
        assertEquals(listOf("UNKNOWN" to 3L), executor.execute(recorded).rows.map { it["coverage"] to (it["n"] as Number).toLong() })
        assertEquals(3L, (executor.execute("MATCH (c:CallSite) RETURN count(c) AS n").rows.single()["n"] as Number).toLong())
    }

    @Test
    fun `an attested graph without a gap, an unattested graph and a graph without evidence are three answers`() {
        val clean = graph(attested = true, emptyMap())
        val unattested = graph(attested = false, listed)
        val bare = DefaultGraph.Builder().build()
        val graphs = listOf(CypherGraph("clean", clean), CypherGraph("unattested", unattested), CypherGraph("bare", bare))
        val states = CrossGraphCypherExecutor(graphs).execute(state).rows
        assertEquals(
            listOf(listOf("clean", "COMPLETE", 0L), listOf("unattested", "ABSENT", 0L), listOf("bare", "ABSENT", 0L)),
            states.map { listOf(it["graph"], it["coverage"], (it["n"] as Number).toLong()) })
        assertEquals(emptyList(), CypherExecutor(unattested).execute(report).rows)
    }

    @Test
    fun `a cancelled query ends the lookup of the method inventory`() {
        val source = graph(attested = true, listed)
        val identity = listOf("graphite", "method-body-gap", 1L).map { CypherExpr.Literal(it) }
        val call = CypherExpr.FunctionCall("facts", identity)
        fun evaluate(allowed: Int): Int {
            var polls = 0
            val check = { if (++polls > allowed) throw InterruptedException("cancelled") }
            val facts = FactRows(listOf(CypherGraph("g", source)), qualified = false)
            ExpressionEvaluator({ null }, check, source, facts).evaluate(call, emptyMap())
            return polls
        }
        // Uncancelled, the call polls for the listed methods it charges and again for each method the inventory is asked
        // about; cancelled at any poll before the last, it ends there.
        val polls = evaluate(Int.MAX_VALUE)
        assertEquals(true, polls > listed.size)
        for (allowed in 0 until polls) assertFailsWith<InterruptedException>("$allowed") { evaluate(allowed) }
    }
}
