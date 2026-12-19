package io.johnsonlee.graphite.webgraph

import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes

internal fun graphSaveTarget(dir: Path): Path {
    val path = dir.toAbsolutePath()
    var current = requireNotNull(path.root)
    for (part in path) {
        when (part.toString()) {
            "." -> continue
            ".." -> {
                // Cancel only a real directory. A symlink's parent can be somewhere else entirely.
                require(Files.isDirectory(current, NOFOLLOW_LINKS)) { "Ambiguous parent traversal: $dir" }
                current = current.parent ?: current
            }
            else -> current = current.resolve(part)
        }
    }
    return current
}

internal class GraphSaveStage(parent: Path, name: String) {
    val path: Path = Files.createTempDirectory(parent, ".$name.saving-")
    private val key = requireNotNull(directoryKey()) { "Cannot establish staging directory identity: $path" }

    private fun directoryKey(): Any? = if (Files.isDirectory(path, NOFOLLOW_LINKS)) {
        Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS).fileKey()
    } else null

    fun requireOwned() {
        require(key == directoryKey()) { "Staging directory changed during save: $path" }
    }

    fun discardIfOwned() {
        if (key == directoryKey()) {
            Files.walk(path).use { paths -> paths.sorted(Comparator.reverseOrder()).forEach(Files::delete) }
        }
    }
}
