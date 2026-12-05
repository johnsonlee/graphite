package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonElement
import io.johnsonlee.graphite.schema.projection.BindingApplicability
import io.johnsonlee.graphite.schema.projection.ProjectionApplicability
import io.johnsonlee.graphite.schema.projection.OperationId
import io.johnsonlee.graphite.schema.projection.ProjectionBinding
import io.johnsonlee.graphite.schema.projection.ProjectionId
import io.johnsonlee.graphite.schema.projection.ProjectionPlan
import io.johnsonlee.graphite.schema.projection.PublishedProjection
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.QualificationCounts
import io.johnsonlee.graphite.schema.qualification.QualificationInventory

internal const val QUALIFICATION_FILE = "graph.facts.qualification"
internal const val QUALIFICATION_SEAL = "qualification_payload"
internal const val QUALIFICATION = "qualification"
internal const val APPLICABILITY = "projection_applicability"
internal const val PROJECTIONS = "projections"

private const val NAMESPACE = "namespace"
private const val BINDINGS = "bindings"
private const val OPERATION = "operation"
private const val DEPENDENCIES = "dependencies"
private const val BATCH_MEMBERS = "batch_members"
private const val VERSION = "version"
private const val COUNTS = "counts"
private const val ASSIGNMENTS = "assignments"

internal fun decodeQualificationInventory(j: JsonElement): QualificationInventory = with(j.fields(VERSION, COUNTS)) {
    val version = field(VERSION).integer().toUInt()
    if (version != 1u) throw UnsupportedOperationException("Unsupported qualification version: $version")
    with(field(COUNTS).fields("runs", "bases", "batches", BATCH_MEMBERS, ASSIGNMENTS, "domains", "claims")) {
        fun count(k: String) = field(k).integer().toULong()
        QualificationInventory(version, QualificationCounts(count("runs"), count("bases"), count("batches"),
            count(BATCH_MEMBERS), count(ASSIGNMENTS), count("domains"), count("claims")))
    }
}

private fun QualificationCounts.kinds() = listOf(runs, bases, batches, batchMembers, assignments, domains, claims)

internal class QualificationBudget(counts: QualificationCounts) {
    private val remaining = counts.kinds().toMutableList()
    var declared = counts
        private set
    var total = counts.total()
        private set

    fun extend(c: QualificationCounts) {
        val added = c.total()
        val d = declared
        require(added <= ULong.MAX_VALUE - d.total()) { "Combined qualification count overflow" }
        declared = QualificationCounts(d.runs + c.runs, d.bases + c.bases, d.batches + c.batches,
            d.batchMembers + c.batchMembers, d.assignments + c.assignments, d.domains + c.domains, d.claims + c.claims)
        c.kinds().forEachIndexed { i, n -> remaining[i] = remaining[i] + n }
        total += added
    }

    fun consume(item: Item) {
        val kind = when (item) {
            is Item.Run -> Kind.RUN
            is Item.Evidence -> Kind.BASIS
            is Item.Batch -> Kind.BATCH
            is Item.BatchMember -> Kind.BATCH_MEMBER
            is Item.Assignment -> Kind.ASSIGNMENT
            is Item.Domain -> Kind.DOMAIN
            is Item.Claim -> Kind.CLAIM
        }
        require(remaining[kind.ordinal] > 0u) { "Qualification count exceeded for $kind" }
        remaining[kind.ordinal]--
        total--
    }
    private enum class Kind { RUN, BASIS, BATCH, BATCH_MEMBER, ASSIGNMENT, DOMAIN, CLAIM }
}

internal fun decodeProjection(j: JsonElement): PublishedProjection =
    with(j.fields("id", "meaning", "fields", DEPENDENCIES, BINDINGS)) {
        val id = projectionId(field("id"))
        PublishedProjection(id, field("meaning").text(), FactWireReader.roles(field("fields")),
            field(DEPENDENCIES).asJsonArray.map(FactWireReader::id), field(BINDINGS).asJsonArray.map { binding ->
                with(binding.fields("id", "source", "required", "plan")) {
                    val plan = with(field("plan").fields(OPERATION, "parameters")) {
                        ProjectionPlan(operation(field(OPERATION)), FactWireReader.value(field("parameters")))
                    }
                    ProjectionBinding(field("id").text(), FactWireReader.id(field("source")),
                        field("required").asJsonArray.map(::operation), plan)
                }
            })
    }

private fun operation(j: JsonElement) = with(j.fields(NAMESPACE, "name", VERSION)) {
    OperationId(field(NAMESPACE).text(), field("name").text(), field(VERSION).text())
}

private fun projectionId(j: JsonElement) = with(j.fields(NAMESPACE, "name", "revision")) {
    ProjectionId(field(NAMESPACE).text(), field("name").text(), field("revision").text())
}

private const val STATUS = "status"
private const val REASON = "reason"

internal fun decodeApplicability(j: JsonElement) = with(j.fields("projection", "scope", BINDINGS)) {
    ProjectionApplicability(projectionId(field("projection")), field("scope").text(), field(BINDINGS).asJsonObject.asMap().mapValues {
        val value = it.value
        when (val status = value.asJsonObject.field(STATUS).text()) {
            "applicable" -> { value.fields(STATUS); BindingApplicability.Applicable }
            "inapplicable" -> BindingApplicability.Inapplicable(value.fields(STATUS, REASON).field(REASON).text())
            "unknown" -> BindingApplicability.Unknown(value.fields(STATUS, REASON).field(REASON).text())
            else -> throw IllegalArgumentException("Unknown projection applicability status: $status")
        }
    })
}
