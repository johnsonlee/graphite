package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphWorkBatchConsumer
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import io.johnsonlee.graphite.ir.v1.FactValue

/** The contract an inventory that holds a record reference declares (`ir/graphite_facts.proto`). This build reads 1 and 2. */
const val FACT_REFERENCE_CONTRACT_VERSION = 2

/** A fact definition as a reader that builds none of its records needs it: its roles in order and what it depends on. */
data class FactDefinition(val roles: List<FactRole>, val dependencies: List<FactIdentity>)

/**
 * The definitions a graph holds, without their records: what a reader compares across graphs, and what names the key a record
 * reference holds. A definition the reader derives from the graph's metadata is the one
 * `backend/storage/schema/fact-definitions.txt` states; any other is a family of the graph's own inventory.
 */
object FactDefinitions {
    /** The definition of [identity] in [graph], or null when the graph neither derives nor stores it. */
    fun of(graph: Graph, identity: FactIdentity): FactDefinition? = of(graph, identity, null)

    fun of(graph: Graph, identity: FactIdentity, work: GraphWorkBatchConsumer?): FactDefinition? {
        if (identity in DERIVED_IDENTITIES) {
            val roles = DEFINITION_ROLES.getValue(identity)
            return FactDefinition(roles, FactRecordReferences.dependencies(roles))
        }
        return FactInventories.storedFamilies(graph, work).firstOrNull { it.identity == identity }?.let {
            FactDefinition(it.rolesList, it.dependenciesList)
        }
    }

    /**
     * Refuses [identity] when it is a definition read through an access of its own (`specialized` in
     * `fact-definitions.txt`). Such a family is known, so asking `facts()` for it is not "the graph does not hold it": it
     * is unavailable that way, and the answer says so, as the Rust reader's does.
     */
    fun requireSelectable(identity: FactIdentity) {
        if (identity in SPECIALIZED_IDENTITIES) {
            throw FactInventoryException(
                "${identity.namespace}:${identity.name}@${identity.version.toUInt()} is not available through facts(): " +
                    "its records are read one at a time by a pattern (MATCH (m:Method))")
        }
    }
}

/**
 * The record reference of the fact contract (`FACT_TYPE_RECORD_REF`): a role whose value is the key of a record of the
 * definition the role names as its target, in the same graph. The Rust reader holds a stored inventory to the same rules
 * (`facts.rs`, `reference_targets` and `refers`).
 */
internal object FactRecordReferences {
    /** What a reference role of a stored family refers to: the target's key role types, in role order, and the keys it holds. */
    class Target(val keyTypes: List<FactType>, val keys: Set<List<Any>>)

    /**
     * Holds [inventory] to a contract version this build reads and answers whether that version has the record reference.
     * A reference is what version 2 adds, and it needs no pass of its own to keep out of version 1: it is a value only of a
     * role that names its target, so a version-1 inventory is refused where its roles are checked ([targets]) if it declares
     * such a role, and where its values are checked if a reference appears in one.
     */
    fun allowedBy(inventory: FactInventory): Boolean {
        val version = inventory.contractVersion
        if (version != FACT_CONTRACT_VERSION && version != FACT_REFERENCE_CONTRACT_VERSION) {
            throw FactInventoryException(
                "Fact contract version ${version.toUInt()} is not $FACT_CONTRACT_VERSION or $FACT_REFERENCE_CONTRACT_VERSION")
        }
        return version == FACT_REFERENCE_CONTRACT_VERSION
    }

    /**
     * The targets of [family]'s reference roles, by role position, checked as the contract says for a stored family: a role
     * refers to a record exactly when its type says so, and only under a contract that has the reference ([allowed]); the
     * target is another family of the same inventory ([families]), not one a reader only derives, since a stored record
     * cannot be checked against that; it is one of the family's dependencies; and it has a key. [same] is the contract's
     * value equality. A role that has nothing to do with a reference costs one comparison here.
     */
    fun targets(
        family: FactFamily,
        families: Map<FactIdentity, FactFamily>,
        allowed: Boolean,
        what: String,
        same: (FactValue) -> Any,
        work: GraphWorkBatchConsumer?
    ): Map<Int, Target> {
        val targets = HashMap<Int, Target>()
        family.rolesList.forEachIndexed { at, role ->
            val reference = role.type == FactType.FACT_TYPE_RECORD_REF
            if (!reference && !role.hasTarget()) return@forEachIndexed
            val named = "$what.${role.name}"
            require(allowed, named) { "is a record reference, which contract version 1 does not have" }
            require(role.hasTarget(), named) { "is a record reference that names no target" }
            require(reference, named) { "names a target but is not a record reference" }
            require(!role.isKey, named) { "is a record reference and cannot be a key" }
            val held = families[role.target].takeIf { role.target != family.identity }
            require(held != null, named) { "refers to a definition that is not another family of this inventory" }
            require(role.target in family.dependenciesList, named) { "refers to a definition the family does not depend on" }
            val keys = held!!.rolesList.indices.filter { held.getRoles(it).isKey }
            require(keys.isNotEmpty(), named) { "refers to a definition that has no key" }
            targets[at] =
                Target(
                    keys.map { held.getRoles(it).type },
                    held.recordsList.mapTo(HashSet()) { record ->
                        work?.consume()
                        record.fieldsList.filter { it.role in keys }.map { same(it.value) }
                    })
        }
        return targets
    }

    /**
     * Whether [value] is a reference to a record [target] holds: a key of the target's key roles, each of that role's type
     * ([holds]) and not null, that one of the target's records has. Null is not one: only an optional single reference role
     * may hold it, which the record check decides.
     */
    fun refers(target: Target, value: FactValue, holds: (FactType, FactValue) -> Boolean, same: (FactValue) -> Any): Boolean {
        val key = value.recordRefValue.keyList
        val typed =
            value.valueCase == FactValue.ValueCase.RECORD_REF_VALUE &&
                key.size == target.keyTypes.size &&
                key.indices.all { key[it].valueCase != FactValue.ValueCase.NULL_VALUE && holds(target.keyTypes[it], key[it]) }
        return typed && key.map(same) in target.keys
    }

    /**
     * What a definition depends on by its roles: the definitions its reference roles refer to, each once, in role order. The
     * definitions file states a target with its role, so a derived definition's dependencies are these and no second list
     * has to agree with them.
     */
    fun dependencies(roles: List<FactRole>): List<FactIdentity> = roles.filter { it.hasTarget() }.map { it.target }.distinct()

    /**
     * A reference as a query sees it: the definition it refers to and the key of the record by the target's key role names
     * ([keyNames], in role order), `{target: {namespace, name, version}, key: {...}}`. A join compares `key` with the target's
     * own roles in the same graph; the target is named so that what was joined to is on the row. [plain] renders a key member.
     */
    fun projected(target: FactIdentity, keyNames: List<String>, value: FactValue, plain: (FactValue) -> Any?): Any? =
        when (value.valueCase) {
            FactValue.ValueCase.LIST_VALUE -> value.listValue.valuesList.map { projected(target, keyNames, it, plain) }
            FactValue.ValueCase.RECORD_REF_VALUE ->
                linkedMapOf(
                    "target" to
                        linkedMapOf(
                            "namespace" to target.namespace,
                            "name" to target.name,
                            "version" to target.version.toUInt().toLong()),
                    "key" to
                        keyNames.zip(value.recordRefValue.keyList).associateTo(LinkedHashMap()) { (name, member) ->
                            name to plain(member)
                        })
            // The one null the contract names, in an optional reference role.
            else -> null
        }

    /** The names of the key roles of [roles], in role order: what a reference to a record of that definition holds values for. */
    fun keyNames(roles: List<FactRole>): List<String> = roles.filter { it.isKey }.map { it.name }

    private inline fun require(holds: Boolean, what: String, problem: () -> String) {
        if (!holds) throw FactInventoryException("Fact family $what ${problem()}")
    }
}
