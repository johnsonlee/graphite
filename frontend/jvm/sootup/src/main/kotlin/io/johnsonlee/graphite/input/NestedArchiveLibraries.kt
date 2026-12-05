package io.johnsonlee.graphite.input

import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.ZipEntry
import java.util.zip.ZipFile

/** Coordinates are taken from the source archive's central directory before extraction. */
internal data class ArchiveMember(val path: String, val ordinal: Int, val extracted: Path) {
    val name: String get() = path.substringAfterLast('/')
}

/** Resolve selected libraries using the same filename filter as the legacy projection. */
internal class NestedArchiveLibraries(
    private val matchesLibraryFilter: (String) -> Boolean,
    private val jarInScope: (Path, String) -> Boolean,
    private val log: (String) -> Unit
) {
    fun springBoot(zip: ZipFile, tempDir: Path, artifactOrder: List<String>): List<ArchiveMember> {
        val rank = artifactOrder.withIndex().associate { (index, path) -> path to index }
        return libraries(zip, tempDir, JavaArchiveLayout.BOOT_INF_LIB)
            .sortedBy { rank[it.path] ?: rank[it.name] ?: Int.MAX_VALUE }
    }

    fun war(zip: ZipFile, tempDir: Path): List<ArchiveMember> = libraries(zip, tempDir, JavaArchiveLayout.WEB_INF_LIB)

    fun libraries(zip: ZipFile, tempDir: Path, prefix: String): List<ArchiveMember> {
        val jars = zip.entries().asSequence().withIndex().filter { (_, entry) ->
            !entry.isDirectory && entry.name.startsWith(prefix) && entry.name.endsWith(JavaArchiveLayout.JAR_EXTENSION)
        }.toList()
        val filtered = jars.filter { (_, entry) -> matchesLibraryFilter(entry.name.substringAfterLast('/')) }
        requireUniqueMemberNames(filtered.asSequence().map { it.value.name })
        val selected = filtered.mapNotNull { (ordinal, entry) ->
            val member = extract(zip, tempDir, ordinal, entry)
            if (jarInScope(member.extracted, member.name)) {
                member
            } else {
                Files.delete(member.extracted)
                null
            }
        }
        if (prefix == JavaArchiveLayout.WEB_INF_LIB) {
            log("Found ${jars.size} JARs in $prefix")
            selected.forEach { log("  + Loading JAR: ${it.name}") }
            log("Loaded ${selected.size} JARs (skipped: ${jars.size - filtered.size} by filter, " +
                "${filtered.size - selected.size} by package)")
        }
        return selected
    }

    companion object {
        fun extract(zip: ZipFile, tempDir: Path, ordinal: Int, entry: ZipEntry): ArchiveMember {
            val target = Files.createDirectories(tempDir.resolve("member-$ordinal")).resolve("content.jar")
            zip.getInputStream(entry).use { Files.copy(it, target) }
            return ArchiveMember(entry.name, ordinal, target)
        }
    }
}

/** ZipFile opens a cached entry by name, so duplicate names cannot establish which bytes an ordinal identifies. */
internal fun requireUniqueMemberNames(names: Sequence<String>) {
    val seen = HashSet<String>()
    names.forEach { name -> require(seen.add(name)) { "Ambiguous duplicate ZIP member: $name" } }
}
