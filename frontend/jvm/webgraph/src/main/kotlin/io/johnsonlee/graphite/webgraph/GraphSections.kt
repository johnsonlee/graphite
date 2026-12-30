package io.johnsonlee.graphite.webgraph

import java.io.InputStream
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path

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

    fun format(names: Set<String>): String = when {
        names.any { it.startsWith(EXTENSION) } -> "3"
        PARALLEL_FILE in names -> "2"
        else -> "1"
    }

    fun declareNative(attributes: MutableMap<String, String>, names: Set<String>) {
        for (name in native) if (name in names) attributes[ATTRIBUTE + name] = REQUIRED
    }

    fun parse(attributes: Map<String, String>, entries: Map<String, GraphManifest.Entry>): Map<String, GraphManifest.Section> {
        val declarations = attributes.filterKeys { it.startsWith(ATTRIBUTE) }.mapKeys { it.key.removePrefix(ATTRIBUTE) }
        val extensions = entries.keys.filter { it.startsWith(EXTENSION) }
        if (declarations.isEmpty() && extensions.isEmpty()) return emptyMap() // Legacy inventory.
        val expected = native.filterTo(mutableSetOf(), entries::containsKey) + extensions
        checkGraphIntegrity(expected == declarations.keys) {
            "Section declarations disagree with graph entries: " +
                "missing ${expected - declarations.keys}, unexpected ${declarations.keys - expected}"
        }
        return declarations.mapValues { (name, value) ->
            val entry = entries.getValue(name)
            if (name in native) {
                if (value != REQUIRED) throw GraphIntegrityException("Unsupported native section $name: $value")
                GraphManifest.Section(true, 1, entry)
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
            val name = EXTENSION + extension.id
            val version = extension.version
            require(validExtension(name) && version > 0) { "Invalid graph extension $name version $version" }
            require(ATTRIBUTE + name !in attributes) { "Duplicate graph extension $name" }
            attributes[ATTRIBUTE + name] = "optional $version"
            extension.openStream().use { Files.copy(it, stage.resolve(name)) }
        }
        val saved = GraphManifest.write(stage, attributes)
        for ((name, section) in source?.extensions.orEmpty()) {
            if (saved.sections[name] != section) throw GraphIntegrityException("Graph extension $name changed since load")
        }
    }
}

/** Preserve bytes by reference to their sealed identity, without retaining unbounded payloads on the JVM heap. */
internal class SavedGraphOrigin(val dir: Path, manifest: GraphManifest.Manifest) {
    val importHeader = manifest.attributes[GraphManifest.IMPORT_HEADER]
    val extensions = manifest.sections.filterKeys { it.startsWith(GraphSections.EXTENSION) }

    fun copyExtensions(stage: Path, attributes: MutableMap<String, String>) {
        for ((name, section) in extensions) {
            attributes[GraphSections.ATTRIBUTE + name] = "optional ${section.version}"
            val path = dir.resolve(name)
            if (!Files.isRegularFile(path, NOFOLLOW_LINKS)) throw GraphIntegrityException("Missing or unsafe extension $path")
            Files.newInputStream(path, NOFOLLOW_LINKS).use { Files.copy(it, stage.resolve(name)) }
        }
    }
}

internal interface GraphManifestCarrier {
    var savedOrigin: SavedGraphOrigin?
}
