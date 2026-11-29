package io.johnsonlee.graphite.input

import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphOwnedResources
import java.io.Closeable
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.ZipFile
import kotlin.io.path.extension
import kotlin.io.path.isDirectory
import kotlin.io.path.isRegularFile

private const val GLOBSTAR_SLASH_LENGTH = 3
private const val GLOBSTAR_LENGTH = 2

/**
 * [ResourceAccessor] that supports directories, JARs, Spring Boot fat JARs, WARs, AARs, and APKs.
 *
 * Selected nested JARs can also contribute resources.
 */
class ArchiveResourceAccessor private constructor(
    private val sources: List<ResourceSource>,
    private val closers: List<Closeable> = emptyList(),
    private val tempDirs: List<Path> = emptyList(),
    internal val sourcePath: Path? = null,
    internal val dexApi: Int? = null
) : ResourceAccessor, Closeable, GraphOwnedResources {
    private var owner: Graph? = null
    private var closed = false

    internal fun transferTo(graph: Graph) { owner = graph }

    override fun closeFor(graph: Graph) {
        if (owner === graph) close()
    }


    @Synchronized
    override fun close() {
        if (closed) return
        closed = true
        owner = null
        closers.asReversed().forEach {
            try {
                it.close()
            } catch (_: Exception) {
            }
        }
        tempDirs.forEach { it.toFile().deleteRecursively() }
    }

    override fun list(pattern: String): Sequence<ResourceEntry> {
        val regex = globToRegex(pattern)
        return sources.asSequence().flatMap { source ->
            source.entries().filter { regex.matches(it.path) }
        }
    }

    private fun globToRegex(pattern: String): Regex {
        val expr = buildString {
            var i = 0
            val p = pattern
            while (i < p.length) {
                when {
                    p.startsWith("**/", i) -> { append("(.+/)?"); i += GLOBSTAR_SLASH_LENGTH }
                    p.startsWith("**", i) -> { append(".*"); i += GLOBSTAR_LENGTH }
                    p[i] == '*' -> { append("[^/]*"); i++ }
                    p[i] == '.' -> { append("\\."); i++ }
                    else -> { append(p[i]); i++ }
                }
            }
        }
        return Regex("^$expr$")
    }

    override fun open(path: String): InputStream =
        sources.firstNotNullOfOrNull { it.read(path) }
            ?: throw IOException("Resource not found: $path")

    companion object {
        /**
         * Create a ResourceAccessor for the given path.
         *
         * The returned accessor should be [closed][close] when no longer needed
         * to clean up any temporary files extracted from nested JARs.
         */
        fun create(path: Path, dexApi: Int? = null): ArchiveResourceAccessor =
            create(path, dexApi, null, null)

        internal fun create(
            path: Path, dexApi: Int?, aarMembers: List<Pair<String, Path>>?, extractionDirectory: Path?
        ): ArchiveResourceAccessor {
            val sources = mutableListOf<ResourceSource>()
            val closers = mutableListOf<Closeable>()
            val tempDirs = listOfNotNull(extractionDirectory).toMutableList()
            val accessor = ArchiveResourceAccessor(sources, closers, tempDirs, path, dexApi)
            var complete = false
            try {
                when {
                    path.isDirectory() -> {
                        sources.add(DirectorySource(path))
                        collectDirectoryJars(path).appendTo(sources, closers)
                    }
                    path.extension.lowercase() in listOf("jar", "apk") -> {
                        val zip = ZipFile(path.toFile())
                        val hasBootInf = zip.getEntry(JavaArchiveLayout.BOOT_INF_CLASSES) != null
                        if (hasBootInf) {
                            // Spring Boot fat JAR
                            sources.addManaged(
                                NestedJarSource(zip, JavaArchiveLayout.BOOT_INF_CLASSES, JavaArchiveLayout.BOOT_INF_CLASSES),
                                zip,
                                closers
                            )
                            addNestedJars(zip, JavaArchiveLayout.BOOT_INF_LIB, sources, closers, tempDirs)
                        } else {
                            sources.addManaged(ZipSource(zip, path.fileName.toString()), zip, closers)
                        }
                    }
                    path.extension.equals("aar", ignoreCase = true) -> {
                        val zip = ZipFile(path.toFile())
                        sources.addManaged(ZipSource(zip, path.fileName.toString()), zip, closers)
                        if (aarMembers == null) {
                            addNestedJars(zip, "", sources, closers, tempDirs) { it == "classes.jar" }
                        } else addExtractedMembers(aarMembers, sources, closers)
                    }
                    path.extension.lowercase() == "war" -> {
                        val zip = ZipFile(path.toFile())
                        sources.addManaged(
                            NestedJarSource(zip, JavaArchiveLayout.WEB_INF_CLASSES, JavaArchiveLayout.WEB_INF_CLASSES),
                            zip,
                            closers
                        )
                        addNestedJars(zip, JavaArchiveLayout.WEB_INF_LIB, sources, closers, tempDirs)
                    }
                    // The loader reads a .zip as a plain class archive (never a Spring Boot layout),
                    // so its entries are listed the same way: an archive the build reads but never
                    // listed would report no multi-release copies and no duplicate definitions.
                    path.extension.lowercase() == "zip" -> {
                        val zip = ZipFile(path.toFile())
                        sources.addManaged(ZipSource(zip, path.fileName.toString()), zip, closers)
                    }
                }
                complete = true
                return accessor
            } finally {
                if (!complete) accessor.close()
            }
        }

        private data class ArchiveSourceBundle(
            val sources: List<ResourceSource> = emptyList(),
            val closers: List<Closeable> = emptyList()
        )

        private fun ArchiveSourceBundle.appendTo(
            sources: MutableList<ResourceSource>,
            closers: MutableList<Closeable>
        ) {
            sources.addAll(this.sources)
            closers.addAll(this.closers)
        }

        private fun MutableList<ResourceSource>.addManaged(
            source: ResourceSource,
            closer: Closeable,
            closers: MutableList<Closeable>
        ) {
            add(source)
            closers.add(closer)
        }

        private fun addExtractedMembers(
            members: List<Pair<String, Path>>, sources: MutableList<ResourceSource>, closers: MutableList<Closeable>
        ) {
            members.forEach { (name, path) ->
                val zip = ZipFile(path.toFile())
                sources.addManaged(ZipSource(zip, name), zip, closers)
            }
        }

        private fun collectDirectoryJars(root: Path): ArchiveSourceBundle {
            if (!Files.exists(root)) return ArchiveSourceBundle()
            val sources = mutableListOf<ResourceSource>()
            val closers = mutableListOf<Closeable>()
            Files.walk(root).use { stream ->
                stream.filter { Files.isRegularFile(it) }
                    .filter {
                        when (it.fileName.toString().substringAfterLast('.', "").lowercase()) {
                            "jar", "war", "zip", "apk" -> true
                            else -> false
                        }
                    }
                    .sorted()
                    .forEach { archivePath ->
                        try {
                            val zip = ZipFile(archivePath.toFile())
                            sources.addManaged(
                                ZipSource(zip, root.relativize(archivePath).toString().replace('\\', '/')),
                                zip,
                                closers
                            )
                        } catch (_: Exception) {
                        }
                    }
            }
            return ArchiveSourceBundle(sources = sources, closers = closers)
        }

        private fun addNestedJars(
            zip: ZipFile, libPrefix: String, sources: MutableList<ResourceSource>, closers: MutableList<Closeable>,
            tempDirs: MutableList<Path>, selected: (String) -> Boolean = { true }
        ) {
            val entries = zip.entries().asSequence()
                .filter { it.name.startsWith(libPrefix) && it.name.endsWith(".jar") && !it.isDirectory && selected(it.name) }
                .toList()
            if (entries.isEmpty()) return
            requireUniqueMemberNames(entries.asSequence().map { it.name })

            val tempDir = Files.createTempDirectory("graphite-resources")
            tempDirs.add(tempDir)

            entries.forEachIndexed { index, entry ->
                val jarName = entry.name.substringAfterLast("/")
                val tempFile = tempDir.resolve("$index.jar")
                zip.getInputStream(entry).use { input ->
                    Files.copy(input, tempFile)
                }
                try {
                    val nestedZip = ZipFile(tempFile.toFile())
                    sources.addManaged(ZipSource(nestedZip, jarName), nestedZip, closers)
                } catch (_: java.util.zip.ZipException) {
                    // A malformed optional nested JAR contributes no resources.
                }
            }

        }
    }
}

/**
 * Internal interface for resource sources.
 */
private interface ResourceSource {
    fun entries(): Sequence<ResourceEntry>
    fun read(path: String): InputStream?
}

/**
 * Resources from a filesystem directory.
 */
private class DirectorySource(private val root: Path) : ResourceSource {
    override fun entries(): Sequence<ResourceEntry> {
        if (!Files.exists(root)) return emptySequence()
        return Files.walk(root).use { stream ->
            stream.filter { Files.isRegularFile(it) }
                .filter { !isArchive(it) }
                .map { file ->
                    ResourceEntry(
                        path = root.relativize(file).toString().replace('\\', '/'),
                        source = root.fileName.toString()
                    )
                }
                .toList()
        }.asSequence()
    }

    override fun read(path: String): InputStream? {
        val file = root.resolve(path)
        return if (file.isRegularFile() && !isArchive(file)) Files.newInputStream(file) else null
    }

    private fun isArchive(path: Path): Boolean =
        when (path.fileName.toString().substringAfterLast('.', "").lowercase()) {
            "jar", "war", "zip", "apk" -> true
            else -> false
        }
}

/**
 * Resources from a ZIP/JAR file.
 */
private class ZipSource(
    private val zip: ZipFile,
    private val sourceName: String
) : ResourceSource {
    override fun entries(): Sequence<ResourceEntry> {
        return zip.entries().asSequence()
            .filter { !it.isDirectory }
            .map { entry ->
                ResourceEntry(
                    path = entry.name,
                    source = sourceName
                )
            }
    }

    override fun read(path: String): InputStream? {
        val entry = zip.getEntry(path) ?: return null
        return zip.getInputStream(entry)
    }
}

/**
 * Resources from a prefix within a ZIP, such as [JavaArchiveLayout.BOOT_INF_CLASSES] inside a fat JAR.
 * The prefix is stripped from the returned paths.
 */
private class NestedJarSource(
    private val zip: ZipFile,
    private val prefix: String,
    private val sourceName: String
) : ResourceSource {
    override fun entries(): Sequence<ResourceEntry> {
        return zip.entries().asSequence()
            .filter { it.name.startsWith(prefix) && !it.isDirectory && it.name != prefix }
            .map { entry ->
                ResourceEntry(
                    path = entry.name.removePrefix(prefix),
                    source = sourceName
                )
            }
    }

    override fun read(path: String): InputStream? {
        val entry = zip.getEntry("$prefix$path") ?: return null
        return zip.getInputStream(entry)
    }
}
