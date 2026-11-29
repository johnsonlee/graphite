package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.input.ArchiveResourceAccessor
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.webgraph.GraphStore
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import java.nio.file.Files
import java.nio.file.Path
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
            for (mode in listOf("selected", "resourcesOnly", "invalid")) {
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
            if (mode == "invalid") {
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
            } else if (mode == "invalid") {
                zip.putNextEntry(ZipEntry("classes.jar"))
                zip.write(byteArrayOf(1))
                zip.closeEntry()
            }
        }
    }
}
