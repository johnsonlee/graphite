package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.ir.IrExtendedDatasetSink
import io.johnsonlee.graphite.webgraph.QualificationReferences
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.TreeToken
import io.johnsonlee.graphite.webgraph.FactBuildSession
import io.johnsonlee.graphite.webgraph.FactTransportCodec

/** Translate explicitly local IR domains. Text and opaque payloads have no reference semantics. */
internal class IrFactImport(private val session: FactBuildSession) : IrExtendedDatasetSink {
    private lateinit var localRecords: String
    private lateinit var localNodes: String
    private val remaining = mutableMapOf<DefinitionId, ULong>()

    override fun begin(recordScope: String, nodeScope: String, spec: ByteArray) = begin(recordScope, nodeScope, spec, null)
    override fun beginExtended(recordScope: String, nodeScope: String, spec: ByteArray, savedNodeId: (UInt) -> UInt) =
        begin(recordScope, nodeScope, spec, savedNodeId)

    private fun begin(recordScope: String, nodeScope: String, spec: ByteArray, savedNodeId: ((UInt) -> UInt)?) {
        val extended = savedNodeId != null
        val dataset = FactTransportCodec.spec(spec)
        require(extended || dataset.qualification == null && dataset.projections.isEmpty()) { "Extended facts require IR v3" }
        dataset.qualification?.let(session::declareQualification)
        require(dataset.dependencies.isEmpty()) { "IR dataset requires external snapshots that were not supplied" }
        require(dataset.scope == recordScope && dataset.baseBinding == nodeScope) { "IR inventory has conflicting producer scopes" }
        localRecords = recordScope
        localNodes = nodeScope
        FactRegistry(dataset.inventory.map { it.definition })
        for (family in dataset.inventory) {
            val id = family.definition.id
            require(extended || id != IrProvenanceDataset.definitionId) { "IR inventory conflicts with importer provenance" }
            require(remaining.put(id, family.count) == null) { "Duplicate IR family inventory: $id" }
            session.declare(family.definition)
            session.expect(id, family.count)
        }
        if (savedNodeId != null) dataset.projections.map(references(savedNodeId)::projection).forEach(session::publishProjection)
        dataset.projectionApplicability.forEach { session.declareApplicability(it.copy(scope = session.scope)) }
        dataset.coverage.forEach {
            require(it.scope == localRecords && it.definition in remaining) { "IR coverage outside producer inventory" }
            session.claim(it.copy(scope = session.scope))
        }
        dataset.runs.forEach(session::addRun)
    }

    override fun record(bytes: ByteArray, savedNodeId: (UInt) -> UInt) {
        val record = FactTransportCodec.record(bytes)
        val reference = local(record.reference)
        val count = remaining.getValue(reference.definition)
        require(count > 0u) { "IR carries more records than declared for ${reference.definition}" }
        session.emit(record.copy(reference = reference, roles = record.roles.mapValues { remap(it.value, savedNodeId) }))
        remaining[reference.definition] = count - 1u
    }

    override fun qualification(bytes: ByteArray, savedNodeId: (UInt) -> UInt) {
        session.qualify(references(savedNodeId).item(FactTransportCodec.qualificationItem(bytes)))
    }

    private fun references(savedNodeId: (UInt) -> UInt) =
        QualificationReferences({ require(it.scope == localRecords); it.copy(scope = session.scope) }, ::local, {
            require(it.scope == localNodes) { "IR qualification node outside producer scope" }
            FactValue.NodeRef(session.nodeScope, savedNodeId(it.id))
        })


    fun checkCounts() {
        require(remaining.values.all { it == 0uL }) { "IR is missing declared family records" }
    }

    private fun local(ref: RecordRef): RecordRef {
        require(ref.scope == localRecords && ref.definition in remaining) { "IR record reference outside producer inventory" }
        return ref.copy(scope = session.scope)
    }

    private fun remap(value: FactValue, savedNodeId: (UInt) -> UInt): FactValue = when (value) {
        is FactValue.Ref -> FactValue.Ref(local(value.reference))
        is FactValue.NodeRef -> {
            require(value.scope == localNodes) { "IR node reference outside producer scope" }
            FactValue.NodeRef(session.nodeScope, savedNodeId(value.id))
        }
        is FactValue.ListValue -> FactValue.ListValue(value.values.map { remap(it, savedNodeId) })
        is FactValue.Record -> FactValue.Record(value.fields.mapValues { remap(it.value, savedNodeId) })
        is FactValue.ListTree -> FactValue.ListTree(value.tokens.map {
            if (it is TreeToken.Leaf) it.copy(value = remap(it.value, savedNodeId)) else it
        })
        else -> value
    }
}
