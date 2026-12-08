package io.johnsonlee.graphite.ir

import com.google.protobuf.Descriptors.FieldDescriptor
import com.google.protobuf.InvalidProtocolBufferException
import com.google.protobuf.Message
import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.FactInventorySource
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphWorkBatchConsumer
import io.johnsonlee.graphite.graph.MethodMetadataScanConsumer
import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactMap
import io.johnsonlee.graphite.ir.v1.FactNull
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import io.johnsonlee.graphite.ir.v1.FactValue
import java.io.ByteArrayInputStream

/** The contract of `ir/graphite_facts.proto` this build reads; an inventory of another version is refused. */
const val FACT_CONTRACT_VERSION = 1

/** A fact inventory that is not what `ir/graphite_facts.proto` defines, or that its graph does not bear out. */
class FactInventoryException(message: String, cause: Throwable? = null) : RuntimeException(message, cause)

/**
 * A graph that checks a stored inventory against its nodes on first use and retains the checked result.
 * It returns null when it stores no inventory.
 */
interface CheckedFactInventorySource {
    fun checkedFactInventory(): FactInventory?

    /** The first read may charge [work] while checking previously unread records. */
    fun checkedFactInventory(work: GraphWorkBatchConsumer?): FactInventory? = checkedFactInventory()
}

/**
 * The fact families of a graph, in the one model `ir/graphite_facts.proto` defines: the enum declarations the graph's metadata
 * already holds ([ENUM_DECLARATION], derived on each call and stored nowhere else), then the families of the graph's inventory.
 * A consumer selects a family by its identity, reads records by role, follows node references and counts; it needs no code for
 * a definition it has never seen.
 */
@Suppress("TooManyFunctions")
object FactInventories {
    /** The identity of the enum declaration family: the cases a graph declares, with or without a use. */
    val ENUM_DECLARATION: FactIdentity = ENUM_DECLARATION_IDENTITY

    /** The identity of the class origin family: the artifact or source container each class was read from. */
    val CLASS_ORIGIN: FactIdentity = CLASS_ORIGIN_IDENTITY

    /** The identity of the artifact dependency family: the graph's recorded source key, target key and weight. */
    val ARTIFACT_DEPENDENCY: FactIdentity = ARTIFACT_DEPENDENCY_IDENTITY

    /** Every family of [graph]: the ones derived from its metadata, then the families it stores ([storedFamilies]). */
    fun families(graph: Graph): List<FactFamily> = DerivedFactFamilies.all(graph) + storedFamilies(graph)

    /**
     * The family of [identity] that is derived from [graph]'s metadata, or null when the identity is not one of the
     * definitions `backend/storage/schema/fact-definitions.txt` states. Such a family is read from what the graph already
     * stores, on each call, and is stored nowhere else. A family that reads the graph's method inventory to build its
     * records polls [scan] as every method lookup does, so a caller's cancellation ends that read; like any method scan
     * it charges no graph work. The two-argument form existing callers were compiled against is kept.
     */
    @JvmOverloads
    fun derivedFamily(graph: Graph, identity: FactIdentity, scan: MethodMetadataScanConsumer? = null): FactFamily? =
        DerivedFactFamilies.of(graph, identity, scan)

    fun derivedFamily(
        graph: Graph,
        identity: FactIdentity,
        scan: MethodMetadataScanConsumer?,
        work: GraphWorkBatchConsumer?
    ): FactFamily? = DerivedFactFamilies.of(graph, identity, scan, work)

    /**
     * How many records [derivedFamily] builds for [identity], or null when the identity is not a derived definition. A
     * derived family is built whole on each call; a caller that works under a budget charges this many before asking.
     */
    fun derivedRecordCount(graph: Graph, identity: FactIdentity): Int? = DerivedFactFamilies.size(graph, identity)

    /**
     * The families of the inventory [graph] stores. A graph opened from a saved directory checks and caches its inventory
     * on first use ([CheckedFactInventorySource]); any other graph's bytes are checked against its nodes on each call.
     * An invalid inventory is an error, never an empty answer.
     */
    fun storedFamilies(graph: Graph): List<FactFamily> = storedFamilies(graph, null)

    fun storedFamilies(graph: Graph, work: GraphWorkBatchConsumer?): List<FactFamily> {
        val inventory =
            if (graph is CheckedFactInventorySource) {
                graph.checkedFactInventory(work)
            } else {
                (graph as? FactInventorySource)?.factInventory()?.let { parse(it, work) { id -> graph.node(NodeId(id)) != null } }
            }
        return inventory?.familiesList.orEmpty()
    }

    /**
     * The enum cases [graph] declares. Coverage is unknown: no graph records whether its enum metadata is all its input
     * declared. A constructor argument that is no value of the contract (which only a graph never saved can hold) is an error.
     */
    fun enumDeclarations(graph: Graph): FactFamily = DerivedFactFamilies.enumDeclarations(graph)

    /**
     * The records of [family] as maps from role name to value, for a query to unwind with the operators it already has. A
     * role a record lacks is not a key of its map. A node reference is a map of the graph it belongs to and its id
     * (`{graphId, id}`), with [graphId] the id the graph is registered under: node ids repeat from graph to graph, so a join
     * compares both (`n.graphId = r.site.graphId AND id(n) = r.site.id`) and cannot meet another graph's node by its number.
     *
     * A record reference is `{target: {namespace, name, version}, key: {...}}`, the key by the target's key role names, which
     * [roles] answers: the definitions this build states are known without it; a target another inventory stores needs that
     * inventory's roles.
     */
    fun rows(
        family: FactFamily,
        graphId: String,
        roles: (FactIdentity) -> List<FactRole>? = DEFINITION_ROLES::get
    ): List<Map<String, Any?>> =
        family.recordsList.map { record ->
            record.fieldsList.associate { field ->
                val role = family.getRoles(field.role)
                val keys = if (role.hasTarget()) FactRecordReferences.keyNames(roles(role.target).orEmpty()) else null
                role.name to
                    if (keys == null) plain(field.value, graphId)
                    else FactRecordReferences.projected(role.target, keys, field.value) { plain(it, graphId) }
            }
        }

    /**
     * Parses a serialized inventory and checks it: the contract version, every message for fields the contract does not
     * define, and every family ([check]). [hasNode] says whether the graph holds a node id. Any encoding of the message is
     * read: protobuf has no canonical byte form, and a field's place among its neighbours says nothing.
     */
    fun parse(bytes: ByteArray, hasNode: (Int) -> Boolean): FactInventory = parse(bytes, null, hasNode)

    fun parse(bytes: ByteArray, work: GraphWorkBatchConsumer?, hasNode: (Int) -> Boolean): FactInventory {
        val inventory =
            try {
                FactInventory.parseFrom(InterruptibleFactInput(bytes, work))
            } catch (e: InvalidProtocolBufferException) {
                throw FactInventoryException("The fact inventory is not a FactInventory message", e)
            }
        check(inventory, work, hasNode)
        checkInterrupted()
        work?.consume(0)
        return inventory
    }

    /** Checks [inventory] as [parse] does. */
    fun check(inventory: FactInventory, hasNode: (Int) -> Boolean) = check(inventory, null, hasNode)

    private fun check(inventory: FactInventory, work: GraphWorkBatchConsumer?, hasNode: (Int) -> Boolean) {
        checkInterrupted()
        val references = FactRecordReferences.allowedBy(inventory)
        requireKnownFields(inventory, work)
        val families = inventory.familiesList.associateBy { it.identity }
        // An inventory holds at least one family: a graph without facts has no inventory, and says so by its format.
        if (inventory.familiesCount == 0) throw FactInventoryException("The fact inventory holds no family")
        val identities = HashSet<FactIdentity>()
        val twice = inventory.familiesList.map { it.identity }.filterNot(identities::add).toSet()
        for (family in inventory.familiesList) {
            work?.consume()
            val id = family.identity
            // The version is an unsigned 32-bit number: every value but 0 names one, the upper half included.
            val what = "${id.namespace}:${id.name}@${id.version.toUInt()}"
            require(id.namespace.isNotEmpty() && id.name.isNotEmpty() && id.version != 0, what) { "is not an identity" }
            require(id !in DERIVED_IDENTITIES, what) { "is derived from the graph's metadata and cannot be stored as a family" }
            // Nor one read through an access of its own: a stored family under that identity would be a second copy no
            // reader consults, and a reference to it could not be resolved.
            require(id !in SPECIALIZED_IDENTITIES, what) { "is read from the graph's own records and cannot be stored as a family" }
            require(id !in twice, what) { "is given twice" }
            require(family.coverage != FactCoverage.UNRECOGNIZED, what) { "has a coverage the contract does not name" }
            val missing = family.dependenciesList.filter { it !in DERIVED_IDENTITIES && it !in identities }
            require(missing.isEmpty() && id !in family.dependenciesList, what) { "depends on definitions the inventory does not hold" }
            checkRoles(family, what)
            val targets = FactRecordReferences.targets(family, families, references, what, ::same, work)
            val keys = family.rolesList.indices.filter { family.getRoles(it).isKey }
            val seen = HashSet<List<Any>>()
            family.recordsList.forEachIndexed { at, record ->
                checkInterrupted()
                work?.consume()
                checkRecord(family, record, "$what record $at", targets, hasNode)
                // The key roles are required, so each is the field of its own position among the key roles' fields.
                val key = record.fieldsList.filter { it.role in keys }.map { same(it.value) }
                require(keys.isEmpty() || seen.add(key), "$what record $at") { "repeats the key of an earlier record" }
            }
        }
    }

    private fun checkRoles(family: FactFamily, what: String) {
        require(family.rolesCount > 0 && family.rolesList.map { it.name }.toSet().size == family.rolesCount, what) {
            "names no role, or one twice"
        }
        for (role in family.rolesList) {
            val known = role.type != FactType.FACT_TYPE_UNSPECIFIED && role.type != FactType.UNRECOGNIZED
            require(role.name.isNotEmpty() && known, what) { "has a role without a name or a type" }
            require(role.isRepeated || !(role.isOrdered || role.isUnique), named(what, role)) { "is ordered or unique but not repeated" }
            require(!role.isKey || (role.isRequired && !role.isRepeated), named(what, role)) { "is a key but not required and single" }
        }
    }

    /** A role of a family or of one of its records, for a message. */
    private fun named(what: String, role: FactRole): String = "$what.${role.name}"

    private fun checkRecord(
        family: FactFamily,
        record: FactRecord,
        what: String,
        targets: Map<Int, FactRecordReferences.Target>,
        hasNode: (Int) -> Boolean
    ) {
        val roles = record.fieldsList.map { it.role }
        // In role order, so no role has two fields.
        require(roles.zipWithNext().all { (a, b) -> a < b } && roles.all { it in 0 until family.rolesCount }, what) {
            "names a role the definition does not have, or one out of order"
        }
        family.rolesList.forEachIndexed { at, role -> require(!role.isRequired || at in roles, what) { "has no ${role.name}" } }
        for (field in record.fieldsList) {
            val role = family.getRoles(field.role)
            val value = field.value
            // A reference role holds references to records its target holds, and nothing else holds one: `holds` refuses a
            // reference wherever no role types it.
            val target = targets[field.role]
            val held = { element: FactValue ->
                if (target == null) holds(role.type, element, hasNode)
                else FactRecordReferences.refers(target, element, { type, member -> holds(type, member, hasNode) }, ::same)
            }
            val fits =
                if (role.isRepeated) {
                    value.valueCase == FactValue.ValueCase.LIST_VALUE &&
                        value.listValue.valuesList.all(held) &&
                        (!role.isUnique || value.listValue.valuesList.map(::same).toSet().size == value.listValue.valuesCount)
                } else if (target != null && value.valueCase == FactValue.ValueCase.NULL_VALUE) {
                    // An optional single reference may hold the contract's null: it refers to nothing, so there is no key to
                    // resolve. A required one, and every element of a repeated one, is a reference that resolves.
                    value.nullValue == FactNull.FACT_NULL && !role.isRequired
                } else {
                    held(value) && !(role.isKey && value.valueCase == FactValue.ValueCase.NULL_VALUE)
                }
            require(fits, named(what, role)) { "does not hold what the role declares" }
        }
    }

    /** Whether [value] is a value of [type]: null is one of every type, and nothing unset or unnamed is a value. */
    private fun holds(type: FactType, value: FactValue, hasNode: (Int) -> Boolean): Boolean {
        val free = type == FactType.FACT_TYPE_VALUE
        return when (value.valueCase) {
            FactValue.ValueCase.NULL_VALUE -> value.nullValue == FactNull.FACT_NULL
            FactValue.ValueCase.NODE_VALUE -> (free || type == FactType.FACT_TYPE_NODE) && hasNode(value.nodeValue)
            FactValue.ValueCase.LIST_VALUE -> free && value.listValue.valuesList.all { holds(FactType.FACT_TYPE_VALUE, it, hasNode) }
            FactValue.ValueCase.MAP_VALUE -> free && holdsEntries(value.mapValue, hasNode)
            // A record reference is a value only of a role that names its target, never inside a free value.
            FactValue.ValueCase.RECORD_REF_VALUE, FactValue.ValueCase.VALUE_NOT_SET -> false
            // A scalar is a value of its own type, and of the free one.
            else -> free || SCALAR_TYPES[value.valueCase] == type
        }
    }

    /** A named structure names each entry once, and each entry holds a value. */
    private fun holdsEntries(map: FactMap, hasNode: (Int) -> Boolean): Boolean =
        map.entriesList.map { it.name }.toSet().size == map.entriesCount &&
            map.entriesList.all { holds(FactType.FACT_TYPE_VALUE, it.value, hasNode) }

    /** The role type each scalar member of a value is a value of. */
    private val SCALAR_TYPES =
        mapOf(
            FactValue.ValueCase.BOOL_VALUE to FactType.FACT_TYPE_BOOL,
            FactValue.ValueCase.INT32_VALUE to FactType.FACT_TYPE_INT32,
            FactValue.ValueCase.INT64_VALUE to FactType.FACT_TYPE_INT64,
            FactValue.ValueCase.FLOAT32_VALUE to FactType.FACT_TYPE_FLOAT32,
            FactValue.ValueCase.FLOAT64_VALUE to FactType.FACT_TYPE_FLOAT64,
            FactValue.ValueCase.STRING_VALUE to FactType.FACT_TYPE_STRING,
            FactValue.ValueCase.ENUM_REF_VALUE to FactType.FACT_TYPE_ENUM_REF)

    /**
     * What two values must share to be the same value, as the contract defines it for keys and unique roles: the same
     * member of the value and the same payload. A 32-bit 1 is not a 64-bit 1. Floats are the same when their bits are, so a
     * NaN is itself (a NaN of other bits is not) and 0.0 is not -0.0. Lists are the same element by element in order, maps
     * entry by entry in order.
     */
    private fun same(value: FactValue): Any =
        when (value.valueCase) {
            FactValue.ValueCase.FLOAT32_VALUE -> value.valueCase to value.float32Value.toRawBits()
            FactValue.ValueCase.FLOAT64_VALUE -> value.valueCase to value.float64Value.toRawBits()
            FactValue.ValueCase.LIST_VALUE -> value.valueCase to value.listValue.valuesList.map(::same)
            FactValue.ValueCase.MAP_VALUE -> value.valueCase to value.mapValue.entriesList.map { it.name to same(it.value) }
            FactValue.ValueCase.RECORD_REF_VALUE -> value.valueCase to value.recordRefValue.keyList.map(::same)
            // Every other member's payload is compared as the value it is.
            else -> value
        }

    /** Refuses a message, anywhere in [message], that carries a field the contract does not define. */
    private fun requireKnownFields(message: Message, work: GraphWorkBatchConsumer?) {
        checkInterrupted()
        work?.consume(0)
        if (message.unknownFields.asMap().isNotEmpty()) {
            val fields = message.unknownFields.asMap().keys
            throw FactInventoryException("${message.descriptorForType.name} carries fields $fields the fact contract does not define")
        }
        for ((field, value) in message.allFields) {
            if (field.javaType == FieldDescriptor.JavaType.MESSAGE) {
                (if (field.isRepeated) value as List<*> else listOf(value)).forEach { requireKnownFields(it as Message, work) }
            }
        }
    }

    private inline fun require(holds: Boolean, what: String, problem: () -> String) {
        if (!holds) throw FactInventoryException("Fact family $what ${problem()}")
    }

    /** A checked value as a query sees it: numbers keep their width, a node carries its graph, a named structure is a map. */
    private fun plain(value: FactValue, graphId: String): Any? =
        when (value.valueCase) {
            FactValue.ValueCase.BOOL_VALUE -> value.boolValue
            FactValue.ValueCase.INT32_VALUE -> value.int32Value
            FactValue.ValueCase.INT64_VALUE -> value.int64Value
            FactValue.ValueCase.FLOAT32_VALUE -> value.float32Value
            FactValue.ValueCase.FLOAT64_VALUE -> value.float64Value
            FactValue.ValueCase.STRING_VALUE -> value.stringValue
            FactValue.ValueCase.ENUM_REF_VALUE -> EnumValueReference(value.enumRefValue.enumClass, value.enumRefValue.enumName)
            FactValue.ValueCase.NODE_VALUE -> mapOf("graphId" to graphId, "id" to value.nodeValue)
            FactValue.ValueCase.LIST_VALUE -> value.listValue.valuesList.map { plain(it, graphId) }
            FactValue.ValueCase.MAP_VALUE -> value.mapValue.entriesList.associate { it.name to plain(it.value, graphId) }
            // Null; a value that is not set does not pass the check.
            else -> null
        }

    /** [inventory] with every node reference moved by [shift]: an IR stream numbers nodes from 0, a graph from 1. */
    internal fun shiftNodes(inventory: FactInventory, shift: Int): FactInventory =
        inventory.toBuilder()
            .clearFamilies()
            .addAllFamilies(
                inventory.familiesList.map { family ->
                    family.toBuilder()
                        .clearRecords()
                        .addAllRecords(
                            family.recordsList.map { record ->
                                record.toBuilder()
                                    .clearFields()
                                    .addAllFields(record.fieldsList.map { it.toBuilder().setValue(shiftNodes(it.value, shift)).build() })
                                    .build()
                            })
                        .build()
                })
            .build()

    private fun shiftNodes(value: FactValue, shift: Int): FactValue =
        when (value.valueCase) {
            FactValue.ValueCase.NODE_VALUE -> value.toBuilder().setNodeValue(value.nodeValue + shift).build()
            // Each message is rebuilt from itself, so a field the contract does not define stays where the check finds it.
            FactValue.ValueCase.LIST_VALUE -> {
                val values = value.listValue.valuesList.map { shiftNodes(it, shift) }
                value.toBuilder().setListValue(value.listValue.toBuilder().clearValues().addAllValues(values)).build()
            }
            FactValue.ValueCase.MAP_VALUE -> {
                val entries = value.mapValue.entriesList.map { it.toBuilder().setValue(shiftNodes(it.value, shift)).build() }
                value.toBuilder().setMapValue(value.mapValue.toBuilder().clearEntries().addAllEntries(entries)).build()
            }
            // A reference to a record keyed by a node names that node: it moves with the record it names.
            FactValue.ValueCase.RECORD_REF_VALUE -> {
                val key = value.recordRefValue.keyList.map { shiftNodes(it, shift) }
                value.toBuilder().setRecordRefValue(value.recordRefValue.toBuilder().clearKey().addAllKey(key)).build()
            }
            else -> value
        }
}

private fun checkInterrupted() {
    if (Thread.currentThread().isInterrupted) throw InterruptedException("Fact inventory read interrupted")
}

/** Keep the generated protobuf decoder, which refills its stream buffer in bounded chunks. */
private class InterruptibleFactInput(bytes: ByteArray, private val work: GraphWorkBatchConsumer?) : ByteArrayInputStream(bytes) {
    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        checkInterrupted()
        work?.consume()
        return super.read(buffer, offset, if (work == null) length else length.coerceAtMost(FACT_READ_CHUNK_BYTES))
    }
}

private const val FACT_READ_CHUNK_BYTES = 4096
