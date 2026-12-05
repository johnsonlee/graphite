package io.johnsonlee.graphite.webgraph

import java.nio.channels.FileChannel
import java.nio.file.StandardOpenOption.WRITE
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING
import java.security.SecureRandom
import java.nio.file.FileVisitResult
import java.nio.file.Files
import java.nio.file.SimpleFileVisitor
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes

/** Produce and validate a full generation before changing the single public carrier. */
internal fun publishBuildGraph(output: Path, allowExistingFacts: Boolean = true, write: (Path) -> Unit) {
    val target = output.toAbsolutePath().normalize()
    if (Files.notExists(target, NOFOLLOW_LINKS)) return publishFactGraph(target, write)
    require(Files.isDirectory(target, NOFOLLOW_LINKS) && !Path.of("").toRealPath().startsWith(target.toRealPath())) {
        "Refusing to replace this directory: $target"
    }
    val rootKey = DirectoryWriterLock.fileKey(target, true)
    val native = rootKey is WindowsFileId
    val selection = DirectoryGeneration.read(target)
    val current = selection?.locate(target) ?: target
    val lockBefore = DirectoryWriterLock.existingKey(target)
    val controls = if (selection == null && lockBefore != null) setOf(DirectoryWriterLock.NAME) else emptySet()
    val previous = BuildGeneration.read(current, native, controls)
    require(allowExistingFacts || previous.files.keys.none { it.startsWith(FACT_PREFIX) }) {
        "Ordinary graph save would discard facts from $target"
    }
    previous.verifyGraph(current, verifyManifest = false)
    DirectoryWriterLock.withLock(target) { lockPath, lockKey ->
        require(DirectoryWriterLock.fileKey(target, true) == rootKey && (lockBefore == null || lockBefore == lockKey))
        require(DirectoryGeneration.read(target)?.child == selection?.child) { "Output changed before publication" }
        val control = if (selection == null && lockPath != null) setOf(lockPath.fileName.toString()) else emptySet()
        require(BuildGeneration.read(current, native, control) == previous) { "Graph output changed before publication" }
        CarrierPublication(target, rootKey, selection, current, previous, lockKey).publish(write)
    }
}

private class CarrierPublication(
    private val target: Path, private val rootKey: Any, private val selection: DirectoryGeneration?,
    private val current: Path, private val previous: BuildGeneration, private val lockKey: Any?
) {
    private val native = rootKey is WindowsFileId

    fun publish(write: (Path) -> Unit) {
        val carrier = DirectoryGeneration.fromToken(ByteArray(DirectoryGeneration.TOKEN_BYTES).also(SecureRandom()::nextBytes))
        val stage = Files.createDirectory(target.resolve(carrier.child))
        val stageKey = DirectoryWriterLock.fileKey(stage, true)
        var committed = false
        var sealed: BuildGeneration? = null
        try {
            write(stage)
            val next = BuildGeneration.read(stage, native).also { it.requireProducerEntries() }
            require(GraphStore.NODE_DATA_FILE in next.files) { "Incomplete new graph generation" }
            sealed = next
            next.verifyGraph(stage)
            commit(carrier, stage, stageKey, next)
            committed = true
        } finally {
            if (!committed && Files.exists(stage, NOFOLLOW_LINKS) && DirectoryWriterLock.fileKey(stage, true) == stageKey) {
                // Only remove the exact owned set. A partially written or externally changed directory is retained.
                retireDisplaced(target, stage) { path ->
                    val expected = sealed
                    if (expected != null) expected.remove(path, native)
                    else Files.delete(path)
                }
            }
        }
    }

    private fun commit(carrier: DirectoryGeneration, stage: Path, stageKey: Any, next: BuildGeneration) {
        val pending = Files.createTempFile(target, ".graphite-carrier-", ".tmp")
        val pendingKey = DirectoryWriterLock.fileKey(pending, false)
        try {
            carrier.write(pending)
            FileChannel.open(pending, WRITE).use { it.force(true) }
            val excluded = if (selection == null) {
                setOfNotNull(lockKey?.let { DirectoryWriterLock.NAME }, carrier.child, pending.fileName.toString())
            } else emptySet()
            require(rootKey == DirectoryWriterLock.fileKey(target, true))
            require(lockKey == null || lockKey == DirectoryWriterLock.fileKey(target.resolve(DirectoryWriterLock.NAME), false))
            require(stageKey == DirectoryWriterLock.fileKey(stage, true) && pendingKey == DirectoryWriterLock.fileKey(pending, false))
            require(DirectoryGeneration.read(target)?.child == selection?.child &&
                BuildGeneration.read(current, native, excluded) == previous) {
                "Graph output changed during publication"
            }
            next.requireAt(stage, native)
            val slot = target.resolve(GraphStore.NODE_DATA_FILE)
            if (GraphStore.NODE_DATA_FILE in previous.files) Files.move(pending, slot, ATOMIC_MOVE, REPLACE_EXISTING)
            else ExclusiveGraphRename.current().move(pending, slot)
        } finally {
            if (Files.exists(pending, NOFOLLOW_LINKS) && DirectoryWriterLock.fileKey(pending, false) == pendingKey) Files.delete(pending)
        }
    }
}

/** Same-source preservation is idempotent. Verify all bytes and the source identity before acknowledging it. */
internal fun keepFactGeneration(target: Path, sourceKey: Any?, check: () -> Unit) {
    val nativeKey = sourceKey is WindowsFileId
    val existing = BuildGeneration.read(target, nativeKey)
    require(sourceKey != null && existing.directory == sourceKey) { "A different graph generation owns $target" }
    check()
    existing.requireAt(target, nativeKey)
}

internal fun retireDisplaced(target: Path, stage: Path, remove: (Path) -> Unit) {
    try {
        remove(stage)
    } catch (failure: java.io.IOException) {
        reportDisplaced(target, stage, failure)
    } catch (failure: IllegalArgumentException) {
        reportDisplaced(target, stage, failure)
    }
}

private fun reportDisplaced(target: Path, stage: Path, failure: Exception) {
    System.err.println("Published $target, retained displaced files at $stage: ${failure.message}")
}

internal const val FOLD_REPORT_FILE = "graph.folds.json"

internal val graphFiles = setOf(
    "forward.graph", "forward.offsets", "forward.properties", "backward.graph", "backward.offsets", "backward.properties",
    "graph.strings", "graph.strings.identity", "graph.nodedata", "graph.metadata", "graph.labels", "graph.nodeindex",
    "graph.nodeoffsets", "graph.typeindex", "graph.comparisons", "graph.classoverview", "graph.resources", "graph.branchdefs",
    "graph.labelprefix", "graph.types", "graph.declared-keys", "graph.declared-presence", "graph.callsite-ordinals",
    "graph.callsite-string-index", "graph.callsite-string-content.identity", "graph.completeness", FOLD_REPORT_FILE, QUALIFICATION_FILE,
    "graph.folds.plan.json", GraphManifest.FILE_NAME, FACT_CATALOG, FACT_CATALOG_SEAL
)

private val factFile = Regex("""graph\.facts\.[0-9a-f]{8}""")

private data class BuildEntry(val key: Any, val seal: FactSeal) {
    companion object {
        fun read(path: Path, nativeKey: Boolean): BuildEntry {
            val attributes = Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
            require(attributes.isRegularFile) { "Unrelated entry in graph directory: $path" }
            return BuildEntry(entryKey(path, attributes, nativeKey), factSeal(path))
        }
    }
}

private fun entryKey(path: Path, attr: BasicFileAttributes, nativeKey: Boolean): Any =
    if (nativeKey) WindowsIdentity.pin(path, attr.isDirectory).use { it.id } else requireNotNull(attr.fileKey())

private const val MANIFEST_DIRECTORY = "META-INF"
private const val MANIFEST_FILE = "META-INF/graphite.manifest"

/** Full private byte copy on the output volume; validation may rewrite derived indexes. */
internal fun withBuildVerificationCopy(path: Path, names: Set<String>, directories: Set<String>, verify: (Path) -> Unit) {
    val view = Files.createTempDirectory(path.toAbsolutePath().parent, ".graphite-verify-build-")
    try {
        directories.forEach { Files.createDirectories(view.resolve(it)) }
        names.forEach { Files.copy(path.resolve(it), view.resolve(it)) }
        verify(view)
    } finally {
        deleteFactDirectory(view)
    }
}

private data class BuildGeneration(val directory: Any, val files: Map<String, BuildEntry>, val directories: Map<String, Any>) {
    fun requireProducerEntries() {
        require(directories.keys.all { it == MANIFEST_DIRECTORY }) { "Unrelated directory in new graph generation" }
        require(files.keys.all { it in graphFiles || it == MANIFEST_FILE || factFile.matches(it) }) {
            "Unrelated file in new graph generation"
        }
    }

    fun verifyGraph(path: Path, verifyManifest: Boolean = true) {
        if (files.isEmpty() && directories.isEmpty()) return
        require(GraphStore.NODE_DATA_FILE in files) { "Nonempty graph output has no node data: $path" }
        // Readers may rebuild indexes. A private byte copy keeps inspection independent of the previous generation.
        withBuildVerificationCopy(path, files.keys, directories.keys) { view ->
            // An independently produced replacement may repair a stale destination seal. Only its disposable
            // classification copy omits that seal; original entry identities and new-generation admission remain checked.
            if (!verifyManifest) Files.deleteIfExists(view.resolve(GraphManifest.FILE_NAME))
            if (hasFactMarker(view)) FactDatasetFiles.open(view).validateAll()
            GraphDatasetSnapshot(GraphStore.loadGeneration(view, GraphStore.LoadMode.MAPPED), null).close()
        }
    }

    fun requireAt(path: Path, nativeKey: Boolean) =
        require(read(path, nativeKey) == this) { "Graph output generation changed: $path" }

    fun remove(path: Path, nativeKey: Boolean) {
        requireProducerEntries()
        requireAt(path, nativeKey)
        for ((name, expected) in files) {
            val entry = path.resolve(name)
            require(BuildEntry.read(entry, nativeKey) == expected) { "Displaced entry changed, retained at $path" }
            Files.delete(entry)
        }
        val manifestDirectory = directories[MANIFEST_DIRECTORY]
        if (manifestDirectory != null) {
            val meta = path.resolve(MANIFEST_DIRECTORY)
            require(directoryKey(meta, nativeKey) == manifestDirectory) { "Displaced manifest directory changed, retained at $path" }
            Files.delete(meta)
        }
        Files.delete(path)
    }

    companion object {
        private fun directoryKey(path: Path, nativeKey: Boolean): Any {
            val attr = Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
            require(attr.isDirectory) { "Output entry is not a directory: $path" }
            return entryKey(path, attr, nativeKey)
        }

        fun read(path: Path, nativeKey: Boolean = false, excluded: Set<String> = emptySet()): BuildGeneration {
            val key = directoryKey(path, nativeKey)
            val files = mutableMapOf<String, BuildEntry>()
            val directories = mutableMapOf<String, Any>()
            fun relative(entry: Path) = path.relativize(entry).joinToString("/")
            Files.walkFileTree(path, object : SimpleFileVisitor<Path>() {
                override fun preVisitDirectory(dir: Path, attrs: BasicFileAttributes): FileVisitResult {
                    val name = relative(dir)
                    if (name in excluded) return FileVisitResult.SKIP_SUBTREE
                    if (dir != path) directories[name] = directoryKey(dir, nativeKey)
                    return FileVisitResult.CONTINUE
                }

                override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                    val name = relative(file)
                    if (name !in excluded) files[name] = BuildEntry.read(file, nativeKey)
                    return FileVisitResult.CONTINUE
                }
            })
            require(directoryKey(path, nativeKey) == key) { "Directory changed during inspection: $path" }
            return BuildGeneration(key, files, directories)
        }
    }
}
