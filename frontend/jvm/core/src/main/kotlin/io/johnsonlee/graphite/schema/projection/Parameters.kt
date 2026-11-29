package io.johnsonlee.graphite.schema.projection

import io.johnsonlee.graphite.schema.FactPredicate
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactSelection
import io.johnsonlee.graphite.schema.FactSelectionSpec
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.checkName
import io.johnsonlee.graphite.schema.compileSelection
import io.johnsonlee.graphite.schema.frozenValue
import io.johnsonlee.graphite.schema.qualification.wireOrder

private const val EQUALS_FIELDS = 3

internal data class Parameters(val mapping: Map<String, String>, val predicates: List<FactPredicate>)
private fun FactValue.fields() = (this as? FactValue.Record)?.fields ?: throw IllegalArgumentException("Expected typed record")
private fun name(v: FactValue?): String = requireNotNull((v as? FactValue.Text)?.value).also(::checkName)

internal fun parse(params: FactValue, fields: Map<String, FactRole>): Parameters {
    val obj = params.fields()
    require(obj.keys == setOf("roles", "predicates")) { "Expected roles and predicates" }
    val roles = obj.getValue("roles").fields()
    require(roles.keys == fields.keys) { "Mapping must bind exactly the published fields" }
    val conditions = requireNotNull(obj["predicates"] as? FactValue.ListValue)
    val predicates = conditions.values.map {
        val c = it.fields()
        val role = name(c["role"])
        when (name(c["op"])) {
            "present" -> FactPredicate.Present(role).also { require(c.size == 2) }
            "absent" -> FactPredicate.Absent(role).also { require(c.size == 2) }
            "equals" -> FactPredicate.Equals(role, requireNotNull(c["value"])).also { require(c.size == EQUALS_FIELDS) }
            else -> throw IllegalArgumentException("Unknown select-map predicate")
        }
    }
    return Parameters(roles.mapValues { name(it.value) }, predicates)
}

fun resolveProjection(id: ProjectionId, declarations: Iterable<PublishedProjection?>): PublishedProjection {
    id.validate()
    var selected: PublishedProjection? = null
    for (entry in declarations) {
        if (entry == null || entry.id != id) throw ProjectionException.Missing(id)
        if (selected != null && selected != entry) throw ProjectionException.Conflict(id)
        selected = entry
    }
    return selected ?: missing(id)
}

private fun missing(id: ProjectionId): Nothing = throw ProjectionException.Missing(id)

private data class BindingEvaluator(val selection: FactSelection, val mapping: Map<String, String>)
private fun compileBinding(b: ProjectionBinding, p: PublishedProjection, registry: FactRegistry): BindingEvaluator {
    val (mapping, predicates) = parse(b.plan.parameters, p.fields)
    val source = registry[b.source]
    for ((alias, role) in mapping) {
        val output = p.fields.getValue(alias)
        val input = requireNotNull(source.roles[role]) { "Unknown mapped source role" }
        require(output.valueType == input.valueType && (!output.required || input.required)) { "Projection changes type or presence" }
    }
    return BindingEvaluator(registry.compileSelection(FactSelectionSpec(b.source, mapping.values.distinct(), predicates)), mapping)
}

fun discover(p: PublishedProjection, registry: FactRegistry): ProjectionCapability = discoverScoped(p, registry, "", null)

fun discoverScoped(
    p: PublishedProjection, registry: FactRegistry, scope: String, statement: ProjectionApplicability?
): ProjectionCapability {
    statement?.check(scope, p)
    p.validate()
    val missing = p.dependencies.filter { registry.definitionOrNull(it) == null }
    val bindings = p.bindings.map { b ->
        val sources = listOf(b.source).filter { registry.definitionOrNull(it) == null }
        val unsupported = (listOf(b.plan.operation) + b.required).filterNot { it == SELECT_MAP }.distinct().sortedWith(
            compareBy<OperationId, String>(wireOrder) { it.namespace }.thenBy(wireOrder) { it.name }.thenBy(wireOrder) { it.version }
        )
        val status = statement?.bindings?.getValue(b.id) ?: BindingApplicability.Applicable
        val supported = status == BindingApplicability.Applicable && missing.isEmpty() && sources.isEmpty() && unsupported.isEmpty()
        if (supported) compileBinding(b, p, registry)
        BindingCapability(b.id, b.source, supported, sources, unsupported, status)
    }
    val complete = missing.isEmpty() && bindings.all { it.supported || it.applicability is BindingApplicability.Inapplicable }
    return ProjectionCapability(p.id, missing, complete, bindings)
}

fun compileProjection(p: PublishedProjection, registry: FactRegistry): ProjectionEvaluator = compileLocal(p, registry, null, null)

fun compileScoped(
    p: PublishedProjection, registry: FactRegistry, scope: String, statement: ProjectionApplicability?
): ProjectionEvaluator {
    statement?.check(scope, p)
    return compileLocal(p, registry, scope, statement)
}

private fun compileLocal(
    p: PublishedProjection, registry: FactRegistry, scope: String?, statement: ProjectionApplicability?
): ProjectionEvaluator {
    p.validate()
    p.dependencies.forEach { registry[it] }
    val plans = p.bindings.filter { b ->
        when (statement?.bindings?.getValue(b.id)) {
            is BindingApplicability.Unknown -> throw IllegalArgumentException("Unknown projection binding applicability")
            is BindingApplicability.Inapplicable -> false
            else -> true
        }
    }.associate { b ->
        (listOf(b.plan.operation) + b.required).firstOrNull { it != SELECT_MAP }?.let { throw ProjectionException.Unsupported(it) }
        b.id to compileBinding(b, p, registry)
    }
    return object : ProjectionEvaluator {
        override fun project(binding: String, record: FactRecord): ProjectedRow? {
            require(scope == null || scope == record.reference.scope) { "Projection source scope mismatch" }
            val evaluator = requireNotNull(plans[binding]) { "Unknown projection binding" }
            val selected = evaluator.selection.select(record) ?: return null
            val roles = buildMap {
                for ((alias, from) in evaluator.mapping) selected.roles[from]?.let { put(alias, it) }
            }
            val result = ProjectedRow(p.id, binding, selected.reference, roles)
            ProjectionWire.row(result)
            return result.copy(roles = roles.mapValues { it.value.frozenValue() })
        }
    }
}
