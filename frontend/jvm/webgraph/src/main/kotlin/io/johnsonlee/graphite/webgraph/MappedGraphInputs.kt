package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.ClassOverview
import io.johnsonlee.graphite.graph.DeclaredTypeTable
import io.johnsonlee.graphite.input.ResourceAccessor
import it.unimi.dsi.webgraph.ImmutableGraph
import java.io.File
import java.nio.MappedByteBuffer
import java.nio.file.Path

internal class MappedNodeStorage(
    val mappedNodeData: MappedByteBuffer,
    val nodeDataVersion: Int,
    val stringTable: StringTable,
    val nodeOffsets: NodeOffsetIndex,
    val nodeTypeIndex: NodeTypeIndex
)

internal class MappedEdgeStorage(
    val forward: ImmutableGraph,
    val backward: Lazy<ImmutableGraph>,
    val forwardLabels: ByteArray,
    val cumulativeOutdeg: MappedLabelOffsets,
    val edgeCount: Long,
    val comparisonLookup: BranchComparisonLookup,
    val parallel: ParallelEdges = ParallelEdges()
)

internal class MappedGraphDeclarations(
    val declaredTypeTable: Lazy<DeclaredTypeTable> = lazyOf(DeclaredTypeTable.EMPTY),
    val declaredPresence: Lazy<DeclaredPresence?> = lazyOf(null),
    val analysisCompleteness: Lazy<AnalysisCompleteness?> = lazyOf(null)
) {
    /**
     * The binding of the completeness evidence this graph was loaded with ([AnalysisCompletenessStore.Bound.binding]), asked
     * only when the graph's inventory holds a statement about that evidence: it reads and verifies the evidence.
     */
    var evidenceBinding: (() -> String?)? = null
}

internal class MappedGraphSidecars(
    val metadataFile: File,
    val metadata: Lazy<GraphMetadata>,
    val methodCount: Long,
    val classOverviewProvider: (Int) -> ClassOverview?,
    val resourceAccessor: Lazy<ResourceAccessor>,
    val branchDefinitions: Lazy<PersistedBranchDefinitions> = lazy { PersistedBranchDefinitions.EMPTY },
    val callSiteOrdinals: Lazy<CallSiteOrdinals> = lazy { CallSiteOrdinals.EMPTY },
    val declarations: MappedGraphDeclarations = MappedGraphDeclarations(),
    val holdsFactInventory: Boolean = false
)

/**
 * [mappedBytes] is the bound of what the graph maps, counted against [closedMappings] from its close until the collector releases it.
 */
internal class MappedIndexFiles(
    val callSiteStringIndexFile: Path,
    val persistentCallSiteStringIndexEnabled: Boolean,
    val mappedBytes: Long = 0L,
    val closedMappings: ClosedGraphMappings = ClosedGraphMappings.process
)
