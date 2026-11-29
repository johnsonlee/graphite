package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.QualificationEmitter
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.FamilyInventory
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.TreeToken
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.validateDeclaration
import io.johnsonlee.graphite.schema.validateShape
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.QualificationInventory
import io.johnsonlee.graphite.schema.projection.ProjectionApplicability
import io.johnsonlee.graphite.schema.projection.validateApplicability
import io.johnsonlee.graphite.schema.projection.PublishedProjection
import io.johnsonlee.graphite.schema.projection.ProjectionWire
import io.johnsonlee.graphite.schema.projection.validateDeclarations
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.security.DigestOutputStream
import java.security.MessageDigest
import java.util.UUID

/**
 * Private disk-backed sink for a single serial producer traversal. Submit a family's expected count
 * independently of its rows. Saving binds the session's provisional references to a reproducible
 * output identity. Close the session even when analysis, finalization or publication fails.
 */
interface FactBuildSession : QualificationEmitter, AutoCloseable {
    fun declareApplicability(statement: ProjectionApplicability)
    fun publishProjection(projection: PublishedProjection)

    /** Seal the submission for this exact immutable base. */
    fun finish(binding: String): FactDataset
}

internal class SpoolingFactBuildSession(
    private val directory: Path = Files.createTempDirectory("graphite-producer-")
) : FactBuildSession {
    private val owner = Thread.currentThread()
    override val scope = "producer-session:${UUID.randomUUID()}"
    override val nodeScope = "$scope:nodes"
    private val normalize = LocalDomains(scope, nodeScope, LOCAL_RECORDS, LOCAL_NODES)
    private val families = sortedMapOf<DefinitionId, Submission>(
        compareBy(DefinitionId::namespace, DefinitionId::name, DefinitionId::version))
    private val active = LinkedHashMap<Submission, Unit>(MAX_OPEN_SPOOLS, DEFAULT_MAP_LOAD_FACTOR, true)
    private val claims = ArrayList<CoverageClaim>()
    private val history = ArrayList<RunProvenance>()
    private var indexedClaims = false
    private var qualifications: QualificationSubmission? = null
    private val applicability = mutableListOf<ProjectionApplicability>()
    private val projections = mutableListOf<PublishedProjection>()
    private var open = true

    override fun declareQualification(inventory: QualificationInventory) {
        checkOpen()
        inventory.validate()
        val current = qualifications
        if (current == null) qualifications = QualificationSubmission(inventory, directory.resolve("qualification"))
        else current.extend(inventory)
    }

    override fun qualify(item: Item) {
        checkOpen()
        val submission = requireNotNull(qualifications) { "Undeclared qualification items" }
        try { submission.append(normalize.qualification.item(item)) } catch (failure: java.io.IOException) {
            abort()
            throw failure
        }
    }

    override fun declareApplicability(statement: ProjectionApplicability) {
        checkOpen()
        require(statement.scope == scope) { "Projection applicability outside producer session" }
        applicability += statement.copy(scope = LOCAL_RECORDS, bindings = statement.bindings.toMap())
    }

    override fun publishProjection(projection: PublishedProjection) {
        checkOpen()
        val frozen = decodeProjection(FactJson.read(FactJson.bytes(ProjectionWire.declaration(projection))))
        projections += normalize.qualification.projection(frozen)
    }


    override fun declare(definition: FactDefinition) {
        checkOpen()
        definition.validateDeclaration()
        val frozen = FactWireReader.definition(FactJson.read(FactJson.bytes(FactWire.definition(definition))))
        val old = families[frozen.id]
        if (old == null) {
            families[frozen.id] = Submission(frozen, directory.resolve(families.size.toString()))
        } else require(old.definition == frozen) { "Conflicting producer definition: ${definition.id}" }
    }

    override fun expect(family: DefinitionId, additionalRecords: ULong) {
        checkOpen()
        val submission = families.getValue(family)
        require(additionalRecords <= ULong.MAX_VALUE - submission.expected) { "Fact count overflow" }
        submission.expected += additionalRecords
    }

    override fun emit(record: FactRecord) {
        checkOpen()
        val submission = families.getValue(record.reference.definition)
        submission.definition.validateShape(record)
        try {
            if (active.put(submission, Unit) == null && active.size > MAX_OPEN_SPOOLS) {
                active.keys.iterator().let { oldest -> oldest.next().close(); oldest.remove() }
            }
            submission.append(normalize.record(record))
        } catch (failure: java.io.IOException) {
            abort()
            throw failure
        }
    }

    override fun claim(coverage: CoverageClaim) { storeClaim(coverage) }

    override fun claimIndexed(coverage: CoverageClaim): UInt {
        val index = storeClaim(coverage)
        indexedClaims = true
        return index
    }

    private fun storeClaim(coverage: CoverageClaim): UInt {
        checkOpen()
        require(coverage.scope == scope) { "Claim outside producer session" }
        claims += FactWireReader.coverage(FactJson.read(FactJson.bytes(FactWire.coverage(coverage.copy(scope = LOCAL_RECORDS)))))
        return claims.lastIndex.toUInt()
    }

    override fun addRun(run: RunProvenance) { addRunIndexed(run) }

    override fun addRunIndexed(run: RunProvenance): UInt {
        checkOpen()
        history += FactWireReader.run(FactJson.read(FactJson.bytes(FactWire.provenance(run))))
        return history.lastIndex.toUInt()
    }

    override fun finish(binding: String): FactDataset {
        checkOpen()
        require(Regex("sha256:[0-9a-f]{64}").matches(binding)) { "Invalid immutable base binding" }
        open = false
        FactRegistry(families.values.map { it.definition })
        validateDeclarations(projections)
        validateApplicability(LOCAL_RECORDS, projections, applicability)
        val q = qualifications
        val qSeal = q?.seal()
        val published = projections.toList()
        val sealed = families.mapValues { (_, submission) -> submission.seal() }
        val declared = families.mapValues { (_, family) -> FamilyInventory(family.definition, family.expected) }
        val coverage = if (q != null || indexedClaims) claims.toList() else claims.sortedBy {
            canonicalBytes(FactWire.coverage(it)).toString(Charsets.UTF_8)
        }
        val metadata = object : FactDataset {
            override val projectionApplicability = applicability.toList()
            override val projections = published
            override val qualification = q?.inventory
            override fun qualificationItems() = if (q == null) emptySequence() else
                framedItems(q.path, q.inventory.counts.total(), requireNotNull(qSeal), FactTransportCodec::qualificationItem)
            override val scope = LOCAL_RECORDS
            override val baseBinding = binding
            override val inventory = declared.values.toList()
            override val coverage = coverage
            override val runs = history.toList()
            override fun records(family: DefinitionId) =
                framedFacts(families.getValue(family).path, declared.getValue(family), sealed.getValue(family), LOCAL_RECORDS)
        }
        val digest = factDigest()
        digest.update("graphite.producer-output.v1\u0000".toByteArray())
        digest.component(canonicalBytes(FactWire.spec(metadata)))
        // Hash one digest per framed family in definition-ID order, including empty families.
        sealed.values.forEach { digest.component(java.util.HexFormat.of().parseHex(it.sha256)) }
        qSeal?.let { digest.component(java.util.HexFormat.of().parseHex(it.sha256)) }
        val scope = "graphite-output-v1:${digest.digest().factHex()}"
        val bind = LocalDomains(LOCAL_RECORDS, LOCAL_NODES, scope, binding)
        return object : FactDataset by metadata {
            override val scope = scope
            override val projectionApplicability = metadata.projectionApplicability.map { it.copy(scope = scope) }
            override val projections = metadata.projections.map(bind.qualification::projection)
            override fun qualificationItems() = metadata.qualificationItems().map(bind.qualification::item)
            override val coverage = metadata.coverage.map { it.copy(scope = scope) }
            override fun records(family: DefinitionId) = metadata.records(family).map(bind::record)
        }
    }

    private fun checkOpen() {
        check(open && Thread.currentThread() === owner) { "Fact session is closed or used outside its producer traversal" }
    }

    override fun abort() = close()

    override fun close() {
        open = false
        try {
            try { qualifications?.close() } finally { families.values.forEach { it.close() } }
        } finally {
            directory.toFile().deleteRecursively()
        }
    }

    private class Submission(val definition: FactDefinition, val path: Path) : AutoCloseable {
        private val digest = factDigest()
        private var output: DataOutputStream? = null
        init { Files.createFile(path) }
        var expected = 0uL
        private var actual = 0uL


        fun append(record: FactRecord) {
            require(actual < expected) { "Row exceeds expected source count for ${definition.id}" }
            val bytes = FactWire.encodeRecord(record, ::canonicalBytes)
            val stream = output ?: DataOutputStream(DigestOutputStream(
                Files.newOutputStream(path, java.nio.file.StandardOpenOption.APPEND).buffered(), digest)).also { output = it }
            stream.writeInt(bytes.size)
            stream.write(bytes)
            actual++
        }

        fun seal(): FactSeal {
            require(actual == expected) { "Missing declared rows for ${definition.id}" }
            close()
            return FactSeal(Files.size(path), digest.digest().factHex())
        }

        override fun close() {
            output?.close()
            output = null
        }
    }
}

private const val DEFAULT_MAP_LOAD_FACTOR = 0.75f
private const val MAX_OPEN_SPOOLS = 16
private const val LOCAL_RECORDS = "graphite.session.local-records"
private const val LOCAL_NODES = "graphite.session.local-nodes"

internal fun canonicalBytes(value: Map<String, Any?>) = FactJson.bytes(canonical(value)!!)

private fun canonical(value: Any?): Any? = when (value) {
    is Map<*, *> -> value.entries.associate { (k, v) -> k as String to canonical(v) }.toSortedMap()
    is Iterable<*> -> value.map(::canonical)
    else -> value
}

private fun MessageDigest.component(bytes: ByteArray) {
    update(ByteBuffer.allocate(Int.SIZE_BYTES).putInt(bytes.size).array())
    update(bytes)
}

private class LocalDomains(val from: String, val fromNodes: String, val to: String, val toNodes: String) {
    val qualification = QualificationReferences({ require(it.scope == from); it.copy(scope = to) }, ::ref, ::node)

    private fun node(n: FactValue.NodeRef): FactValue.NodeRef {
        require(n.scope == fromNodes) { "Node reference outside producer's node domain" }
        return n.copy(scope = toNodes)
    }

    private fun ref(ref: RecordRef): RecordRef {
        require(ref.scope == from) { "Reference outside the producer's declared scope: ${ref.scope}" }
        return ref.copy(scope = to)
    }

    fun record(record: FactRecord) = record.copy(reference = ref(record.reference), roles = record.roles.mapValues { value(it.value) })

    private fun value(value: FactValue): FactValue = when (value) {
        is FactValue.NodeRef -> {
            require(value.scope == fromNodes) { "Node reference outside producer's node domain" }
            value.copy(scope = toNodes)
        }
        is FactValue.Ref -> value.copy(reference = ref(value.reference))
        is FactValue.Record -> value.copy(fields = value.fields.mapValues { value(it.value) })
        is FactValue.ListValue -> value.copy(values = value.values.map(::value))
        is FactValue.ListTree -> value.copy(tokens = value.tokens.map { token ->
            if (token is TreeToken.Leaf) token.copy(value = value(token.value)) else token
        })
        else -> value
    }
}
