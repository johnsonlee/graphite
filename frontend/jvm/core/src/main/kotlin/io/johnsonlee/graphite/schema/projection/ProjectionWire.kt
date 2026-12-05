package io.johnsonlee.graphite.schema.projection

import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.MAX_ELEMENTS
import io.johnsonlee.graphite.schema.ValidationBudget
import io.johnsonlee.graphite.schema.checkId
import io.johnsonlee.graphite.schema.checkName
import io.johnsonlee.graphite.schema.qualification.validateFrame

internal val SELECT_MAP = OperationId("graphite.structural", "select-map", "1")
internal fun ProjectionId.validate() { checkName(namespace); checkName(name); checkName(revision) }
private fun OperationId.validate() { checkName(namespace); checkName(name); checkName(version) }

object ProjectionWire {
    private const val STATUS = "status"
    private fun id(p: ProjectionId) = mapOf("namespace" to p.namespace, "name" to p.name, "revision" to p.revision)
    private fun op(o: OperationId) = mapOf("namespace" to o.namespace, "name" to o.name, "version" to o.version)

    fun declaration(p: PublishedProjection): Map<String, Any?> = checked(p).first

    fun applicability(entry: ProjectionApplicability): Map<String, Any> = mapOf(
        "projection" to id(entry.projection), "scope" to entry.scope, "bindings" to entry.bindings.mapValues { (_, state) ->
            when (state) {
                BindingApplicability.Applicable -> mapOf(STATUS to "applicable")
                is BindingApplicability.Inapplicable -> mapOf(STATUS to "inapplicable", "reason" to state.reason)
                is BindingApplicability.Unknown -> mapOf(STATUS to "unknown", "reason" to state.reason)
            }
        }
    )

    internal fun checked(p: PublishedProjection): Pair<Map<String, Any?>, Int> {
        p.id.validate()
        require(p.meaning.isNotBlank() && p.bindings.isNotEmpty()) { "Missing projection meaning or binding" }
        val budget = ValidationBudget()
        budget.consume(p.dependencies.size)
        budget.consume(p.bindings.size)
        val dependencies = mutableSetOf<io.johnsonlee.graphite.schema.DefinitionId>()
        for (id in p.dependencies) { checkId(id); require(dependencies.add(id)) { "Duplicate projection dependency" } }
        val ids = mutableSetOf<String>()
        val bindings = p.bindings.map { b ->
            checkName(b.id)
            require(ids.add(b.id)) { "Duplicate projection binding" }
            checkId(b.source)
            dependencies += b.source
            binding(b, budget)
        }
        for ((name, field) in p.fields) {
            checkName(name)
            budget.checkType(field.valueType, dependencies::contains, 1)
        }
        val wire = mapOf(
            "id" to id(p.id), "meaning" to p.meaning, "fields" to FactWire.roles(p.fields),
            "dependencies" to p.dependencies.map(FactWire::id), "bindings" to bindings
        )
        val size = validateFrame(wire)
        p.bindings.filter { it.plan.operation == SELECT_MAP }.forEach { parse(it.plan.parameters, p.fields) }
        return wire to size
    }
    private fun binding(b: ProjectionBinding, budget: ValidationBudget): Map<String, Any> {
        b.plan.operation.validate()
        budget.consume(b.required.size)
        val seen = mutableSetOf<OperationId>()
        b.required.forEach { it.validate(); require(seen.add(it)) { "Duplicate required operation" } }
        val before = budget.remaining
        val encoder = FactWire.ValueEncoder(before)
        val parameters = encoder.value(b.plan.parameters, 1, PARAMETER_DEPTH)
        budget.consume(before - encoder.remaining)
        return mapOf(
            "id" to b.id, "source" to FactWire.id(b.source), "required" to b.required.map(::op),
            "plan" to mapOf("operation" to op(b.plan.operation), "parameters" to parameters)
        )
    }
    fun row(row: ProjectedRow): Map<String, Any?> {
        val encoder = FactWire.ValueEncoder()
        return mapOf(
            "projection" to id(row.projection), "binding" to row.binding, "source" to FactWire.reference(row.source),
            "roles" to row.roles.mapValues { encoder.value(it.value, 1, ROLE_DEPTH) }
        ).also(::validateFrame)
    }

    fun declarations(items: List<PublishedProjection>): List<Map<String, Any?>> {
        require(items.size <= MAX_ELEMENTS) { "Too many published projections" }
        val ids = mutableSetOf<ProjectionId>()
        var remaining = MAX_BYTES - 2
        return items.mapIndexed { index, p ->
            require(ids.add(p.id)) { "Duplicate published projection revision" }
            val (wire, bytes) = checked(p)
            remaining -= bytes + if (index == 0) 0 else 1
            require(remaining >= 0) { "Published projection bytes exceeded" }
            wire
        }
    }
    private const val MAX_BYTES = 4 * 1024 * 1024
    private const val PARAMETER_DEPTH = 5
    private const val ROLE_DEPTH = 3
}
fun validateDeclarations(items: List<PublishedProjection>) { ProjectionWire.declarations(items) }
fun PublishedProjection.validate() { ProjectionWire.declaration(this) }
