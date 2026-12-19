package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.ComparisonOp
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.ControlFlowKind
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertSame

class LargeCorpusExpectationTest {
    @Test
    fun `approval requires the exact product identity and corpus and changes only graph totals`() {
        val identity = "a".repeat(64)
        val original = LargeCorpusBaselines.tika
        val approved = ApprovedCorpusCounts(1, 2, 3, 4, 5)
        val approvals = mapOf((identity to "tika") to approved)
        assertSame(original, applyApprovedCounts(original, "b".repeat(64), approvals))
        assertSame(original, applyApprovedCounts(original, null, approvals))
        assertSame(LargeCorpusBaselines.hive, applyApprovedCounts(LargeCorpusBaselines.hive, identity, approvals))
        assertEquals(original.copy(nodeCount = 1, sourceEdgeCount = 2, persistedEdgeCount = 3,
            methodCount = 4, callSiteCount = 5, legacyArcCount = null), applyApprovedCounts(original, identity, approvals))
    }

    @Test
    fun `unapproved products retain historical baselines and invalid identities fail`() {
        assertEquals(LargeCorpusBaselines.tika, LargeCorpusBaselines.forProduct("tika", "a".repeat(64)))
        for (invalid in listOf("arbitrary", "a".repeat(40), "a".repeat(63), "a".repeat(65), "A".repeat(64))) {
            assertFailsWith<IllegalArgumentException> { LargeCorpusBaselines.forProduct("tika", invalid) }
        }
        assertFailsWith<IllegalArgumentException> { ApprovedCorpusCounts(-1, 2, 3, 4, 5) }
    }

    @Test
    fun `only the reviewed product activates the three exact lossless expectations`() {
        val approved = LargeCorpusBaselines.LOSSLESS_PRODUCT
        val other = (if (approved.first() == '0') "1" else "0") + approved.drop(1)
        for ((id, arcs, edges) in listOf(
            Triple("tika", 4_353_588L, 4_407_617L),
            Triple("hive", 6_376_682L, 6_457_747L),
            Triple("kotlin-compiler", 3_785_858L, 3_840_026L)
        )) {
            val default = LargeCorpusBaselines.forProduct(id, null)
            assertSame(default, LargeCorpusBaselines.forProduct(id, other))
            val legacy = LargeCorpusBaselines.forProduct(id, LargeCorpusBaselines.LEGACY_PRODUCT)
            assertEquals(default.copy(persistedEdgeCount = arcs, legacyArcCount = null), legacy)
            assertEquals(legacy.copy(persistedEdgeCount = edges, legacyArcCount = arcs), LargeCorpusBaselines.forProduct(id, approved))
        }
        assertFailsWith<IllegalStateException> { LargeCorpusBaselines.forProduct("unknown", approved) }
        assertFailsWith<IllegalArgumentException> { ApprovedCorpusCounts(3, 2, 3, 1, 1, 1) }
        assertFailsWith<IllegalArgumentException> { ApprovedCorpusCounts(3, 2, 2, 1, 1, 2) }
    }

    private fun graph(vararg edges: Edge) = DefaultGraph.Builder().apply {
        repeat(3) { addNode(IntConstant(NodeId(it), it)) }
        edges.forEach { addEdge(it) }
    }.build()

    @Test
    fun `a count change cannot select the transition or hide a dropped duplicated or mutated edge`() {
        val pass = DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.PARAMETER_PASS)
        val assign = pass.copy(kind = DataFlowKind.ASSIGN)
        val old = LargeCorpusBaselines.tika.copy(nodeCount = 3, sourceEdgeCount = 3, persistedEdgeCount = 1, legacyArcCount = null)
        val next = old.copy(persistedEdgeCount = 2, legacyArcCount = 1)
        for ((first, last) in listOf(pass to assign, assign to pass)) {
            val source = graph(first, first, last)
            val legacy = EdgeCounts.source(source, old)
            val lossless = EdgeCounts.source(source, next)
            legacy.verify(graph(last), old)
            lossless.verify(graph(first, last), next)
            assertFailsWith<AssertionError> { legacy.verify(graph(first), old) }
            assertFailsWith<AssertionError> { legacy.verify(graph(first, last), old) }
            assertFailsWith<AssertionError> { lossless.verify(graph(last), next) }
            assertFailsWith<AssertionError> { lossless.verify(graph(first, first, last), next) }
            assertFailsWith<AssertionError> { lossless.verify(graph(first, first), next) }
            assertFailsWith<AssertionError> { lossless.verify(graph(first, last.copy(to = NodeId(2))), next) }
            assertFailsWith<AssertionError> { EdgeCounts.source(source, old.copy(persistedEdgeCount = 2)) }
            assertFailsWith<AssertionError> { EdgeCounts.source(graph(first, last), next) }
            assertFailsWith<AssertionError> { EdgeCounts.source(graph(first, first, first), next) }
        }
    }

    @Test
    fun `readback preserves comparison presence operands operators and both call flags`() {
        val comparison = BranchComparison(ComparisonOp.EQ, NodeId(2))
        val branch = ControlFlowEdge(NodeId(0), NodeId(1), ControlFlowKind.BRANCH_TRUE, comparison)
        val call = CallEdge(NodeId(0), NodeId(1), isVirtual = false, isDynamic = true)
        val next = LargeCorpusBaselines.hive.copy(nodeCount = 3, sourceEdgeCount = 2, persistedEdgeCount = 2, legacyArcCount = 1)
        val expected = EdgeCounts.source(graph(branch, call), next)
        expected.verify(graph(branch, call), next)
        for (changed in listOf(branch.copy(comparison = null), branch.copy(comparison = comparison.copy(operator = ComparisonOp.NE)),
            branch.copy(comparison = comparison.copy(comparandNodeId = NodeId(1))))) {
            assertFailsWith<AssertionError> { expected.verify(graph(changed, call), next) }
            val twoBranches = EdgeCounts.source(graph(branch, changed), next)
            twoBranches.verify(graph(branch, changed), next)
            assertFailsWith<AssertionError> { twoBranches.verify(graph(branch, branch), next) }
        }
        for (changed in listOf(call.copy(isVirtual = true), call.copy(isDynamic = false))) {
            assertFailsWith<AssertionError> { expected.verify(graph(branch, changed), next) }
        }
    }
}
