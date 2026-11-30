package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonElement
import io.johnsonlee.graphite.schema.projection.PublishedProjection
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.QualificationInventory
import io.johnsonlee.graphite.schema.qualification.QualificationWire
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.FamilyInventory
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
private const val FRAME_BUFFER_BYTES = 64 * 1024
private const val SHA_HEX_LENGTH = 64
private const val PAYLOAD_ORDINAL_WIDTH = 8
private const val PAYLOADS = "payloads"
private const val PAYLOAD_HEX_RADIX = 16

private fun payloadName(index: Int) = FACT_PREFIX + index.toString(PAYLOAD_HEX_RADIX).padStart(PAYLOAD_ORDINAL_WIDTH, '0')

internal class FactDatasetFiles private constructor(
    val dir: Path,
    spec: FactTransportSpec,
    private val qualificationSeal: FactSeal?,
    val snapshot: SnapshotDependency,
    private val seals: List<FactSeal>
) : FactDataset {
    override val scope = spec.scope
    override val baseBinding = spec.baseBinding
    override val inventory = spec.inventory
    override val runs = spec.runs
    override val coverage = spec.coverage
    override val qualification = spec.qualification
    override val dependencies = spec.dependencies
    override val projectionApplicability = spec.projectionApplicability
    override val projections = spec.projections
    private val ordinals = inventory.withIndex().associate { (index, entry) -> entry.definition.id to index }

    init {
        require(ordinals.size == inventory.size && inventory.size == seals.size) { "Fact family inventory mismatch" }
        require(factBaseBinding(dir) == baseBinding) { "Fact catalogue belongs to a different base" }
        val names = inventory.indices.map(::payloadName).toMutableSet().apply { add(FACT_CATALOG); add(FACT_CATALOG_SEAL) }
        require((qualification != null) == (qualificationSeal != null)) { "Qualification inventory and seal disagree" }
        if (qualification != null) {
            names.add(QUALIFICATION_FILE)
            checkSeal(QUALIFICATION_FILE, requireNotNull(qualificationSeal), QualificationBudget(qualification.counts).total)
        }
        val actual = Files.list(dir).use { entries ->
            entries.map { it.fileName.toString() }.filter { it.startsWith(FACT_PREFIX) }.toList()
        }
        require(names == actual.toSet()) { "Unexpected fact payload inventory" }
        for ((index, seal) in seals.withIndex()) checkSeal(payloadName(index), seal, inventory[index].count)
        // Validate schema, scope and all author-provided coverage even when no family is ever scanned.
        validateInventory()
    }

    private fun checkSeal(name: String, seal: FactSeal, count: ULong) {
        require(seal.sha256.matches(Regex("[0-9a-f]{64}")) && seal.bytes == Files.size(dir.resolve(name))) {
            "Invalid fact payload seal for $name"
        }
        require(count <= seal.bytes.toULong() / 5u) { "Impossible fact record count for $name" }
    }

    override fun qualificationItems() = qualificationItems(emptyList())

    fun qualificationItems(supplied: Collection<FactDatasetFiles>): Sequence<Item> {
        if (qualification == null) return emptySequence()
        FactFederation(this, supplied).validateAll()
        return rawQualificationItems()
    }

    internal fun rawQualificationItems(): Sequence<Item> {
        val counts = qualification?.counts ?: return emptySequence()
        return sequence {
            val remaining = QualificationBudget(counts)
            yieldAll(framedItems(dir.resolve(QUALIFICATION_FILE), remaining.total, requireNotNull(qualificationSeal)) { bytes ->
                FactTransportCodec.qualificationItem(bytes).also(remaining::consume)
            })
        }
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
            if (version !in setOf("1", "2", "3")) throw UnsupportedOperationException("Unsupported fact catalogue version: $version")
            val catalog = json.fields(CATALOG_VERSION, SPEC_FIELD, PAYLOADS, QUALIFICATION_SEAL)
            val spec = FactTransportCodec.spec(catalog.field(SPEC_FIELD))
            if (version.toInt() < catalogVersion(spec.qualification, spec.projections, spec.dependencies)) {
                throw UnsupportedOperationException("Fact catalogue version $version cannot carry its declared capabilities")
            }
            return FactDatasetFiles(dir, spec, catalog.get(QUALIFICATION_SEAL)?.takeUnless { it.isJsonNull }?.let(::seal),
                SnapshotDependency(spec.scope, spec.baseBinding, digest),
                catalog.field(PAYLOADS).asJsonArray.map(::seal))
        }

        private fun seal(json: JsonElement) = with(json.fields("bytes", "sha256")) {
            FactSeal(field("bytes").integer().toLong(), field("sha256").text())
        }

        private fun readBounded(path: Path, limit: Int) = Files.newInputStream(path).use { input ->
            input.readNBytes(limit + 1).also { require(it.size <= limit) { "Oversized fact file: $path" } }
        }
    }
}

private const val EXTENDED_CATALOG_VERSION = 3

private fun catalogVersion(q: QualificationInventory?, projections: List<PublishedProjection>, dependencies: List<SnapshotDependency>) =
    when {
        q != null || projections.isNotEmpty() -> EXTENDED_CATALOG_VERSION
        dependencies.isNotEmpty() -> 2
        else -> 1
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
        private val refs = QualificationReferences({ it }, { it }, { value ->
            bindNodes(value, producer.baseBinding, binding, allowedBases) as FactValue.NodeRef
        })
        override val projections = producer.projections.map(refs::projection)
        override fun qualificationItems() = producer.qualificationItems().map(refs::item)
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
    val version = catalogVersion(dataset.qualification, dataset.projections, dataset.dependencies)
    val catalog = mutableMapOf<String, Any>(CATALOG_VERSION to version, SPEC_FIELD to FactWire.spec(dataset), PAYLOADS to seals)
    val items = dataset.qualificationItems()
    dataset.qualification?.let { inventory ->
        val budget = QualificationBudget(inventory.counts)
        val digest = factDigest()
        val stream = Files.newOutputStream(stage.resolve(QUALIFICATION_FILE), CREATE_NEW).buffered()
        val counted = CountingOutputStream(DigestOutputStream(stream, digest))
        DataOutputStream(counted).use { output ->
            for (item in items) {
                budget.consume(item)
                val bytes = FactJson.bytes(QualificationWire.item(item))
                output.writeInt(bytes.size)
                output.write(bytes)
            }
        }
        require(budget.total == 0uL) { "Missing declared qualification items" }
        catalog[QUALIFICATION_SEAL] = FactSeal(counted.bytesWritten, digest.digest().factHex()).wire()
    } ?: require(items.none()) { "Qualification items without a declaration" }
    val bytes = FactJson.bytes(catalog)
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

internal fun framedFacts(path: Path, entry: FamilyInventory, seal: FactSeal, scope: String) =
    framedItems(path, entry.count, seal) { bytes ->
        FactTransportCodec.record(bytes).also { row ->
            require(row.reference.scope == scope && row.reference.definition == entry.definition.id) { "Record outside family" }
        }
    }

internal fun <T> framedItems(path: Path, expected: ULong, seal: FactSeal, decode: (ByteArray) -> T) = sequence {
    // Bound each read before yielding so abandoning a Sequence never leaks an open descriptor.
    var offset = 0L
    var count = 0uL
    val digest = factDigest()
    while (count < expected) {
        val batch = ArrayList<T>()
        java.io.FileInputStream(path.toFile()).use { file ->
            file.channel.position(offset)
            val input = java.io.DataInputStream(java.io.BufferedInputStream(file, FRAME_BUFFER_BYTES))
            val start = offset
            while (count < expected && batch.size < RECORD_BATCH_COUNT && offset - start < RECORD_BATCH_BYTES) {
                val bytes = readFrame(input, file.channel, offset, digest)
                offset += Int.SIZE_BYTES + bytes.size
                batch.add(decode(bytes))
                count++
            }
            // Discard read-ahead before yielding. The next batch reopens at the
            // consumed offset, so no buffered bytes survive a consumer pause.
        }
        yieldAll(batch)
    }
    require(seal.bytes == offset && Files.size(path) == offset && digest.digest().factHex() == seal.sha256) {
        "Fact payload digest, length or count mismatch"
    }
}

private fun readFrame(
    input: java.io.DataInputStream, channel: java.nio.channels.FileChannel, offset: Long,
    digest: java.security.MessageDigest
): ByteArray {
    val prefix = ByteArray(Int.SIZE_BYTES).also(input::readFully)
    val length = java.nio.ByteBuffer.wrap(prefix).int
    require(length in 1..FACT_ITEM_BYTES && length <= channel.size() - offset - Int.SIZE_BYTES) { "Invalid fact frame length" }
    val bytes = ByteArray(length).also(input::readFully)
    digest.update(prefix)
    digest.update(bytes)
    return bytes
}
