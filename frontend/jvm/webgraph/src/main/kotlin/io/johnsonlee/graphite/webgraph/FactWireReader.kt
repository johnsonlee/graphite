package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonElement
import com.google.gson.JsonObject
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.TreeToken

internal object FactWireReader {
    private const val IDENTITY = "identity"
    private const val ROLES = "roles"
    private const val VERSION = "version"
    private const val NAMESPACE = "namespace"
    private const val DEPENDENCIES = "dependencies"
    private const val KIND = "kind"
    private const val VALUE = "value"
    private const val DEFINITION = "definition"
    private const val HEX_RADIX = 16
    private const val F32_DIGITS = 8
    private const val F64_DIGITS = 16
    private const val SCOPE = "scope"
    private const val GRAMMAR = "grammar"

    private fun id(json: JsonElement): DefinitionId = with(json.fields(NAMESPACE, "name", VERSION)) {
        DefinitionId(field(NAMESPACE).text(), field("name").text(), field(VERSION).text())
    }

    private fun ref(json: JsonElement): RecordRef = with(json.fields(SCOPE, DEFINITION, "id")) {
        RecordRef(field(SCOPE).text(), id(field(DEFINITION)), field("id").text())
    }

    fun definition(json: JsonElement): FactDefinition = with(json.fields("id", "meaning", ROLES, IDENTITY, DEPENDENCIES)) {
        FactDefinition(id(field("id")), field("meaning").text(), roles(field(ROLES)), field(IDENTITY).asJsonArray.map { it.text() },
            field(DEPENDENCIES).asJsonArray.map(::id).toSet())
    }

    private fun roles(json: JsonElement): Map<String, FactRole> = json.entries {
        with(it.fields("value_type", "required")) { FactRole(type(field("value_type")), field("required").flag()) }
    }

    private fun type(json: JsonElement): FactType = with(json.asJsonObject) {
        when (val kind = field(KIND).text()) {
            "nullable" -> FactType.Nullable(type(fields(KIND, "inner").field("inner")))
            "opaque" -> FactType.Opaque(fields(KIND, GRAMMAR).field(GRAMMAR).text())
            "record_ref" -> FactType.RecordRef(id(fields(KIND, DEFINITION).field(DEFINITION)))
            "list_tree" -> FactType.ListTree(fields(KIND, "variants").field("variants").entries(::type))
            "record" -> FactType.Record(roles(fields(KIND, "fields").field("fields")))
            "list" -> with(fields(KIND, "element", "ordered", "allow_duplicates")) {
                FactType.ListOf(type(field("element")), field("ordered").flag(), field("allow_duplicates").flag())
            }
            else -> {
                fields(KIND)
                FactType.Scalar.entries.single { it.name.lowercase() == kind }
            }
        }
    }

    fun record(json: JsonElement): FactRecord = with(json.fields("reference", ROLES)) {
        FactRecord(ref(field("reference")), field(ROLES).entries(::value))
    }

    private fun decimal(json: JsonElement, signed: Boolean): String = json.text().also { raw ->
        val canonical = if (signed) raw.toLong().toString() else raw.toULong().toString()
        require(canonical == raw) { "Noncanonical fact integer" }
    }

    private fun bits(json: JsonElement, width: Int): ULong = json.text().let { raw ->
        require(raw.length == width && raw.all { it in '0'..'9' || it in 'a'..'f' }) { "Invalid floating point bits" }
        raw.toULong(HEX_RADIX)
    }

    private fun value(json: JsonElement): FactValue = with(json.asJsonObject) {
        val kind = field(KIND).text()
        if (kind == "null") {
            fields(KIND, VALUE)
            require(get(VALUE)?.isJsonNull != false) { "Invalid null payload" }
            return FactValue.Null
        }
        val payload = fields(KIND, VALUE).field(VALUE)
        when (kind) {
            "bool" -> FactValue.Bool(payload.flag())
            "i32" -> FactValue.I32(payload.integer().toInt())
            "u32" -> FactValue.U32(payload.integer().toUInt())
            "i64" -> FactValue.I64(decimal(payload, true).toLong())
            "u64" -> FactValue.U64(decimal(payload, false).toULong())
            "f32" -> FactValue.F32(bits(payload, F32_DIGITS).toUInt())
            "f64" -> FactValue.F64(bits(payload, F64_DIGITS))
            "string" -> FactValue.Text(payload.text())
            else -> structured(kind, payload)
        }
    }

    private fun structured(kind: String, payload: JsonElement): FactValue = when (kind) {
        "record_ref" -> FactValue.Ref(ref(payload))
        "node_ref" -> with(payload.fields(SCOPE, "id")) { FactValue.NodeRef(field(SCOPE).text(), field("id").integer().toUInt()) }
        "opaque" -> with(payload.fields(GRAMMAR, "text")) { FactValue.Opaque(field(GRAMMAR).text(), field("text").text()) }
        "record" -> FactValue.Record(payload.entries(::value))
        "list" -> FactValue.ListValue(payload.asJsonArray.map(::value))
        "list_tree" -> FactValue.ListTree(payload.asJsonArray.map(::token))
        else -> throw IllegalArgumentException("Unknown fact value type: $kind")
    }

    private fun token(json: JsonElement): TreeToken = when (json.asJsonObject.field("op").text()) {
        "begin_list" -> TreeToken.BeginList.also { json.fields("op") }
        "end_list" -> TreeToken.EndList.also { json.fields("op") }
        "leaf" -> with(json.fields("op", "variant", VALUE)) { TreeToken.Leaf(field("variant").text(), value(field(VALUE))) }
        else -> throw IllegalArgumentException("Unknown list tree operation")
    }

    fun coverage(json: JsonElement): CoverageClaim = with(json.fields(SCOPE, DEFINITION, "domain", "conditions", "coverage")) {
        val coverage = get("coverage")?.let {
            when (it.asJsonObject.field(KIND).text()) {
                "unknown" -> FactCoverage.Unknown.also { _ -> it.fields(KIND) }
                "complete" -> FactCoverage.Complete.also { _ -> it.fields(KIND) }
                "partial" -> FactCoverage.Partial(it.fields(KIND, "gaps").field("gaps").asJsonArray.map { gap -> gap.text() })
                else -> throw IllegalArgumentException("Unknown coverage")
            }
        } ?: FactCoverage.Unknown
        CoverageClaim(field(SCOPE).text(), id(field(DEFINITION)), field("domain").text(),
            field("conditions").entries { it.text() }, coverage)
    }

    fun run(json: JsonElement): RunProvenance = with(json.fields("run_id", "producer", VERSION, "inputs", "options")) {
        RunProvenance(optional("run_id")?.text(), optional("producer")?.text(), optional(VERSION)?.text(),
            optional("inputs")?.asJsonArray?.map { it.text() }, optional("options")?.entries { it.text() })
    }

    private fun JsonObject.optional(name: String): JsonElement? = get(name)?.takeUnless { it.isJsonNull }
}
