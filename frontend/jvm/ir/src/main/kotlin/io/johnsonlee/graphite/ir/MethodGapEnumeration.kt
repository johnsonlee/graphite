package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactField
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactValue

/**
 * The stored family `graphite:method-gap-enumeration@1` (`backend/storage/schema/fact-definitions.txt`): a producer's
 * statement that, within one domain, every method whose status is not `ANALYZED` is listed in the graph's completeness
 * evidence. It is one record in a graph's fact inventory, so it is carried by every save and a reader that predates the
 * inventory refuses the graph instead of dropping the statement.
 *
 * The record names the evidence it was made about by that evidence's SHA-256 trailer. A save writes it for the evidence it
 * writes ([attested]). A graph's own inventory bytes are never rewritten by a read: a statement whose evidence the graph no
 * longer binds stays in them, is left out of what the graph answers ([projected]), and is not one a save may carry
 * ([names]). Nothing here reads the evidence or decides who may make the statement: that is the producer's marker,
 * [io.johnsonlee.graphite.graph.MethodGapAttestationSource].
 *
 * Every function that takes bytes expects an inventory the strict check ([FactInventories.parse]) has accepted.
 */
object MethodGapEnumeration {
    /** The one domain a producer enumerates: the methods the graph holds whose class the evidence records as `ANALYZED`. */
    const val DOMAIN = "held-methods-of-analyzed-classes"

    /** The two definitions the statement is about, which it declares as its dependencies. */
    private val ABOUT = setOf(METHOD_ANALYSIS_GAP_IDENTITY, ANALYSIS_SCOPE_IDENTITY)

    /** [inventory], or a new one, holding the statement about [evidence] in place of any it held; all else is kept. */
    fun attested(inventory: ByteArray?, evidence: String): ByteArray {
        val family =
            FactFamily.newBuilder()
                .setIdentity(METHOD_GAP_ENUMERATION_IDENTITY)
                .setCoverage(FactCoverage.FACT_COVERAGE_COMPLETE)
                .addAllDependencies(ABOUT)
                .addAllRoles(METHOD_GAP_ENUMERATION_ROLES)
                .addRecords(FactRecord.newBuilder().addFields(field(0, DOMAIN)).addFields(field(1, evidence)))
                .build()
        val base = inventory?.let(FactInventory::parseFrom) ?: FactInventory.newBuilder().setContractVersion(FACT_CONTRACT_VERSION).build()
        return others(base).addFamilies(family).build().toByteArray()
    }

    /** Whether [inventory] holds a family under the statement's identity, whatever evidence it names. */
    fun claims(inventory: ByteArray?): Boolean = inventory?.let(FactInventory::parseFrom)?.let(::statement) != null

    /**
     * Whether [inventory] holds the statement about the evidence a graph binds. [bound] answers that evidence's binding, or
     * null when the graph binds none; it is asked only when the inventory holds a statement, since answering it reads the
     * evidence.
     */
    fun names(inventory: ByteArray?, bound: () -> String?): Boolean =
        inventory?.let(FactInventory::parseFrom)?.let { names(it, bound) } == true

    /** [inventory] without the statement: the same bytes when it holds none, null when it holds nothing else. */
    fun without(inventory: ByteArray?): ByteArray? {
        val parsed = inventory?.let(FactInventory::parseFrom)
        return if (parsed == null || statement(parsed) == null) inventory else rest(parsed)?.toByteArray()
    }

    /**
     * What a graph answers of [inventory], given the binding of the evidence it holds ([bound], as in [names]): the
     * inventory itself when it holds no statement or its statement names that evidence, and otherwise the inventory
     * without the statement, or null when that leaves nothing.
     */
    fun projected(inventory: FactInventory, bound: () -> String?): FactInventory? =
        if (statement(inventory) == null || names(inventory, bound)) inventory else rest(inventory)

    /** [inventory] without its statement, or null when it held nothing else. */
    private fun rest(inventory: FactInventory): FactInventory? = others(inventory).takeIf { it.familiesCount > 0 }?.build()

    private fun names(inventory: FactInventory, bound: () -> String?): Boolean {
        val evidence = statement(inventory)?.let(::evidenceOf) ?: return false
        return bound()?.equals(evidence, ignoreCase = true) == true
    }

    /**
     * The evidence [family] names when it is exactly the statement this build writes, else null: the stated roles, the
     * claim, the two definitions it is about, and one record of the one domain. A family under the identity that differs
     * in any of these says something else (another domain, no claim, other prerequisites), which no reader answers as the
     * statement and no save carries; the Rust reader holds it to the same (`facts.rs`, `bound_statement`).
     */
    private fun evidenceOf(family: FactFamily): String? {
        val fields = family.recordsList.singleOrNull()?.fieldsList.orEmpty()
        val text = { role: Int -> fields.singleOrNull { it.role == role }?.value?.takeIf { it.hasStringValue() }?.stringValue }
        val exact =
            listOf(
                family.rolesList == METHOD_GAP_ENUMERATION_ROLES,
                family.coverage == FactCoverage.FACT_COVERAGE_COMPLETE,
                family.dependenciesList.toSet() == ABOUT,
                family.dependenciesCount == ABOUT.size,
                fields.size == METHOD_GAP_ENUMERATION_ROLES.size,
                text(0) == DOMAIN)
        return text(1).takeIf { exact.all { it } }
    }

    private fun statement(inventory: FactInventory): FactFamily? =
        inventory.familiesList.firstOrNull { it.identity == METHOD_GAP_ENUMERATION_IDENTITY }

    /** [inventory] as it is but for the statement: its version, its other families in order and whatever else it carries. */
    private fun others(inventory: FactInventory): FactInventory.Builder {
        val kept = inventory.familiesList.filterNot { it.identity == METHOD_GAP_ENUMERATION_IDENTITY }
        return inventory.toBuilder().clearFamilies().addAllFamilies(kept)
    }

    private fun field(role: Int, text: String): FactField =
        FactField.newBuilder().setRole(role).setValue(FactValue.newBuilder().setStringValue(text)).build()
}
