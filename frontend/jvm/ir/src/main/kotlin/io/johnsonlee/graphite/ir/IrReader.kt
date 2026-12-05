package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.FieldDescriptor
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.FullGraphBuilder
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.MethodRef
import io.johnsonlee.graphite.ir.v1.TypeRef
import io.johnsonlee.graphite.ir.v1.Value
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.Path

/** The schema this reader understands; a header with another version is refused. */
const val IR_SCHEMA_VERSION = 1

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
    private val originSites = HashSet<NodeId>()
    /** The IR ids of the call sites read so far, for the evidence the trailer may hold about them. */
    private val callSites = java.util.BitSet()
    private var header: Header? = null
    private var nodeCount = 0L
    private var edgeCount = 0L

    fun read(path: Path): Pair<Graph, IrSummary> = Files.newInputStream(path).buffered().use { read(it) }

    fun read(path: Path, sink: IrDatasetSink): Pair<Graph, IrSummary> =
        Files.newInputStream(path).buffered().use { read(it, sink) }

    fun read(input: InputStream): Pair<Graph, IrSummary> = read(input, null)

    fun read(input: InputStream, sink: IrDatasetSink?): Pair<Graph, IrSummary> {
        val dataset = IrDatasetTransport(sink)
        var trailer: io.johnsonlee.graphite.ir.v1.Trailer? = null
        var chunk = Chunk.parseDelimitedFrom(input)
        while (chunk != null && trailer == null) {
            trailer = readChunk(chunk, dataset)
            if (trailer == null) chunk = Chunk.parseDelimitedFrom(input)
        }
        val head = header ?: throw IrFormatException("IR stream is empty")
        val tail = trailer ?: throw IrFormatException("IR stream is truncated: no trailer")
        checkStreamEnd(input)
        check(tail, head)
        dataset.trailer(tail)
        checkReferences()
        // The frontend's own account of what it analysed; a stream without one leaves the graph answering "not recorded".
        if (tail.hasCompleteness()) {
            builder.setAnalysisCompleteness(
                readCompleteness(tail.completeness, ::method) { id -> if (id >= 0 && callSites.get(id)) nodeId(id) else null })
        }
        val graph = builder.build().checkedOrigins(originSites)
        return graph to IrSummary(head, nodeCount, edgeCount, strings.size.toLong())
    }

    private fun readChunk(chunk: Chunk, dataset: IrDatasetTransport): io.johnsonlee.graphite.ir.v1.Trailer? {
        if (header == null && !chunk.hasHeader()) {
            throw IrFormatException("IR stream does not start with a header")
        }
        when (chunk.chunkCase) {
            Chunk.ChunkCase.HEADER -> readHeader(chunk.header, dataset)
            Chunk.ChunkCase.DATASET -> dataset.begin(chunk.dataset) { id -> reference(id.toInt()).value.toUInt() }
            Chunk.ChunkCase.FACT_RECORD -> dataset.record(chunk.factRecord) { id -> reference(id.toInt()).value.toUInt() }
            Chunk.ChunkCase.QUALIFICATION_ITEM -> dataset.qualification(chunk.qualificationItem) { id ->
                reference(id.toInt()).value.toUInt()
            }
            Chunk.ChunkCase.STRINGS -> strings.addAll(chunk.strings.valuesList)
            Chunk.ChunkCase.NODES -> chunk.nodes.nodesList.forEach { readNode(it) }
            Chunk.ChunkCase.EDGES -> chunk.edges.edgesList.forEach { readEdge(it) }
            Chunk.ChunkCase.TRAILER -> Unit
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
                    builder.addTypeRelation(type(it.subtype), type(it.supertype), typeRelation(it.relation))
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

    private fun checkReferences() {
        val dangling = referenced.filter { it >= nodeCount }.sorted()
        if (dangling.isNotEmpty()) {
            throw IrFormatException("IR refers to nodes it never declared: ${dangling.take(MAX_DANGLING_NODE_EXAMPLES)}")
        }
    }

    private fun readHeader(h: Header, dataset: IrDatasetTransport) {
        if (header != null) throw IrFormatException("IR stream has two headers")
        dataset.header(h)
        header = h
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
        nodeCount++
        val node = decodeIrNode(n, nodeId(n.id))
        if (node is CallSiteNode) callSites.set(n.id)
        builder.addNode(node)
    }

    private fun readEdge(e: io.johnsonlee.graphite.ir.v1.Edge) {
        edgeCount++
        builder.addEdge(decodeIrEdge(e, reference(e.from), reference(e.to)))
    }

    internal fun requireIrVersion(version: Int) {
        if ((header?.schemaVersion ?: 0) < version) throw IrFormatException("Extended node fields require IR v$version")
    }

    internal fun derivedOrigin(ordinal: Int?, target: Int): NodeId {
        if (ordinal == null || ordinal >= 0) throw IrFormatException("Call-site origin requires a negative ordinal")
        return reference(target).also { originSites.add(it) }
    }

    internal fun registerAnnotation(node: AnnotationNode) {
        builder.addMemberAnnotation(node.className, node.memberName, node.name, node.values)
    }

    internal fun reference(irId: Int): NodeId {
        if (irId !in 0 until Int.MAX_VALUE) throw IrFormatException("IR refers to node ${irId.toUInt()}, beyond any dense id range")
        referenced.add(irId)
        return nodeId(irId)
    }

    internal fun string(id: Int): String =
        strings.getOrNull(id) ?: throw IrFormatException("IR string $id is not in the table of ${strings.size}")

    internal fun type(t: TypeRef): TypeDescriptor = TypeDescriptor(string(t.name), t.typeArgumentsList.map(::type))

    internal fun method(m: MethodRef): MethodDescriptor =
        MethodDescriptor(type(m.declaringClass), string(m.name), m.parameterTypesList.map(::type), type(m.returnType))

    internal fun value(v: Value): Any? =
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

private fun nodeId(irId: Int): NodeId = NodeId(irId + 1)

internal fun IrReader.field(f: io.johnsonlee.graphite.ir.v1.FieldRef): FieldDescriptor =
    FieldDescriptor(type(f.declaringClass), string(f.name), type(f.type))

private fun Graph.checkedOrigins(origins: Set<NodeId>): Graph = apply {
    if (origins.any { node(it) !is CallSiteNode }) throw IrFormatException("Call-site origin must reference a call site")
}

private fun checkStreamEnd(input: InputStream) {
    // Bytes after the trailer are corruption or a second stream.
    if (input.read() != -1) throw IrFormatException("IR stream continues after its trailer")
}
