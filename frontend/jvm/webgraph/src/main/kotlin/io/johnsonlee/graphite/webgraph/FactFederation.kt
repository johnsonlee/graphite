package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.withValidatedFactRecords
import io.johnsonlee.graphite.schema.projection.BindingApplicability
import io.johnsonlee.graphite.schema.projection.ProjectionId
import io.johnsonlee.graphite.schema.projection.PublishedProjection
import io.johnsonlee.graphite.schema.projection.compileScoped

/** Resolve only explicitly supplied, content-bound snapshots. No path discovery or transitive authority. */
internal class FactFederation(private val owner: FactDatasetFiles, supplied: Collection<FactDatasetFiles>) {
    private val stores = (listOf(owner) + supplied).associateBy { it.scope }

    private val ordered = mutableListOf<FactDatasetFiles>()

    init {
        require(stores.size == supplied.size + 1 && stores.size <= MAX_SNAPSHOTS) { "Invalid or repeated snapshot scope" }
        val dependents = mutableMapOf<String, MutableList<String>>()
        val counts = stores.mapValues { it.value.dependencies.size }.toMutableMap()
        for (source in stores.values) for (dependency in source.dependencies) {
            val target = stores[dependency.scope] ?: throw UnsupportedOperationException("Missing dependency snapshot: ${dependency.scope}")
            require(target.snapshot == dependency) { "Snapshot dependency binding mismatch" }
            dependents.getOrPut(target.scope) { mutableListOf() }.add(source.scope)
        }
        val ready = ArrayDeque(counts.filterValues { it == 0 }.keys)
        var visited = 0
        while (ready.isNotEmpty()) {
            visited++
            val scope = ready.removeFirst()
            ordered += stores.getValue(scope)
            for (child in dependents[scope].orEmpty()) {
                val count = counts.getValue(child) - 1
                counts[child] = count
                if (count == 0) ready.add(child)
            }
        }
        require(visited == stores.size) { "Cyclic snapshot dependencies" }
    }

    fun project(id: ProjectionId) = sequence {
        val projection = requireNotNull(owner.projections.singleOrNull { it.id == id }) { "Unknown published projection: $id" }
        checkParameters(owner, listOf(projection))
        val statement = owner.projectionApplicability.singleOrNull { it.projection == id }
        val evaluator = compileScoped(projection, FactRegistry(owner.definitions.values), owner.scope, statement)
        val active = projection.bindings.filterNot { statement?.bindings?.get(it.id) is BindingApplicability.Inapplicable }
        if (active.isNotEmpty()) validate(active.mapTo(mutableSetOf()) { it.source })
        for (binding in active) {
            val rows = owner.validationView(setOf(binding.source)).records(binding.source)
            yieldAll(rows.mapNotNull { evaluator.project(binding.id, it) })
        }
    }

    private fun checkParameters(root: FactDatasetFiles, projections: Collection<PublishedProjection>) {
        if (projections.isEmpty()) return
        val refs = PublishedProjectionRefs(projections)
        val direct = root.dependencies.map { stores.getValue(it.scope) } + root
        val bases = direct.associateBy { it.baseBinding }
        for ((scope, nodes) in refs.nodes.groupBy { it.scope }) {
            val source = requireNotNull(bases[scope]) { "Projection node reference outside direct dependencies" }
            FactNodeDomain(source.dir).use { domain ->
                require(nodes.all { domain.contains(it.id) }) { "Projection node reference names an absent node" }
            }
        }
        val scopes = direct.associateBy { it.scope }
        for ((scope, records) in refs.records.groupBy { it.scope }) {
            val target = requireNotNull(scopes[scope]) { "Projection record reference outside direct dependencies" }
            val selected = records.mapTo(mutableSetOf()) { it.definition }
            require(target.definitions.keys.containsAll(selected)) { "Missing projection reference family" }
            if (target != root) selectedDefinitions(selected, listOf(root, target))
            validate(selected, target) { exists ->
                require(records.all(exists)) { "Projection record reference names an absent occurrence" }
            }
        }
    }

    fun validateAll() {
        ordered.forEach { checkParameters(it, it.projections) }
        if (ordered.none { it.qualification != null }) {
            for (store in ordered) validate(store.definitions.keys, store)
        } else {
            validateQualifiedStores(ordered)
        }
    }

    fun validate(selected: Set<DefinitionId>, root: FactDatasetFiles = owner, checked: ((RecordRef) -> Boolean) -> Unit = {}) {
        val active = closure(listOf(root)) { store -> store.dependencies.map { stores.getValue(it.scope) } }
        val ids = selectedDefinitions(selected, active)
        val views = active.map { it.validationView(ids) }
        val baseOwners = active.associateBy { it.baseBinding }
        val nodes = mutableMapOf<String, FactNodeDomain>()
        try {
            withValidatedFactRecords(views, { binding, id ->
                nodes.getOrPut(binding) { FactNodeDomain(baseOwners.getValue(binding).dir) }.contains(id)
            }, checked)
        } finally {
            nodes.values.forEach(FactNodeDomain::close)
        }
    }

    private fun selectedDefinitions(selected: Set<DefinitionId>, sources: Collection<FactDatasetFiles>) =
        closure(selected) { id ->
            val matches = sources.mapNotNull { it.definitions[id] }.distinct()
            require(matches.size == 1) { "Missing or conflicting definition: $id" }
            matches.single().dependencies
        }

    private fun <T> closure(roots: Collection<T>, next: (T) -> Collection<T>): Set<T> {
        val seen = roots.toMutableSet()
        val queue = ArrayDeque(seen)
        while (queue.isNotEmpty()) {
            for (item in next(queue.removeFirst())) if (seen.add(item)) queue.add(item)
        }
        return seen
    }

    private companion object { const val MAX_SNAPSHOTS = 65_536 }
}
