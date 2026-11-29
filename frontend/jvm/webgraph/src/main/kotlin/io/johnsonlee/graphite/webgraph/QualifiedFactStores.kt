package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.qualification.Inputs
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.Key
import io.johnsonlee.graphite.schema.qualification.QualificationWire
import io.johnsonlee.graphite.schema.qualification.Qualification
import io.johnsonlee.graphite.schema.qualification.Resolver
import io.johnsonlee.graphite.schema.qualification.Work
import io.johnsonlee.graphite.schema.withValidatedFactRecords

/** Dependencies precede their consumers. Qualified references have authority only over a declared direct dependency. */
internal fun validateQualifiedStores(ordered: List<FactDatasetFiles>) {
    val byScope = ordered.associateBy { it.scope }
    val baseOwners = ordered.associateBy { it.baseBinding }
    val nodes = mutableMapOf<String, FactNodeDomain>()
    val compiled = mutableMapOf<String, QualifiedStore>()
    val work = Work()
    var bytes = 0L
    val reachable = mutableMapOf<String, Set<String>>()
    fun nodeExists(binding: String, id: UInt): Boolean =
        nodes.getOrPut(binding) { FactNodeDomain(baseOwners.getValue(binding).dir) }.contains(id)
    try {
        val views = ordered.map { it.validationView(it.definitions.keys) }
        withValidatedFactRecords(views, ::nodeExists) { recordExists ->
            for (store in ordered) {
                val scopes = store.dependencies.mapTo(mutableSetOf(store.scope)) { it.scope }
                val active = scopes.flatMapTo(mutableSetOf()) { reachable[it].orEmpty() } + scopes
                reachable[store.scope] = active
                val all = active.flatMap { byScope.getValue(it).inventory }.map { it.definition }
                FactRegistry(all.distinct()) // Reject conflicting declarations along this owner’s active dependency closure.
                if (store.qualification != null) {
                    val bases = store.dependencies.mapTo(mutableSetOf(store.baseBinding)) { it.baseBinding }
                    val resolver = object : Resolver {
                        override fun hasRecord(reference: RecordRef) = reference.scope in scopes && recordExists(reference)
                        override fun hasNode(scope: String, id: UInt) = scope in bases && nodeExists(scope, id)
                        override fun externalRun(key: Key) = compiled[key.scope]?.takeIf { key.scope in scopes }?.qualification?.run(key)
                        override fun hasExternalBasis(key: Key) =
                            key.scope in scopes && compiled[key.scope]?.bases?.contains(key.id) == true
                        override fun hasExternalClaim(key: Key) =
                            key.scope in scopes && compiled[key.scope]?.claims?.contains(key.id) == true
                    }
                    val evidence = mutableSetOf<String>()
                    val claims = mutableSetOf<String>()
                    val items = store.rawQualificationItems().onEach {
                        work.tick()
                        bytes += FactJson.bytes(QualificationWire.item(it)).size
                        require(bytes <= MAX_QUALIFICATION_BYTES) { "Qualification inventory byte limit exceeded" }
                        if (it is Item.Evidence) evidence += it.id
                        if (it is Item.Claim) claims += it.id
                    }
                    val registry = FactRegistry(store.inventory.map { it.definition })
                    val inputs = Inputs(store.scope, registry, store.runs, store.coverage, resolver)
                    compiled[store.scope] = QualifiedStore(Qualification.compile(inputs, items, work), evidence, claims)
                }
            }
        }
    } finally { nodes.values.forEach(FactNodeDomain::close) }
}

private const val MAX_QUALIFICATION_BYTES = 32L * 1024 * 1024

private data class QualifiedStore(val qualification: Qualification, val bases: Set<String>, val claims: Set<String>)
