package io.johnsonlee.graphite.webgraph

import java.io.IOException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes

/**
 * Pins a generation published by Graphite directory replacement. Source files in a published generation are immutable.
 * Complete seals detect observed changes during copying. They cannot establish transactional reads of arbitrary
 * concurrent in-place edits. Once copied, no query or fact read depends on the original directory.
 */
internal class ReaderGeneration private constructor(
    val root: Path, val generation: Path, val factBearing: Boolean, val copied: Boolean
) {
    val view: Path = root.resolve("query")

    fun verifySource(target: Path) {
        if (copied) {
            require(treeSeal(target, ignoreDerived = true) == treeSeal(generation, ignoreDerived = true)) {
                "Graph entry changed since load"
            }
        } else {
            GraphFactSnapshots.verifyPinnedEntries(target, generation, ignoreDerived = true)
        }
    }

    companion object {
        fun capture(source: Path, key: Any?, temporary: Path): ReaderGeneration {
            val store = Files.getFileStore(source)
            val useTemp = !temporary.startsWith(source.toRealPath()) && Files.getFileStore(temporary) == store
            // A read-only mount does not pin an external path across unmount or directory replacement.
            val parent = if (useTemp) temporary else source.parent
            return captureAt(source, key, temporary, parent.takeUnless { store.isReadOnly })
        }

        // Catch only to attach the original link error to any copy failure, then rethrow that same failure.
        @Suppress("TooGenericExceptionCaught")
        internal fun captureAt(source: Path, key: Any?, temporary: Path, linkParent: Path?): ReaderGeneration {
            val failure = if (linkParent == null) null else try {
                return linked(source, key, linkParent)
            } catch (error: CannotCreateLeaseLink) {
                error
            }
            return try {
                require(!temporary.toRealPath().startsWith(source.toRealPath())) { "Lease directory is inside graph source" }
                privateRoot(temporary) { root ->
                    val generation = Files.createDirectory(root.resolve("generation"))
                    verifiedGenerationCopy(source, generation)
                    key?.let { GraphFactSnapshots.requireGeneration(source, it) }
                    ReaderGeneration(root, generation, hasFactMarker(generation), copied = true).apply {
                        createView { target, path ->
                            try {
                                leaseLink { Files.createLink(target, path) }
                            } catch (_: CannotCreateLeaseLink) {
                                Files.copy(path, target)
                            }
                        }
                    }
                }
            } catch (error: Exception) {
                failure?.let(error::addSuppressed)
                throw error
            }
        }

        private fun linked(source: Path, key: Any?, parent: Path): ReaderGeneration =
            privateRoot(parent, linked = true) { root ->
                val facts = hasFactMarker(source)
                val generation = if (facts || key == null) {
                    Files.createDirectory(root.resolve("generation")).also { dest ->
                        copyGraphEntries(source, dest) { path, target -> leaseLink { Files.createLink(target, path) } }
                    }
                } else source.toRealPath()
                ReaderGeneration(root, generation, facts, copied = false).apply {
                    createView { target, path -> leaseLink { Files.createLink(target, path) } }
                    if (key == null) GraphFactSnapshots.verifyPinnedEntries(source, generation)
                    else GraphFactSnapshots.requireGeneration(source, key)
                }
            }

        private inline fun privateRoot(parent: Path, linked: Boolean = false, build: (Path) -> ReaderGeneration): ReaderGeneration {
            val root = if (linked) leaseLink { GraphLeaseRoots.create(parent) }
                else GraphLeaseRoots.create(parent)
            var transferred = false
            val cleanup = AutoCloseable { if (!transferred) GraphLeaseRoots.remove(root) }
            return cleanup.use { build(root).also { transferred = true } }
        }
    }

    private fun createView(pin: (Path, Path) -> Unit) {
        Files.createDirectory(view)
        Files.list(generation).use { files ->
            files.filter { it.fileName.toString() in graphFiles && !it.fileName.toString().startsWith(FACT_PREFIX) }
                .filter(Files::isRegularFile).forEach { path -> pin(view.resolve(path.fileName.toString()), path.toRealPath()) }
        }
    }
}

private class CannotCreateLeaseLink(cause: Exception) : IOException(cause)

private inline fun <T> leaseLink(block: () -> T): T = try {
    block()
} catch (error: NoSuchFileException) {
    throw error
} catch (error: IOException) {
    throw CannotCreateLeaseLink(error)
} catch (error: UnsupportedOperationException) {
    throw CannotCreateLeaseLink(error)
}

private fun treeSeal(source: Path, ignoreDerived: Boolean = false): Map<String, FactSeal?> = buildMap {
    Files.walk(source).use { entries ->
        entries.skip(1).forEach { path ->
            val name = source.relativize(path)
            if (!ignoreDerived || !GraphReaderCaches.derived(name)) {
                val attrs = Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
                require(attrs.isRegularFile || attrs.isDirectory) { "Unexpected non-file in graph directory: $path" }
                put(name.joinToString("/"), if (attrs.isDirectory) null else factSeal(path))
            }
        }
    }
}

internal fun copyGraphEntries(source: Path, target: Path, copyFile: (Path, Path) -> Unit = { from, to -> Files.copy(from, to) }) {
    Files.walk(source).use { entries ->
        entries.skip(1).forEach { path ->
            val destination = source.relativize(path).fold(target) { parent, component ->
                val name = parent.fileSystem.getPath(component.toString())
                require(name.root == null && name.nameCount == 1 && name.toString() == component.toString() &&
                    name.toString() !in setOf(".", "..")) {
                    "Graph entry name cannot be represented on the lease filesystem: $component"
                }
                parent.resolve(name)
            }
            if (Files.isDirectory(path, NOFOLLOW_LINKS)) {
                Files.createDirectory(destination)
            } else {
                require(Files.isRegularFile(path, NOFOLLOW_LINKS)) { "Unexpected non-file in graph directory: $path" }
                copyFile(path, destination)
            }
        }
    }
}

/** Retain all entries, including empty directories, and check both the bytes on disk and the source after acquisition. */
internal fun verifiedGenerationCopy(source: Path, target: Path, copyFile: (Path, Path) -> Unit = { from, to -> Files.copy(from, to) }) {
    val before = treeSeal(source)
    copyGraphEntries(source, target, copyFile)
    require(treeSeal(target) == before && treeSeal(source) == before) { "Graph changed during snapshot copy" }
}
