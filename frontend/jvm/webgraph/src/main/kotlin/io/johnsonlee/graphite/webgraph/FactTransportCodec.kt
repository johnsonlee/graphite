package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonElement
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.QualificationInventory
import io.johnsonlee.graphite.schema.projection.ProjectionApplicability
import io.johnsonlee.graphite.schema.projection.validateApplicability
import io.johnsonlee.graphite.schema.projection.PublishedProjection
import io.johnsonlee.graphite.schema.projection.validateDeclarations
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FamilyInventory
import io.johnsonlee.graphite.schema.SnapshotDependency
import io.johnsonlee.graphite.schema.RunProvenance

/** The producer-declared inventory, independent of the order and presence of records. */
data class FactTransportSpec(
    val scope: String,
    val baseBinding: String,
    val inventory: List<FamilyInventory>,
    val runs: List<RunProvenance>,
    val coverage: List<CoverageClaim>,
    val dependencies: List<SnapshotDependency> = emptyList(),
    val qualification: QualificationInventory? = null,
    val projections: List<PublishedProjection> = emptyList(),
    val projectionApplicability: List<ProjectionApplicability> = emptyList()
)

/** Strict single-item decoders shared by dataset transport and physical catalogues. */
object FactTransportCodec {
    private const val SCOPE = "scope"
    private const val BASE = "base_binding"

    fun record(bytes: ByteArray): FactRecord = readItem { FactWireReader.record(FactJson.read(bytes)) }

    fun qualificationItem(bytes: ByteArray): Item = readItem { QualificationItemReader.item(FactJson.read(bytes)) }

    fun spec(bytes: ByteArray): FactTransportSpec = readItem { spec(FactJson.read(bytes)) }

    private inline fun <T> readItem(read: () -> T): T = try {
        read()
    } catch (e: IllegalStateException) {
        throw IllegalArgumentException("Unexpected JSON type in fact transport", e)
    }

    internal fun spec(json: JsonElement): FactTransportSpec {
        val spec = json.fields(SCOPE, BASE, "families", "runs", "coverage", "dependencies", QUALIFICATION, PROJECTIONS, APPLICABILITY)
        return FactTransportSpec(
            spec.field(SCOPE).text(), spec.field(BASE).text(),
            spec.field("families").asJsonArray.map { with(it.fields("definition", "count")) {
                FamilyInventory(FactWireReader.definition(field("definition")), field("count").integer().toULong())
            } }, spec.field("runs").asJsonArray.map(FactWireReader::run), spec.field("coverage").asJsonArray.map(FactWireReader::coverage),
            spec.get("dependencies")?.asJsonArray?.map { with(it.fields(SCOPE, BASE, "catalog_sha256")) {
                SnapshotDependency(field(SCOPE).text(), field(BASE).text(), field("catalog_sha256").text())
            } }.orEmpty(),
            spec.get(QUALIFICATION)?.takeUnless { it.isJsonNull }?.let(::decodeQualificationInventory),
            spec.get(PROJECTIONS)?.asJsonArray?.map(::decodeProjection).orEmpty().also(::validateDeclarations),
            spec.get(APPLICABILITY)?.asJsonArray?.map(::decodeApplicability).orEmpty()
        ).also { validateApplicability(it.scope, it.projections, it.projectionApplicability) }
    }
}
