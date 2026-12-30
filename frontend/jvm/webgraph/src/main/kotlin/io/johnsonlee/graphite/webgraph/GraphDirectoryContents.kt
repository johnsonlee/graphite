package io.johnsonlee.graphite.webgraph

import java.io.DataInputStream
import java.io.IOException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes
import java.nio.file.attribute.FileTime

/** Reject declared fields or extensions before building a fresh graph. Publication always checks again. */
fun checkGraphRebuildTarget(dir: Path) {
    val target = graphSaveTarget(dir)
    if (Files.isDirectory(target, NOFOLLOW_LINKS)) {
        checkExtensions(target, GraphManifest.readDeclarations(target), null)
    }
}

private fun checkExtensions(
    dir: Path,
    manifest: GraphManifest.Manifest?,
    source: SavedGraphOrigin?
): Map<String, GraphManifest.Section> {
    val extensions = manifest?.sections.orEmpty().filterKeys { it.startsWith(GraphSections.EXTENSION) }
    val hasFields = FIELD_DIRECTORY in manifest?.attributes.orEmpty()
    require((extensions.isEmpty() && !hasFields) || source?.matches(dir, manifest) == true) {
        "Refusing to overwrite extensions in $dir: reload that graph or choose a new output"
    }
    return extensions
}

/** An inventory of precisely the entries a save may displace. Never descend into arbitrary subdirectories. */
internal class GraphDirectoryContents private constructor(
    private val entries: Map<String, Stamp>,
    private val extensions: Map<String, GraphManifest.Section>
) {
    private data class Stamp(val key: Any?, val size: Long, val modified: FileTime)

    fun requireUnchanged(dir: Path) {
        require(snapshot(dir) == entries) { "Refusing to replace $dir: contents changed during save" }
    }

    /** An explicit edit affects only the requested names. Every other section must survive unchanged. */
    fun requirePreserved(stage: Path, edited: Set<String>) {
        require(extensions.keys.containsAll(edited)) { "Cannot edit an absent extension" }
        if (extensions.isEmpty()) return
        val saved = requireNotNull(GraphManifest.read(stage))
        for ((name, section) in extensions) {
            require(name in edited || saved.sections[name] == section) { "Refusing to discard or change graph extension $name" }
        }
    }

    fun removeFrom(dir: Path) {
        requireUnchanged(dir)
        // Children precede their parents. An unexpected new child prevents removal of its directory.
        for (name in entries.keys.reversed()) {
            val path = dir.resolve(name)
            if (name != META && name.isNotEmpty()) {
                require(stamp(path, directory = false) == entries[name]) { "Displaced file changed: $path" }
            }
            Files.delete(path)
        }
    }

    companion object {
        const val FOLD_REPORT = "graph.folds.json"
        private const val META = "META-INF"
        private const val CONTAINER = "META-INF/graphite.manifest"

        // Mirror the optional entries in backend/storage/src/container.rs. A prefix is never evidence of ownership.
        private val files = GraphManifest.REQUIRED_FILES.toSet() + setOf(
            GraphManifest.FILE_NAME, NODE_INDEX_FILE, GraphStore.COMPARISONS_FILE, "graph.classoverview",
            "graph.resources", GraphStore.BRANCH_DEFINITIONS_FILE, LABEL_PREFIX_FILE, "graph.strings.identity",
            "graph.types", "graph.declared-keys", "graph.declared-presence", "graph.completeness",
            GraphStore.CALL_SITE_ORDINALS_FILE, GraphStore.CALL_SITE_STRING_INDEX_FILE, CALL_SITE_STRING_CONTENT_IDENTITY_FILE,
            FOLD_REPORT, PARALLEL_FILE, "backward.graph", "backward.offsets", "backward.properties"
        )

        private val transpose = setOf("backward.graph", "backward.offsets", BACKWARD_PROPERTIES)
        private val derived = transpose + setOf(NODE_INDEX_FILE, GraphStore.CALL_SITE_STRING_INDEX_FILE)

        fun inspect(
            dir: Path,
            reports: GraphStore.FoldReports? = null,
            source: SavedGraphOrigin? = null
        ): GraphDirectoryContents {
            val entries = snapshot(dir)
            val extensions = if (entries.size > 1) {
                require(entries.keys.containsAll(GraphManifest.REQUIRED_FILES)) { "Incomplete graph in $dir" }
                try {
                    checkFormat(dir, entries, reports, source)
                } catch (failure: IOException) {
                    throw IllegalArgumentException("Unreadable graph in $dir", failure)
                } catch (failure: GraphIntegrityException) {
                    throw IllegalArgumentException("Invalid graph in $dir", failure)
                }
            } else emptyMap()
            return GraphDirectoryContents(entries, extensions)
        }

        private fun checkFormat(
            dir: Path,
            entries: Map<String, Stamp>,
            reports: GraphStore.FoldReports?,
            source: SavedGraphOrigin?
        ): Map<String, GraphManifest.Section> {
            // Legacy directories have no seal. Check both versioned headers without loading or creating any index.
            val manifest = GraphManifest.read(dir)
            require(readGraphNodeDataHeader(dir, manifest).second >= 0) { "Invalid node count in $dir" }
            DataInputStream(Files.newInputStream(dir.resolve(GraphStore.METADATA_FILE))).use {
                NodeSerializer.readHeader(it, NodeSerializer.MAGIC_METADATA)
            }
            require(PARALLEL_FILE !in entries || manifest?.entries?.containsKey(PARALLEL_FILE) == true) {
                "Unowned $PARALLEL_FILE"
            }
            val extensions = checkExtensions(dir, manifest, source)
            require(entries.keys.none { it.startsWith(GraphSections.EXTENSION) && it !in extensions }) {
                "Unowned graph extension in $dir"
            }
            if (FOLD_REPORT in entries && manifest?.entries?.containsKey(FOLD_REPORT) != true) {
                // Older CLI builds wrote the report after sealing. Only the producing frontend knows its schema.
                requireNotNull(reports) { "Unlisted fold report in $dir" }.validatePrevious(dir.resolve(FOLD_REPORT))
            }
            if (manifest != null) {
                checkSealed(dir, entries, manifest)
            } else {
                checkDerived(dir, entries.keys.intersect(derived), null)
                checkLegacySidecars(dir, entries.keys - derived - GraphManifest.REQUIRED_FILES - setOf("", META, CONTAINER, FOLD_REPORT))
            }
            if (META in entries) {
                val lines = Files.readAllLines(dir.resolve(CONTAINER))
                require(lines.firstOrNull() == GraphManifest.HEADER) { "Invalid container manifest in $dir" }
                val names = lines.drop(1).filter(String::isNotBlank).map { line ->
                    val (name, entry) = GraphManifest.entry(line, CONTAINER)
                    require((name in files || name in extensions) && entries[name]?.size == entry.size) { "Invalid container entry $name" }
                    name
                }
                require(names.containsAll(GraphManifest.REQUIRED_FILES)) { "Incomplete container manifest in $dir" }
            }
            return extensions
        }

        private fun checkSealed(dir: Path, entries: Map<String, Stamp>, manifest: GraphManifest.Manifest) {
            val extras = entries.keys - manifest.entries.keys - setOf("", META, CONTAINER, GraphManifest.FILE_NAME, FOLD_REPORT)
            require(derived.containsAll(extras)) { "Unlisted graph files in $dir: $extras" }
            checkDerived(dir, extras, manifest.digest)
            for ((name, entry) in manifest.entries) {
                require((name in files || name in manifest.sections) && name in entries) {
                    "Missing or unknown graph file: $name"
                }
                val limit = if (name == GraphStore.BRANCH_DEFINITIONS_FILE) entry.size else Long.MAX_VALUE
                require(GraphManifest.describe(dir.resolve(name), limit) == entry) { "Changed $name in $dir" }
                if (entries.getValue(name).size != entry.size) {
                    // Re-saving repairs a branch sidecar with trailing bytes. Require its own format header first.
                    require(name == GraphStore.BRANCH_DEFINITIONS_FILE) { "Unexpected size for $name" }
                    DataInputStream(Files.newInputStream(dir.resolve(name))).use {
                        require(it.readInt() == (NodeSerializer.MAGIC_BRANCHDEFS or NodeSerializer.BRANCH_DEFINITIONS_VERSION))
                    }
                }
            }
        }

        private fun checkDerived(dir: Path, extras: Set<String>, digest: String?) {
            if (extras.any { it in transpose }) {
                require(extras.containsAll(transpose)) { "Incomplete transpose in $dir" }
                checkTransposeOwnership(dir, digest)
            }
            if (NODE_INDEX_FILE in extras) {
                DataInputStream(Files.newInputStream(dir.resolve(NODE_INDEX_FILE))).use {
                    checkNodeIndex(dir, it)
                }
            }
            if (GraphStore.CALL_SITE_STRING_INDEX_FILE in extras) checkDerivedIndex(dir)
        }

        private fun snapshot(dir: Path): Map<String, Stamp> {
            require(Files.isDirectory(dir, NOFOLLOW_LINKS)) { "${GraphStore.NOT_A_DIRECTORY_PREFIX} $dir" }
            val result = linkedMapOf("" to stamp(dir, directory = true))
            Files.newDirectoryStream(dir).use { children ->
                for (path in children) {
                    val name = path.fileName.toString()
                    require(name in files || name == META || name.startsWith(GraphSections.EXTENSION)) {
                        "Refusing to replace $dir: it holds files that are not part of a graph ($name)"
                    }
                    result[name] = stamp(path, directory = name == META)
                    if (name == META) result[CONTAINER] = containerStamp(dir)
                }
            }
            return result
        }

        private fun containerStamp(dir: Path): Stamp {
            val manifest = dir.resolve(CONTAINER)
            Files.newDirectoryStream(dir.resolve(META)).use { children ->
                require(children.singleOrNull() == manifest) { "Unexpected container metadata in $dir" }
            }
            return stamp(manifest, directory = false)
        }

        private fun stamp(path: Path, directory: Boolean): Stamp {
            val attributes = Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
            require(if (directory) attributes.isDirectory else attributes.isRegularFile) { "Unexpected file type: $path" }
            return Stamp(attributes.fileKey(), attributes.size(), attributes.lastModifiedTime())
        }
    }
}
