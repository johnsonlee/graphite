package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.input.ArchiveResourceAccessor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.webgraph.GraphStore
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import java.nio.file.Files
import java.nio.file.Path
import java.nio.charset.StandardCharsets
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

class JvmArtifactInputsTest {
    @Test
    fun equalHashedBytesRetainDistinctFileAndDirectoryIdentities() {
        val root = Files.createTempDirectory("graphite-content-domain")
        try {
            val tree = Files.createDirectory(root.resolve("tree"))
            Files.writeString(tree.resolve("a"), "x")
            val file = Files.write(root.resolve("raw"), byteArrayOf(97, 0, 49, 0, 120))
            GraphStore.newFactSession().use { session ->
                session.declare(JvmArtifacts.content)
                val inputs = JvmArtifactInputs(session, tree)
                val raw = inputs.content(file)
                assertEquals(inputs.primary.digest, raw.digest)
                assertNotEquals(inputs.record(inputs.primary), inputs.record(raw))
                assertEquals(inputs.record(raw), inputs.record(inputs.content(file)))
            }
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun aarPackageSelectionAndResourcesOnlyArchivesKeepTheirActualInventory() {
        val root = Files.createTempDirectory("graphite-aar-library")
        val classes = buildJarFromClasses(findTestClassesDir(), "sample/simple/")
        try {
            for (mode in listOf("selected", "resourcesOnly", "invalid", "invalidLibrary")) {
                val path = root.resolve("$mode.aar")
                writeAar(path, classes, mode)
                checkAar(path, root.resolve(mode), mode)
            }
        } finally {
            Files.deleteIfExists(classes)
            root.toFile().deleteRecursively()
        }
    }

    private fun checkAar(path: Path, saved: Path, mode: String) {
        ArchiveResourceAccessor.create(path).use {
            assertEquals("asset", it.open("res/raw/test.txt").bufferedReader().use { stream -> stream.readText() })
        }
        val loader = JavaProjectLoader(LoaderConfig(includeLibraries = true, includePackages = listOf("sample.simple")))
        assertTrue(loader.canLoad(path))
        GraphStore.newFactSession().use { session ->
            if (mode.startsWith("invalid")) {
                assertFailsWith<java.util.zip.ZipException> { loader.loadFacts(path, session) }
                return@use
            }
            GraphStore.save(loader.loadFacts(path, session), session, saved)
            GraphStore.openDataset(saved).use { snapshot ->
                val facts = assertNotNull(snapshot.facts)
                val inputs = facts.records(JvmArtifacts.origin.id).toList()
                val expected = if (mode == "selected") listOf("classes.jar", "libs/shared.jar") else emptyList()
                assertEquals(expected.map(FactValue::Text), inputs.map { it.roles["member_path"] })
                assertTrue(facts.records(JvmDeclarations.clazz.id).any() == expected.isNotEmpty())
                assertEquals("asset", snapshot.graph.resources.open("res/raw/test.txt").bufferedReader().use { it.readText() })
            }
        }
    }

    @Test
    fun identicalZipMemberNamesAreRejectedBeforePublishingTheirBytes() {
        val root = Files.createTempDirectory("graphite-ambiguous-members")
        try {
            val path = root.resolve("ambiguous.war")
            val one = "WEB-INF/lib/same1.jar"
            val two = "WEB-INF/lib/same2.jar"
            ZipOutputStream(Files.newOutputStream(path)).use { zip ->
                for (entry in listOf(one, two)) {
                    zip.putNextEntry(ZipEntry(entry))
                    zip.write(entry.toByteArray())
                    zip.closeEntry()
                }
            }
            // ZIP permits duplicate names. ZipOutputStream requires unique names when writing.
            val encoding = StandardCharsets.ISO_8859_1
            Files.write(path, Files.readString(path, encoding).replace(two, one).toByteArray(encoding))
            val output = root.resolve("saved")
            val loader = JavaProjectLoader(LoaderConfig(includeLibraries = true))
            GraphStore.newFactSession().use { session ->
                val failure = assertFailsWith<IllegalArgumentException> {
                    GraphStore.save(loader.loadFacts(path, session), session, output)
                }
                assertTrue(failure.message.orEmpty().contains(one))
                assertTrue(Files.notExists(output))
            }
            assertFailsWith<IllegalArgumentException> { ArchiveResourceAccessor.create(path) }
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun failedBuilderReleasesItsExtractedArchiveGeneration() {
        val root = Files.createTempDirectory("graphite-failed-aar")
        val classes = buildJarFromClasses(findTestClassesDir(), "sample/simple/")
        var extracted: Path? = null
        try {
            val path = root.resolve("sample.aar")
            writeAar(path, classes, "selected")
            val existing = aarDirectories()
            val loader = JavaProjectLoader(LoaderConfig()) {
                extracted = (aarDirectories() - existing).single { candidate ->
                    val member = candidate.resolve("member-1/content.jar")
                    Files.isRegularFile(member) && Files.mismatch(member, classes) == -1L
                }
                error("builder unavailable")
            }
            assertEquals("builder unavailable", assertFailsWith<IllegalStateException> { loader.load(path) }.message)
            assertTrue(Files.notExists(assertNotNull(extracted)))
        } finally {
            Files.deleteIfExists(classes)
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun returnedGraphKeepsResourcesThroughSaveAndReleasesThemOnClose() {
        val root = Files.createTempDirectory("graphite-aar-ownership")
        val classes = buildJarFromClasses(findTestClassesDir(), "sample/simple/")
        try {
            val path = root.resolve("sample.aar")
            writeAar(path, classes, "selected")
            for (mmap in listOf(false, true)) {
                val saved = root.resolve("saved-$mmap")
                val existing = aarDirectories()
                val graph = JavaProjectLoader(LoaderConfig(), mmap).load(path)
                val owner = (aarDirectories() - existing).single { Files.isRegularFile(it.resolve("member-1/content.jar")) }
                val borrower = DefaultGraph.Builder().setResources(graph.resources).build() as java.io.Closeable
                borrower.close()
                (graph as java.io.Closeable).use {
                    GraphStore.save(graph, saved)
                    assertEquals("asset", graph.resources.open("res/raw/test.txt").bufferedReader().use { it.readText() })
                }
                graph.close()
                assertTrue(Files.notExists(owner))
                GraphStore.openDataset(saved).use { snapshot ->
                    GraphStore.save(snapshot.graph, saved)
                    assertEquals("asset", snapshot.graph.resources.open("res/raw/test.txt").bufferedReader().use { it.readText() })
                }
            }
        } finally {
            Files.deleteIfExists(classes)
            root.toFile().deleteRecursively()
        }
    }

    private fun aarDirectories(): Set<Path> = Files.list(Path.of(System.getProperty("java.io.tmpdir"))).use { paths ->
        paths.filter { it.fileName.toString().startsWith("graphite-aar") }.toList().toSet()
    }

    private fun writeAar(path: Path, classes: Path, mode: String) {
        ZipOutputStream(Files.newOutputStream(path)).use { zip ->
            zip.putNextEntry(ZipEntry("res/raw/test.txt"))
            zip.write("asset".toByteArray())
            zip.closeEntry()
            if (mode == "selected") {
                for (name in listOf("classes.jar", "libs/shared.jar")) {
                    zip.putNextEntry(ZipEntry(name))
                    Files.copy(classes, zip)
                    zip.closeEntry()
                }
            } else if (mode == "invalidLibrary") {
                zip.putNextEntry(ZipEntry("classes.jar"))
                Files.copy(classes, zip)
                zip.closeEntry()
                zip.putNextEntry(ZipEntry("libs/broken.jar"))
                zip.write(byteArrayOf(1))
                zip.closeEntry()
            } else if (mode == "invalid") {
                zip.putNextEntry(ZipEntry("classes.jar"))
                zip.write(byteArrayOf(1))
                zip.closeEntry()
            }
        }
    }
}
