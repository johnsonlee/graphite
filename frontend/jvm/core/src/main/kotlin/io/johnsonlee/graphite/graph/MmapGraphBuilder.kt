package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ComparisonOp
import io.johnsonlee.graphite.core.ConstantNode
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.ControlFlowKind
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.FieldDescriptor
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceRelation
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.core.TypeEdge
import io.johnsonlee.graphite.core.TypeRelation
import io.johnsonlee.graphite.input.EmptyResourceAccessor
import io.johnsonlee.graphite.input.ResourceAccessor
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInput
import java.io.DataInputStream
import java.io.DataOutput
import java.io.DataOutputStream
import java.io.File
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.DirectoryNotEmptyException
import java.util.IdentityHashMap

/**
 * A graph builder that writes nodes and edges to disk-backed files, avoiding heap accumulation for large graphs.
 *
 * Nodes and edges are appended to temporary files as they are added. [build] creates an [MmapGraph] that reads data on demand from disk,
 * keeping only lightweight indexes in memory.
 *
 * **Memory profile during construction:** O(index structures) -- the node and edge payloads live on disk, not on the JVM heap. Only small
 * metadata (methods, type hierarchy, annotations, enum values, branch scopes) is kept in memory because it is typically less than 1% of
 * total data.
 *
 * **Memory profile after build:** Only node/edge indexes are in heap (~10 bytes per node, ~16 bytes per edge). Actual node/edge data is
 * read from disk on demand via [MmapGraph].
 *
 * @param workDir directory for data files; defaults to a fresh temp directory. The directory is NOT deleted after [build] because
 *   [MmapGraph] continues to read from it.
 */
// The disk-backed builder implements the complete FullGraphBuilder contract.
@Suppress("TooManyFunctions")
class MmapGraphBuilder(internal val workDir: Path = Files.createTempDirectory("graphite-mmap")) :
    FullGraphBuilder, FactInventorySink, MethodGapAttestationSink {

    private val nodeStream = workDir.resolve(NODES_FILE).toFile().outputStream().buffered()
    private val edgeStream = workDir.resolve(EDGES_FILE).toFile().outputStream().buffered()
    private var ownsOutgoingOffsets = !Files.exists(workDir.resolve(OUTGOING_OFFSETS_FILE))

    private var nodeCount = 0
    private var edgeCount = 0L

    // Small metadata (kept in memory -- typically <1% of total data)
    private val methods = linkedSetOf<MethodDescriptor>()
    private val nodeMethodIds = IdentityHashMap<MethodDescriptor, Int>()
    private val nodeMethods = mutableListOf<MethodDescriptor>()
    private val nodeTypeIds = mutableMapOf<String, Int>()
    private val nodeTypes = mutableListOf<TypeDescriptor>()
    private val typeHierarchyBuilder = TypeHierarchy.Builder()
    private val enumValues = mutableMapOf<String, List<Any?>>()
    private val classOrigins = mutableMapOf<String, String>()
    private val syntheticIdentities = mutableMapOf<String, String>()
    private val artifactDependencies = mutableMapOf<String, MutableMap<String, Int>>()
    private val memberAnnotations = mutableMapOf<String, MutableMap<String, Map<String, Any?>>>()
    private val branchScopes = mutableListOf<DefaultGraph.RawBranchScope>()
    private val localDefinitions = HashMap<Int, IntArray>()
    private var resourceAccessor: ResourceAccessor = EmptyResourceAccessor
    private var declaredTypeTable: DeclaredTypeTable = DeclaredTypeTable.EMPTY
    private var analysisCompleteness: AnalysisCompleteness? = null
    private var factInventory: ByteArray? = null
    private var methodGapsEnumerated = false

    override fun attestMethodGaps() {
        methodGapsEnumerated = true
    }

    /**
     * Abandon a failed build, closing both output streams and removing its data files.
     * Never call this after handing the built graph to a consumer: it owns these files then.
     */
    fun abort() {
        try {
            nodeStream.use { edgeStream.close() }
        } finally {
            listOf(NODES_FILE, EDGES_FILE).forEach { Files.deleteIfExists(workDir.resolve(it)) }
            if (ownsOutgoingOffsets) Files.deleteIfExists(workDir.resolve(OUTGOING_OFFSETS_FILE))
            try {
                Files.deleteIfExists(workDir)
            } catch (_: DirectoryNotEmptyException) {
                // A caller-supplied directory can also hold files the builder does not own.
            }
        }
    }

    override fun setDeclaredTypes(table: DeclaredTypeTable): FullGraphBuilder {
        declaredTypeTable = table
        return this
    }

    override fun setAnalysisCompleteness(completeness: AnalysisCompleteness): FullGraphBuilder {
        analysisCompleteness = completeness
        return this
    }

    override fun setFactInventory(inventory: ByteArray) {
        // The builder's own copy: the caller's array can change afterwards without changing the graph.
        factInventory = inventory.copyOf()
    }

    private val nodeDos = DataOutputStream(nodeStream)
    private val edgeDos = DataOutputStream(edgeStream)
    private var nodeBuffer = ReusableByteArrayOutputStream(NODE_SERIALIZATION_BUFFER_BYTES)
    private var nodeBufferDos = DataOutputStream(nodeBuffer)

    override fun addNode(node: Node): FullGraphBuilder {
        writeNode(nodeDos, node)
        nodeCount++
        return this
    }

    override fun addEdge(edge: Edge): FullGraphBuilder {
        writeEdge(edgeDos, edge)
        edgeCount++
        return this
    }

    override fun addMethod(method: MethodDescriptor): FullGraphBuilder {
        methods.add(method)
        ensureNodeMethodId(method)
        return this
    }

    override fun addTypeRelation(subtype: TypeDescriptor, supertype: TypeDescriptor, relation: TypeRelation): FullGraphBuilder {
        typeHierarchyBuilder.addRelation(subtype, supertype, relation)
        return this
    }

    override fun addEnumValues(enumClass: String, enumName: String, values: List<Any?>): FullGraphBuilder {
        enumValues["$enumClass#$enumName"] = values
        return this
    }

    override fun addMemberAnnotation(
        className: String,
        memberName: String,
        annotationFqn: String,
        values: Map<String, Any?>
    ): FullGraphBuilder {
        memberAnnotations.getOrPut("$className#$memberName") { mutableMapOf() }[annotationFqn] = values
        return this
    }

    override fun hasMemberAnnotation(className: String, memberName: String, annotationFqn: String): Boolean =
        memberAnnotations["$className#$memberName"]?.containsKey(annotationFqn) == true

    override fun addClassOrigin(className: String, source: String): FullGraphBuilder {
        classOrigins.putIfAbsent(className, source)
        return this
    }

    override fun addSyntheticIdentity(member: String, fingerprint: String): FullGraphBuilder {
        syntheticIdentities[member] = fingerprint
        return this
    }

    override fun addArtifactDependency(fromArtifact: String, toArtifact: String, weight: Int): FullGraphBuilder {
        val invalidName = fromArtifact.isBlank() || toArtifact.isBlank()
        if (invalidName || fromArtifact == toArtifact || weight <= 0) return this
        artifactDependencies.getOrPut(fromArtifact) { mutableMapOf() }.merge(toArtifact, weight, Int::plus)
        return this
    }

    override fun addBranchScope(
        conditionNodeId: NodeId,
        method: MethodDescriptor,
        comparison: BranchComparison,
        trueBranchNodeIds: IntArray,
        falseBranchNodeIds: IntArray,
        trueDefinitions: IntArray,
        falseDefinitions: IntArray
    ): FullGraphBuilder {
        branchScopes.add(
            DefaultGraph.RawBranchScope(
                conditionNodeId = conditionNodeId.value,
                method = method,
                comparison = comparison,
                trueBranchNodeIds = trueBranchNodeIds,
                falseBranchNodeIds = falseBranchNodeIds,
                trueDefinitions = trueDefinitions,
                falseDefinitions = falseDefinitions))
        return this
    }

    override fun addLocalDefinitions(localNodeId: NodeId, definitions: IntArray): FullGraphBuilder {
        localDefinitions[localNodeId.value] = definitions
        return this
    }

    override fun setResources(resources: ResourceAccessor): FullGraphBuilder {
        this.resourceAccessor = resources
        return this
    }

    override fun build(): Graph {
        nodeDos.flush()
        edgeDos.flush()
        nodeStream.close()
        edgeStream.close()

        val nodeFile = workDir.resolve(NODES_FILE).toFile()
        val nodeFileLen = nodeFile.length()
        val (maxNodeId, nodeTypeCounts) = scanNodeIndexShape(nodeFile, nodeFileLen)
        val nodeIndex = if (maxNodeId >= 0) LongArray(maxNodeId + 1) { -1L } else LongArray(0)
        val nodeTypeArrays = nodeTypeCounts.mapValues { (_, count) -> IntArray(count) }
        val nodeTypeCursors = HashMap<Class<out Node>, Int>(nodeTypeArrays.size)

        var offset = 0L
        DataInputStream(nodeFile.inputStream().buffered()).use { dis ->
            while (offset < nodeFileLen) {
                val len = dis.readInt()
                val nodeId = dis.readInt()
                val tag = dis.readByte().toInt()
                skipFully(dis, len - NODE_ID_BYTES - NODE_TAG_BYTES)
                nodeIndex[nodeId] = offset
                val nodeClass = nodeClassForTag(tag)
                val cursor = nodeTypeCursors[nodeClass] ?: 0
                nodeTypeArrays.getValue(nodeClass)[cursor] = nodeId
                nodeTypeCursors[nodeClass] = cursor + 1
                offset += LENGTH_PREFIX_BYTES + len
            }
        }
        val nodeTypeIndex = nodeTypeArrays
        val nodeCapacity = nodeIndex.size
        validateMappedEdgeCount(edgeCount)
        val totalEdges = edgeCount.toInt()
        val outgoingCounts = IntArray(nodeCapacity)

        offset = 0L
        val edgeFile = workDir.resolve(EDGES_FILE).toFile()
        val edgeFileLen = edgeFile.length()
        DataInputStream(edgeFile.inputStream().buffered()).use { edgeDis ->
            while (offset < edgeFileLen) {
                val from = edgeDis.readInt()
                edgeDis.readInt()
                outgoingCounts[from]++
                offset += EDGE_ENDPOINT_BYTES + skipEdgePayload(edgeDis)
            }
        }

        val outgoingStarts = buildPrefixStarts(outgoingCounts)
        val outgoingOffsetIndex = buildOutgoingEdgeOffsetIndex(edgeFile, edgeFileLen, totalEdges, outgoingStarts, outgoingCounts)

        val methodIndex = LinkedHashMap<String, MethodDescriptor>(methods.size)
        methods.forEach { methodIndex[it.identity] = it }

        return MmapGraph(
            nodes = MappedNodeInputs(workDir, nodeIndex, nodeTypeIndex, nodeMethods.toList(), nodeTypes.toList()),
            edges = MappedEdgeInputs(MmapGraph.EdgeOffsetIndex(outgoingStarts, outgoingOffsetIndex), null),
            metadata =
                GraphMetadataInputs(
                    methodIndex = methodIndex,
                    typeHierarchy = typeHierarchyBuilder.build(),
                    enumValues = enumValues.toMap(),
                    classOrigins = classOrigins.toMap(),
                    syntheticIdentities = syntheticIdentities.toMap(),
                    artifactDependencies = artifactDependencies.mapValues { (_, deps) -> deps.toMap() },
                    memberAnnotations = memberAnnotations.mapValues { it.value.toMap() },
                    declaredTypes = declaredTypeTable,
                    completeness = analysisCompleteness)
                    .also {
                        it.factInventory = factInventory
                        it.methodGapsEnumerated = methodGapsEnumerated
                    },
            branches = RawBranchInputs(branchScopes.toList(), localDefinitions.toMap()),
            resources = resourceAccessor)
    }

    private fun buildOutgoingEdgeOffsetIndex(
        edgeFile: File,
        edgeFileLen: Long,
        totalEdges: Int,
        outgoingStarts: IntArray,
        outgoingCounts: IntArray
    ): MmapGraph.LongOffsetIndex {
        if (totalEdges == 0) {
            return MmapGraph.HeapLongOffsetIndex(LongArray(0))
        }

        val outgoingOffsetsFile = workDir.resolve(OUTGOING_OFFSETS_FILE)
        System.arraycopy(outgoingStarts, 0, outgoingCounts, 0, outgoingCounts.size)
        MmapGraph.createMappedLongOffsetIndex(outgoingOffsetsFile, totalEdges).use { outgoingOffsets ->
            ownsOutgoingOffsets = true
            var offset = 0L
            DataInputStream(edgeFile.inputStream().buffered()).use { edgeDis ->
                while (offset < edgeFileLen) {
                    val recordOffset = offset
                    val from = edgeDis.readInt()
                    edgeDis.readInt()
                    offset += EDGE_ENDPOINT_BYTES + skipEdgePayload(edgeDis)
                    outgoingOffsets.putLong(outgoingCounts[from]++, recordOffset)
                }
            }
        }
        return MmapGraph.MappedLongOffsetIndex(outgoingOffsetsFile)
    }

    companion object {
        private const val NODES_FILE = "nodes.dat"
        private const val EDGES_FILE = "edges.dat"
        private const val OUTGOING_OFFSETS_FILE = "outgoing-offsets.dat"
        private const val LENGTH_PREFIX_BYTES = 4
        private const val NODE_ID_BYTES = 4
        private const val NODE_TAG_BYTES = 1
        private const val EDGE_ENDPOINT_BYTES = 8
        private const val EDGE_TAG_BYTES = 1
        private const val EDGE_KIND_BYTES = 1
        private const val EDGE_FLAGS_BYTES = 1
        private const val CONTROL_FLOW_HAS_COMPARISON_BYTES = 1
        private const val COMPARISON_OPERATOR_BYTES = 1
        private const val COMPARISON_NODE_ID_BYTES = 4
        private const val NODE_SERIALIZATION_BUFFER_BYTES = 128
        private const val MAX_REUSABLE_NODE_BUFFER_BYTES = 1_048_576

        // Node type tags
        internal const val TAG_INT_CONSTANT = 0
        internal const val TAG_STRING_CONSTANT = 1
        internal const val TAG_LONG_CONSTANT = 2
        internal const val TAG_FLOAT_CONSTANT = 3
        internal const val TAG_DOUBLE_CONSTANT = 4
        internal const val TAG_BOOLEAN_CONSTANT = 5
        internal const val TAG_NULL_CONSTANT = 6
        internal const val TAG_ENUM_CONSTANT = 7
        internal const val TAG_LOCAL_VARIABLE = 8
        internal const val TAG_FIELD_NODE = 9
        internal const val TAG_PARAMETER_NODE = 10
        internal const val TAG_RETURN_NODE = 11
        internal const val TAG_CALL_SITE_NODE = 12
        internal const val TAG_ANNOTATION_NODE = 13
        internal const val TAG_RESOURCE_VALUE_NODE = 14
        internal const val TAG_RESOURCE_FILE_NODE = 15
        internal const val TAG_CLASS_CONSTANT = 16

        private val NODE_CLASSES_BY_TAG: Array<Class<out Node>> =
            arrayOf(
                IntConstant::class.java,
                StringConstant::class.java,
                LongConstant::class.java,
                FloatConstant::class.java,
                DoubleConstant::class.java,
                BooleanConstant::class.java,
                NullConstant::class.java,
                EnumConstant::class.java,
                LocalVariable::class.java,
                FieldNode::class.java,
                ParameterNode::class.java,
                ReturnNode::class.java,
                CallSiteNode::class.java,
                AnnotationNode::class.java,
                ResourceValueNode::class.java,
                ResourceFileNode::class.java,
                ClassConstant::class.java)

        // Edge type tags
        internal const val TAG_EDGE_DATAFLOW = 0
        internal const val TAG_EDGE_CALL = 1
        internal const val TAG_EDGE_TYPE = 2
        internal const val TAG_EDGE_CONTROL_FLOW = 3
        internal const val TAG_EDGE_RESOURCE = 4

        // Value type tags (for Any? serialization)
        internal const val VAL_INT = 0
        internal const val VAL_LONG = 1
        internal const val VAL_STRING = 2
        internal const val VAL_FLOAT = 3
        internal const val VAL_DOUBLE = 4
        internal const val VAL_BOOLEAN = 5
        internal const val VAL_NULL = 6
        internal const val VAL_ENUM_REF = 7
        internal const val VAL_LIST = 8

        /** Deserialize a node from its length-prefixed bytes (excluding the 4-byte length prefix). */
        internal fun deserializeNode(bytes: ByteArray, nodeMethods: List<MethodDescriptor>): Node =
            deserializeNode(DataInputStream(ByteArrayInputStream(bytes)), nodeMethods, emptyList())

        /** The node of a spilled record; the record's codec is generated from the schema (`GeneratedNodeSpill.kt`). */
        internal fun deserializeNode(s: DataInput, nodeMethods: List<MethodDescriptor>, nodeTypes: List<TypeDescriptor>): Node =
            readSpilledNode(s, nodeMethods, nodeTypes)

        /**
         * Deserialize an edge from a [RandomAccessFile] at its current position. The file pointer is advanced past the entire edge record.
         */
        internal fun deserializeEdge(input: java.io.DataInput): Edge {
            val from = NodeId(input.readInt())
            val to = NodeId(input.readInt())
            return when (val tag = input.readByte().toInt()) {
                TAG_EDGE_DATAFLOW -> DataFlowEdge(from, to, DataFlowKind.entries[input.readByte().toInt()])
                TAG_EDGE_CALL -> {
                    val flags = input.readByte().toInt()
                    CallEdge(from, to, isVirtual = (flags and 1) != 0, isDynamic = (flags and 2) != 0)
                }
                TAG_EDGE_TYPE -> TypeEdge(from, to, TypeRelation.entries[input.readByte().toInt()])
                TAG_EDGE_CONTROL_FLOW -> {
                    val kind = ControlFlowKind.entries[input.readByte().toInt()]
                    val hasComparison = input.readByte().toInt() == 1
                    val comparison =
                        if (hasComparison) {
                            BranchComparison(ComparisonOp.entries[input.readByte().toInt()], NodeId(input.readInt()))
                        } else {
                            null
                        }
                    ControlFlowEdge(from, to, kind, comparison)
                }
                TAG_EDGE_RESOURCE -> ResourceEdge(from, to, ResourceRelation.entries[input.readByte().toInt()])
                else -> error("Unknown edge type tag: $tag")
            }
        }

        private fun nodeClassForTag(tag: Int): Class<out Node> {
            require(tag in NODE_CLASSES_BY_TAG.indices) { "Unknown node type tag during index build: $tag" }
            return NODE_CLASSES_BY_TAG[tag]
        }

        /**
         * Skip past the payload of an edge record (after from/to have been read).
         *
         * @return number of bytes consumed after the 8-byte from/to endpoint header.
         */
        private fun skipEdgePayload(input: DataInput): Int {
            return when (input.readByte().toInt()) {
                TAG_EDGE_DATAFLOW -> {
                    input.readByte() // kind
                    EDGE_TAG_BYTES + EDGE_KIND_BYTES
                }
                TAG_EDGE_CALL -> {
                    input.readByte() // flags
                    EDGE_TAG_BYTES + EDGE_FLAGS_BYTES
                }
                TAG_EDGE_TYPE -> {
                    input.readByte() // kind
                    EDGE_TAG_BYTES + EDGE_KIND_BYTES
                }
                TAG_EDGE_CONTROL_FLOW -> {
                    input.readByte() // kind
                    var consumed = EDGE_TAG_BYTES + EDGE_KIND_BYTES + CONTROL_FLOW_HAS_COMPARISON_BYTES
                    val hasComparison = input.readByte().toInt() == 1
                    if (hasComparison) {
                        input.readByte() // operator
                        input.readInt() // comparandNodeId
                        consumed += COMPARISON_OPERATOR_BYTES + COMPARISON_NODE_ID_BYTES
                    }
                    consumed
                }
                TAG_EDGE_RESOURCE -> {
                    input.readByte() // kind
                    EDGE_TAG_BYTES + EDGE_KIND_BYTES
                }
                else -> error("Unknown edge type tag during skip")
            }
        }

        internal fun readMethodDescriptor(dis: DataInput, nodeMethods: List<MethodDescriptor>): MethodDescriptor {
            val methodId = dis.readInt()
            return nodeMethods[methodId]
        }

        internal fun readAnyValue(dis: DataInput, nodeTypes: List<TypeDescriptor>): Any? =
            when (dis.readByte().toInt()) {
                VAL_INT -> dis.readInt()
                VAL_LONG -> dis.readLong()
                VAL_STRING -> readString(dis)
                VAL_FLOAT -> dis.readFloat()
                VAL_DOUBLE -> dis.readDouble()
                VAL_BOOLEAN -> dis.readBoolean()
                VAL_NULL -> null
                VAL_ENUM_REF -> EnumValueReference(readString(dis), readString(dis))
                VAL_LIST -> List(dis.readInt()) { readAnyValue(dis, nodeTypes) }
                else -> readString(dis)
            }

        internal fun readTypeDescriptor(input: DataInput, nodeTypes: List<TypeDescriptor>): TypeDescriptor {
            return if (nodeTypes.isEmpty()) {
                TypeDescriptor(readString(input))
            } else {
                nodeTypes[input.readInt()]
            }
        }

        internal fun writeString(out: DataOutput, value: String) {
            val bytes = value.toByteArray(Charsets.UTF_8)
            out.writeInt(bytes.size)
            out.write(bytes)
        }

        internal fun readString(input: DataInput): String {
            val size = input.readInt()
            val bytes = ByteArray(size)
            input.readFully(bytes)
            return String(bytes, Charsets.UTF_8)
        }

        private fun scanNodeIndexShape(nodeFile: File, fileLen: Long): Pair<Int, Map<Class<out Node>, Int>> {
            var maxNodeId = -1
            val nodeTypeCounts = HashMap<Class<out Node>, Int>()
            var offset = 0L
            DataInputStream(nodeFile.inputStream().buffered()).use { dis ->
                while (offset < fileLen) {
                    val len = dis.readInt()
                    val nodeId = dis.readInt()
                    val tag = dis.readByte().toInt()
                    skipFully(dis, len - NODE_ID_BYTES - NODE_TAG_BYTES)
                    maxNodeId = maxOf(maxNodeId, nodeId)
                    nodeTypeCounts.merge(nodeClassForTag(tag), 1, Int::plus)
                    offset += LENGTH_PREFIX_BYTES + len
                }
            }
            return maxNodeId to nodeTypeCounts
        }

        private fun buildPrefixStarts(counts: IntArray): IntArray {
            val starts = IntArray(counts.size + 1)
            for (i in counts.indices) {
                starts[i + 1] = starts[i] + counts[i]
            }
            return starts
        }
    }

    // ========================================================================
    // Instance serialization methods (write to RandomAccessFile during build)
    // ========================================================================

    private fun writeNode(out: DataOutputStream, node: Node) {
        val baos = nodeBuffer
        val dos = nodeBufferDos
        baos.reset()

        dos.writeInt(node.id.value)
        writeSpilledNodeFields(dos, node, this)
        dos.flush()
        out.writeInt(baos.size())
        baos.writeTo(out)

        releaseOversizedNodeBuffer(baos.capacity)
    }

    private fun releaseOversizedNodeBuffer(capacity: Int) {
        if (capacity > MAX_REUSABLE_NODE_BUFFER_BYTES) {
            nodeBuffer = ReusableByteArrayOutputStream(NODE_SERIALIZATION_BUFFER_BYTES)
            nodeBufferDos = DataOutputStream(nodeBuffer)
        }
    }

    private fun writeEdge(out: DataOutputStream, edge: Edge) {
        out.writeInt(edge.from.value)
        out.writeInt(edge.to.value)
        when (edge) {
            is DataFlowEdge -> {
                out.writeByte(TAG_EDGE_DATAFLOW)
                out.writeByte(edge.kind.ordinal)
            }
            is CallEdge -> {
                out.writeByte(TAG_EDGE_CALL)
                out.writeByte((if (edge.isVirtual) 1 else 0) or (if (edge.isDynamic) 2 else 0))
            }
            is TypeEdge -> {
                out.writeByte(TAG_EDGE_TYPE)
                out.writeByte(edge.kind.ordinal)
            }
            is ControlFlowEdge -> {
                out.writeByte(TAG_EDGE_CONTROL_FLOW)
                out.writeByte(edge.kind.ordinal)
                if (edge.comparison != null) {
                    out.writeByte(1)
                    out.writeByte(edge.comparison.operator.ordinal)
                    out.writeInt(edge.comparison.comparandNodeId.value)
                } else {
                    out.writeByte(0)
                }
            }
            is ResourceEdge -> {
                out.writeByte(TAG_EDGE_RESOURCE)
                out.writeByte(edge.kind.ordinal)
            }
        }
    }

    internal fun writeMethodDescriptor(dos: DataOutput, md: MethodDescriptor) {
        dos.writeInt(ensureNodeMethodId(md))
    }

    internal fun writeTypeDescriptor(dos: DataOutput, type: TypeDescriptor) {
        dos.writeInt(ensureNodeTypeId(type))
    }

    private fun ensureNodeMethodId(method: MethodDescriptor): Int {
        return nodeMethodIds.getOrPut(method) {
            val id = nodeMethods.size
            nodeMethods += method
            id
        }
    }

    private fun ensureNodeTypeId(type: TypeDescriptor): Int {
        val className = type.className
        return nodeTypeIds.getOrPut(className) {
            val id = nodeTypes.size
            nodeTypes += TypeDescriptor(className)
            id
        }
    }

    internal fun writeAnyValue(dos: DataOutput, value: Any?) {
        when (value) {
            is Int -> {
                dos.writeByte(VAL_INT)
                dos.writeInt(value)
            }
            is Long -> {
                dos.writeByte(VAL_LONG)
                dos.writeLong(value)
            }
            is String -> {
                dos.writeByte(VAL_STRING)
                writeString(dos, value)
            }
            is Float -> {
                dos.writeByte(VAL_FLOAT)
                dos.writeFloat(value)
            }
            is Double -> {
                dos.writeByte(VAL_DOUBLE)
                dos.writeDouble(value)
            }
            is Boolean -> {
                dos.writeByte(VAL_BOOLEAN)
                dos.writeBoolean(value)
            }
            null -> {
                dos.writeByte(VAL_NULL)
            }
            is EnumValueReference -> {
                dos.writeByte(VAL_ENUM_REF)
                writeString(dos, value.enumClass)
                writeString(dos, value.enumName)
            }
            is List<*> -> {
                dos.writeByte(VAL_LIST)
                dos.writeInt(value.size)
                value.forEach { writeAnyValue(dos, it) }
            }
            else -> {
                dos.writeByte(VAL_STRING)
                writeString(dos, value.toString())
            }
        }
    }

    private class ReusableByteArrayOutputStream(initialSize: Int) : ByteArrayOutputStream(initialSize) {
        val capacity: Int
            get() = buf.size
    }
}
