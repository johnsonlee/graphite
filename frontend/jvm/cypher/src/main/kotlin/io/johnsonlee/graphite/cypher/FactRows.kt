package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphWorkBatchConsumer
import io.johnsonlee.graphite.graph.MethodMetadataScanConsumer
import io.johnsonlee.graphite.ir.FactDefinition
import io.johnsonlee.graphite.ir.FactDefinitions
import io.johnsonlee.graphite.ir.FactInventories
import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactValue
import java.util.IdentityHashMap

internal const val FUNCTION_FACTS = "facts"

internal fun factKey(args: List<Any?>): List<String>? {
    if (args.size != 1) throw CypherException("factKey() expects one facts() record or reference key map")
    return when (val row = args.single()) {
        null -> null
        is FactRecordMap -> row.tokens.ifEmpty { null }
        else -> throw CypherException("factKey() expects one facts() record or reference key map")
    }
}

/** Only the explicit accessor sees the key. The map entries keep their ordinary Cypher values. */
private class FactRecordMap : LinkedHashMap<String, Any?>() {
    val tokens = ArrayList<String>()

    fun member(family: FactIdentity, role: String): MutableList<String> {
        if (tokens.isEmpty()) {
            tokens.add("fk1")
            tokens.add(family.namespace)
            tokens.add(family.name)
            tokens.add(family.version.toUInt().toString())
        }
        tokens.add(role)
        return tokens
    }
}

private const val HEX32 = 8
private const val HEX64 = 16

// Same token stream as Rust fact_rows.rs. Children follow their container count in wire order.
private fun MutableList<String>.appendKey(graph: String, wire: FactValue) {
    when (wire.valueCase) {
        FactValue.ValueCase.NULL_VALUE -> add("null")
        FactValue.ValueCase.BOOL_VALUE -> addAll(listOf("bool", wire.boolValue.toString()))
        FactValue.ValueCase.INT32_VALUE -> addAll(listOf("i32", wire.int32Value.toString()))
        FactValue.ValueCase.INT64_VALUE -> addAll(listOf("i64", wire.int64Value.toString()))
        FactValue.ValueCase.FLOAT32_VALUE ->
            addAll(listOf("f32", Integer.toHexString(wire.float32Value.toRawBits()).padStart(HEX32, '0')))
        FactValue.ValueCase.FLOAT64_VALUE ->
            addAll(listOf("f64", java.lang.Long.toHexString(wire.float64Value.toRawBits()).padStart(HEX64, '0')))
        FactValue.ValueCase.STRING_VALUE -> addAll(listOf("str", wire.stringValue))
        FactValue.ValueCase.NODE_VALUE -> addAll(listOf("node", graph, wire.nodeValue.toUInt().toString()))
        FactValue.ValueCase.ENUM_REF_VALUE -> addAll(listOf("enum", wire.enumRefValue.enumClass, wire.enumRefValue.enumName))
        FactValue.ValueCase.LIST_VALUE -> addAll(listOf("list", wire.listValue.valuesCount.toString()))
        FactValue.ValueCase.MAP_VALUE -> addAll(listOf("map", wire.mapValue.entriesCount.toString()))
        else -> error("Invalid key member in a validated fact inventory")
    }
}

/**
 * `facts(namespace, name, version)`: what each graph the query selected holds of one fact definition, as a list a query
 * unwinds with the operators it already has. There is one map per selected graph, in the order the graphs were selected:
 * `{graphId, coverage, records}`.
 *
 * `coverage` is what the graph's producer claimed for the definition: `COMPLETE` (the records are every fact of the
 * definition in its input, so an empty list says "none"), `UNKNOWN` (no claim: an empty list says nothing), or `ABSENT` (the
 * graph does not hold the definition at all). An empty answer is therefore always one of the three, per graph.
 *
 * `records` is a list of maps from role name to value, empty for an absent definition. A role a record lacks is not a key;
 * a role that holds null is one. A node reference is the node itself, of the graph the map belongs to, so it joins by the
 * identity every other node value has and never meets another graph's node by its number. An enum reference is
 * `{enumClass, enumName}`.
 *
 * The definition is selected by its identity and by nothing else: the enum declarations a graph's metadata holds
 * (`graphite`, `enum-declaration`, 1, of unknown coverage) and any definition a graph's inventory carries are read the
 * same way.
 *
 * A definition is its roles, in order, and the set of definitions it depends on. Two selected graphs that hold the requested
 * identity, or an identity it depends on at any distance, with another definition hold two meanings under one name, and
 * reading them together is refused; each is still read alone.
 */
internal class FactRows(private val sources: List<CypherGraph>, private val qualified: Boolean) {
    fun select(
        args: List<Any?>,
        checkCancelled: (() -> Unit)?,
        work: GraphWorkBatchConsumer? = null
    ): List<Map<String, Any?>> {
        val identity = identity(args)
        // A definition read through a pattern is known and is not a family: an error, not `ABSENT`.
        FactDefinitions.requireSelectable(identity)
        val definitions = HashMap<FactIdentity, Definition>()
        return sources.map { source ->
            checkCancelled?.invoke()
            val family = family(source, identity, checkCancelled, work)
            // The list grows with the records the caller's check has let through: nothing is sized by the family before a
            // record is charged.
            val records = ArrayList<Map<String, Any?>>()
            if (family != null) {
                checkDefinitions(source, family, definitions, checkCancelled, work)
                // Once a family, not once a record: the key role names of what each reference role refers to.
                val keys = family.rolesList.map { if (it.hasTarget()) keyNames(source, it.target, work) else null }
                for (record in family.recordsList) records.add(record(source, family, keys, record, checkCancelled))
            }
            linkedMapOf(GRAPH_ID_PROPERTY to source.id, "coverage" to coverage(family), "records" to records)
        }
    }

    /** What the graph's producer claimed for the definition, or that the graph does not hold it. */
    private fun coverage(family: FactFamily?): String =
        when (family?.coverage) {
            null -> "ABSENT"
            FactCoverage.FACT_COVERAGE_COMPLETE -> "COMPLETE"
            // The inventory's check refuses a coverage the contract does not name.
            else -> "UNKNOWN"
        }

    private fun record(
        source: CypherGraph,
        family: FactFamily,
        keys: List<List<String>?>,
        record: FactRecord,
        checkCancelled: (() -> Unit)?
    ): Map<String, Any?> {
        checkCancelled?.invoke()
        val roles = FactRecordMap()
        for (field in record.fieldsList) {
            val role = family.getRoles(field.role)
            val referred = keys[field.role]
            roles[role.name] =
                if (referred != null) referenceTo(source, role.target, referred, field.value, checkCancelled)
                else value(source, field.value, checkCancelled, if (role.isKey) roles.member(family.identity, role.name) else null)
        }
        return roles
    }

    /** The key role names of the definition a reference role refers to, looked up without the target's records. */
    private fun keyNames(source: CypherGraph, target: FactIdentity, work: GraphWorkBatchConsumer?): List<String> =
        definition(source, target, work).roles.filter { it.isKey }.map { it.name }

    /**
     * A record reference as a query sees it: the definition it refers to and the key of the record by the target's key role
     * names, `{target: {namespace, name, version}, key: {...}}`; a repeated role holds a list of them. Use factKey() on
     * the key map and target record to join within the same graph.
     */
    private fun referenceTo(
        source: CypherGraph,
        target: FactIdentity,
        keys: List<String>,
        value: FactValue,
        checkCancelled: (() -> Unit)?
    ): Any? {
        checkCancelled?.invoke()
        return when (value.valueCase) {
            FactValue.ValueCase.LIST_VALUE -> value.listValue.valuesList.map { referenceTo(source, target, keys, it, checkCancelled) }
            FactValue.ValueCase.RECORD_REF_VALUE ->
                linkedMapOf(
                    "target" to
                        linkedMapOf("namespace" to target.namespace, "name" to target.name, "version" to target.version.toUInt().toLong()),
                    "key" to
                        FactRecordMap().apply {
                            keys.forEachIndexed { index, name ->
                                put(name, value(source, value.recordRefValue.getKey(index), checkCancelled, member(target, name)))
                            }
                        })
            // The one null the contract names, in an optional reference role.
            else -> null
        }
    }

    /** The definition of [identity] in [source], which holds it: the inventory's check refuses a missing dependency. */
    private fun definition(source: CypherGraph, identity: FactIdentity, work: GraphWorkBatchConsumer?): FactDefinition =
        FactDefinitions.of(source.graph, identity, work)
            ?: throw CypherException("${source.id}: missing fact dependency ${named(identity)}")

    /**
     * Holds [selected] and every definition it depends on, at any distance, to what the graphs read before [source] said
     * of the same identities. A dependency is looked up in the graph that names it, which holds it: the inventory's check
     * refuses a family whose dependency the graph does not hold.
     */
    private fun checkDefinitions(
        source: CypherGraph,
        selected: FactFamily,
        definitions: MutableMap<FactIdentity, Definition>,
        checkCancelled: (() -> Unit)?,
        work: GraphWorkBatchConsumer?
    ) {
        checkDefinition(selected.identity, FactDefinition(selected.rolesList, selected.dependenciesList), definitions)
        val visited = hashSetOf(selected.identity)
        val pending = ArrayDeque(selected.dependenciesList)
        while (pending.isNotEmpty()) {
            val id = pending.removeLast()
            if (!visited.add(id)) continue
            checkCancelled?.invoke()
            // A dependency is compared by its definition alone: its records are not built for a query that selected
            // another family.
            val depended = definition(source, id, work)
            checkDefinition(id, depended, definitions)
            pending.addAll(depended.dependencies)
        }
    }

    private fun checkDefinition(identity: FactIdentity, stated: FactDefinition, definitions: MutableMap<FactIdentity, Definition>) {
        val found = Definition(stated.roles, stated.dependencies.toSet())
        val previous = definitions.putIfAbsent(identity, found)
        if (previous != null && previous != found) throw CypherException("Conflicting fact definitions for ${named(identity)}")
    }

    /** The version is the contract's unsigned 32-bit number: an integer from 1 to 4294967295, and no other number. */
    private fun identity(args: List<Any?>): FactIdentity {
        // Exactly three arguments: anything past the third fails the shape below as a missing one does.
        val (namespace, name, version) = List(FACTS_ARITY) { at -> args.getOrNull(at).takeIf { args.size == FACTS_ARITY } }
        if (namespace !is String || name !is String || !isInteger(version)) {
            throw CypherException("facts() expects namespace, name and a positive integer version")
        }
        val number = (version as Number).toLong()
        if (number !in 1..MAX_VERSION) throw CypherException("facts() expects a positive 32-bit version")
        // The binding holds an unsigned 32-bit field in an Int: the upper half of the range is its negative half.
        return FactIdentity.newBuilder().setNamespace(namespace).setName(name).setVersion(number.toInt()).build()
    }

    /** An integer of any width the engine holds; a float is none, whole or not. */
    private fun isInteger(value: Any?): Boolean = value is Long || value is Int || value is Short || value is Byte

    private fun named(id: FactIdentity): String = "${id.namespace}:${id.name}@${id.version.toUInt()}"

    /**
     * The families each selected graph stores, kept for the life of the pipeline. A graph opened from a saved directory
     * hands out the inventory its load checked; a graph built in memory has its bytes parsed and checked once here.
     */
    private val stored = IdentityHashMap<Graph, Map<FactIdentity, FactFamily>>()

    /**
     * The family of [identity] in [source], or null when the graph holds none. A family the graph's metadata provides is
     * built whole on each call and kept nowhere, so the records it will build are charged to the caller's check before
     * anything is built: a query that cannot afford the metadata section ends here, and a serving process retains no copy
     * of a large graph's metadata on a query's account.
     */
    private fun family(
        source: CypherGraph,
        identity: FactIdentity,
        checkCancelled: (() -> Unit)?,
        work: GraphWorkBatchConsumer?
    ): FactFamily? {
        val records = FactInventories.derivedRecordCount(source.graph, identity)
        if (records != null) {
            if (checkCancelled != null) repeat(records) { checkCancelled() }
            val scan = checkCancelled?.let { MethodMetadataScanConsumer(it) }
            return FactInventories.derivedFamily(source.graph, identity, scan, work)
        }
        return synchronized(stored) {
            stored.getOrPut(source.graph) { FactInventories.storedFamilies(source.graph, work).associateBy { it.identity } }[identity]
        }
    }

    private fun value(
        source: CypherGraph,
        value: FactValue,
        checkCancelled: (() -> Unit)?,
        key: MutableList<String>?
    ): Any? {
        checkCancelled?.invoke()
        key?.appendKey(source.id, value)
        return when (value.valueCase) {
            FactValue.ValueCase.BOOL_VALUE -> value.boolValue
            FactValue.ValueCase.INT32_VALUE -> value.int32Value.toLong()
            FactValue.ValueCase.INT64_VALUE -> value.int64Value
            FactValue.ValueCase.FLOAT32_VALUE -> value.float32Value
            FactValue.ValueCase.FLOAT64_VALUE -> value.float64Value
            FactValue.ValueCase.STRING_VALUE -> value.stringValue
            FactValue.ValueCase.ENUM_REF_VALUE ->
                linkedMapOf("enumClass" to value.enumRefValue.enumClass, "enumName" to value.enumRefValue.enumName)
            FactValue.ValueCase.NODE_VALUE -> node(source, value.nodeValue)
            FactValue.ValueCase.LIST_VALUE -> value.listValue.valuesList.map { value(source, it, checkCancelled, key) }
            FactValue.ValueCase.MAP_VALUE ->
                value.mapValue.entriesList.associateTo(LinkedHashMap()) {
                    key?.add(it.name)
                    it.name to value(source, it.value, checkCancelled, key)
                }
            // Null: the inventory's check lets no unset value through.
            else -> null
        }
    }

    /** The node a record refers to, as every other node value of the query is: qualified by its graph across graphs. */
    private fun node(source: CypherGraph, id: Int): Any? {
        // The inventory's check found the node in this graph.
        val node = source.graph.node(NodeId(id))
        return if (qualified && node != null) QualifiedNode(source.id, source.graph, node) else node
    }

    /** Roles compare in order, dependencies as a set. */
    private data class Definition(val roles: List<FactRole>, val dependencies: Set<FactIdentity>)

    private companion object {
        const val FACTS_ARITY = 3
        const val MAX_VERSION = 0xFFFF_FFFFL
    }
}
