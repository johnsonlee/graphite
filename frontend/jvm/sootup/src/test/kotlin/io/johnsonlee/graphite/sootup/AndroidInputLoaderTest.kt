package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.ArtifactRole
import io.johnsonlee.graphite.graph.nodes
import io.johnsonlee.graphite.input.ArchiveResourceAccessor
import io.johnsonlee.graphite.input.DependencyBodyScope
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.sootup.testfixture.minimalAndroidSdk
import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.ZipEntry
import java.util.zip.ZipFile
import java.util.zip.ZipOutputStream
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class AndroidInputLoaderTest {
    private val root = Files.createTempDirectory("graphite-android-input")
    private val appClass = "sample.simple.SimpleService"
    private val helperClass = "sample.generics.GenericFieldService"
    private val helper = "helper.jar"

    @AfterTest
    fun cleanUp() {
        root.toFile().deleteRecursively()
    }

    @Test
    fun `AAR reads application bytecode and outer resources with the original archive as their source`() {
        val input = aar(
            "classes.jar" to jar("sample/simple/"),
            "libs/$helper" to jar("sample/generics/"),
            "res/raw/message.txt" to "example".toByteArray()
        )
        val loader = JavaProjectLoader(LoaderConfig(), useMmapBuilder = false)
        assertTrue(loader.canLoad(input))
        assertNull(androidPlatformJar(input, LoaderConfig(includeLibraries = true)))
        val graph = loader.load(input)
        val accessor = graph.resources as ArchiveResourceAccessor
        val extracted = accessor.aarRoots.values.map { it.fileSystem }
        accessor.use { resources ->
            val evidence = assertNotNull(graph.analysisCompleteness())
            assertEquals(mapOf("sample.aar" to ArtifactRole.APPLICATION), evidence.artifacts.mapValues { it.value.role })
            assertEquals("sample.aar", evidence.classes.getValue(appClass).origin)
            assertEquals(AnalysisStatus.ANALYZED, evidence.classStatus(appClass))
            assertEquals(AnalysisStatus.EXTERNAL, evidence.classStatus(helperClass))
            assertTrue(graph.nodes<CallSiteNode>().any {
                it.caller.declaringClass.className == appClass && it.caller.name == "processItem" &&
                    it.callee.declaringClass.className == "java.lang.String" && it.callee.name == "toUpperCase"
            })
            assertFalse(graph.nodes<FieldNode>().any { it.descriptor.declaringClass.className == helperClass })
            val resource = resources.list("res/raw/*").single()
            assertEquals("sample.aar", resource.source)
            assertEquals("example", resources.open(resource.path).bufferedReader().use { it.readText() })
            assertEquals("sample.aar", resources.list("sample/simple/SimpleService.class").single().source)
        }
        assertTrue(extracted.all { !it.isOpen })
    }

    @Test
    fun `AAR library body analysis respects artifact filters and preserves dependency attribution`() {
        val input = aar(
            "classes.jar" to jar("sample/simple/"),
            "libs/$helper" to jar("sample/generics/"),
            "assets/other.jar" to jar("sample/controlflow/")
        )
        val config = LoaderConfig(
            includePackages = listOf("sample.simple"),
            includeLibraries = true,
            dependencyBodies = DependencyBodyScope.Declared(artifacts = listOf("help*.jar"))
        )
        val graph = JavaProjectLoader(config, useMmapBuilder = false).load(input)
        (graph.resources as ArchiveResourceAccessor).use {
            val evidence = assertNotNull(graph.analysisCompleteness())
            assertEquals(
                mapOf("sample.aar" to ArtifactRole.APPLICATION, helper to ArtifactRole.LIBRARY),
                evidence.artifacts.mapValues { it.value.role }
            )
            assertEquals(helper, evidence.classes.getValue(helperClass).origin)
            assertEquals(AnalysisStatus.ANALYZED, evidence.classStatus(helperClass))
            assertTrue(graph.nodes<FieldNode>().any {
                it.descriptor.declaringClass.className == helperClass && it.descriptor.name == "users"
            })
        }
        val filtered = JavaProjectLoader(config.copy(libraryFilters = listOf("other-*")), useMmapBuilder = false).load(input)
        (filtered.resources as ArchiveResourceAccessor).use {
            assertEquals(AnalysisStatus.EXTERNAL, assertNotNull(filtered.analysisCompleteness()).classStatus(helperClass))
        }
    }

    @Test
    fun `missing or empty AAR code is reported instead of saving a graph with no application classes`() {
        val loader = JavaProjectLoader(LoaderConfig(), useMmapBuilder = false)
        val missing = aar("libs/$helper" to jar("sample/simple/"))
        val failure = assertFailsWith<IllegalArgumentException> { loader.load(missing) }
        assertTrue(failure.message.orEmpty().contains("root classes.jar"))
        val empty = aar("classes.jar" to jar("sample/missing/"))
        val noClasses = assertFailsWith<IllegalArgumentException> { loader.load(empty) }
        assertTrue(noClasses.message.orEmpty().contains("no readable classes"))
    }

    @Test
    fun `bare DEX reads the original bytes with no siblings and the highest complete Android platform`() {
        val apk = Path.of(requireNotNull(System.getProperty("frontend.correctness.android")))
        val bytes = ZipFile(apk.toFile()).use { zip -> zip.getInputStream(zip.getEntry("classes.dex")).use { it.readBytes() } }
        val dex = Files.write(root.resolve("standalone.dex"), bytes)
        Files.writeString(root.resolve("classes2.dex"), "ignored")
        val lower = Files.createDirectories(root.resolve("platforms/android-19"))
        val higher = Files.createDirectories(root.resolve("platforms/android-21"))
        Files.createDirectories(root.resolve("platforms/android-33"))
        Files.write(lower.resolve("android.jar"), jar("sample/missing/"))
        val platform = Files.write(higher.resolve("android.jar"), jar("sample/simple/"))
        val config = LoaderConfig(androidSdk = root, includeLibraries = true, includePackages = listOf("fixture.frontend.android"))
        assertEquals(platform, androidPlatformJar(dex, config))
        assertNull(androidPlatformJar(dex, config.copy(includeLibraries = false)))
        val loader = JavaProjectLoader(config, useMmapBuilder = false)
        assertTrue(loader.canLoad(dex))
        val graph = loader.load(dex)
        (graph.resources as ArchiveResourceAccessor).use { resources ->
            val evidence = assertNotNull(graph.analysisCompleteness())
            val owner = "fixture.frontend.android.RegisterReuse"
            assertEquals("standalone.dex", evidence.classes.getValue(owner).origin)
            assertEquals(ArtifactRole.APPLICATION, evidence.artifacts.getValue("standalone.dex").role)
            assertEquals(ArtifactRole.PLATFORM, evidence.artifacts.getValue("android-21/android.jar").role)
            assertEquals("android-21/android.jar", evidence.classes.getValue(appClass).origin)
            assertEquals(2, graph.nodes<CallSiteNode>().count {
                it.caller.declaringClass.className == owner && it.caller.name == "pair" &&
                    it.callee.declaringClass.className == "java.lang.Runnable" && it.callee.name == "run"
            })
            assertEquals("standalone.dex", resources.list("**").single().path)
            assertContentEquals(bytes, resources.open("standalone.dex").use { it.readBytes() })
        }
    }

    @Test
    fun `a ZIP renamed to DEX fails bytecode validation`() {
        val dex = Files.write(root.resolve("invalid.dex"), jar("sample/simple/"))
        val sdk = minimalAndroidSdk("invalid-dex-sdk", apiLevel = 21)
        try {
            val loader = JavaProjectLoader(LoaderConfig(androidSdk = sdk), useMmapBuilder = false)
            val error = assertFails { loader.load(dex) }
            assertTrue(error.message.orEmpty().contains("dex", ignoreCase = true), error.toString())
        } finally {
            sdk.toFile().deleteRecursively()
        }
    }

    private fun jar(prefix: String): ByteArray {
        val source = buildJarFromClasses(findTestClassesDir(), prefix)
        return try {
            Files.readAllBytes(source)
        } finally {
            Files.deleteIfExists(source)
        }
    }

    private fun aar(vararg entries: Pair<String, ByteArray>): Path {
        val path = root.resolve("sample.aar")
        ZipOutputStream(Files.newOutputStream(path)).use { out ->
            entries.forEach { (name, bytes) ->
                out.putNextEntry(ZipEntry(name))
                out.write(bytes)
                out.closeEntry()
            }
        }
        return path
    }
}
