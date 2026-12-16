package io.johnsonlee.graphite.webgraph

import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.attribute.BasicFileAttributes
import java.nio.file.attribute.FileTime

/**
 * Writes a graph directory as a whole or not at all.
 *
 * The writer fills a sibling staging directory and only then takes the target's place, so:
 * - a graph mapped from the target (`save(loadMapped(dir), dir)`) keeps reading its own files while the new ones are written, where
 *   truncating them in place left it, and the saved graph, with no nodes;
 * - no file of an earlier graph survives beside the new one (a `backward.*` transpose or a sidecar this writer does not know), so the
 *   writer no longer keeps a list of files to delete;
 * - a writer that exits leaves either the earlier or the new graph at the published name.
 *
 * A target that cannot be renamed (a mount point, a volume root) is refused rather than emptied and refilled: replacing its files one by
 * one would delete the earlier graph before the new one is complete, and a directory left half way would have no manifest and read as a
 * legacy graph, unchecked. Such a target keeps its earlier graph and the save asks for a directory below it.
 *
 * Replacement requires directory exchange support on macOS or Linux. A name lookup observes one generation.
 * Readers opening several files across an exchange still need to coordinate with the writer for a consistent snapshot.
 */
internal object GraphDirectoryPublication {
    private val GRAPH_FILE_PREFIXES = listOf("graph.", "forward.", "backward.")
    private const val CONTAINER_METADATA = "META-INF"

    fun <T> publish(dir: Path, write: (Path) -> T): T {
        val target = dir.toAbsolutePath().normalize()
        val name = requireNotNull(target.fileName) { "Cannot save a graph as the file system root: $dir" }.toString()
        val parent = checkNotNull(target.parent)
        Files.createDirectories(parent)
        val previous = snapshot(target)
        val stage = Files.createTempDirectory(parent, ".$name.saving-")
        var published = false
        try {
            val result = write(stage)
            require(previous == snapshot(target)) { "Target changed during save: $target" }
            if (previous == null) Files.move(stage, target, StandardCopyOption.ATOMIC_MOVE) else swap(stage, target)
            published = true
            if (previous != null) {
                // The stage now names someone else's generation. Only unlink entries we actually displaced.
                require(previous == snapshot(stage)) { "Displaced directory changed, preserved at $stage" }
                for (entry in previous.keys.reversed()) Files.delete(stage.resolve(entry))
            }
            return result
        } finally {
            if (!published) {
                Files.walk(stage).use { paths -> paths.sorted(Comparator.reverseOrder()).forEach(Files::delete) }
            }
        }
    }

    internal fun isGraphFile(name: String): Boolean = name == CONTAINER_METADATA || GRAPH_FILE_PREFIXES.any(name::startsWith)

    private data class Entry(val key: Any?, val size: Long, val modified: FileTime)

    private fun snapshot(target: Path): Map<Path, Entry>? {
        if (Files.notExists(target, NOFOLLOW_LINKS)) return null
        require(Files.isDirectory(target, NOFOLLOW_LINKS)) { "${GraphStore.NOT_A_DIRECTORY_PREFIX} $target" }
        val entries = linkedMapOf<Path, Entry>()
        Files.walk(target, 2).use { paths ->
            paths.forEach { path ->
                val name = target.relativize(path)
                val attributes = Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
                val allowed = when {
                    path == target || name.toString() == CONTAINER_METADATA -> attributes.isDirectory
                    name.nameCount == 1 -> attributes.isRegularFile && isGraphFile(name.toString())
                    else -> attributes.isRegularFile && name == Path.of(CONTAINER_METADATA, "graphite.manifest")
                }
                require(allowed) { "Refusing to replace $target: it holds files that are not part of a graph ($name)" }
                entries[name] = Entry(attributes.fileKey(), attributes.size(), attributes.lastModifiedTime())
            }
        }
        return entries
    }

    internal fun swap(stage: Path, target: Path, exchange: (Path, Path) -> Unit = DirectoryExchange::exchange) {
        // Exchange the two names in one filesystem operation. The old graph now occupies the
        // staging name and is removed by publish. Never fall back to a pair of renames.
        try {
            exchange(target, stage)
        } catch (refused: java.io.IOException) {
            throw java.io.IOException(
                "Cannot replace $target as a whole: atomic directory exchange failed (${refused.message}). " +
                    "It is unchanged; save into a directory below it instead.",
                refused)
        }
    }
}
