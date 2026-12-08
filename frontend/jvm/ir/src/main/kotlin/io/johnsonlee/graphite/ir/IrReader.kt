package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.core.TypeEdge
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.FactInventorySink
import io.johnsonlee.graphite.graph.FullGraphBuilder
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.MethodRef
import io.johnsonlee.graphite.ir.v1.TypeRef
import io.johnsonlee.graphite.ir.v1.Value
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.Path

/** The schema written by existing IR producers. */
const val IR_SCHEMA_VERSION = 1

/**
 * The schema a stream declares when it holds anything a reader of version 1 could not preserve: a class literal, a call
 * site's recorded ordinal or origin, or a fact inventory (`Chunk.facts`). A reader that predates them refuses its header. A
 * writer declares it only for such a stream, so every other stream stays the version-1 stream older readers take.
 */
const val IR_EXTENDED_SCHEMA_VERSION = 2

private const val MAX_DANGLING_NODE_EXAMPLES = 5

/** What a stream declared about itself, returned beside the graph. */
data class IrSummary(val header: Header, val nodeCount: Long, val edgeCount: Long, val stringCount: Long)

/** A malformed or truncated IR stream. */
class IrFormatException(message: String, cause: Throwable? = null) : RuntimeException(message, cause)

/**
 * Reads a Graph IR stream (see `ir/graphite_ir.proto`) into a [Graph] through a [FullGraphBuilder], so an imported graph is the same object
 * the JVM frontend builds and persists the same way.
 *
 * IR node ids are dense from 0; graph node ids start at 1 (`NodeId.next()` never yields 0), so every IR id is shifted by one on the way in.
 * Density is enforced as the nodes arrive: the next id must equal the node count so far. That also keeps protobuf's unsigned ids out of the
 * signed range's top half, where `4294967294` would become `NodeId(-1)`, the persistence sentinel for "no receiver".
 */
class IrReader(private val builder: FullGraphBuilder = DefaultGraph.Builder()) {

    private val strings = ArrayList<String>()
    private val referenced = HashSet<Int>()
    /** The IR ids of the call sites read so far, for the evidence the trailer may hold about them. */
    private val callSites = java.util.BitSet()
    private var header: Header? = null
    private var facts: FactInventory? = null
    private val typeRelations = ArrayList<FactRecord>()
    private var nodeCount = 0L
    private var edgeCount = 0L

    fun read(path: Path): Pair<Graph, IrSummary> = Files.newInputStream(path).buffered().use { read(it) }

    fun read(input: InputStream): Pair<Graph, IrSummary> {
        var trailer: io.johnsonlee.graphite.ir.v1.Trailer? = null
        var chunk = Chunk.parseDelimitedFrom(input)
        while (chunk != null && trailer == null) {
            trailer = readChunk(chunk)
            if (trailer == null) {
                chunk = if (header?.schemaVersion == IR_EXTENDED_SCHEMA_VERSION) readFactAwareChunk(input)
                else Chunk.parseDelimitedFrom(input)
            }
        }
        val head = header ?: throw IrFormatException("IR stream is empty")
        val tail = trailer ?: throw IrFormatException("IR stream is truncated: no trailer")
        checkStreamEnd(input)
        check(tail, head)
        checkReferences()
        keepFacts()
        // The frontend's own account of what it analysed; a stream without one leaves the graph answering "not recorded".
        if (tail.hasCompleteness()) {
            builder.setAnalysisCompleteness(
                readCompleteness(tail.completeness, ::method) { id -> if (id >= 0 && callSites.get(id)) nodeId(id) else null })
        }
        return builder.build() to IrSummary(head, nodeCount, edgeCount, strings.size.toLong())
    }

    private fun readChunk(chunk: Chunk): io.johnsonlee.graphite.ir.v1.Trailer? {
        if (header == null && !chunk.hasHeader()) {
            throw IrFormatException("IR stream does not start with a header")
        }
        when (chunk.chunkCase) {
            Chunk.ChunkCase.HEADER -> readHeader(chunk.header)
            Chunk.ChunkCase.STRINGS -> strings.addAll(chunk.strings.valuesList)
            Chunk.ChunkCase.NODES -> chunk.nodes.nodesList.forEach { readNode(it) }
            Chunk.ChunkCase.EDGES -> chunk.edges.edgesList.forEach { readEdge(it) }
            Chunk.ChunkCase.TRAILER -> Unit
            Chunk.ChunkCase.FACTS -> readFacts(chunk.facts)
            Chunk.ChunkCase.CHUNK_NOT_SET -> throw IrFormatException("IR chunk carries nothing")
            Chunk.ChunkCase.METHODS, Chunk.ChunkCase.TYPE_RELATIONS, Chunk.ChunkCase.CLASS_ORIGINS,
            Chunk.ChunkCase.ENUM_VALUES, Chunk.ChunkCase.ARTIFACT_DEPENDENCIES -> readMetadataChunk(chunk)
        }
        return if (chunk.hasTrailer()) chunk.trailer else null
    }

    private fun readMetadataChunk(chunk: Chunk) {
        when (chunk.chunkCase) {
            Chunk.ChunkCase.METHODS -> chunk.methods.methodsList.forEach { builder.addMethod(method(it)) }
            Chunk.ChunkCase.TYPE_RELATIONS ->
                chunk.typeRelations.relationsList.forEach {
                    val subtype = type(it.subtype)
                    val supertype = type(it.supertype)
                    val kind = typeRelation(it.relation)
                    builder.addTypeRelation(subtype, supertype, kind)
                    if (builder is FactInventorySink) {
                        typeRelations.add(DerivedFactFamilies.record(descriptor(subtype), descriptor(supertype), kind.name))
                    }
                }
            Chunk.ChunkCase.CLASS_ORIGINS -> chunk.classOrigins.originsList.forEach { builder.addClassOrigin(it.className, it.source) }
            Chunk.ChunkCase.ENUM_VALUES ->
                chunk.enumValues.entriesList.forEach { builder.addEnumValues(it.enumClass, it.enumName, it.valuesList.map(::value)) }
            // readChunk has excluded every other case.
            else ->
                chunk.artifactDependencies.dependenciesList.forEach {
                    builder.addArtifactDependency(it.fromArtifact, it.toArtifact, it.weight)
                }
        }
    }

    private fun checkStreamEnd(input: InputStream) {
        // Bytes after the trailer are corruption or a second stream.
        if (input.read() != -1) throw IrFormatException("IR stream continues after its trailer")
    }

    private fun checkReferences() {
        val dangling = referenced.filter { it >= nodeCount }.sorted()
        if (dangling.isNotEmpty()) {
            throw IrFormatException("IR refers to nodes it never declared: ${dangling.take(MAX_DANGLING_NODE_EXAMPLES)}")
        }
    }

    private fun readHeader(h: Header) {
        if (header != null) throw IrFormatException("IR stream has two headers")
        if (h.schemaVersion !in IR_SCHEMA_VERSION..IR_EXTENDED_SCHEMA_VERSION) {
            throw IrFormatException("IR schema version ${h.schemaVersion} is not $IR_SCHEMA_VERSION or $IR_EXTENDED_SCHEMA_VERSION")
        }
        header = h
    }

    /**
     * [what] is something a reader of version 1 could not preserve: the stream that holds it declared version 2, so that such
     * a reader refused it. This is the one gate for everything version 2 added. The reverse is not required: a version-2
     * stream that holds none of it is read as what it holds; it is a writer that chooses version 1 for such a stream, to
     * stay readable by older readers.
     */
    private fun requireExtended(what: String) {
        if (header?.schemaVersion != IR_EXTENDED_SCHEMA_VERSION) {
            throw IrFormatException("IR stream holds $what: these require schema version $IR_EXTENDED_SCHEMA_VERSION")
        }
    }

    /** A stream holds one inventory, in a version-2 stream, for a builder that will not build the graph without it. */
    private fun readFacts(inventory: FactInventory) {
        val problem =
            when {
                facts != null -> "IR stream has two fact inventories"
                builder !is FactInventorySink -> "IR stream holds a fact inventory, which ${builder::class.java.name} cannot keep"
                else -> null
            }
        if (problem != null) throw IrFormatException(problem)
        requireExtended("a fact inventory")
        facts = inventory
    }

    /**
     * Preserve submitted facts and typed hierarchy declarations. Node references from the stream are shifted before
     * validation. The legacy builder interface still receives its existing hierarchy projection.
     */
    private fun keepFacts() {
        if (facts == null && typeRelations.isEmpty()) return
        val inventory = facts?.let { FactInventories.shiftNodes(it, 1).toBuilder() }
            ?: FactInventory.newBuilder().setContractVersion(FACT_CONTRACT_VERSION)
        if (typeRelations.isNotEmpty()) {
            val relationFamily = FactFamily.newBuilder()
                .setIdentity(IR_TYPE_RELATION_IDENTITY)
                .addAllRoles(IR_TYPE_RELATION_ROLES)
                .addAllRecords(typeRelations)
                .build()
            val submitted = inventory.familiesList.firstOrNull { it.identity == IR_TYPE_RELATION_IDENTITY }
            when {
                submitted == null -> inventory.addFamilies(relationFamily)
                submitted != relationFamily -> throw IrFormatException("IR type relations contradict the submitted type relation facts")
            }
        }
        val shifted = inventory.build()
        try {
            FactInventories.check(shifted) { id -> id >= 1 && id <= nodeCount }
        } catch (e: FactInventoryException) {
            throw IrFormatException("IR fact inventory: ${e.message}", e)
        }
        // The chunk was refused unless the builder is a sink.
        (builder as FactInventorySink).setFactInventory(shifted.toByteArray())
    }

    private fun check(tail: io.johnsonlee.graphite.ir.v1.Trailer, head: Header) {
        val mismatch =
            when {
                tail.nodeCount != nodeCount -> "IR trailer declares ${tail.nodeCount} nodes, stream carried $nodeCount"
                tail.edgeCount != edgeCount -> "IR trailer declares ${tail.edgeCount} edges, stream carried $edgeCount"
                tail.stringCount != strings.size.toLong() ->
                    "IR trailer declares ${tail.stringCount} strings, stream carried ${strings.size}"
                head.language.isEmpty() -> "IR header names no language"
                else -> null
            }
        if (mismatch != null) throw IrFormatException(mismatch)
    }

    private fun readNode(n: io.johnsonlee.graphite.ir.v1.Node) {
        if (nodeCount >= Int.MAX_VALUE || n.id.toUInt().toLong() != nodeCount) {
            throw IrFormatException("IR node ids must be dense from 0: expected node $nodeCount, found ${n.id.toUInt()}")
        }
        val recordedCallSite = n.hasCallSite() && (n.callSite.hasOrdinal() || n.callSite.hasOrigin())
        if (n.hasClassConstant() || recordedCallSite) {
            requireExtended("node ${n.id} with a class literal or a call site's ordinal or origin")
        }
        nodeCount++
        // Every kind the IR carries, field by field: generated from `backend/storage/schema` (GeneratedIrNodes.kt).
        val node = readIrNode(n, nodeId(n.id), nodes)
        if (node is CallSiteNode) callSites.set(n.id)
        if (node is AnnotationNode) builder.addMemberAnnotation(node.className, node.memberName, node.name, node.values)
        builder.addNode(node)
    }

    private val nodes =
        object : IrNodeReader {
            override fun string(id: Int): String = this@IrReader.string(id)

            override fun type(type: TypeRef): TypeDescriptor = this@IrReader.type(type)

            override fun method(method: MethodRef): MethodDescriptor = this@IrReader.method(method)

            override fun value(value: Value): Any? = this@IrReader.value(value)

            override fun reference(id: Int): NodeId = this@IrReader.reference(id)
        }

    private fun readEdge(e: io.johnsonlee.graphite.ir.v1.Edge) {
        edgeCount++
        val from = reference(e.from)
        val to = reference(e.to)
        val edge =
            when (e.kindCase) {
                io.johnsonlee.graphite.ir.v1.Edge.KindCase.DATA_FLOW -> DataFlowEdge(from, to, dataFlowKind(e.dataFlow.kind))
                io.johnsonlee.graphite.ir.v1.Edge.KindCase.RESOURCE ->
                    ResourceEdge(from, to, resourceRelation(e.resource.kind))
                io.johnsonlee.graphite.ir.v1.Edge.KindCase.CALL -> CallEdge(from, to, e.call.isVirtual, e.call.isDynamic)
                io.johnsonlee.graphite.ir.v1.Edge.KindCase.TYPE -> TypeEdge(from, to, typeRelation(e.type.kind))
                io.johnsonlee.graphite.ir.v1.Edge.KindCase.CONTROL_FLOW ->
                    ControlFlowEdge(
                        from,
                        to,
                        controlFlowKind(e.controlFlow.kind),
                        if (e.controlFlow.hasComparison()) {
                            BranchComparison(
                                comparisonOp(e.controlFlow.comparison.operator),
                                reference(e.controlFlow.comparison.comparand))
                        } else {
                            null
                        })
                io.johnsonlee.graphite.ir.v1.Edge.KindCase.KIND_NOT_SET ->
                    throw IrFormatException("IR edge ${e.from} -> ${e.to} has no kind")
            }
        builder.addEdge(edge)
    }

    private fun nodeId(irId: Int): NodeId = NodeId(irId + 1)

    private fun reference(irId: Int): NodeId {
        if (irId < 0) throw IrFormatException("IR refers to node ${irId.toUInt()}, beyond any dense id range")
        referenced.add(irId)
        return nodeId(irId)
    }

    private fun string(id: Int): String =
        strings.getOrNull(id) ?: throw IrFormatException("IR string $id is not in the table of ${strings.size}")

    private fun type(t: TypeRef): TypeDescriptor = TypeDescriptor(string(t.name), t.typeArgumentsList.map(::type))

    private fun method(m: MethodRef): MethodDescriptor =
        MethodDescriptor(type(m.declaringClass), string(m.name), m.parameterTypesList.map(::type), type(m.returnType))

    private fun value(v: Value): Any? =
        when (v.valueCase) {
            Value.ValueCase.NULL_VALUE,
            Value.ValueCase.VALUE_NOT_SET -> null
            Value.ValueCase.STRING_VALUE -> v.stringValue
            Value.ValueCase.INT_VALUE -> v.intValue
            Value.ValueCase.DOUBLE_VALUE -> v.doubleValue
            Value.ValueCase.BOOL_VALUE -> v.boolValue
            Value.ValueCase.LIST_VALUE -> v.listValue.valuesList.map(::value)
            Value.ValueCase.MAP_VALUE -> v.mapValue.entriesList.associate { it.name to value(it.value) }
            Value.ValueCase.ENUM_VALUE -> EnumValueReference(v.enumValue.enumClass, v.enumValue.enumName)
        }
}

private fun descriptor(type: TypeDescriptor): List<Any> =
    listOf(type.className, type.typeArguments.map(::descriptor))
