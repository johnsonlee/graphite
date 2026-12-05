package io.johnsonlee.graphite.schema

import io.johnsonlee.graphite.schema.projection.ProjectionWire
import io.johnsonlee.graphite.schema.projection.validateApplicability
import io.johnsonlee.graphite.schema.qualification.QualificationInventory

/** JSON-compatible objects for the shared graphite-schema contract. Serialization belongs to the transport. */
object FactWire {
    private const val MAX_WIRE_DEPTH = 96
    private const val MAX_RECORD_BYTES = 4 * 1024 * 1024
    private const val ROLE_VALUE_WIRE_DEPTH = 3
    private const val TREE_LEAF_WIRE_LEVELS = 3
    private const val HEX_RADIX = 16
    private const val F32_HEX_DIGITS = 8
    private const val F64_HEX_DIGITS = 16
    private const val VERSION = "version"
    private const val SCOPE = "scope"
    private const val DEFINITION = "definition"

    /** Mirrors the native DatasetSpec; records are emitted separately, one item at a time. */
    fun spec(dataset: FactDataset): Map<String, Any> = mapOf(
        SCOPE to dataset.scope, "base_binding" to dataset.baseBinding,
        "families" to dataset.inventory.map { family ->
            mapOf(DEFINITION to definition(family.definition), "count" to family.count.toString().toBigInteger())
        },
        "runs" to dataset.runs.map(::provenance), "coverage" to dataset.coverage.map(::coverage)
    ) + extraInventory(dataset) + if (dataset.dependencies.isEmpty()) emptyMap() else mapOf("dependencies" to dataset.dependencies.map {
        mapOf(SCOPE to it.scope, "base_binding" to it.baseBinding, "catalog_sha256" to it.catalogSha256)
    })

    private fun extraInventory(dataset: FactDataset): Map<String, Any> = buildMap {
        dataset.qualification?.let { put("qualification", qualification(it)) }
        if (dataset.projectionApplicability.isNotEmpty()) {
            validateApplicability(dataset.scope, dataset.projections, dataset.projectionApplicability)
            put("projection_applicability", dataset.projectionApplicability.map(ProjectionWire::applicability))
        }
        if (dataset.projections.isNotEmpty()) {
            put("projections", ProjectionWire.declarations(dataset.projections))
        }
    }

    fun qualification(inventory: QualificationInventory): Map<String, Any> {
        inventory.validate()
        val c = inventory.counts
        return mapOf(VERSION to inventory.version.toLong(), "counts" to mapOf(
            "runs" to c.runs, "bases" to c.bases, "batches" to c.batches, "batch_members" to c.batchMembers,
            "assignments" to c.assignments, "domains" to c.domains, "claims" to c.claims
        ).mapValues { it.value.toString().toBigInteger() })
    }

    fun definition(definition: FactDefinition): Map<String, Any> = mapOf(
        "id" to id(definition.id),
        "meaning" to definition.meaning,
        "roles" to roles(definition.roles),
        "identity" to definition.identity,
        "dependencies" to definition.dependencies
            .sortedWith(compareBy(DefinitionId::namespace, DefinitionId::name, DefinitionId::version)).map(::id)
    )

    fun record(record: FactRecord): Map<String, Any> =
        mapOf("reference" to reference(record.reference), "roles" to recordRoles(record.roles))

    fun recordRoles(roles: Map<String, FactValue>): Map<String, Any> {
        val encoder = ValueEncoder()
        return roles.mapValues { encoder.value(it.value, 1, ROLE_VALUE_WIRE_DEPTH) }
    }

    /** Encodes a single item using the transport's compact UTF-8 JSON serializer. */
    fun encodeRecord(record: FactRecord, serialize: (Map<String, Any>) -> ByteArray): ByteArray =
        serialize(record(record)).also { require(it.size <= MAX_RECORD_BYTES) { "Wire record size exceeded" } }

    fun coverage(claim: CoverageClaim): Map<String, Any> = mapOf(
        SCOPE to claim.scope,
        DEFINITION to id(claim.definition),
        "domain" to claim.domain,
        "conditions" to claim.conditions,
        "coverage" to when (val coverage = claim.coverage) {
            FactCoverage.Unknown -> mapOf("kind" to "unknown")
            FactCoverage.Complete -> mapOf("kind" to "complete")
            is FactCoverage.Partial -> mapOf("kind" to "partial", "gaps" to coverage.gaps)
        }
    )

    fun provenance(run: RunProvenance): Map<String, Any?> = mapOf(
        "run_id" to run.runId, "producer" to run.producer, VERSION to run.version,
        "inputs" to run.inputs, "options" to run.options
    )

    internal fun id(id: DefinitionId) = mapOf("namespace" to id.namespace, "name" to id.name, VERSION to id.version)

    internal fun reference(reference: RecordRef) =
        mapOf(SCOPE to reference.scope, DEFINITION to id(reference.definition), "id" to reference.id)

    internal fun roles(roles: Map<String, FactRole>): Map<String, Any> =
        roles.mapValues { (_, role) -> mapOf("value_type" to type(role.valueType), "required" to role.required) }

    private fun type(type: FactType): Map<String, Any> = when (type) {
        is FactType.Scalar -> mapOf("kind" to type.name.lowercase())
        is FactType.Nullable -> mapOf("kind" to "nullable", "inner" to type(type.inner))
        is FactType.Opaque -> mapOf("kind" to "opaque", "grammar" to type.grammar)
        is FactType.RecordRef -> mapOf("kind" to "record_ref", DEFINITION to id(type.definition))
        is FactType.ListOf -> mapOf(
            "kind" to "list", "element" to type(type.element), "ordered" to type.ordered,
            "allow_duplicates" to type.allowDuplicates
        )
        is FactType.ListTree -> mapOf("kind" to "list_tree", "variants" to type.variants.mapValues { type(it.value) })
        is FactType.Record -> mapOf("kind" to "record", "fields" to roles(type.fields))
    }

    private fun tagged(kind: String, payload: Any) = mapOf("kind" to kind, "value" to payload)

    internal class ValueEncoder(initialBudget: Int = MAX_ELEMENTS) {
        var remaining = initialBudget
            private set

        private fun consume(count: Int) {
            require(count <= remaining) { "Too many fields or values" }
            remaining -= count
        }

        private fun tree(tokens: List<TreeToken>, depth: Int, wireDepth: Int): List<Map<String, Any>> {
            consume(tokens.size)
            visitTreeLeaves(tokens) { }
            return tokens.map { token ->
                when (token) {
                    TreeToken.BeginList -> mapOf("op" to "begin_list")
                    TreeToken.EndList -> mapOf("op" to "end_list")
                    is TreeToken.Leaf -> mapOf(
                        "op" to "leaf", "variant" to token.variant,
                        "value" to value(token.value, depth + 1, wireDepth + TREE_LEAF_WIRE_LEVELS)
                    )
                }
            }
        }

        private fun nestedWireContainers(value: FactValue): Int = when (value) {
            is FactValue.Ref, is FactValue.ListTree -> 2
            is FactValue.Record, is FactValue.ListValue, is FactValue.Opaque, is FactValue.NodeRef -> 1
            else -> 0
        }

        fun value(value: FactValue, depth: Int, wireDepth: Int): Map<String, Any> {
            consume(1)
            require(depth <= MAX_TYPE_DEPTH) { "Value nesting depth exceeded" }
            require(wireDepth + nestedWireContainers(value) <= MAX_WIRE_DEPTH) { "Wire nesting depth exceeded" }
            return when (value) {
                FactValue.Null -> mapOf("kind" to "null")
                is FactValue.Bool -> tagged("bool", value.value)
                is FactValue.I32 -> tagged("i32", value.value)
                is FactValue.I64 -> tagged("i64", value.value.toString())
                is FactValue.U32 -> tagged("u32", value.value.toLong())
                is FactValue.U64 -> tagged("u64", value.value.toString())
                is FactValue.F32 -> tagged("f32", value.bits.toString(HEX_RADIX).padStart(F32_HEX_DIGITS, '0'))
                is FactValue.F64 -> tagged("f64", value.bits.toString(HEX_RADIX).padStart(F64_HEX_DIGITS, '0'))
                is FactValue.Text -> tagged("string", value.value)
                is FactValue.Opaque -> tagged("opaque", mapOf("grammar" to value.grammar, "text" to value.text))
                is FactValue.Ref -> tagged("record_ref", reference(value.reference))
                is FactValue.NodeRef -> tagged("node_ref", mapOf(SCOPE to value.scope, "id" to value.id.toLong()))
                is FactValue.ListTree -> tagged("list_tree", tree(value.tokens, depth, wireDepth))
                is FactValue.ListValue -> tagged("list", value.values.map { value(it, depth + 1, wireDepth + 2) })
                is FactValue.Record -> tagged("record", value.fields.mapValues { value(it.value, depth + 1, wireDepth + 2) })
            }
        }
    }
}
