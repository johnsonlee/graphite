package io.johnsonlee.graphite.webgraph

import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.StandardCopyOption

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
    fun <T> publish(
        dir: Path,
        reports: GraphStore.FoldReports? = null,
        source: SavedGraphOrigin? = null,
        edited: Set<String> = emptySet(),
        write: (Path) -> T
    ): T {
        val target = graphSaveTarget(dir)
        val name = requireNotNull(target.fileName) { "Cannot save a graph as the file system root: $dir" }.toString()
        val parent = checkNotNull(target.parent)
        Files.createDirectories(parent)
        val previous = if (Files.notExists(target, NOFOLLOW_LINKS)) null else GraphDirectoryContents.inspect(target, reports, source)
        source?.requireCurrent()
        val owned = GraphSaveStage(parent, name)
        val stage = owned.path
        var published = false
        try {
            val result = write(stage)
            owned.requireOwned()
            // Streams supplied by an extension writer may have taken arbitrarily long to finish.
            source?.requireCurrent(verifyContents = true)
            if (previous == null) {
                require(Files.notExists(target, NOFOLLOW_LINKS)) { "Target appeared during save: $target" }
                Files.move(stage, target, StandardCopyOption.ATOMIC_MOVE)
            } else {
                previous.requirePreserved(stage, edited)
                previous.requireUnchanged(target)
                swap(stage, target)
            }
            published = true
            previous?.removeFrom(stage)
            return result
        } finally {
            if (!published) owned.discardIfOwned()
        }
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
