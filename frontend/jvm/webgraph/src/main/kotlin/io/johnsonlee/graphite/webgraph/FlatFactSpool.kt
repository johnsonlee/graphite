package io.johnsonlee.graphite.webgraph

import com.google.gson.stream.JsonWriter
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef

/** Both encodings use the same ordered layout for text and local-reference roles. */
internal class FlatFactSpool private constructor(
    fields: List<Field>
) {
    private data class Field(val name: String, val target: DefinitionId?, val required: Boolean)

    private val orderedFields = fields
    private val textFields = fields.filter { it.target == null }
    private val referenceFields = fields.filter { it.target != null }
    val localReferences: Set<String> = referenceFields.mapTo(linkedSetOf()) { it.name }
    private val hasRequiredReference = referenceFields.any { it.required }
    val hasOptionalReference = referenceFields.any { !it.required }

    fun writeCompact(row: FactRecord, output: JsonWriter) {
        output.beginObject().name(ID).value(row.reference.id).name(ROLES).beginObject()
        for (field in textFields) {
            val value = row.roles[field.name] ?: continue
            val text = value as FactValue.Text
            output.name(field.name).beginObject().name(KIND).value(STRING).name(VALUE).value(text.value).endObject()
        }
        output.endObject()
        if (hasRequiredReference || referenceFields.any { it.name in row.roles }) {
            output.name("local_references").beginObject()
            for (field in referenceFields) {
                val value = row.roles[field.name] ?: continue
                output.name(field.name).value((value as FactValue.Ref).reference.id)
            }
            output.endObject()
        }
        output.endObject()
    }

    /** The identity digest still uses the full canonical transport bytes. */
    fun writeCanonical(row: FactRecord, output: JsonWriter, scope: String) {
        output.beginObject().name("reference")
        output.reference(row.reference, scope)
        output.name(ROLES).beginObject()
        for ((name, target) in orderedFields) {
            val value = row.roles[name] ?: continue
            output.name(name).beginObject().name(KIND)
            if (target == null) {
                output.value(STRING).name(VALUE).value((value as FactValue.Text).value)
            } else {
                output.value("record_ref").name(VALUE)
                output.reference((value as FactValue.Ref).reference, scope)
            }
            output.endObject()
        }
        output.endObject().endObject()
    }

    private fun JsonWriter.reference(reference: RecordRef, scope: String) {
        beginObject().name("definition").beginObject()
        name("name").value(reference.definition.name)
        name("namespace").value(reference.definition.namespace)
        name("version").value(reference.definition.version)
        endObject().name(ID).value(reference.id)
        name("scope").value(scope).endObject()
    }

    companion object {
        private const val ROLES = "roles"
        private const val ID = "id"
        private const val KIND = "kind"
        private const val STRING = "string"
        private const val VALUE = "value"

        fun forDefinition(definition: FactDefinition): FlatFactSpool? {
            val roles = definition.roles
            val supported = roles.values.all { role ->
                role.valueType == FactType.Scalar.STRING || role.valueType is FactType.RecordRef
            }
            if (roles.isEmpty() || !supported) return null
            val fields = roles.toSortedMap().map { (name, role) ->
                Field(name, (role.valueType as? FactType.RecordRef)?.definition, role.required)
            }
            return FlatFactSpool(fields)
        }
    }
}
