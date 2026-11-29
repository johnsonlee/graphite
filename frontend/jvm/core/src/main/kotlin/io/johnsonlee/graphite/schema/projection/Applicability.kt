package io.johnsonlee.graphite.schema.projection

import io.johnsonlee.graphite.schema.MAX_ELEMENTS
import io.johnsonlee.graphite.schema.checkName
import io.johnsonlee.graphite.schema.qualification.validateFrame

sealed interface BindingApplicability {
    data object Applicable : BindingApplicability
    data class Inapplicable(val reason: String) : BindingApplicability
    data class Unknown(val reason: String) : BindingApplicability
}

data class ProjectionApplicability(
    val projection: ProjectionId,
    val scope: String,
    val bindings: Map<String, BindingApplicability>
) {
    internal fun check(expectedScope: String, declaration: PublishedProjection) {
        checkName(scope)
        require(projection == declaration.id && scope == expectedScope) { "Projection applicability scope or revision mismatch" }
        require(bindings.size <= MAX_ELEMENTS && bindings.size == declaration.bindings.size) { "Expected every projection binding" }
        declaration.bindings.forEach {
            when (val status = requireNotNull(bindings[it.id]) { "Missing projection binding applicability" }) {
                BindingApplicability.Applicable -> Unit
                is BindingApplicability.Unknown -> checkName(status.reason)
                is BindingApplicability.Inapplicable -> checkName(status.reason)
            }
        }
        validateFrame(ProjectionWire.applicability(this))
    }
}

fun validateApplicability(scope: String, projections: List<PublishedProjection>, entries: List<ProjectionApplicability>) {
    if (entries.isEmpty()) return
    require(entries.size <= MAX_ELEMENTS && projections.size <= MAX_ELEMENTS) { "Too many projection applicability statements" }
    val declarations = projections.associateBy { it.id }
    val seen = mutableSetOf<ProjectionId>()
    var remaining = MAX_ELEMENTS - entries.size
    entries.forEach {
        require(it.bindings.size <= remaining) { "Too many projection applicability bindings" }
        remaining -= it.bindings.size
        require(seen.add(it.projection)) { "Duplicate projection applicability" }
        it.check(scope, requireNotNull(declarations[it.projection]) { "Undeclared projection applicability" })
    }
    validateFrame(entries.map(ProjectionWire::applicability))
}
