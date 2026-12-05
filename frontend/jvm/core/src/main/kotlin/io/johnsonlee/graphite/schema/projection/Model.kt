package io.johnsonlee.graphite.schema.projection

import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef

data class ProjectionId(val namespace: String, val name: String, val revision: String)
data class OperationId(val namespace: String, val name: String, val version: String)
data class ProjectionPlan(val operation: OperationId, val parameters: FactValue)
data class ProjectionBinding(val id: String, val source: DefinitionId, val required: List<OperationId>, val plan: ProjectionPlan)
data class PublishedProjection(
    val id: ProjectionId, val meaning: String, val fields: Map<String, FactRole>,
    val dependencies: List<DefinitionId>, val bindings: List<ProjectionBinding>
)
data class ProjectedRow(val projection: ProjectionId, val binding: String, val source: RecordRef, val roles: Map<String, FactValue>)
data class BindingCapability(
    val binding: String, val source: DefinitionId, val supported: Boolean,
    val missingDefinitions: List<DefinitionId>, val unsupportedOperations: List<OperationId>,
    val applicability: BindingApplicability = BindingApplicability.Applicable
)
data class ProjectionCapability(
    val projection: ProjectionId, val missingDependencies: List<DefinitionId>, val supported: Boolean, val bindings: List<BindingCapability>
)
interface ProjectionEvaluator {
    fun project(binding: String, record: FactRecord): ProjectedRow?
}
sealed class ProjectionException(message: String) : IllegalArgumentException(message) {
    class Missing(val id: ProjectionId) : ProjectionException("Missing projection revision: $id")
    class Conflict(val id: ProjectionId) : ProjectionException("Conflicting projection revision: $id")
    class Unsupported(val operation: OperationId) : ProjectionException("Unsupported projection operation: $operation")
}
