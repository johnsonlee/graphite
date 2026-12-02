package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.projection.ProjectionId
import io.johnsonlee.graphite.schema.FactDataset
import java.io.Closeable
import java.io.IOException
import java.lang.ref.Cleaner
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes
import java.util.WeakHashMap

/** A graph and its producer inventory from the same saved generation. Closing it releases its source. */
class GraphDatasetSnapshot internal constructor(val graph: Graph, val facts: FactDataset?) : AutoCloseable {
    /** Identity of the exact catalogue bytes retained by this handle. Keep supplied handles open through use. */
    val snapshot get() = GraphFactSnapshots.facts(graph)?.snapshot

    /** Execute the declaration and concrete references retained by this snapshot. */
    fun project(id: ProjectionId) = GraphFactSnapshots.project(graph, id)

    override fun close() {
        try {
            (graph as? AutoCloseable)?.close()
        } finally {
            GraphFactSnapshots.release(graph)
        }
    }
}

internal fun hasFactMarker(dir: Path): Boolean =
    Files.isDirectory(dir) && Files.newDirectoryStream(dir, "$FACT_PREFIX*").use { it.iterator().hasNext() }

/** Publish only into a fresh sibling. A failed validation or rename cannot truncate source or target. */
internal fun publishFactGraph(target: Path, write: (Path) -> Unit) {
    val destination = target.toAbsolutePath().normalize()
    require(Files.notExists(destination, LinkOption.NOFOLLOW_LINKS)) { "Fact publication requires a new destination: $target" }
    Files.createDirectories(destination.parent)
    val privateRoot = Files.createTempDirectory(destination.parent, ".graphite-publish-")
    try {
        // Use the normal new-directory permissions inside the private staging parent.
        val stage = Files.createDirectory(privateRoot.resolve("graph"))
        write(stage)
        ExclusiveGraphRename.current().move(stage, destination)
    } finally {
        deleteFactDirectory(privateRoot)
    }
}

internal fun deleteFactDirectory(directory: Path) {
    if (Files.exists(directory)) Files.walk(directory).use { entries ->
        entries.sorted(Comparator.reverseOrder()).forEach(Files::deleteIfExists)
    }
}

/**
 * Retain immutable generation entries for each loaded graph. Lazy legacy loads and
 * lazy fact reads use the same directory. Publication never truncates files in a fact generation.
 */
internal object GraphFactSnapshots {
    private const val SEAL_BYTES = 65
    private val cleaner = Cleaner.create()
    private val snapshots = WeakHashMap<Graph, Lease>()

    private class Lease(
        val retained: ReaderGeneration, val sourceKey: Any?, val cleanable: Cleaner.Cleanable, private val seal: ByteArray?
    ) {
        val dir get() = retained.generation
        val readerView get() = retained.view
        val factBearing get() = retained.factBearing

        // Record presence while the private view is complete; a later unlink must fail a copy.
        val resourceFile = readerView.resolve(PersistedResourceStore.FILE_NAME).takeUnless { Files.notExists(it) }
        val foldReport = readerView.resolve(FOLD_REPORT_FILE).takeUnless { Files.notExists(it) }

        // Retain the explicit handles as long as a live bound graph can be queried or saved.
        var inputs: List<GraphDatasetSnapshot> = emptyList()
        val supplied get() = dependencyStores(inputs)
        val dataset by lazy { checkedDataset(dir) }

        fun checkedDataset(path: Path): FactDatasetFiles {
            require(seal != null && seal.size == SEAL_BYTES && seal.contentEquals(readSeal(path))) { "Graph generation changed since load" }
            return FactDatasetFiles.open(path)
        }
    }

    private fun readSeal(path: Path): ByteArray? {
        val seal = path.resolve(FACT_CATALOG_SEAL)
        return if (Files.notExists(seal)) null else Files.newInputStream(seal).use { it.readNBytes(SEAL_BYTES + 1) }
    }

    internal fun requireGeneration(source: Path, key: Any) {
        val current = Files.readAttributes(source, BasicFileAttributes::class.java).fileKey()
        require(current == key) { "Graph generation changed during load" }
    }

    fun load(dir: Path, loader: (Path) -> Graph): Graph {
        if (!Files.isDirectory(dir)) return loader(dir)
        val source = dir.toAbsolutePath().normalize()
        return DirectoryGeneration.capture(source) { physical ->
            val key = Files.readAttributes(physical, BasicFileAttributes::class.java).fileKey()
            loadPinned(physical, key, loader)
        }
    }

    internal fun loadPinned(source: Path, key: Any?, loader: (Path) -> Graph): Graph {
        val temporary = Path.of(System.getProperty("java.io.tmpdir")).toRealPath()
        val owner = if (key == null && WindowsIdentity.supported(source) && hasFactMarker(source)) {
            try {
                WindowsIdentity.pin(source, directory = true)
            } catch (_: IOException) {
                // Providers without a usable directory ID keep the keyless preservation boundary.
                null
            }
        } else null
        val ownership = object : Closeable {
            var held = owner
            override fun close() { held?.close() }
        }
        val retained = ownership.use {
            ReaderGeneration.capture(source, key, temporary).also { ownership.held = null }
        }
        return loadCaptured(source, key, retained, owner, loader)
    }

    internal fun loadCaptured(
        source: Path, key: Any?, retained: ReaderGeneration, owner: WindowsIdentityHandle? = null,
        loader: (Path) -> Graph
    ): Graph {
        val pinned = retained.root
        val view = retained.view
        var transferred = false
        try {
            if (owner != null) WindowsIdentity.pin(source, directory = true).use {
                require(it.id == owner.id) { "Graph generation changed during load" }
            }
            GraphManifest.checkSizes(retained.generation)
            val seal = if (retained.factBearing) readSeal(retained.generation) else null
            GraphReaderCaches.register(view, source, if (retained.copied) null else key, retained.factBearing)
            val graph = loader(view)
            val cleanup = cleaner.register(graph, Runnable { releaseView(pinned, view, owner) })
            val lease = Lease(retained, key ?: owner?.id, cleanup, seal)
            synchronized(snapshots) { snapshots[graph] = lease }
            transferred = true
            return graph
        } finally {
            if (!transferred) releaseView(pinned, view, owner)
        }
    }

    private fun retainedLease(graph: Graph): Lease? = synchronized(snapshots) { snapshots[graph] } ?: run {
        val source = (graph.preservation() as? RetainedGraphPreservation)?.source
        source?.let {
            require(graph.resources === it.resources) { "Changed resource access cannot preserve the source generation" }
            synchronized(snapshots) { snapshots[it] }
        }
    }

    /** A new analysis owns its report. Reserializing a loaded graph keeps the report from that exact source generation. */
    fun copyFoldReport(graph: Graph, stage: Path) {
        val report = retainedLease(graph)?.foldReport ?: return
        Files.copy(report, stage.resolve(FOLD_REPORT_FILE))
    }

    /** Copy from this graph's retained reader view, including its original component presence. */
    fun copyRecordedResources(graph: Graph, stage: Path): Boolean {
        val lease = retainedLease(graph) ?: return false
        require(Files.isDirectory(lease.readerView)) { "Graph generation has been released" }
        lease.resourceFile?.let { source ->
            Files.copy(source, stage.resolve(PersistedResourceStore.FILE_NAME))
            PersistedResourceStore.validateIfPresent(stage)
        }
        return true
    }

    private fun releaseView(root: Path, view: Path, owner: WindowsIdentityHandle?) {
        try {
            closeView(root, view)
        } finally {
            owner?.close()
        }
    }

    private fun closeView(root: Path, view: Path) {
        GraphReaderCaches.forget(view)
        GraphLeaseRoots.remove(root)
    }

    /** Providers without directory file keys can still compare every source inode with the retained hard link. */
    internal fun verifyPinnedEntries(source: Path, generation: Path, ignoreDerived: Boolean = false) {
        Files.walk(source).use { entries ->
            entries.filter { Files.isRegularFile(it, LinkOption.NOFOLLOW_LINKS) }.forEach { entry ->
                val name = source.relativize(entry)
                require(ignoreDerived && GraphReaderCaches.derived(name) || Files.isSameFile(entry, generation.resolve(name))) {
                    "Graph entry changed during load"
                }
            }
        }
        Files.walk(generation).use { entries ->
            entries.filter { Files.isRegularFile(it, LinkOption.NOFOLLOW_LINKS) }.forEach { entry ->
                val name = generation.relativize(entry)
                require(ignoreDerived && GraphReaderCaches.derived(name) || Files.isSameFile(entry, source.resolve(name))) {
                    "Graph entry disappeared during load"
                }
            }
        }
    }

    fun preservation(graph: Graph): io.johnsonlee.graphite.graph.GraphPreservation? =
        synchronized(snapshots) { snapshots[graph] }?.let { RetainedGraphPreservation(graph, it.readerView) }

    fun facts(graph: Graph): FactDatasetFiles? = retainedLease(graph)?.takeIf { it.factBearing }?.dataset

    fun project(graph: Graph, id: ProjectionId) = synchronized(snapshots) {
        val lease = requireNotNull(snapshots[graph]?.takeIf { it.factBearing }) { "Missing retained fact snapshot" }
        FactFederation(lease.dataset, lease.supplied).project(id)
    }

    fun bind(graph: Graph, inputs: Collection<GraphDatasetSnapshot>): FactDataset? {
        val lease = synchronized(snapshots) { snapshots[graph] }?.takeIf { it.factBearing } ?: return null
        val owner = lease.dataset
        return if (inputs.isEmpty()) owner else {
            FactFederation(owner, dependencyStores(inputs))
            lease.inputs = inputs.toList()
            object : FactDataset by owner {
                override fun records(family: DefinitionId) = owner.records(family, lease.supplied)
                override fun qualificationItems() = owner.qualificationItems(lease.supplied)
            }
        }
    }

    fun release(graph: Graph) {
        synchronized(snapshots) { snapshots[graph] }?.cleanable?.clean()
    }

    fun preserve(graph: Graph, target: Path): Boolean {
        val lease = synchronized(snapshots) { snapshots[graph] }?.takeIf { it.factBearing } ?: return false
        if (Files.exists(target, LinkOption.NOFOLLOW_LINKS)) {
            val selection = DirectoryGeneration.read(target)
            val selected = selection?.locate(target) ?: target
            keepFactGeneration(selected, lease.sourceKey) {
                lease.retained.verifySource(selected)
                lease.checkedDataset(selected).validateAll(lease.supplied)
                PersistedResourceStore.validateIfPresent(selected)
            }
            require(DirectoryGeneration.read(target)?.child == selection?.child) { "Graph generation changed during save" }
        } else {
            publishFactGraph(target) { stage ->
                copyGraphEntries(lease.dir, stage)
                lease.checkedDataset(stage).validateAll(lease.supplied)
                PersistedResourceStore.validateIfPresent(stage)
            }
        }
        return true
    }

}

internal fun dependencyStores(dependencies: Collection<GraphDatasetSnapshot>) = dependencies.map {
    requireNotNull(GraphFactSnapshots.facts(it.graph)) { "Dependency graph lacks a fact catalogue" }
}
