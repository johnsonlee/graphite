package io.johnsonlee.graphite.webgraph

import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.StandardOpenOption.CREATE
import java.nio.file.StandardOpenOption.TRUNCATE_EXISTING
import java.security.MessageDigest
import java.util.HexFormat
import java.util.Properties

/** A persisted graph that is not the graph its manifest describes: a file is missing, cut short, replaced or of a newer format. */
class GraphIntegrityException(message: String) : IllegalStateException(message) {
    internal constructor(message: String, cause: Throwable) : this(message) {
        initCause(cause)
    }
}

internal inline fun checkGraphIntegrity(valid: Boolean, message: () -> String) {
    if (!valid) throw GraphIntegrityException(message())
}

/**
 * The inventory of a saved graph directory (`graph.manifest`), written last by every writer.
 *
 * It answers three questions no single sidecar could: which files make up the graph (one list, instead of each reader and writer
 * knowing its own subset), which producer wrote them (`@producer`), and whether the bytes on disk are still the ones that were written.
 * The format is the container manifest's (`META-INF/graphite.manifest`): a header line, then `sha256  size  name` per file, with
 * `@key value` attribute lines before the entries. A reader checks every listed file's presence and size at load, which costs one `stat`
 * per file. [readExtension] verifies the requested bytes. [verify] and strict loading (`GRAPHITE_VERIFY_GRAPHS=1` or `true`) hash
 * every file. A directory without a manifest is a graph written before it existed and is read as before.
 *
 * The inventory proves itself complete: its last line, `@seal <sha256>`, is the SHA-256 of every byte before it, and it must list each
 * file every writer produces ([REQUIRED_FILES]). A manifest cut short at a line boundary, down to its header, therefore fails instead of
 * certifying the fewer files it still names.
 */
object GraphManifest {
    const val FILE_NAME = "graph.manifest"
    const val HEADER = "graphite-graph 1"
    const val PRODUCER = "producer"
    const val STORAGE_FORMAT = "storage-format"
    const val SEAL = "seal"

    /**
     * The attribute of an imported graph that holds the portable part of the header of the stream it was imported from
     * ([io.johnsonlee.graphite.ir.ImportSource.portable]): a `Header` message of `ir/graphite_ir.proto`, serialized and
     * Base64-encoded on one line, so every value reads back as the frontend wrote it, line breaks included, with the presence
     * it had. [PRODUCER] stays the writer of the saved files; this is the producer of what was imported. A graph that was not
     * imported has none, and a loaded graph that has one keeps it when it is saved again.
     */
    const val IMPORT_HEADER = "import-header"

    /**
     * The files every graph writer produces; a manifest that does not list them all is not the inventory of a complete graph.
     * Generated from `backend/storage/schema/graph-files.txt`, as the Rust list is.
     */
    val REQUIRED_FILES: List<String> = REQUIRED_GRAPH_FILES

    /** The storage format this reader understands. A manifest naming a later one was written by a newer producer and is refused. */
    const val CURRENT_STORAGE_FORMAT = 3

    private const val ENTRY_SEPARATOR = "  "
    private const val ENTRY_FIELDS = 3
    private const val SHA256_HEX_LENGTH = 64
    private const val READ_BUFFER_BYTES = 1 shl 16

    data class Entry(val size: Long, val sha256: String)

    /** A directory section spans the whole file. The codec version is independent of the file's internal data header. */
    data class Section(val required: Boolean, val version: Int, val entry: Entry) {
        val offset: Long get() = 0L
    }

    class Manifest(val attributes: Map<String, String>, val entries: Map<String, Entry>, val digest: String) {
        val sections: Map<String, Section> = GraphSections.parse(attributes, entries)
        val producer: String?
            get() = attributes[PRODUCER]
        internal var fields: GraphFieldDirectory? = null
            private set

        internal fun bind(dir: Path): Manifest {
            fields = attributes[FIELD_DIRECTORY]?.let { GraphFieldDirectory.read(dir, it) }
            return this
        }
    }

    /** `graphite-jvm <version>` of the writer in this class path. */
    val producer: String by lazy { "graphite-jvm ${producerVersion()}" }

    internal fun producerVersion(resource: String = "producer.properties"): String {
        val properties = Properties()
        GraphManifest::class.java.getResourceAsStream(resource)?.use(properties::load)
        return properties.getProperty("version")?.takeIf { it.isNotBlank() && !it.startsWith("\${") } ?: "unknown"
    }

    /** Writes the manifest of every regular file in [dir]; the files must be complete. Returns the manifest written. */
    fun write(dir: Path, attributes: Map<String, String> = emptyMap()): Manifest {
        checkGraphIntegrity(attributes.keys.none { it.startsWith(GraphSections.ATTRIBUTE + GraphSections.EXTENSION) }) {
            "Cannot create or update opaque sections"
        }
        return seal(dir, attributes)
    }

    internal fun seal(dir: Path, attributes: Map<String, String>): Manifest {
        val names = Files.list(dir).use { paths -> paths.filter(Files::isRegularFile).map { it.fileName.toString() }.toList() }
        val previous = if (FILE_NAME in names) read(dir) else null
        checkGraphIntegrity(previous?.sections.orEmpty().keys.none { it.startsWith(GraphSections.EXTENSION) }) {
            "Cannot replace a manifest with opaque sections"
        }
        val entries = names.filter { it != FILE_NAME }.sorted().associateWith { name ->
            describe(dir.resolve(name), unmarked = name == GraphStore.NODE_DATA_FILE && FIELD_DIRECTORY !in attributes)
        }
        // Fields may refer to rows in any original member. Adding a section is safe, rebinding those rows is not.
        if (previous?.fields != null) {
            val sameDirectory = previous.attributes[FIELD_DIRECTORY] == attributes[FIELD_DIRECTORY]
            val sameMembers = previous.entries.all { (name, entry) -> entries[name] == entry }
            checkGraphIntegrity(sameDirectory && sameMembers) {
                "Cannot rebind existing graph fields to changed files in $dir"
            }
        }
        val all = linkedMapOf(PRODUCER to producer, STORAGE_FORMAT to GraphSections.format(entries.keys, attributes))
        GraphSections.declareNative(all, entries.keys)
        all.putAll(attributes)
        val bytes = render(all, entries).toByteArray(Charsets.UTF_8)
        val path = dir.resolve(FILE_NAME)
        val manifest = parse(bytes, path.toString()).bind(dir)
        manifest.fields?.verify()
        GraphSections.checkFiles(dir, manifest)
        Files.write(path, bytes, CREATE, TRUNCATE_EXISTING, NOFOLLOW_LINKS)
        return manifest
    }

    /** The manifest of [dir], or null for a graph written before manifests existed. */
    fun read(dir: Path): Manifest? = readDeclarations(dir)?.bind(dir)

    /** Read declarations only, without opening any graph payload. */
    internal fun readDeclarations(dir: Path): Manifest? {
        val path = dir.resolve(FILE_NAME)
        checkGraphIntegrity(!Files.isSymbolicLink(path)) { "$path: refusing linked manifest" }
        if (!Files.isRegularFile(path)) return null
        val bytes = Files.readAllBytes(path)
        return parse(bytes, path.toString())
    }

    /**
     * Read one optional extension into memory, checking its exact bytes. Inspect the version before decoding.
     * Retain the result to open repeatable streams over the verified snapshot without reading the directory again.
     */
    fun readExtension(dir: Path, id: String): GraphExtension? {
        val name = GraphSections.EXTENSION + id
        require(GraphSections.validExtension(name)) { "Invalid graph extension id $id" }
        val manifest = read(dir)
        GraphSections.checkFiles(dir, manifest)
        val section = manifest?.sections?.get(name) ?: return null
        val path = dir.resolve(name)
        val entry = section.entry
        checkGraphIntegrity(Files.isRegularFile(path, NOFOLLOW_LINKS) && Files.size(path) == entry.size) {
            "$path: missing or incorrect extension size"
        }
        require(entry.size < Int.MAX_VALUE) { "$name is too large to read into an array" }
        val bytes = Files.newInputStream(path, NOFOLLOW_LINKS).use { it.readNBytes(entry.size.toInt()) }
        checkGraphIntegrity(bytes.size.toLong() == entry.size && sha256Hex(bytes) == entry.sha256) {
            "$path: extension digest mismatch"
        }
        return object : GraphExtension {
            override val id = id
            override val version = section.version
            override fun openStream() = bytes.inputStream()
        }
    }

    internal fun parse(bytes: ByteArray, origin: String): Manifest {
        val lines = unseal(String(bytes, Charsets.UTF_8), origin).lines()
        if (lines.firstOrNull() != HEADER) throw GraphIntegrityException("$origin: does not start with \"$HEADER\"")
        val attributes = linkedMapOf<String, String>()
        val entries = linkedMapOf<String, Entry>()
        for (line in lines.drop(1).filter(String::isNotBlank)) {
            if (line.startsWith("@")) {
                val attribute = line.substring(1)
                val key = attribute.substringBefore(' ')
                checkGraphIntegrity(key.isNotEmpty() && key != SEAL && key !in attributes) {
                    "$origin: invalid or duplicate attribute @$key"
                }
                attributes[key] = attribute.substringAfter(' ', "")
            } else {
                val (name, entry) = entry(line, origin)
                checkGraphIntegrity(name !in entries) { "$origin: duplicate entry $name" }
                entries[name] = entry
            }
        }
        checkFormat(attributes, origin, entries.keys)
        val missing = REQUIRED_FILES.filterNot(entries::containsKey)
        if (missing.isNotEmpty()) {
            throw GraphIntegrityException("$origin: does not list ${missing.joinToString()}; it is not the inventory of a complete graph")
        }
        return Manifest(attributes, entries, sha256Hex(bytes))
    }

    /** The manifest text before its seal line, once the seal proves it whole. */
    private fun unseal(text: String, origin: String): String {
        // The last line, without its newline; a text that does not end in one has no complete last line.
        val start = if (text.endsWith('\n')) text.lastIndexOf('\n', text.length - 2) + 1 else text.length
        val last = text.substring(start).removeSuffix("\n")
        if (!last.startsWith("@$SEAL ")) throw GraphIntegrityException("$origin: has no $SEAL line; the inventory was cut short or edited")
        val body = text.substring(0, start)
        if (sha256Hex(body.toByteArray(Charsets.UTF_8)) != last.removePrefix("@$SEAL ")) {
            throw GraphIntegrityException("$origin: the $SEAL does not match the inventory; it was edited after the save")
        }
        return body
    }

    internal fun entry(line: String, origin: String): Pair<String, Entry> {
        val parts = line.split(ENTRY_SEPARATOR, limit = ENTRY_FIELDS)
        val sha = parts[0].takeIf { it.length == SHA256_HEX_LENGTH && it.all { c -> c in '0'..'9' || c in 'a'..'f' } }
        val size = parts.getOrNull(1)?.toLongOrNull()?.takeIf { it >= 0 }
        val name = parts.getOrNull(2)?.takeUnless { it.isEmpty() || it == "." || it == ".." || '/' in it || '\\' in it || '\u0000' in it }
        if (sha == null || size == null || name == null) throw GraphIntegrityException("$origin: malformed line \"$line\"")
        return name to Entry(size, sha)
    }

    /** A manifest naming a later storage format was written by a newer producer: refused by name rather than misread. */
    private fun checkFormat(attributes: Map<String, String>, origin: String, names: Set<String>) {
        attributes[FIELD_DIRECTORY]?.let { sha ->
            checkGraphIntegrity(sha.length == SHA256_HEX_LENGTH && sha.all { it in '0'..'9' || it in 'a'..'f' }) {
                "$origin: invalid field directory digest"
            }
        }
        val raw = attributes[STORAGE_FORMAT] ?: "1"
        val format = raw.toIntOrNull()
        if (format != null && format > CURRENT_STORAGE_FORMAT) {
            throw GraphIntegrityException(
                "$origin: storage format $format was written by ${attributes[PRODUCER] ?: "an unknown producer"}; " +
                    "this reader supports format $CURRENT_STORAGE_FORMAT")
        }
        if (raw != GraphSections.format(names, attributes)) {
            throw GraphIntegrityException("$origin: storage format $raw disagrees with graph entries")
        }
    }

    /**
     * Checks that every file the manifest lists is present with its listed size. Cheap enough for every load; returns the manifest, or
     * null for a legacy directory.
     */
    fun checkSizes(dir: Path): Manifest? {
        val manifest = read(dir)
        GraphSections.checkFiles(dir, manifest)
        if (manifest == null) return null
        val strict = System.getenv("GRAPHITE_VERIFY_GRAPHS").let { it == "1" || it.equals("true", ignoreCase = true) }
        for ((name, entry) in manifest.entries) {
            val path = dir.resolve(name)
            if (!Files.isRegularFile(path)) throw GraphIntegrityException("$path: listed in $FILE_NAME but missing")
            val size = Files.size(path)
            if (size != entry.size) {
                throw GraphIntegrityException("$path: $size bytes, but $FILE_NAME lists ${entry.size}; the graph was modified or cut short")
            }
            if (strict) checkGraphIntegrity(describe(path) == entry) { "$path: digest mismatch" }
        }
        if (strict) manifest.fields?.verify() else manifest.fields?.checkOffsets()
        return manifest
    }

    /** Hashes every listed file and returns one message per file that does not match; empty when the graph is intact. */
    fun verify(dir: Path): List<String> = try {
        val manifest = read(dir)
        GraphSections.checkFiles(dir, manifest)
        manifest?.fields?.verify()
        manifest?.entries?.mapNotNull { (name, entry) ->
            val path = dir.resolve(name)
            when {
                !Files.isRegularFile(path, NOFOLLOW_LINKS) -> "$name: missing"
                else -> {
                    val actual = describe(path, unmarked = name == GraphStore.NODE_DATA_FILE && manifest.fields == null)
                    if (actual == entry) null else "$name: expected ${entry.size} bytes sha256 ${entry.sha256}, " +
                        "found ${actual.size} bytes sha256 ${actual.sha256}"
                }
            }
        } ?: listOf("${dir.resolve(FILE_NAME)}: missing; nothing to verify the graph against")
    } catch (damaged: GraphIntegrityException) {
        listOf(damaged.message.orEmpty())
    }

    /** Whether [name] is a file the manifest of [dir] seals; a sealed file must not be rewritten in place. */
    internal fun seals(dir: Path, name: String): Boolean = read(dir)?.entries?.containsKey(name) == true

    /** The identity of the graph in [dir] for files derived from it after the save: the manifest digest, or null for a legacy graph. */
    internal fun identity(dir: Path): String? = read(dir)?.digest

    internal fun render(attributes: Map<String, String>, entries: Map<String, Entry>): String {
        val body = buildString {
            append(HEADER).append('\n')
            for ((key, value) in attributes) append('@').append(key).append(' ').append(value).append('\n')
            for ((name, entry) in entries) {
                append(entry.sha256).append(ENTRY_SEPARATOR).append(entry.size).append(ENTRY_SEPARATOR).append(name).append('\n')
            }
        }
        return "$body@$SEAL ${sha256Hex(body.toByteArray(Charsets.UTF_8))}\n"
    }

    internal fun describe(path: Path, limit: Long = Long.MAX_VALUE, unmarked: Boolean = false): Entry {
        val digest = MessageDigest.getInstance("SHA-256")
        var size = 0L
        Files.newInputStream(path, NOFOLLOW_LINKS).use { input ->
            val buffer = ByteArray(READ_BUFFER_BYTES)
            while (size < limit) {
                val read = input.read(buffer, 0, minOf(limit - size, buffer.size.toLong()).toInt())
                if (read < 0) break
                // Check the version byte in the existing digest pass. An ordinary save never reopens the file.
                if (unmarked && size < Int.SIZE_BYTES && size + read >= Int.SIZE_BYTES) {
                    val version = buffer[Int.SIZE_BYTES - 1 - size.toInt()].toInt()
                    checkGraphIntegrity(version and FIELD_MARKER == 0) { "Missing field directory declaration for $path" }
                }
                digest.update(buffer, 0, read)
                size += read
            }
        }
        return Entry(size, HexFormat.of().formatHex(digest.digest()))
    }

    private fun sha256Hex(bytes: ByteArray): String = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes))
}
