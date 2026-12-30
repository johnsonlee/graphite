package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.ClassOverview
import io.johnsonlee.graphite.graph.DeclaredTypeTable
import io.johnsonlee.graphite.graph.FactInventorySource
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MemberTypeKey
import io.johnsonlee.graphite.graph.MethodGapAttestationSource
import io.johnsonlee.graphite.graph.MmapGraph
import io.johnsonlee.graphite.ir.FactInventories
import io.johnsonlee.graphite.ir.MethodGapEnumeration
import it.unimi.dsi.fastutil.io.BinIO
import it.unimi.dsi.webgraph.BVGraph
import java.io.BufferedOutputStream
import java.io.DataOutputStream
import java.nio.file.Files
import java.nio.file.Path
import java.util.HexFormat

/**
 * The graph's fact inventory for this save, or null when it holds none. The graph is asked once; the bytes it answers
 * with are checked against the contract and against the graph's nodes (`FactInventories.parse`, the importer's own check)
 * before any file is written, and those same bytes are what the save writes. So whoever gave a builder an inventory, a
 * saved graph never seals facts a later reader would refuse, and a source that answers differently a second time cannot
 * change what was checked.
 */
internal fun checkedFactInventory(graph: Graph): ByteArray? {
    val inventory = (graph as? FactInventorySource)?.factInventory() ?: return null
    FactInventories.parse(inventory) { id -> graph.node(NodeId(id)) != null }
    // The statement about the completeness evidence is the save's to write, for a graph whose producer made it about
    // the evidence the graph carries. One the graph cannot bind (its evidence is gone or another's, or no producer is
    // behind it) is neither carried into a new graph as if it held nor dropped: the save is refused.
    check(!MethodGapEnumeration.claims(inventory) || (graph as? MethodGapAttestationSource)?.methodGapsEnumerated() == true) {
        "The fact inventory states graphite:method-gap-enumeration@1 about evidence this graph does not bind; " +
            "it cannot be saved as stated"
    }
    return inventory
}

/** Attach the checked inventory to newly collected storage metadata. */
private fun withFactInventory(metadata: GraphMetadata, factInventory: ByteArray?): GraphMetadata =
    metadata.also { it.factInventory = factInventory }

/**
 * [metadata] with the statement `graphite:method-gap-enumeration@1` about the evidence this save wrote, whose binding is
 * [evidence], in place of any the inventory carried: the statement names its evidence by that binding, and a save writes a
 * new one. It is written when the graph's producer made it ([MethodGapAttestationSource]), the save wrote evidence, and the
 * graph holds a method of a class that evidence records as analysed, which is the domain the statement is about; otherwise
 * the saved graph makes none. The inventory is checked again when the statement changed it.
 */
private fun withMethodGapStatement(
    metadata: GraphMetadata,
    graph: Graph,
    completeness: AnalysisCompleteness?,
    evidence: String?
): GraphMetadata {
    val attested = (graph as? MethodGapAttestationSource)?.methodGapsEnumerated() == true
    val inDomain = { method: MethodDescriptor -> completeness?.classStatus(method.declaringClass.className) == AnalysisStatus.ANALYZED }
    val inventory =
        if (attested && evidence != null && metadata.methods.values.any(inDomain)) {
            MethodGapEnumeration.attested(metadata.factInventory, evidence)
        } else {
            MethodGapEnumeration.without(metadata.factInventory)
        }
    if (inventory === metadata.factInventory) return metadata
    inventory?.let { bytes -> FactInventories.parse(bytes) { id -> graph.node(NodeId(id)) != null } }
    return withFactInventory(metadata, inventory)
}

internal fun saveGraphFiles(
    graph: Graph,
    dir: Path,
    compressionThreads: Int,
    prepareCallSiteStringIndex: Boolean,
    declaredTypeVersion: Int,
    // The inventory the caller took from the graph once and checked; it is written as given and the graph is not asked again.
    factInventory: ByteArray?,
    fields: GraphFieldWriter?
) {
    // A loaded graph reads its evidence on first use, from the directory this save will replace:
    // materialise it before the new graph takes that directory's place. [dir] is a fresh staging
    // directory (GraphDirectoryPublication), so no file of an earlier graph needs removing.
    val completeness = graph.analysisCompleteness()
    Files.createDirectories(dir)

    // 1. Stream nodes: find maxNodeId, count nodes, collect strings
    var maxNodeId = 0
    var nodeCount = 0
    var ordinalCount = 0
    val allStrings = mutableSetOf<String>()
    val nodeTypeCounts = IntArray(UByte.MAX_VALUE.toInt() + 1)
    val classOverviewBuilder = ClassOverviewBuilder()
    for (node in graph.nodes(Node::class.java)) {
        if (node.id.value > maxNodeId) maxNodeId = node.id.value
        nodeCount++
        nodeTypeCounts[graphNodeTagOf(node)]++
        collectNodeStrings(node, allStrings)
        if (node is CallSiteNode) {
            classOverviewBuilder.add(node)
            if (node.ordinal != null) ordinalCount++
        }
    }
    NodeIdSpace.requireBounded(nodeCount, maxNodeId)
    val classOverviewCounts = classOverviewBuilder.topClassCounts(ClassOverviewStore.MAX_PERSISTED_CLASSES)
    val classOverviewEdges = ClassOverviewEdgeBuilder(classOverviewCounts.keys)
    val prepareCallSiteIndex =
        classOverviewBuilder.callSiteCount() > 0L && (prepareCallSiteStringIndex || mappedCallSiteStringIndexPreparationEnabled())
    val callSiteIndexInput =
        if (prepareCallSiteIndex) {
            CallSiteIndexPersistenceInput(classOverviewBuilder.callSiteCount().toInt())
        } else {
            null
        }

    val declaredTypes = graph.declaredTypes()

    // 2. Collect metadata
    val metadata = withFactInventory(GraphStore.collectMetadata(graph), factInventory)
    collectGraphMetadataStrings(metadata, allStrings)
    ClassOverviewStore.collectStrings(
        ClassOverview(classCounts = classOverviewCounts, classEdges = emptyMap(), callSiteCount = classOverviewBuilder.callSiteCount()),
        allStrings)
    val declaredTypePlan = DeclaredTypeStore.collectStrings(declaredTypes, allStrings, declaredTypeVersion)
    val stringTable = StringTable.build(allStrings, dir, declaredTypes != DeclaredTypeTable.EMPTY)
    allStrings.clear()

    // 3. Build forward adjacency + labels + comparisons
    val numNodes = maxNodeId + 1
    val parallel = ParallelEdges()
    val comparisonMap = mutableMapOf<Long, BranchComparison>()
    val (forwardAdj, labelArray) =
        if (graph is MmapGraph) {
            buildForwardGraphData(graph, numNodes, comparisonMap, parallel)
        } else {
            buildForwardGraphData(graph, numNodes, comparisonMap, parallel)
        }

    // 4. Store BVGraph (forward only)
    val forwardGraph = GraphStore.PrecomputedImmutableGraph(forwardAdj)
    BVGraph.store(
        forwardGraph,
        dir.resolve(GraphStore.FORWARD_GRAPH).toString(),
        BVGraph.DEFAULT_WINDOW_SIZE,
        BVGraph.DEFAULT_MAX_REF_COUNT,
        BVGraph.DEFAULT_MIN_INTERVAL_LENGTH,
        BVGraph.DEFAULT_ZETA_K,
        0,
        compressionThreads)
    stripPropertiesComments(dir.resolve("${GraphStore.FORWARD_GRAPH}.properties"))

    // 5. Store labels + comparisons
    parallel.write(dir)
    BinIO.storeBytes(labelArray, dir.resolve(GraphStore.LABELS_FILE).toString())
    BinIO.storeInts(forwardAdj.offsets, dir.resolve(LABEL_PREFIX_FILE).toString())
    DataOutputStream(BufferedOutputStream(dir.resolve(GraphStore.COMPARISONS_FILE).toFile().outputStream())).use { dos ->
        NodeSerializer.writeComparisons(dos, comparisonMap)
    }

    // 6. Write nodedata + nodeindex and capture compact ordinal fields and the declared-key
    //    summary in the same pass.
    val ordinalInput = CallSiteOrdinalPersistenceInput(ordinalCount)
    val declaredKeys = if (declaredTypes == DeclaredTypeTable.EMPTY) null else DeclaredKeySummaryBuilder(declaredTypes, maxNodeId)
    val layoutDigest =
        NodeDataWriter(
                graph,
                dir,
                NodeWritePlan(
                    nodeCount,
                    maxNodeId,
                    nodeTypeCounts,
                    classOverviewBuilder.callSiteCount().toInt(),
                    stringTable,
                    classOverviewEdges,
                    callSiteIndexInput,
                    ordinalInput,
                    declaredKeys),
                fields)
            .write()
    // The node layout identity: which node sits at which id. Sidecars indexed by node id carry it.
    ForwardProperties.write(dir, mapOf(ForwardProperties.NODE_LAYOUT_KEY to HexFormat.of().formatHex(layoutDigest)))
    // The build's evidence, when the graph carries one, bound to this save of the graph.
    val evidence = AnalysisCompletenessStore.save(dir, completeness, layoutDigest)

    // 7. Save metadata with the trailer that binds it to the branch-definition sidecar and, last,
    //    the binding of the call-site ordinal sidecar, then the two sidecars.
    val branchDefinitions = encodeBranchDefinitions(metadata.branchScopes, metadata.localDefinitions)
    val callSiteOrdinals = ordinalInput.encode()
    DataOutputStream(BufferedOutputStream(dir.resolve(GraphStore.METADATA_FILE).toFile().outputStream())).use { dos ->
        writeGraphMetadata(withMethodGapStatement(metadata, graph, completeness, evidence), dos, stringTable)
        writeBranchDefinitionMetadataTrailer(dos, branchDefinitions.payloadDigest)
        writeGraphSyntheticIdentities(metadata, dos, stringTable)
        if (callSiteOrdinals != null) writeCallSiteOrdinalBinding(dos, callSiteOrdinals.digest)
    }
    Files.write(dir.resolve(GraphStore.BRANCH_DEFINITIONS_FILE), branchDefinitions.bytes)
    if (callSiteOrdinals != null) Files.write(dir.resolve(GraphStore.CALL_SITE_ORDINALS_FILE), callSiteOrdinals.bytes)

    val typesDigest = DeclaredTypeStore.save(declaredTypePlan, dir, stringTable)
    if (declaredKeys != null && typesDigest != null) {
        Files.write(dir.resolve(DeclaredKeySummaryBuilder.FILE_NAME), declaredKeys.encode(typesDigest, layoutDigest))
        writeGraphDeclaredPresence(dir, metadata, declaredTypes, declaredKeys, typesDigest, layoutDigest)
    }

    // 8. Save class-level overview summary for explorer routes
    ClassOverviewStore.save(
        ClassOverview(
            classCounts = classOverviewCounts,
            classEdges = classOverviewEdges.build(),
            callSiteCount = classOverviewBuilder.callSiteCount()),
        dir,
        stringTable)

    // 9. Save persisted text resources for loaded-graph access
    PersistedResourceStore.save(graph, dir)

    // 10. Build the query-only CallSite index once and persist it for mapped loads.
    if (prepareCallSiteIndex) {
        persistCallSiteStringIndex(checkNotNull(callSiteIndexInput), stringTable, dir)
    }
}

/**
 * The saver's presence answers: the node bits the summary builder collected, and a shape per method in saveMetadata's order, which is
 * the mapped index's.
 */
internal fun writeGraphDeclaredPresence(
    dir: Path,
    metadata: GraphMetadata,
    declaredTypes: DeclaredTypeTable,
    declaredKeys: DeclaredKeySummaryBuilder,
    typesDigest: ByteArray,
    layoutDigest: ByteArray
) {
    val shapes = ByteArray(metadata.methods.size)
    var ordinal = 0
    for ((_, method) in metadata.methods) {
        val key = MemberTypeKey(method.declaringClass.className, method.name, method.descriptor)
        shapes[ordinal++] = DeclaredPresence.shapeByte(declaredTypes.methods[key])
    }
    Files.write(
        dir.resolve(DeclaredPresence.FILE_NAME),
        DeclaredPresence.encode(typesDigest, layoutDigest, declaredKeys.presenceWords, declaredKeys.nodeBits, shapes))
}
