package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.FamilyInventory
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.TreeToken
import io.johnsonlee.graphite.schema.SnapshotDependency
import io.johnsonlee.graphite.schema.validateInventory
import java.io.DataOutputStream
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption.CREATE_NEW
import java.security.DigestOutputStream

internal const val FACT_PREFIX = "graph.facts."
internal const val FACT_CATALOG = "graph.facts.catalog.json"
internal const val FACT_CATALOG_SEAL = "graph.facts.catalog.sha256"
private const val SPEC_FIELD = "spec"
private const val CATALOG_VERSION = "version"
private const val RECORD_BATCH_BYTES = 256 * 1024
private const val RECORD_BATCH_COUNT = 128
private const val SHA_HEX_LENGTH = 64
private const val PAYLOAD_ORDINAL_WIDTH = 8
private const val PAYLOADS = "payloads"
private const val PAYLOAD_HEX_RADIX = 16

private fun payloadName(index: Int) = FACT_PREFIX + index.toString(PAYLOAD_HEX_RADIX).padStart(PAYLOAD_ORDINAL_WIDTH, '0')

internal class FactDatasetFiles private constructor(
    val dir: Path,
    override val scope: String,
    override val baseBinding: String,
    override val inventory: List<FamilyInventory>,
    override val runs: List<RunProvenance>,
    override val coverage: List<CoverageClaim>,
    override val dependencies: List<SnapshotDependency>,
    val snapshot: SnapshotDependency,
    private val seals: List<FactSeal>
) : FactDataset {
    private val ordinals = inventory.withIndex().associate { (index, entry) -> entry.definition.id to index }

    init {
        require(ordinals.size == inventory.size && inventory.size == seals.size) { "Fact family inventory mismatch" }
        require(factBaseBinding(dir) == baseBinding) { "Fact catalogue belongs to a different base" }
        val names = inventory.indices.map(::payloadName).toSet() + FACT_CATALOG + FACT_CATALOG_SEAL
        val actual = Files.list(dir).use { entries ->
            entries.map { it.fileName.toString() }.filter { it.startsWith(FACT_PREFIX) }.toList()
        }
        require(names == actual.toSet()) { "Unexpected fact payload inventory" }
        for ((index, seal) in seals.withIndex()) {
            require(seal.sha256.matches(Regex("[0-9a-f]{64}")) && seal.bytes == Files.size(dir.resolve(payloadName(index)))) {
                "Invalid fact payload seal"
            }
            require(inventory[index].count <= seal.bytes.toULong() / 5u) { "Impossible fact record count" }
        }
        // Validate schema, scope and all author-provided coverage even when no family is ever scanned.
        validateInventory()
    }

    internal val definitions = inventory.associate { it.definition.id to it.definition }

    internal fun validationView(selected: Set<DefinitionId>): FactDataset = object : FactDataset by this {
        override val inventory = this@FactDatasetFiles.inventory.filter { it.definition.id in selected }
        override val coverage = this@FactDatasetFiles.coverage.filter { it.definition in selected }
        override fun records(family: DefinitionId) = readRows(ordinals.getValue(family))
    }

    fun validateAll(supplied: Collection<FactDatasetFiles> = emptyList()) {
        FactFederation(this, supplied).validateAll()
    }

    override fun records(family: DefinitionId): Sequence<FactRecord> = records(family, emptyList())

    fun records(family: DefinitionId, supplied: Collection<FactDatasetFiles>): Sequence<FactRecord> {
        require(family in ordinals) { "Unknown fact family $family" }
        FactFederation(this, supplied).validate(setOf(family))
        return readRows(ordinals.getValue(family))
    }

    private fun readRows(index: Int) = framedFacts(dir.resolve(payloadName(index)), inventory[index], seals[index], scope)

    companion object {
        fun open(dir: Path): FactDatasetFiles {
            val bytes = readBounded(dir.resolve(FACT_CATALOG), FACT_ITEM_BYTES)
            val seal = readBounded(dir.resolve(FACT_CATALOG_SEAL), SHA_HEX_LENGTH + 1)
            val digest = factDigest().digest(bytes).factHex()
            require(seal.contentEquals((digest + "\n").toByteArray())) { "Fact catalogue digest mismatch" }
            val json = FactJson.read(bytes)
            val version = json.asJsonObject.field(CATALOG_VERSION).integer()
            if (version !in setOf("1", "2")) throw UnsupportedOperationException("Unsupported fact catalogue version: $version")
            val catalog = json.fields(CATALOG_VERSION, SPEC_FIELD, PAYLOADS)
            val spec = FactTransportCodec.spec(catalog.field(SPEC_FIELD))
            if (version == "1" && spec.dependencies.isNotEmpty()) throw UnsupportedOperationException("Dependencies require catalogue v2")
            return FactDatasetFiles(dir, spec.scope, spec.baseBinding, spec.inventory, spec.runs, spec.coverage,
                spec.dependencies, SnapshotDependency(spec.scope, spec.baseBinding, digest),
                catalog.field(PAYLOADS).asJsonArray.map { with(it.fields("bytes", "sha256")) {
                    FactSeal(field("bytes").integer().toLong(), field("sha256").text())
                } })
        }

        private fun readBounded(path: Path, limit: Int) = Files.newInputStream(path).use { input ->
            input.readNBytes(limit + 1).also { require(it.size <= limit) { "Oversized fact file: $path" } }
        }
    }
}

internal fun writeFactDataset(
    stage: Path, producer: FactDataset, producerNodeScope: String?, binding: String = factBaseBinding(stage),
    supplied: Collection<FactDatasetFiles> = emptyList()
) {
    require(!hasFactMarker(stage)) { "A staging graph must not contain an existing fact inventory" }
    require(producer.baseBinding == binding ||
        producer.baseBinding == producerNodeScope && !producerNodeScope.isNullOrBlank() && !producerNodeScope.startsWith("sha256:")) {
        "Dataset has no declared mapping to this graph's node domain"
    }
    val allowedBases = producer.dependencies.mapTo(mutableSetOf()) { it.baseBinding }
    val registry = FactRegistry(producer.inventory.map { it.definition })
    val dataset = object : FactDataset by producer {
        override val baseBinding = binding
        override fun records(family: DefinitionId) = producer.records(family).map { row ->
            registry.validate(row)
            row.copy(roles = row.roles.mapValues { (_, value) -> bindNodes(value, producer.baseBinding, binding, allowedBases) })
        }
    }
    val seals = dataset.inventory.mapIndexed { ordinal, family ->
        val path = stage.resolve(payloadName(ordinal))
        var count = 0uL
        val digest = factDigest()
        val counted = CountingOutputStream(DigestOutputStream(Files.newOutputStream(path, CREATE_NEW).buffered(), digest))
        DataOutputStream(counted).use { output ->
            for (row in dataset.records(family.definition.id)) {
                require(count < family.count) { "Unexpected record count for ${family.definition.id}" }
                val bytes = FactWire.encodeRecord(row, FactJson::bytes)
                output.writeInt(bytes.size)
                output.write(bytes)
                count++
            }
        }
        require(count == family.count) { "Missing producer records for ${family.definition.id}" }
        FactSeal(counted.bytesWritten, digest.digest().factHex()).wire()
    }
    val version = if (dataset.dependencies.isEmpty()) 1 else 2
    val bytes = FactJson.bytes(mapOf(CATALOG_VERSION to version, SPEC_FIELD to FactWire.spec(dataset), PAYLOADS to seals))
    Files.write(stage.resolve(FACT_CATALOG), bytes, CREATE_NEW)
    Files.writeString(stage.resolve(FACT_CATALOG_SEAL), factDigest().digest(bytes).factHex() + "\n", CREATE_NEW)
    FactDatasetFiles.open(stage).validateAll(supplied)
}

private fun bindNodes(value: FactValue, producerScope: String, binding: String, external: Set<String>): FactValue = when (value) {
    is FactValue.NodeRef -> {
        if (value.scope == producerScope) value.copy(scope = binding) else {
            require(value.scope in external) { "Unrelated producer node domain: ${value.scope}" }
            value
        }
    }
    is FactValue.ListValue -> FactValue.ListValue(value.values.map { bindNodes(it, producerScope, binding, external) })
    is FactValue.Record -> FactValue.Record(value.fields.mapValues { bindNodes(it.value, producerScope, binding, external) })
    is FactValue.ListTree -> FactValue.ListTree(value.tokens.map {
        if (it is TreeToken.Leaf) it.copy(value = bindNodes(it.value, producerScope, binding, external)) else it
    })
    else -> value
}

internal fun framedFacts(path: Path, entry: FamilyInventory, seal: FactSeal, scope: String) = sequence {
    // Bound each read before yielding so abandoning a Sequence never leaks an open descriptor.
    var offset = 0L
    var count = 0uL
    val digest = factDigest()
    while (count < entry.count) {
        val batch = ArrayList<FactRecord>()
        java.io.RandomAccessFile(path.toFile(), "r").use { file ->
            file.seek(offset)
            while (count < entry.count && batch.size < RECORD_BATCH_COUNT && file.filePointer - offset < RECORD_BATCH_BYTES) {
                val row = readFrame(file, digest)
                require(row.reference.scope == scope && row.reference.definition == entry.definition.id) { "Record outside family" }
                batch.add(row)
                count++
            }
            offset = file.filePointer
        }
        yieldAll(batch)
    }
    require(seal.bytes == offset && Files.size(path) == offset && digest.digest().factHex() == seal.sha256) {
        "Fact payload digest, length or count mismatch"
    }
}

private fun readFrame(file: java.io.RandomAccessFile, digest: java.security.MessageDigest): FactRecord {
    val prefix = ByteArray(Int.SIZE_BYTES).also(file::readFully)
    val length = java.nio.ByteBuffer.wrap(prefix).int
    require(length in 1..FACT_ITEM_BYTES && length <= file.length() - file.filePointer) { "Invalid fact frame length" }
    val bytes = ByteArray(length).also(file::readFully)
    digest.update(prefix)
    digest.update(bytes)
    return FactTransportCodec.record(bytes)
}
