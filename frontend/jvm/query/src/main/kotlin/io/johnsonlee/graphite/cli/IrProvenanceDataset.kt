package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FamilyInventory
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance

/** Carries the IR's available producer evidence through persistence; it asserts no program coverage. */
internal class IrProvenanceDataset(
    header: Header,
    override val scope: String,
    override val baseBinding: String
) : FactDataset {
    companion object {
        val definitionId = DefinitionId("graphite.frontend.ir", "ImportProvenance", "1")
    }
    private val definition = FactDefinition(
        id = definitionId,
        meaning = "Available provenance from the imported Graphite IR header. " +
            "Empty proto3 strings are unavailable, not evidence of absence.",
        roles = linkedMapOf(
            "schema_version" to FactRole(FactType.Scalar.U32, true),
            "language" to FactRole(FactType.Scalar.STRING, false),
            "input_kind" to FactRole(FactType.Scalar.STRING, false),
            "input_path" to FactRole(FactType.Scalar.STRING, false),
            "input_digest" to FactRole(FactType.Scalar.STRING, false)
        )
    )
    override val inventory = listOf(FamilyInventory(definition, 1u))
    override val coverage = emptyList<CoverageClaim>()
    override val runs = listOf(
        RunProvenance(
            producer = header.frontend.name.takeIf(String::isNotEmpty),
            version = header.frontend.version.takeIf(String::isNotEmpty),
            inputs = header.source.path.takeIf(String::isNotEmpty)?.let(::listOf),
            options = header.optionsMap.takeIf { it.isNotEmpty() }?.toMap()
        )
    )
    private val record = FactRecord(
        RecordRef(scope, definition.id, "header"),
        buildMap {
            put("schema_version", FactValue.U32(header.schemaVersion.toUInt()))
            for ((role, value) in listOf(
                "language" to header.language, "input_kind" to header.source.kind,
                "input_path" to header.source.path, "input_digest" to header.source.digest
            )) {
                if (value.isNotEmpty()) put(role, FactValue.Text(value))
            }
        }
    )

    override fun records(family: DefinitionId): Sequence<FactRecord> {
        require(family == definition.id) { "Unknown imported provenance family: $family" }
        return sequenceOf(record)
    }
}
