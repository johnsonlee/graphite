package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.RecordRef
import org.junit.Assume.assumeTrue
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class CompactFactRecordTest {
    private val id = DefinitionId("test", "name \" é \u2028", "1")
    private val definition = FactDefinition(id, "test", mapOf("v" to FactRole(FactType.Scalar.STRING, true)))
    private val scope = "test\" é \u2029"
    private val reference = RecordRef(scope, id, "any/record")

    @Test
    fun readsNearLimitFullFrameAndRejectsOverflowingCompactEnvelope() {
        val codec = CompactFactRecord(scope, definition)
        val empty = FactRecord(reference, mapOf("v" to FactValue.Text("")))
        val width = FactWire.encodeRecord(empty, FactJson::bytes).size
        val full = empty.copy(roles = mapOf("v" to FactValue.Text("a".repeat(FACT_ITEM_BYTES - width))))
        val wire = FactWire.encodeRecord(full, FactJson::bytes)
        assertEquals(FACT_ITEM_BYTES, wire.size)
        assertContentEquals(wire, codec.encode(full))
        assertEquals(full, codec.decode(wire))

        val stored = mapOf("id" to reference.id, "roles" to mapOf("v" to mapOf("kind" to "string", "value" to "")))
        val overhead = FactJson.bytes(stored).size
        val tooLarge = stored + ("roles" to mapOf("v" to mapOf("kind" to "string", "value" to "a".repeat(FACT_ITEM_BYTES - overhead))))
        assertFails { codec.decode(FactJson.bytes(tooLarge)) }
    }

    @Test
    fun rejectsRoleSuppliedInBothCompactMaps() {
        val linked = FactDefinition(id, "test", mapOf("v" to FactRole(FactType.RecordRef(id), true)))
        val codec = CompactFactRecord(scope, linked)
        val roles = FactWire.recordRoles(mapOf("v" to FactValue.Ref(reference)))
        val overlapping = mapOf(
            "id" to reference.id,
            "roles" to roles,
            "local_references" to mapOf("v" to reference.id)
        )
        val failure = assertFailsWith<IllegalArgumentException> { codec.decode(FactJson.bytes(overlapping)) }
        assertEquals("Role supplied in both stored role maps", failure.message)
    }

    @Test
    fun rustWrittenDatasetRestoresOriginalTypedInventory() {
        val rust = System.getenv("GRAPHITE_COMPACT_RUST_FIXTURE")
        val legacy = System.getenv("GRAPHITE_COMPACT_LEGACY_FIXTURE")
        assumeTrue("Requires the Rust compact output and its legacy input", rust != null || legacy != null)
        val actual = FactDatasetFiles.open(Path.of(requireNotNull(rust) { "Set GRAPHITE_COMPACT_RUST_FIXTURE" }))
        val expected = FactDatasetFiles.open(Path.of(requireNotNull(legacy) { "Set GRAPHITE_COMPACT_LEGACY_FIXTURE" }))
        actual.validateAll()
        expected.validateAll()
        assertEquals(expected.inventory, actual.inventory)
        assertEquals(expected.scope, actual.scope)
        assertEquals(expected.baseBinding, actual.baseBinding)
        assertEquals(expected.coverage, actual.coverage)
        assertEquals(expected.runs, actual.runs)
        val families = expected.inventory.map { it.definition.id }.toSet()
        val actualRows = actual.validationView(families)
        val expectedRows = expected.validationView(families)
        for (family in expected.inventory) {
            val a = actualRows.records(family.definition.id).iterator()
            val b = expectedRows.records(family.definition.id).iterator()
            var count = 0uL
            while (b.hasNext()) {
                assertTrue(a.hasNext())
                assertEquals(b.next(), a.next())
                count++
            }
            assertEquals(false, a.hasNext())
            assertEquals(family.count, count)
        }
    }
}
