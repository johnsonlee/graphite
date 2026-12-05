package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonElement
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.RecordRef

private val fullPrefix = "{\"reference\":".toByteArray()

/** Codec for one saved family payload. Its catalogue supplies the local snapshot and definition. */
internal class CompactFactRecord(
    private val scope: String,
    private val definition: FactDefinition,
    private val expansionScope: String = scope,
    private val readJson: (ByteArray) -> JsonElement = FactJson::read
) {
    private val localTypes = definition.roles.mapNotNull { (name, role) ->
        (role.valueType as? FactType.RecordRef)?.let { name to it.definition }
    }.toMap()
    private val ownExpansion = expansion(definition.id)
    private val targetExpansions = localTypes.mapValues { (_, target) -> expansion(target) }

    fun encode(row: FactRecord): ByteArray {
        require(row.reference.scope == scope && row.reference.definition == definition.id) { "Record outside family" }
        val roles = LinkedHashMap<String, FactValue>()
        val local = LinkedHashMap<String, String>()
        for ((name, value) in row.roles) {
            val reference = (value as? FactValue.Ref)?.reference
            if (reference != null && reference.scope == scope && reference.definition == localTypes[name]) {
                local[name] = reference.id
            } else {
                roles[name] = value
            }
        }
        val wire = mutableMapOf<String, Any>("id" to row.reference.id, ROLES to FactWire.recordRoles(roles))
        if (local.isNotEmpty()) wire[LOCAL_REFERENCES] = local
        val bytes = FactJson.bytes(wire)
        return if (withinExpansionLimit(bytes.size, local.keys)) bytes else FactWire.encodeRecord(row, FactJson::bytes)
    }

    fun decode(bytes: ByteArray): FactRecord {
        val json = readJson(bytes)
        if (fullPrefix.indices.all { index -> index < bytes.size && bytes[index] == fullPrefix[index] }) {
            return FactWireReader.record(json).also {
                require(it.reference.scope == scope && it.reference.definition == definition.id) { "Record outside family" }
            }
        }
        val wire = json.fields("id", ROLES, LOCAL_REFERENCES)
        val local = wire.get(LOCAL_REFERENCES)?.entries { it.text() }.orEmpty()
        require(withinExpansionLimit(bytes.size, local.keys)) { "Stored fact reference expansion exceeds the byte limit" }
        val roles = wire.field(ROLES).entries(FactWireReader::value).toMutableMap()
        for ((name, id) in local) {
            val target = requireNotNull(localTypes[name]) { "Implicit reference without a declared target definition" }
            require(roles.putIfAbsent(name, FactValue.Ref(RecordRef(scope, target, id))) == null) {
                "Role supplied in both stored role maps"
            }
        }
        return FactRecord(RecordRef(scope, definition.id, wire.field("id").text()), roles)
    }

    fun withinExpansionLimit(size: Int, names: Set<String>, presentRoles: Map<String, FactValue>? = null): Boolean {
        var remaining = FACT_ITEM_BYTES - size - ownExpansion
        for (name in names) {
            if (presentRoles != null && name !in presentRoles) continue
            remaining -= requireNotNull(targetExpansions[name]) { "Implicit reference without a declared target definition" }
            if (remaining < 0) return false
        }
        return remaining >= 0
    }

    private fun expansion(id: DefinitionId): Int =
        referenceSyntaxBytes + listOf(expansionScope, id.namespace, id.name, id.version).sumOf { FactJson.bytes(it).size }

    private companion object {
        const val ROLES = "roles"
        const val LOCAL_REFERENCES = "local_references"
        // Covers field names, object wrappers and separators for one explicit reference.
        const val referenceSyntaxBytes = 128
    }
}
