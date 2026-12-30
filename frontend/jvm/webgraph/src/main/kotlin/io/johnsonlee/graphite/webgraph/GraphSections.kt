package io.johnsonlee.graphite.webgraph

import java.io.InputStream
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.util.concurrent.ConcurrentHashMap

/**
 * An optional, opaque section saved by [GraphStore.saveWithExtensions]. It must be safe for readers that do not
 * understand it to ignore it. Use a lowercase ASCII identifier beginning with a letter, up to 63 letters, digits or
 * hyphens, and a positive codec version. The store closes the stream after copying it to the staging directory.
 */
interface GraphExtension {
    val id: String
    val version: Int
    fun openStream(): InputStream
}

/** Section headers and their bytes belong to the same sealed inventory. No second set of sizes or hashes. */
internal object GraphSections {
    const val ATTRIBUTE = "section."
    const val EXTENSION = "graph.ext."
    private const val REQUIRED = "required 1"
    private val native = listOf(GraphStore.NODE_DATA_FILE, GraphStore.METADATA_FILE, PARALLEL_FILE)
    private val idPattern = Regex("[a-z][a-z0-9-]{0,62}")

    fun format(names: Set<String>, attributes: Map<String, String>): String = when {
        FIELD_DIRECTORY in attributes || names.any { it.startsWith(EXTENSION) } -> "3"
        PARALLEL_FILE in names -> "2"
        else -> "1"
    }

    fun declareNative(attributes: MutableMap<String, String>, names: Set<String>) {
        for (name in native) if (name in names) attributes[ATTRIBUTE + name] = REQUIRED
    }

    fun parse(attributes: Map<String, String>, entries: Map<String, GraphManifest.Entry>): Map<String, GraphManifest.Section> {
        val declarations = attributes.filterKeys { it.startsWith(ATTRIBUTE) }.mapKeys { it.key.removePrefix(ATTRIBUTE) }
        // A second sealed spelling can resolve to an existing file on a case-insensitive volume.
        // Reserve the namespace before accepting a legacy inventory. Only canonical names can be declared.
        val extensions = entries.keys.filter { it.startsWith(EXTENSION, ignoreCase = true) }
        if (declarations.isEmpty() && extensions.isEmpty() && FIELD_DIRECTORY !in attributes) return emptyMap() // Legacy inventory.
        val expected = native.filterTo(mutableSetOf(), entries::containsKey) + extensions
        checkGraphIntegrity(expected == declarations.keys) {
            "Section declarations disagree with graph entries: " +
                "missing ${expected - declarations.keys}, unexpected ${declarations.keys - expected}"
        }
        return declarations.mapValues { (name, value) ->
            val entry = entries.getValue(name)
            if (name in native) {
                if (value != GraphFieldDirectory.nativeDeclaration(name, attributes)) {
                    throw GraphIntegrityException("Unsupported native section $name: $value")
                }
                GraphManifest.Section(true, if (value == REQUIRED) 1 else 2, entry)
            } else {
                val version = value.substringAfter(' ').toIntOrNull()?.takeIf { it > 0 }
                if (!validExtension(name) || version == null || value != "optional $version") {
                    throw GraphIntegrityException("Unsupported extension section $name: $value")
                }
                GraphManifest.Section(false, version, entry)
            }
        }
    }

    fun validExtension(name: String) =
        name.startsWith(EXTENSION) && idPattern.matches(name.removePrefix(EXTENSION))

    /** Directory entries not in the seal cannot introduce an extension, even in a legacy directory. */
    fun checkFiles(dir: Path, manifest: GraphManifest.Manifest?) {
        if (!Files.isDirectory(dir)) return
        Files.newDirectoryStream(dir).use { children ->
            for (file in children) {
                val name = file.fileName.toString()
                if (!name.startsWith(EXTENSION, ignoreCase = true)) continue
                if (manifest?.sections?.containsKey(name) != true || !Files.isRegularFile(file, NOFOLLOW_LINKS)) {
                    throw GraphIntegrityException("Unlisted or unsafe graph extension $file")
                }
            }
        }
    }

    fun write(
        stage: Path,
        attributes: MutableMap<String, String>,
        source: SavedGraphOrigin?,
        extensions: Iterable<GraphExtension>
    ) {
        source?.copyExtensions(stage, attributes)
        for (extension in extensions) {
            writeExtension(stage, attributes, EXTENSION + extension.id, extension)
        }
        val saved = GraphManifest.write(stage, attributes)
        for ((name, section) in source?.extensions.orEmpty()) {
            if (saved.sections[name] != section) throw GraphIntegrityException("Graph extension $name changed since load")
        }
    }

    fun writeExtension(stage: Path, attributes: MutableMap<String, String>, name: String, extension: GraphExtension) {
        val version = extension.version
        require(validExtension(name) && version > 0) { "Invalid graph extension $name version $version" }
        require(ATTRIBUTE + name !in attributes) { "Duplicate graph extension $name" }
        attributes[ATTRIBUTE + name] = "optional $version"
        extension.openStream().use { Files.copy(it, stage.resolve(name)) }
    }
}

/** Preserve bytes by reference to their sealed identity, without retaining unbounded payloads on the JVM heap. */
internal class SavedGraphOrigin(private val dir: Path, manifest: GraphManifest.Manifest) {
    val importHeader = manifest.attributes[GraphManifest.IMPORT_HEADER]
    val extensions = manifest.sections.filterKeys { it.startsWith(GraphSections.EXTENSION) }
    val fields = manifest.fields
    private val original = manifest.takeIf { extensions.isNotEmpty() || fields != null }
    private val verified = fields?.let { ConcurrentHashMap<GraphFieldKey, GraphField>() }

    fun field(key: GraphFieldKey): GraphField? {
        if (fields == null || key !in fields.keys) return null
        return checkNotNull(verified).computeIfAbsent(key) {
            requireCurrent()
            fields.read(it)
        }
    }

    fun matches(target: Path, current: GraphManifest.Manifest?): Boolean =
        original != null && current?.digest == original.digest && Files.isSameFile(dir, target)

    fun requireCurrent(verifyContents: Boolean = false) {
        checkGraphIntegrity(original == null || GraphManifest.identity(dir) == original.digest) {
            "Graph in $dir changed since load"
        }
        // The manifest itself may be unchanged while a row-key source was edited in place.
        // Verify every sealed member before a save publishes fields, even to a fresh destination.
        if (verifyContents && fields != null) {
            for ((name, entry) in checkNotNull(original).entries) {
                val path = dir.resolve(name)
                checkGraphIntegrity(Files.isRegularFile(path, NOFOLLOW_LINKS) && GraphManifest.describe(path) == entry) {
                    "Cannot preserve fields from changed graph file $path"
                }
            }
        }
    }

    fun updateExtensions(replacements: Iterable<GraphExtension>, removals: Set<String>) {
        val sealed = requireNotNull(original) { "Graph has no extensions to update" }
        val edited = removals.mapTo(mutableSetOf()) { GraphSections.EXTENSION + it }
        val updates = linkedMapOf<String, GraphExtension>()
        for (extension in replacements) {
            val name = GraphSections.EXTENSION + extension.id
            require(edited.add(name)) { "Duplicate or conflicting extension edit: $name" }
            updates[name] = extension
        }
        require(edited.isNotEmpty() && extensions.keys.containsAll(edited)) { "Expected existing graph extension ids" }
        GraphDirectoryPublication.publish(dir, source = this, edited = edited) { stage ->
            val attributes = sealed.attributes.toMutableMap()
            attributes.remove(GraphManifest.STORAGE_FORMAT) // Recompute when the last extension is removed.
            for (name in edited) attributes.remove(GraphSections.ATTRIBUTE + name)
            val kept = sealed.entries - edited
            for (name in kept.keys) copyFile(name, stage)
            for ((name, extension) in updates) GraphSections.writeExtension(stage, attributes, name, extension)
            val saved = GraphManifest.write(stage, attributes)
            checkGraphIntegrity(saved.entries - edited == kept) { "Graph files changed while updating extensions in $dir" }
        }
    }

    fun copyExtensions(stage: Path, attributes: MutableMap<String, String>) {
        for ((name, section) in extensions) {
            attributes[GraphSections.ATTRIBUTE + name] = "optional ${section.version}"
            copyFile(name, stage)
        }
    }

    private fun copyFile(name: String, stage: Path) {
        val path = dir.resolve(name)
        if (!Files.isRegularFile(path, NOFOLLOW_LINKS)) throw GraphIntegrityException("Missing or unsafe graph file $path")
        Files.newInputStream(path, NOFOLLOW_LINKS).use { Files.copy(it, stage.resolve(name)) }
    }
}

internal interface GraphManifestCarrier {
    var savedOrigin: SavedGraphOrigin?
}
