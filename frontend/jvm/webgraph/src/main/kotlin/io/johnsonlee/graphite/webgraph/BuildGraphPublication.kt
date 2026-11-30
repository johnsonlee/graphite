package io.johnsonlee.graphite.webgraph

import com.sun.jna.NativeLibrary
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes

/** Replace only a recognized generation. Lock its inode, exchange siblings, then unlink known entries only. */
internal fun publishBuildGraph(output: Path, write: (Path) -> Unit) =
    publishBuildGraph(output, ExclusiveGraphRename.current()::exchange, write = write)

internal fun publishBuildGraph(
    output: Path, exchange: (Path, Path) -> Unit, allowExistingFacts: Boolean = true, write: (Path) -> Unit
) {
    val target = output.toAbsolutePath().normalize()
    if (Files.notExists(target, NOFOLLOW_LINKS)) return publishFactGraph(target, write)
    require(Files.isDirectory(target, NOFOLLOW_LINKS) && !Path.of("").toRealPath().startsWith(target.toRealPath())) {
        "Refusing to replace this directory: $target"
    }
    val previous = BuildGeneration.read(target)
    require(allowExistingFacts || previous.files.keys.none { it.startsWith(FACT_PREFIX) }) {
        "Ordinary graph save would discard facts from $target"
    }
    val stage = Files.createTempDirectory(target.parent, ".graphite-build-")
    var owned = true
    try {
        write(stage)
        val next = BuildGeneration.read(stage)
        previous.verifyGraph(target)
        withGenerationLocks(stage, target) {
            previous.requireAt(target)
            Files.setPosixFilePermissions(stage, Files.getPosixFilePermissions(target, NOFOLLOW_LINKS))
            exchange(stage, target)
            owned = false
            if (runCatching { BuildGeneration.read(stage) }.getOrNull() != previous) {
                if (runCatching { next.requireAt(target); exchange(stage, target) }.isFailure) {
                    error("Graph output changed during publication; displaced generation retained at $stage")
                }
                owned = true
                error("Output changed during publication; previous directory restored")
            }
            retireDisplaced(target, stage, previous::remove)
        }
    } finally {
        if (owned) deleteFactDirectory(stage)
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

private const val LOCK_EXCLUSIVE_NONBLOCKING = 6

private fun withGenerationLocks(stage: Path, target: Path, action: () -> Unit) =
    withGenerationLock(stage) { withGenerationLock(target, action) }

private fun withGenerationLock(target: Path, action: () -> Unit) {
    require(ExclusiveGraphRename.current() != ExclusiveGraphRename.WINDOWS) { "Atomic directory replacement requires Linux or macOS" }
    val libc = NativeLibrary.getInstance("c")
    val fd = libc.getFunction("open").invokeInt(arrayOf(target.toString(), 0))
    require(fd >= 0) { "Could not open output directory $target" }
    try {
        require(libc.getFunction("flock").invokeInt(arrayOf(fd, LOCK_EXCLUSIVE_NONBLOCKING)) == 0) { "Another publisher owns $target" }
        action()
    } finally {
        libc.getFunction("close").invokeInt(arrayOf(fd))
    }
}

internal const val FOLD_REPORT_FILE = "graph.folds.json"

internal val graphFiles = setOf(
    "forward.graph", "forward.offsets", "forward.properties", "backward.graph", "backward.offsets", "backward.properties",
    "graph.strings", "graph.strings.identity", "graph.nodedata", "graph.metadata", "graph.labels", "graph.nodeindex",
    "graph.nodeoffsets", "graph.typeindex", "graph.comparisons", "graph.classoverview", "graph.resources", "graph.branchdefs",
    "graph.labelprefix", "graph.types", "graph.declared-keys", "graph.declared-presence", "graph.callsite-ordinals",
    "graph.callsite-string-index", "graph.callsite-string-content.identity", "graph.completeness", FOLD_REPORT_FILE, QUALIFICATION_FILE,
    "graph.folds.plan.json", FACT_CATALOG, FACT_CATALOG_SEAL
)

private val factFile = Regex("""graph\.facts\.[0-9a-f]{8}""")

private data class BuildEntry(val key: Any, val seal: FactSeal) {
    companion object {
        fun read(path: Path, nativeKey: Boolean = false): BuildEntry {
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
internal fun withBuildVerificationCopy(path: Path, names: Set<String>, hasManifest: Boolean, verify: (Path) -> Unit) {
    val view = Files.createTempDirectory(path.toAbsolutePath().parent, ".graphite-verify-build-")
    try {
        if (hasManifest) Files.createDirectory(view.resolve(MANIFEST_DIRECTORY))
        names.forEach { Files.copy(path.resolve(it), view.resolve(it)) }
        verify(view)
    } finally {
        deleteFactDirectory(view)
    }
}

private data class BuildGeneration(val directory: Any, val files: Map<String, BuildEntry>, val manifestDirectory: Any?) {
    fun verifyGraph(path: Path) {
        if (files.isEmpty() && manifestDirectory == null) return
        // Readers may rebuild indexes. A private byte copy keeps inspection independent of the previous generation.
        withBuildVerificationCopy(path, files.keys, manifestDirectory != null) { view ->
            if (hasFactMarker(view)) FactDatasetFiles.open(view).validateAll()
            GraphDatasetSnapshot(GraphStore.loadGeneration(view, GraphStore.LoadMode.MAPPED), null).close()
        }
    }

    fun requireAt(path: Path, nativeKey: Boolean = false) =
        require(read(path, nativeKey) == this) { "Graph output generation changed: $path" }

    fun remove(path: Path) {
        requireAt(path)
        for ((name, expected) in files) {
            val entry = path.resolve(name)
            require(BuildEntry.read(entry) == expected) { "Displaced entry changed, retained at $path" }
            Files.delete(entry)
        }
        if (manifestDirectory != null) {
            val meta = path.resolve(MANIFEST_DIRECTORY)
            require(directoryKey(meta) == manifestDirectory) { "Displaced manifest directory changed, retained at $path" }
            Files.delete(meta)
        }
        Files.delete(path)
    }

    companion object {
        private fun directoryKey(path: Path, nativeKey: Boolean = false): Any {
            val attr = Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
            require(attr.isDirectory) { "Output entry is not a directory: $path" }
            return entryKey(path, attr, nativeKey)
        }

        fun read(path: Path, nativeKey: Boolean = false): BuildGeneration {
            val key = directoryKey(path, nativeKey)
            val entries = mutableMapOf<String, BuildEntry>()
            var meta: Any? = null
            Files.walk(path).use { children -> children.skip(1).forEach { child ->
                val name = path.relativize(child).joinToString("/")
                if (name == MANIFEST_DIRECTORY) {
                    meta = directoryKey(child, nativeKey)
                } else {
                    require(name == MANIFEST_FILE || name in graphFiles || factFile.matches(name)) {
                        "Unrelated entry in graph directory: $child"
                    }
                    entries[name] = BuildEntry.read(child, nativeKey)
                }
            } }
            require(directoryKey(path, nativeKey) == key) { "Directory changed during inspection: $path" }
            return BuildGeneration(key, entries, meta)
        }
    }
}
