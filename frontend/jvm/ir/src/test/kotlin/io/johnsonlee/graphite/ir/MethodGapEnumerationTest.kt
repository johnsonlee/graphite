package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import io.johnsonlee.graphite.ir.v1.FactValue
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class MethodGapEnumerationTest {
    private val first = "ab".repeat(32)
    private val second = "cd".repeat(32)

    /** An inventory of one family that is not the statement. */
    private val other: ByteArray =
        FactInventory.newBuilder()
            .setContractVersion(FACT_CONTRACT_VERSION)
            .addFamilies(
                FactFamily.newBuilder()
                    .setIdentity(FactIdentity.newBuilder().setNamespace("probe").setName("other").setVersion(1))
                    .addRoles(FactRole.newBuilder().setName("key").setType(FactType.FACT_TYPE_STRING)))
            .build()
            .toByteArray()

    private fun families(inventory: ByteArray?): List<FactFamily> = FactInventories.parse(inventory!!) { true }.familiesList

    @Test
    fun `the statement is one record of the stated definition, naming its domain and its evidence`() {
        val family = families(MethodGapEnumeration.attested(null, first)).single()
        assertEquals(METHOD_GAP_ENUMERATION_IDENTITY, family.identity)
        assertEquals(METHOD_GAP_ENUMERATION_ROLES, family.rolesList)
        // It is about the two derived definitions, and claims to list every domain the producer enumerates.
        assertEquals(listOf(METHOD_ANALYSIS_GAP_IDENTITY, ANALYSIS_SCOPE_IDENTITY), family.dependenciesList)
        assertEquals(FactCoverage.FACT_COVERAGE_COMPLETE, family.coverage)
        assertEquals(
            listOf(mapOf("domain" to "held-methods-of-analyzed-classes", "evidence" to first)), FactInventories.rows(family, "g"))
        // A stored definition is not one a reader derives.
        assertFalse(METHOD_GAP_ENUMERATION_IDENTITY in DERIVED_IDENTITIES)
    }

    @Test
    fun `a save replaces the statement it carried and keeps every other family in place`() {
        val carried = MethodGapEnumeration.attested(other, first)
        assertEquals(listOf("other", "method-gap-enumeration"), families(carried).map { it.identity.name })
        val again = MethodGapEnumeration.attested(carried, second)
        assertEquals(listOf("other", "method-gap-enumeration"), families(again).map { it.identity.name })
        assertEquals(second, FactInventories.rows(families(again).last(), "g").single()["evidence"])
    }

    @Test
    fun `without the statement an inventory is the bytes it was, and nothing when it held nothing else`() {
        assertNull(MethodGapEnumeration.without(null))
        assertSame(other, MethodGapEnumeration.without(other))
        assertNull(MethodGapEnumeration.without(MethodGapEnumeration.attested(null, first)))
        assertContentEquals(other, MethodGapEnumeration.without(MethodGapEnumeration.attested(other, first)))
        assertFalse(MethodGapEnumeration.claims(null))
        assertFalse(MethodGapEnumeration.claims(other))
        assertTrue(MethodGapEnumeration.claims(MethodGapEnumeration.attested(other, first)))
    }

    @Test
    fun `a graph answers a statement only when it binds the evidence the statement names`() {
        val stated = MethodGapEnumeration.attested(other, first)
        val parsed = FactInventory.parseFrom(stated)
        // The same evidence, however its digest is spelled: answered as it is.
        assertSame(parsed, MethodGapEnumeration.projected(parsed) { first })
        assertSame(parsed, MethodGapEnumeration.projected(parsed) { first.uppercase() })
        assertTrue(MethodGapEnumeration.names(stated) { first })
        // Other evidence, or none: left out of the answer, with every other family still there.
        for (bound in listOf(second, null)) {
            assertEquals(FactInventory.parseFrom(other), MethodGapEnumeration.projected(parsed) { bound })
            assertFalse(MethodGapEnumeration.names(stated) { bound })
        }
        assertNull(MethodGapEnumeration.projected(FactInventory.parseFrom(MethodGapEnumeration.attested(null, first))) { null })
        // An inventory without a statement is answered as it is and names nothing, and the evidence is never asked for:
        // answering for it reads and verifies the evidence, which only a statement about it warrants.
        val unasked = { error("the evidence is read only for a statement about it") }
        val plain = FactInventory.parseFrom(other)
        assertSame(plain, MethodGapEnumeration.projected(plain, unasked))
        assertFalse(MethodGapEnumeration.names(other, unasked))
        assertFalse(MethodGapEnumeration.names(null, unasked))
    }

    /**
     * The same cases the Rust reader refuses (`facts_tests.rs`,
     * `a_statement_about_the_evidence_is_answered_only_for_the_evidence_it_names`): a family under the identity that is not
     * exactly the statement, though it names the evidence the graph binds, is a claim no graph answers or carries.
     */
    @Test
    fun `a family under the identity that is not exactly the statement is answered by no graph, whatever digest it names`() {
        val exact = FactInventory.parseFrom(MethodGapEnumeration.attested(null, first)).getFamilies(0)
        val record = exact.getRecords(0)
        // The family with its one record changed, or with its definition changed.
        fun withRecord(change: FactRecord.Builder.() -> Unit) = exact.toBuilder().setRecords(0, record.toBuilder().apply(change))
        fun withField(role: Int, value: FactValue.Builder) =
            withRecord { setFields(role, record.getFields(role).toBuilder().setValue(value)) }
        fun about(vararg identities: FactIdentity) = exact.toBuilder().clearDependencies().addAllDependencies(identities.toList())
        val others =
            mapOf(
                "another domain" to withField(0, FactValue.newBuilder().setStringValue("every-method")),
                "no claim" to exact.toBuilder().setCoverage(FactCoverage.FACT_COVERAGE_UNKNOWN),
                "one prerequisite" to about(METHOD_ANALYSIS_GAP_IDENTITY),
                "a prerequisite twice" to exact.toBuilder().addDependencies(ANALYSIS_SCOPE_IDENTITY),
                "other prerequisites" to about(ENUM_DECLARATION_IDENTITY, CLASS_ORIGIN_IDENTITY),
                "another role name" to exact.toBuilder().setRoles(1, exact.getRoles(1).toBuilder().setName("digest")),
                "no record" to exact.toBuilder().clearRecords(),
                "two records" to exact.toBuilder().addRecords(record),
                "a record without its evidence" to withRecord { removeFields(1) },
                "evidence of another type" to withField(1, FactValue.newBuilder().setBoolValue(true)),
                "the domain given twice" to withRecord { addFields(record.getFields(0)) })
        for ((name, family) in others) {
            val inventory = FactInventory.newBuilder().setContractVersion(FACT_CONTRACT_VERSION).addFamilies(family).build()
            assertTrue(MethodGapEnumeration.claims(inventory.toByteArray()), name)
            assertFalse(MethodGapEnumeration.names(inventory.toByteArray()) { first }, name)
            assertNull(MethodGapEnumeration.projected(inventory) { first }, name)
        }
        // The exact one, for the same digest, is answered.
        val stated = FactInventory.newBuilder().setContractVersion(FACT_CONTRACT_VERSION).addFamilies(exact).build()
        assertTrue(MethodGapEnumeration.names(stated.toByteArray()) { first })
    }

    @Test
    fun `replacing or removing the statement keeps the rest of the inventory as it was, its version included`() {
        val stated = FactInventory.parseFrom(MethodGapEnumeration.attested(other, first))
        // 2 is the contract of an inventory that holds a record reference, which this build reads; 3 is one it does not,
        // which the strict check refuses. Neither is turned into another by replacing or removing the statement.
        for (version in listOf(FACT_REFERENCE_CONTRACT_VERSION, 3)) {
            val later = stated.toBuilder().setContractVersion(version).build()
            assertEquals(version, FactInventory.parseFrom(MethodGapEnumeration.attested(later.toByteArray(), second)).contractVersion)
            assertEquals(version, FactInventory.parseFrom(MethodGapEnumeration.without(later.toByteArray())).contractVersion)
            assertEquals(version, MethodGapEnumeration.projected(later) { null }!!.contractVersion)
        }
        // The supported one passes the strict check as it stands; the future one does not, statement or no statement.
        FactInventories.check(stated.toBuilder().setContractVersion(FACT_REFERENCE_CONTRACT_VERSION).build()) { true }
        val future = stated.toBuilder().setContractVersion(3).build()
        assertTrue("contract version 3" in assertFailsWith<FactInventoryException> { FactInventories.check(future) { true } }.message!!)
        // A statement written into no inventory starts one of the first contract: it holds no record reference.
        assertEquals(FACT_CONTRACT_VERSION, FactInventory.parseFrom(MethodGapEnumeration.attested(null, first)).contractVersion)
    }
}
