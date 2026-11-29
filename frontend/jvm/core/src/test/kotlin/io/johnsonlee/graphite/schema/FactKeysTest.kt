package io.johnsonlee.graphite.schema

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue

class FactKeysTest {
    @Test
    fun comparesFullKeysUnderCollisionsAcrossGrowthAndChecksForwardTargets() {
        FactKeys { 1 }.use { keys ->
            for (index in 0..132) {
                val key = "same-prefix-$index".toByteArray()
                keys.requireTarget(key)
                assertTrue(keys.add(key))
            }
            for (index in 0..132) assertFalse(keys.add("same-prefix-$index".toByteArray()))
            keys.verifyTargets()
            keys.requireTarget("same-prefix-133".toByteArray())
            assertFails { keys.verifyTargets() }
        }
    }

    @Test
    fun fixedTypeKeysKeepPresenceFloatBitsIntegerWidthsAndListTreeBranchIdentity() {
        val scalars = listOf(
            FactType.Scalar.NULL to FactValue.Null, FactType.Scalar.BOOL to FactValue.Bool(false),
            FactType.Scalar.I32 to FactValue.I32(Int.MIN_VALUE), FactType.Scalar.I64 to FactValue.I64(Long.MIN_VALUE),
            FactType.Scalar.U32 to FactValue.U32(UInt.MAX_VALUE), FactType.Scalar.U64 to FactValue.U64(ULong.MAX_VALUE),
            FactType.Scalar.F32 to FactValue.F32(0x80000000u), FactType.Scalar.F64 to FactValue.F64(0x7ff8000000000001u),
            FactType.Scalar.STRING to FactValue.Text("未记录"), FactType.Scalar.NODE_REF to FactValue.NodeRef("domain", 1u),
            FactType.Opaque("descriptor") to FactValue.Opaque("descriptor", "(I)V"))
        scalars.forEach { (type, value) -> assertEquals(normalized(value, type), normalized(value, type)) }
        assertNotEquals(normalized(FactValue.F32(0x80000000u), FactType.Scalar.F32), normalized(FactValue.F32(0u), FactType.Scalar.F32))
        val id = DefinitionId("source", "target", "1")
        val ref = FactValue.Ref(RecordRef("scope", id, "a"))
        assertNotEquals(normalized(ref, FactType.RecordRef(id)),
            normalized(FactValue.Ref(ref.reference.copy(scope = "another")), FactType.RecordRef(id)))
        val def = FactDefinition(id, "An empty record", emptyMap())
        def.validateShape(FactRecord(ref.reference, emptyMap()))
        assertFails { def.validateShape(FactRecord(ref.reference.copy(definition = id.copy(name = "other")), emptyMap())) }
        val nullable = FactType.Nullable(FactType.Scalar.STRING)
        assertNotEquals(normalized(FactValue.Null, nullable), normalized(FactValue.Text(""), nullable))
        val list = FactType.ListOf(FactType.Scalar.I32, true, true)
        val a = FactValue.ListValue(listOf(FactValue.I32(0), FactValue.I32(1)))
        val b = FactValue.ListValue(a.values.reversed())
        assertNotEquals(normalized(a, list), normalized(b, list))
        val record = FactType.Record(mapOf("a" to FactRole(nullable, false)))
        val presentNull = FactValue.Record(mapOf("a" to FactValue.Null))
        assertNotEquals(normalized(FactValue.Record(emptyMap()), record), normalized(presentNull, record))
    }
}
