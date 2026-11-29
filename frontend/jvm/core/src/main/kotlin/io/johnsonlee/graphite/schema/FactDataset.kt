package io.johnsonlee.graphite.schema

import io.johnsonlee.graphite.schema.projection.ProjectionApplicability
import io.johnsonlee.graphite.schema.projection.PublishedProjection
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.QualificationInventory

/** Names a semantic definition, independently of the producer and physical format versions. */
data class DefinitionId(val namespace: String, val name: String, val version: String)

data class FactDefinition(
    val id: DefinitionId,
    val meaning: String,
    val roles: Map<String, FactRole>,
    /** Required roles forming a semantic key in this order. Empty selects occurrence identity. */
    val identity: List<String> = emptyList(),
    val dependencies: Set<DefinitionId> = emptySet()
)

data class FactRole(val valueType: FactType, val required: Boolean)

sealed interface FactType {
    enum class Scalar : FactType { NULL, BOOL, I32, I64, U32, U64, F32, F64, STRING, NODE_REF }

    data class Nullable(val inner: FactType) : FactType
    data class Opaque(val grammar: String) : FactType
    data class RecordRef(val definition: DefinitionId) : FactType
    data class ListOf(val element: FactType, val ordered: Boolean, val allowDuplicates: Boolean) : FactType
    data class ListTree(val variants: Map<String, FactType>) : FactType
    data class Record(val fields: Map<String, FactRole>) : FactType
}

/** Scope identifies a concrete output, including its identifier assignment. */
data class RecordRef(val scope: String, val definition: DefinitionId, val id: String)

sealed interface FactValue {
    object Null : FactValue
    data class Bool(val value: Boolean) : FactValue
    data class I32(val value: Int) : FactValue
    data class I64(val value: Long) : FactValue
    data class U32(val value: UInt) : FactValue
    data class U64(val value: ULong) : FactValue

    /** Raw IEEE bits retain signed zero and NaN payloads through comparisons and transport. */
    data class F32(val bits: UInt) : FactValue
    data class F64(val bits: ULong) : FactValue
    data class Text(val value: String) : FactValue
    data class Opaque(val grammar: String, val text: String) : FactValue
    data class Ref(val reference: RecordRef) : FactValue
    data class NodeRef(val scope: String, val id: UInt) : FactValue
    data class ListValue(val values: List<FactValue>) : FactValue
    data class ListTree(val tokens: List<TreeToken>) : FactValue
    data class Record(val fields: Map<String, FactValue>) : FactValue
}

/** The logical value is a named leaf or an ordered, duplicate-preserving list of such trees.
 * Preorder tokens are its bounded-depth wire representation. */
sealed interface TreeToken {
    object BeginList : TreeToken
    object EndList : TreeToken
    data class Leaf(val variant: String, val value: FactValue) : TreeToken
}

/** Omit an optional role from the map to represent absence. Explicit null is [FactValue.Null]. */
data class FactRecord(val reference: RecordRef, val roles: Map<String, FactValue>)

sealed interface FactCoverage {
    object Complete : FactCoverage
    data class Partial(val gaps: List<String>) : FactCoverage
    object Unknown : FactCoverage
}

data class CoverageClaim(
    val scope: String,
    val definition: DefinitionId,
    val domain: String,
    val conditions: Map<String, String>,
    val coverage: FactCoverage = FactCoverage.Unknown
)

data class RunProvenance(
    val runId: String? = null,
    val producer: String? = null,
    val version: String? = null,
    val inputs: List<String>? = null,
    val options: Map<String, String>? = null
)

data class SnapshotDependency(val scope: String, val baseBinding: String, val catalogSha256: String)

data class FamilyInventory(val definition: FactDefinition, val count: ULong)

/**
 * The producer declares each family's count independently of record traversal. A zero count is
 * an explicit inventory entry. Input coverage is a separate claim, even for an empty family.
 * Each call to [records] must return a fresh traversal of the same producer snapshot.
 */
interface FactDataset {
    val projectionApplicability: List<ProjectionApplicability> get() = emptyList()
    val projections: List<PublishedProjection> get() = emptyList()
    val qualification: QualificationInventory? get() = null
    fun qualificationItems(): Sequence<Item> = emptySequence()
    val dependencies: List<SnapshotDependency> get() = emptyList()
    val scope: String
    val baseBinding: String
    val inventory: List<FamilyInventory>
    val coverage: Collection<CoverageClaim>
    val runs: List<RunProvenance>
    fun records(family: DefinitionId): Sequence<FactRecord>
}

/** Frontend-independent extension boundary. A receiver publishes a complete submission or fails. */
fun interface FactSink {
    fun submit(dataset: FactDataset)
}

/** Validators perform lookups in a concrete scope, including for legacy node IDs. */
interface FactReferenceResolver {
    fun hasNode(scope: String, id: UInt): Boolean
    fun hasRecord(reference: RecordRef): Boolean
}
