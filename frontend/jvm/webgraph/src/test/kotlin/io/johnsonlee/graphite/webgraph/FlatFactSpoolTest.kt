package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.RecordRef
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull

class FlatFactSpoolTest {
    private val id = DefinitionId("vendor", "declaration", "4")
    private val owner = DefinitionId("vendor", "owner", "8")
    private val scope = "local:records"
    private val definition = FactDefinition(id, "Header", mapOf(
        "owner" to FactRole(FactType.RecordRef(owner), true),
        "name" to FactRole(FactType.Scalar.STRING, true),
        "empty" to FactRole(FactType.Scalar.STRING, true)
    ), dependencies = setOf(owner))
    private val row = FactRecord(RecordRef(scope, id, "ident"), mapOf(
        "owner" to FactValue.Ref(RecordRef(scope, owner, "local:target")),
        "name" to FactValue.Text("😀\u0000\u2028\n" + "é".repeat(35_000)),
        "empty" to FactValue.Text("")
    ))

    @Test
    fun specializationPreservesCanonicalIdentityBytes() {
        val codec = requireNotNull(FlatFactSpool.forDefinition(definition))
        val specialized = FactJson.recordEncoder<FactRecord> { row, out -> codec.writeCanonical(row, out, scope) }
        val compact = FactJson.recordEncoder(codec::writeCompact)
        val generic = FactJson.canonicalRecordEncoder()
        val genericCompact = CompactFactRecord(scope, definition)
        val quoted = FactValue.Text("<>&='\"\\")
        val variant = row.copy(roles = row.roles + ("name" to quoted))
        for (record in listOf(row, variant, row)) {
            assertContentEquals(FactWire.encodeRecord(record, generic), specialized(record))
            val sorted = record.copy(roles = record.roles.toSortedMap())
            assertContentEquals(genericCompact.encode(sorted), compact(record))
            assertEquals(record, genericCompact.decode(compact(record)))
        }
    }

    @Test
    fun distinguishesAbsentOptionalRolesFromEmptyTextAndLocalReferences() {
        val optional = definition.copy(roles = definition.roles.mapValues { (_, role) -> role.copy(required = false) })
        val layout = requireNotNull(FlatFactSpool.forDefinition(optional))
        val canonical = FactJson.recordEncoder<FactRecord> { row, out -> layout.writeCanonical(row, out, scope) }
        val compact = FactJson.recordEncoder(layout::writeCompact)
        val generic = CompactFactRecord(scope, optional)
        val none = row.copy(roles = emptyMap())
        for (record in listOf(none, row.copy(roles = mapOf("empty" to FactValue.Text(""))), row)) {
            assertContentEquals(FactWire.encodeRecord(record, FactJson.canonicalRecordEncoder()), canonical(record))
            assertContentEquals(generic.encode(record.copy(roles = record.roles.toSortedMap())), compact(record))
            assertEquals(record, generic.decode(compact(record)))
        }

        val boundary = (FACT_ITEM_BYTES - 2048 until FACT_ITEM_BYTES).last {
            generic.withinExpansionLimit(it, emptySet())
        }
        assertEquals(false, generic.withinExpansionLimit(boundary, layout.localReferences))
        assertEquals(true, generic.withinExpansionLimit(boundary, layout.localReferences, none.roles))
        assertEquals(false, generic.withinExpansionLimit(boundary, layout.localReferences, row.roles))
    }

    @Test
    fun rejectsUnsupportedRoleKindsAndEmptyDefinitions() {
        assertNull(FlatFactSpool.forDefinition(definition.copy(
            roles = definition.roles + ("node" to FactRole(FactType.Scalar.NODE_REF, true))
        )))
        assertNull(FlatFactSpool.forDefinition(definition.copy(roles = emptyMap())))
    }
}
