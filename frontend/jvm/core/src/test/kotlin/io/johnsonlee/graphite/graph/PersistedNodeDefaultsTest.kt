package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import java.util.concurrent.CancellationException
import java.util.function.IntPredicate
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class PersistedNodeDefaultsTest {
    private class CheckedSource : PersistedNodeIntegrity {
        val row = IntConstant(NodeId(7), 23)
        val domains = mutableListOf<Set<Class<out Node>>?>()
        var failure: RuntimeException? = null
        var visited = 0
        var callback: (() -> Unit)? = null

        override fun validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit) {
            domains += types
            callback = check
            check()
            failure?.let { throw it }
        }
        override fun checkedNode(id: NodeId, check: () -> Unit): Node? {
            check()
            return row.takeIf { it.id == id }
        }
        override fun validateNodeMembers(type: Class<out Node>, check: () -> Unit) { check() }
        override fun checkedNodes(
            type: Class<out Node>, posting: IntPredicate?, inspected: GraphWorkConsumer?, check: () -> Unit
        ): Sequence<Node> = sequence {
            assertEquals(IntConstant::class.java, type)
            assertNull(posting, "Omitted posting predicate must not silently reject members")
            assertNull(inspected, "Omitted inspection observer must remain absent")
            callback = check
            check()
            failure?.let { throw it }
            visited++
            yield(row)
        }
        override fun checkedNodeCount(type: Class<out Node>, check: () -> Unit): Long {
            check()
            return if (type.isInstance(row)) 1 else 0
        }
        override fun validateRelationshipRecords(
            sourceType: Class<out Node>, edgeTypes: Set<String>, incoming: Boolean, check: () -> Unit
        ) { error("No relationship operation belongs to these node fallback paths") }
    }

    @Test
    fun columnDefaultsValidateOnlyTheRequestedKindAndPreserveFailures() {
        val calls: List<(PersistedNodeIntegrity, () -> Unit) -> Boolean> = listOf(
            { source, check -> source.checkedColumnLayout(IntConstant::class.java, check) },
            { source, check -> PersistedNodeDefaults.columns(source, IntConstant::class.java, check) })
        for (call in calls) {
            val source = CheckedSource()
            var polls = 0
            val check = { polls++; Unit }
            assertTrue(call(source, check))
            assertEquals(setOf<Class<out Node>>(IntConstant::class.java), source.domains.single())
            assertSame(check, source.callback)
            assertEquals(1, polls)
            val invalid = GraphIntegrityException("node 7 has an invalid record")
            source.failure = invalid
            assertSame(invalid, assertFailsWith<GraphIntegrityException> { call(source, check) })
            val stop = CancellationException("cancelled before validation")
            assertSame(stop, assertFailsWith<CancellationException> { call(source) { throw stop } })
            source.failure = null
            assertTrue(call(source, check), "An interrupted call must not prevent a clean retry")
            assertEquals(3, polls)
        }
    }

    @Test
    fun missingAcceleratorsLeaveCheckedEnumerationAvailableWithoutChargingOrSwallowingFailure() {
        val predicate = StringPropertyPredicate("value", null, StringMatchMode.EQUALS, "23")
        val lookups: List<(PersistedNodeIntegrity, GraphWorkConsumer, () -> Unit) -> Any?> = listOf(
            { source, work, check -> source.checkedStringNodes(IntConstant::class.java, predicate, 1, work, check) },
            { source, work, check -> source.checkedStringNodes(IntConstant::class.java, listOf(predicate), 1, work, check) },
            { source, work, check -> source.checkedStringRows(
                IntConstant::class.java, listOf(predicate), listOf("value"), 1, work, check) },
            { source, work, check -> PersistedNodeDefaults.strings(source, IntConstant::class.java, predicate, 1, work, check) },
            { source, work, check -> PersistedNodeDefaults.strings(
                source, IntConstant::class.java, listOf(predicate), 1, work, check) },
            { source, work, check -> PersistedNodeDefaults.rows(
                source, IntConstant::class.java, listOf(predicate), listOf("value"), 1, work, check) })
        for (lookup in lookups) {
            val source = CheckedSource()
            var charged = 0
            var polls = 0
            val work = GraphWorkConsumer { charged++ }
            val check = { polls++; Unit }
            assertNull(lookup(source, work, check), "Null requests fallback, not a successful empty result")
            assertEquals(0, charged)
            assertEquals(0, polls)
            assertEquals(0, source.visited)
            val rows = source.checkedNodes(IntConstant::class.java, check = check).toList()
            assertEquals(listOf(source.row), rows)
            assertSame(check, source.callback)
            assertEquals(1, source.visited)
            assertEquals(1, polls)
            val stop = CancellationException("cancelled during fallback")
            val cancelled: () -> Unit = { throw stop }
            assertNull(lookup(source, work, cancelled))
            assertSame(stop, assertFailsWith<CancellationException> {
                source.checkedNodes(IntConstant::class.java, check = cancelled).toList()
            })
            val invalid = GraphIntegrityException("malformed fallback node 7")
            source.failure = invalid
            assertNull(lookup(source, work, check))
            assertSame(invalid, assertFailsWith<GraphIntegrityException> {
                source.checkedNodes(IntConstant::class.java, check = check).toList()
            })
            assertEquals(1, source.visited, "Neither failed fallback may emit a row")
            assertEquals(0, charged)
        }
    }
}
