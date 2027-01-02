package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.graph.Graph
import it.unimi.dsi.fastutil.io.BinIO
import it.unimi.dsi.io.ByteBufferInputStream
import it.unimi.dsi.webgraph.BVGraph
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CompletionException

internal fun graphNotDirectoryMessage(dir: Path): String = "${GraphStore.NOT_A_DIRECTORY_PREFIX} $dir"

internal fun readPersistedMetadataMethodCount(metadataFile: Path): Long =
    DataInputStream(BufferedInputStream(metadataFile.toFile().inputStream())).use { dis ->
        readGraphMetadataMethodCount(dis).toLong()
    }

/** Whether the metadata's header names the format that holds a fact inventory: four bytes, read without the metadata. */
internal fun metadataHoldsFactInventory(metadataFile: Path): Boolean =
    DataInputStream(metadataFile.toFile().inputStream()).use { dis ->
        NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_METADATA) == NodeSerializer.FACT_INVENTORY_METADATA_VERSION
    }

internal fun <T> joinGraphLoad(future: CompletableFuture<T>): T =
    try {
        future.join()
    } catch (e: CompletionException) {
        throw e.cause ?: e
    }

/** Load all nodes eagerly into JVM heap. Best for graphs < 1M nodes. */
internal fun loadEagerGraph(dir: Path, manifest: GraphManifest.Manifest?): Graph {
    val (nodeDataVersion, nodeCount) = readGraphNodeDataHeader(dir, manifest)
    val forwardFuture = CompletableFuture.supplyAsync { BVGraph.load(dir.resolve(GraphStore.FORWARD_GRAPH).toString()) }
    val stringTableFuture = CompletableFuture.supplyAsync { StringTable.load(dir, DeclaredTypeStore.needsSerializedStrings(dir)) }
    val labelsFuture = CompletableFuture.supplyAsync { BinIO.loadBytes(dir.resolve(GraphStore.LABELS_FILE).toString()) }

    val forward = forwardFuture.join()
    val stringTable = stringTableFuture.join()
    val labelBytes = labelsFuture.join()

    val cumulativeOutdeg = loadCumulativeOutdeg(dir, forward)
    // The generation this load reads: the transpose is derived from it, whatever the directory holds when it is first asked for.
    val identity = manifest?.digest
    val backward = lazy { loadBackwardGraph(dir, forward, identity) }

    // Not a required file (graph-files.txt): a writer with no branch comparison to record writes none, as the importer of
    // another frontend's graph does. A sealed directory that lists the file and lost it was refused above, by its size.
    val comparisons = dir.resolve(GraphStore.COMPARISONS_FILE)
    val comparisonMap =
        if (!Files.exists(comparisons)) emptyMap()
        else DataInputStream(BufferedInputStream(comparisons.toFile().inputStream())).use { dis -> NodeSerializer.readComparisons(dis) }
    val comparisonLookup = MapBranchComparisonLookup(comparisonMap)

    val callSiteOrdinals = bindCallSiteOrdinals(dir).value
    val nodesById = mutableMapOf<Int, Node>()
    val coreEnd = manifest?.fields?.coreEnd
    val stream = dir.resolve(GraphStore.NODE_DATA_FILE).toFile().inputStream()
    val core = if (coreEnd == null) stream else NodeRecordInput(stream, coreEnd)
    DataInputStream(BufferedInputStream(core)).use { dis ->
        NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_NODEDATA, coreEnd != null)
        val count = dis.readInt()
        repeat(count) {
            val node = readGraphNode(dis, stringTable, nodeDataVersion, callSiteOrdinals)
            nodesById[node.id.value] = node
        }
    }

    val metadata = loadGraphMetadataWithTrailer(dir, stringTable)
    val classOverview = PersistedClassOverviewProvider(dir, stringTable)::load
    // One mapping of the evidence for the status questions and for a statement about it; nothing of it is read here.
    val evidence = AnalysisCompletenessStore.bound(dir)

    return WebGraphBackedGraph(
        EagerNodeStorage(nodesById, nodeDataVersion),
        EagerEdgeStorage(
            forward, backward, labelBytes, cumulativeOutdeg, comparisonLookup, ParallelEdges.load(dir, labelBytes.size, manifest)),
        EagerGraphSidecars(
            metadata,
            classOverview,
            PersistedResourceStore.load(dir),
            lazy {
                loadPersistedBranchDefinitions(
                    dir, metadata, nodeCount, eagerBranchDefinitionNodeTags(nodesById))
            },
            lazy { DeclaredTypeStore.load(dir, stringTable) },
            evidence.evidence)
            .also { it.evidenceBinding = evidence::binding })
        .also { graph -> graph.savedOrigin = manifest?.let { SavedGraphOrigin(dir, it) } }
}

@Suppress("TooGenericExceptionCaught")
internal fun loadMappedGraph(
    dir: Path,
    prepareCallSiteStringIndex: Boolean = mappedCallSiteStringIndexPreparationEnabled(),
    persistentCallSiteStringIndex: Boolean = mappedCallSiteStringIndexPersistenceEnabled(),
    closedMappings: ClosedGraphMappings = ClosedGraphMappings.process,
    manifest: GraphManifest.Manifest? = GraphManifest.checkSizes(dir)
): Graph {
    require(Files.isDirectory(dir)) { graphNotDirectoryMessage(dir) }

    val (nodeDataVersion, nodeCount) = readGraphNodeDataHeader(dir, manifest)
    val metadataFile = dir.resolve(GraphStore.METADATA_FILE)
    val forwardFuture = CompletableFuture.supplyAsync { BVGraph.load(dir.resolve(GraphStore.FORWARD_GRAPH).toString()) }
    val stringTableFuture = CompletableFuture.supplyAsync { StringTable.load(dir, DeclaredTypeStore.needsSerializedStrings(dir)) }
    val nodeIndexFuture = CompletableFuture.supplyAsync { readMappedNodeIndex(dir, manifest?.fields?.nodeOffsets) }
    val labelsFuture = CompletableFuture.supplyAsync { BinIO.loadBytes(dir.resolve(GraphStore.LABELS_FILE).toString()) }
    val methodCountFuture = CompletableFuture.supplyAsync { readPersistedMetadataMethodCount(metadataFile) }
    val holdsFactInventory = metadataHoldsFactInventory(metadataFile)
    val comparisonFuture = CompletableFuture.supplyAsync { MappedBranchComparisonLookup.load(dir.resolve(GraphStore.COMPARISONS_FILE)) }

    val nodeDataPath = dir.resolve(GraphStore.NODE_DATA_FILE)
    val mappedBuffer = manifest?.fields?.mappedCore ?: FileChannel.open(nodeDataPath, StandardOpenOption.READ).use { channel ->
        channel.map(FileChannel.MapMode.READ_ONLY, 0, channel.size())
    }

    val forward = joinGraphLoad(forwardFuture)
    val labelBytes = joinGraphLoad(labelsFuture)
    val stringTable = joinGraphLoad(stringTableFuture)
    val nodeIndex = joinGraphLoad(nodeIndexFuture)
    val methodCount = joinGraphLoad(methodCountFuture)
    val comparisonLookup = joinGraphLoad(comparisonFuture)
    // The generation this load reads: the transpose is derived from it, whatever the directory holds when it is first asked for.
    val identity = manifest?.digest
    val backward = lazy { loadBackwardGraph(dir, forward, identity) }
    val cumulativeOutdeg = loadMappedLabelOffsets(dir, forward)
    // Pin format-4 metadata to this generation without decoding methods, annotations or facts at startup.
    val mappedMetadata = if (holdsFactInventory) {
        FileChannel.open(metadataFile, StandardOpenOption.READ).use { ByteBufferInputStream.map(it) }
    } else {
        null
    }
    val metadata = lazy {
        if (mappedMetadata == null) {
            loadGraphMetadataWithTrailer(dir, stringTable)
        } else {
            DataInputStream(BufferedInputStream(mappedMetadata.copy())).use { readMetadataWithTrailer(it, stringTable) }
        }
    }
    val branchDefinitions = lazy {
        loadPersistedBranchDefinitions(
            dir, metadata.value, nodeCount, mappedBranchDefinitionNodeTags(nodeIndex.nodeOffsets, mappedBuffer))
    }
    val classOverview = PersistedClassOverviewProvider(dir, stringTable)::load
    // One mapping of the evidence for the status questions and for a statement about it; nothing of it is read here.
    val evidence = AnalysisCompletenessStore.bound(dir)

    val graph =
        MappedWebGraphBackedGraph(
            nodes = MappedNodeStorage(mappedBuffer, nodeDataVersion, stringTable, nodeIndex.nodeOffsets, nodeIndex.nodeTypeIndex),
            edges = MappedEdgeStorage(
                forward, backward, labelBytes, cumulativeOutdeg, labelBytes.size.toLong(), comparisonLookup,
                ParallelEdges.load(dir, labelBytes.size, manifest)),
            sidecars =
                MappedGraphSidecars(
                    metadataFile.toFile(),
                    metadata,
                    methodCount,
                    classOverview,
                    lazy { PersistedResourceStore.load(dir) },
                    branchDefinitions,
                    bindCallSiteOrdinals(dir),
                    MappedGraphDeclarations(
                        // Query-only state: preserve the lazy reads, bindings and validation.
                        lazy { DeclaredTypeStore.load(dir, stringTable) },
                        lazy { DeclaredPresence.load(dir, nodeIndex.nodeOffsets.size, methodCount.toInt()) },
                        evidence.evidence)
                        .also { it.evidenceBinding = evidence::binding },
                    holdsFactInventory = holdsFactInventory),
            indexes =
                MappedIndexFiles(
                    dir.resolve(GraphStore.CALL_SITE_STRING_INDEX_FILE),
                    persistentCallSiteStringIndex,
                    ClosedGraphMappings.mappableBytes(dir),
                    closedMappings))
    try {
        if (prepareCallSiteStringIndex && graph.prepareCallSiteStringIndex()) graph.persistPreparedCallSiteStringIndex()
    } catch (error: Exception) {
        graph.close()
        throw error
    }
    graph.savedOrigin = manifest?.let { SavedGraphOrigin(dir, it) }
    return graph
}

/** Capture both the binding and the mapping before a later save can replace the directory. */
private fun bindCallSiteOrdinals(dir: Path): Lazy<CallSiteOrdinals> =
    CallSiteOrdinals.bind(
        dir.resolve(GraphStore.CALL_SITE_ORDINALS_FILE),
        readCallSiteOrdinalBinding(dir.resolve(GraphStore.METADATA_FILE)))

/**
 * Parse `graph.metadata` with its optional sections: the trailer that binds it to its branch-definition sidecar and the synthetic
 * identities, when present.
 */
internal fun loadGraphMetadataWithTrailer(dir: Path, stringTable: StringTable): GraphMetadata =
    DataInputStream(BufferedInputStream(dir.resolve(GraphStore.METADATA_FILE).toFile().inputStream())).use {
        readMetadataWithTrailer(it, stringTable)
    }

private fun readMetadataWithTrailer(dis: DataInputStream, stringTable: StringTable): GraphMetadata {
    val metadata = readGraphMetadata(dis, stringTable)
    return readGraphMetadataOptionalSections(dis, stringTable, metadata)
}
