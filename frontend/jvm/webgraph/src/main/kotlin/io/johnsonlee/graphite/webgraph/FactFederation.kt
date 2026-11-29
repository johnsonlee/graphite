package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.validateFactRecords

/** Resolve only explicitly supplied, content-bound snapshots. No path discovery or transitive authority. */
internal class FactFederation(private val owner: FactDatasetFiles, supplied: Collection<FactDatasetFiles>) {
    private val stores = (listOf(owner) + supplied).associateBy { it.scope }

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
            for (child in dependents[ready.removeFirst()].orEmpty()) {
                val count = counts.getValue(child) - 1
                counts[child] = count
                if (count == 0) ready.add(child)
            }
        }
        require(visited == stores.size) { "Cyclic snapshot dependencies" }
    }

    fun validateAll() {
        for (store in stores.values) validate(store.definitions.keys, store)
    }

    fun validate(selected: Set<DefinitionId>, root: FactDatasetFiles = owner) {
        val active = closure(listOf(root)) { store -> store.dependencies.map { stores.getValue(it.scope) } }
        val ids = closure(selected) { id ->
            val matches = active.mapNotNull { it.definitions[id] }.distinct()
            require(matches.size == 1) { "Missing or conflicting definition: $id" }
            matches.single().dependencies
        }
        val views = active.map { it.validationView(ids) }
        val baseOwners = active.associateBy { it.baseBinding }
        val nodes = mutableMapOf<String, FactNodeDomain>()
        try {
            validateFactRecords(views) { binding, id ->
                nodes.getOrPut(binding) { FactNodeDomain(baseOwners.getValue(binding).dir) }.contains(id)
            }
        } finally {
            nodes.values.forEach(FactNodeDomain::close)
        }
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
