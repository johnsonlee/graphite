package io.johnsonlee.graphite.webgraph

import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.util.UUID

/**
 * Writes a graph directory as a whole or not at all.
 *
 * The writer fills a sibling staging directory and only then takes the target's place, so:
 * - a graph mapped from the target (`save(loadMapped(dir), dir)`) keeps reading its own files while the new ones are written, where
 *   truncating them in place left it, and the saved graph, with no nodes;
 * - no file of an earlier graph survives beside the new one (a `backward.*` transpose or a sidecar this writer does not know), so the
 *   writer no longer keeps a list of files to delete;
 * - a failed or interrupted save leaves the earlier graph, not a mixture.
 *
 * A target that cannot be renamed (a mount point, a volume root) is refused rather than emptied and refilled: replacing its files one by
 * one would delete the earlier graph before the new one is complete, and a directory left half way would have no manifest and read as a
 * legacy graph, unchecked. Such a target keeps its earlier graph and the save asks for a directory below it.
 *
 * An existing target is replaced only when it is empty or holds nothing but graph files, so a mistaken output path never deletes a
 * directory of anything else.
 */
internal object GraphDirectoryPublication {
    fun <T> publish(dir: Path, reports: GraphStore.FoldReports? = null, write: (Path) -> T): T {
        val target = dir.toAbsolutePath().normalize()
        val name = requireNotNull(target.fileName) { "Cannot save a graph as the file system root: $dir" }.toString()
        val parent = checkNotNull(target.parent)
        Files.createDirectories(parent)
        val previous = if (Files.notExists(target, NOFOLLOW_LINKS)) null else GraphDirectoryContents.inspect(target, reports)
        val stage = Files.createTempDirectory(parent, ".$name.saving-")
        try {
            val result = write(stage)
            swap(stage, target, parent.resolve(".$name.replaced-${UUID.randomUUID()}"), previous = previous)
            return result
        } finally {
            if (Files.exists(stage, NOFOLLOW_LINKS)) {
                Files.walk(stage).use { paths -> paths.sorted(Comparator.reverseOrder()).forEach(Files::delete) }
            }
        }
    }

    internal fun swap(
        stage: Path,
        target: Path,
        aside: Path,
        move: (Path, Path) -> Unit = ::atomicMove,
        previous: GraphDirectoryContents? = GraphDirectoryContents.inspect(target)
    ) {
        if (previous == null) {
            require(Files.notExists(target, NOFOLLOW_LINKS)) { "Target appeared during save: $target" }
            move(stage, target)
            return
        }
        previous.requireUnchanged(target)
        // Two renames: the earlier graph steps aside, the new one takes its name. A failure between them restores the earlier graph.
        try {
            move(target, aside)
        } catch (refused: java.io.IOException) {
            throw java.io.IOException(
                "Cannot replace $target as a whole: it cannot be renamed (${refused.message}), and replacing its files one by one could " +
                    "lose the earlier graph. It is unchanged; save into a directory below it instead.",
                refused)
        }
        var published = false
        try {
            previous.requireUnchanged(aside)
            move(stage, target)
            published = true
        } finally {
            if (!published) move(aside, target)
        }
        // A process that still maps the earlier graph keeps its open files; only the names go.
        previous.removeFrom(aside)
    }

    private fun atomicMove(source: Path, target: Path) {
        Files.move(source, target, StandardCopyOption.ATOMIC_MOVE)
    }
}
