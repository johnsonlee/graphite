package io.johnsonlee.graphite.schema

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull

class FactSelectionTest {
    private val id = DefinitionId("test.selection", "record", "1")
    private fun row(vararg values: Pair<String, FactValue>) = FactRecord(RecordRef("source", id, "r"), mapOf(*values))
    private fun registry(type: FactType) = FactRegistry(listOf(FactDefinition(id, "Selection contract", mapOf(
        "value" to FactRole(type, false), "required" to FactRole(FactType.Scalar.STRING, true)))))
    private val required = "required" to FactValue.Text("kept")
    private fun FactRegistry.select(predicate: FactPredicate) = compileSelection(FactSelectionSpec(id, listOf("value"), listOf(predicate)))

    @Test
    fun `absence null and empty collections remain distinct and scoped identity survives projection`() {
        val registry = registry(FactType.Nullable(FactType.ListOf(FactType.Scalar.I32, true, true)))
        val absent = row(required)
        val explicitNull = row(required, "value" to FactValue.Null)
        val empty = row(required, "value" to FactValue.ListValue(emptyList()))
        val isAbsent = registry.select(FactPredicate.Absent("value"))
        assertEquals(emptyMap(), assertNotNull(isAbsent.select(absent)).roles)
        assertNull(isAbsent.select(explicitNull))
        assertNull(isAbsent.select(empty))
        val isPresent = registry.select(FactPredicate.Present("value"))
        assertNull(isPresent.select(absent))
        assertEquals(explicitNull.reference, assertNotNull(isPresent.select(explicitNull)).reference)
        val equalsNull = registry.select(FactPredicate.Equals("value", FactValue.Null))
        assertNull(equalsNull.select(absent))
        assertNotNull(equalsNull.select(explicitNull))
        assertNull(equalsNull.select(empty))
    }

    @Test
    fun `predicate equality uses declared order and preserves original duplicate occurrences`() {
        val values = listOf(FactValue.I32(2), FactValue.I32(1), FactValue.I32(2))
        val shuffled = FactValue.ListValue(listOf(FactValue.I32(2), FactValue.I32(2), FactValue.I32(1)))
        for (ordered in listOf(false, true)) {
            val registry = registry(FactType.ListOf(FactType.Scalar.I32, ordered, true))
            val selected = registry.select(FactPredicate.Equals("value", shuffled))
                .select(row(required, "value" to FactValue.ListValue(values)))
            if (ordered) assertNull(selected) else {
                assertEquals(FactValue.ListValue(values), assertNotNull(selected).roles["value"])
                assertNull(registry.select(FactPredicate.Equals("value", FactValue.ListValue(values.dropLast(1))))
                    .select(row(required, "value" to FactValue.ListValue(values))))
            }
        }
    }

    @Test
    fun `scalar width float bits opaque grammar and reference scope are not coerced`() {
        val signed = registry(FactType.Scalar.I32)
        assertFailsWith<IllegalArgumentException> { signed.select(FactPredicate.Equals("value", FactValue.I64(1))) }
        val floating = registry(FactType.Scalar.F32)
        for ((left, right) in listOf(0u to 0x80000000u, 0x7fc00001u to 0x7fc00002u)) {
            val selection = floating.select(FactPredicate.Equals("value", FactValue.F32(left)))
            assertNotNull(selection.select(row(required, "value" to FactValue.F32(left))))
            assertNull(selection.select(row(required, "value" to FactValue.F32(right))))
        }
        val opaque = registry(FactType.Opaque("jvm.descriptor"))
        assertFailsWith<IllegalArgumentException> {
            opaque.select(FactPredicate.Equals("value", FactValue.Opaque("other.grammar", "I")))
        }
        val references = registry(FactType.RecordRef(id))
        val expected = RecordRef("source", id, "same")
        val selection = references.select(FactPredicate.Equals("value", FactValue.Ref(expected)))
        assertNotNull(selection.select(row(required, "value" to FactValue.Ref(expected))))
        assertNull(selection.select(row(required, "value" to FactValue.Ref(expected.copy(scope = "other")))))
    }

    @Test
    fun `projection and false predicates cannot hide corruption`() {
        val registry = registry(FactType.Scalar.I32)
        val selection = registry.select(FactPredicate.Absent("value"))
        assertFailsWith<IllegalArgumentException> { selection.select(row("value" to FactValue.I32(1))) }
        assertFailsWith<IllegalArgumentException> {
            selection.select(row(required, "value" to FactValue.I32(1), "unknown" to FactValue.Null))
        }
        assertFailsWith<IllegalArgumentException> {
            registry.compileSelection(FactSelectionSpec(id, listOf("unknown")))
        }
        assertFailsWith<IllegalArgumentException> { registry.select(FactPredicate.Present("unknown")) }
        assertFailsWith<IllegalArgumentException> {
            selection.select(row(required).copy(reference = RecordRef("source", id.copy(version = "2"), "r")))
        }
    }
}
