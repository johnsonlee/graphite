package io.johnsonlee.graphite.webgraph

import java.io.InputStream
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.util.concurrent.ConcurrentHashMap

/** A verified, read-only view of an existing opaque section. */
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
        source: SavedGraphOrigin?
    ) {
        source?.copyExtensions(stage, attributes)
        val saved = GraphManifest.seal(stage, attributes)
        for ((name, section) in source?.extensions.orEmpty()) {
            if (saved.sections[name] != section) throw GraphIntegrityException("Graph extension $name changed since load")
        }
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
