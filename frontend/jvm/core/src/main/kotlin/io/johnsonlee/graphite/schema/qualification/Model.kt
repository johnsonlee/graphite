package io.johnsonlee.graphite.schema.qualification

import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactReferenceResolver
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.MAX_ELEMENTS
import io.johnsonlee.graphite.schema.MAX_TYPE_DEPTH
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance

const val CAPABILITY = "graphite.qualification/1"

data class Key(val scope: String, val id: String)
data class TypedRoles(val definition: DefinitionId, val roles: Map<String, FactValue>)

sealed interface RunSource {
    data class Inline(val provenance: RunProvenance) : RunSource
    data class LegacyIndex(val index: UInt) : RunSource
}
sealed interface Subject {
    data class RunInput(val index: UInt) : Subject
    data class Record(val reference: RecordRef) : Subject
    data class Node(val reference: FactValue.NodeRef) : Subject
}
data class Locator(val subject: Subject, val details: TypedRoles)

sealed interface Premise {
    data class Record(val reference: RecordRef) : Premise
    data class Coverage(val reference: Key) : Premise
}
sealed interface Basis {
    data class Direct(val run: Key, val locator: Locator? = null) : Basis
    data class Derived(val rule: DefinitionId, val premises: List<Premise>, val context: TypedRoles, val run: Key? = null) : Basis
}
sealed interface Target {
    object Scope : Target
    data class Family(val definition: DefinitionId) : Target
    data class Batch(val id: String) : Target
    data class Record(val reference: RecordRef) : Target
}
enum class Mode { APPEND, REPLACE }

sealed interface DomainKey {
    object Scope : DomainKey
    data class Record(val reference: RecordRef) : DomainKey
    data class Node(val reference: FactValue.NodeRef) : DomainKey
    data class Named(val key: TypedRoles) : DomainKey
}
data class Split(val dimension: DefinitionId, val branch: String)

sealed interface Item {
    data class Run(val id: String, val source: RunSource) : Item
    data class Evidence(val id: String, val source: Basis) : Item
    data class Batch(val id: String, val family: DefinitionId) : Item
    data class BatchMember(val batchId: String, val record: RecordRef) : Item
    data class Assignment(val target: Target, val mode: Mode, val bases: List<Key>) : Item
    data class Domain(val id: String, val key: DomainKey, val parent: String? = null, val split: Split? = null) : Item
    data class Claim(
        val id: String, val definition: DefinitionId, val domain: String, val conditions: Map<String, String>,
        val coverage: FactCoverage, val bases: List<Key>, val legacyIndex: UInt? = null, val legacyDomain: String? = null
    ) : Item
}
enum class Support { GROUNDED, UNKNOWN, CYCLIC }
data class EffectiveEvidence(val layers: List<Item.Assignment>, val bases: Set<Key>, val support: Support)
data class EffectiveCoverage(
    val state: FactCoverage, val applicable: List<Key>, val conflicts: List<Key>,
    val exceptions: List<Key>, val overlaps: List<Key>
) {
    val closed: Boolean get() = state == FactCoverage.Complete
}

/** Implementations expose only the owning snapshot and its verified direct dependencies. */
interface Resolver : FactReferenceResolver {
    fun externalRun(key: Key): RunProvenance? = null
    fun hasExternalBasis(key: Key): Boolean = false
    fun hasExternalClaim(key: Key): Boolean = false
    fun externalBasisSupport(key: Key, work: Work): Support = error("Missing external basis")
    fun externalClaimSupport(key: Key, work: Work): Support = error("Missing external claim")
    fun externalRecordSupport(reference: RecordRef, work: Work): Support = Support.UNKNOWN
}

class Work(private val checkpoint: () -> Unit = {}) {
    private var left = MAX_ELEMENTS
    private var externalDepth = 0
    fun tick() {
        require(left-- > 0) { "Qualification work exceeded" }
        checkpoint()
    }
    internal fun <T> external(block: () -> T): T {
        tick()
        require(externalDepth < MAX_TYPE_DEPTH) { "Evidence snapshot depth exceeded" }
        externalDepth++
        return try { block() } finally { externalDepth-- }
    }
}
data class Inputs(
    val scope: String, val registry: FactRegistry, val runs: List<RunProvenance>,
    val coverage: List<CoverageClaim>, val resolver: Resolver
)
