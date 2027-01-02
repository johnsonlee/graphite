package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.ArtifactRole
import io.johnsonlee.graphite.graph.nodes
import io.johnsonlee.graphite.input.ArchiveResourceAccessor
import io.johnsonlee.graphite.input.DependencyBodyScope
import io.johnsonlee.graphite.input.LoaderConfig
import org.jf.dexlib2.Opcodes
import org.jf.dexlib2.dexbacked.DexBackedDexFile
import org.jf.dexlib2.dexbacked.raw.HeaderItem
import org.jf.dexlib2.immutable.ImmutableDexFile
import org.jf.dexlib2.writer.io.MemoryDataStore
import org.jf.dexlib2.writer.pool.DexPool
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.ZipEntry
import java.util.zip.ZipFile
import java.util.zip.ZipOutputStream
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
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
            "assets/other.jar" to jar("sample/controlflow/"),
            "libs/nested/other.jar" to jar("sample/controlflow/")
        )
        val config = LoaderConfig(
            includePackages = listOf("sample.simple"),
            includeLibraries = true,
            dependencyBodies = DependencyBodyScope.Declared(artifacts = listOf("help*.jar"))
        )
        val graph = JavaProjectLoader(config, useMmapBuilder = false).load(input)
        (graph.resources as ArchiveResourceAccessor).use { resources ->
            assertEquals(setOf("sample.aar", helper), resources.aarRoots.keys)
            assertTrue(resources.list("sample/controlflow/**").none())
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
        val resourceOnly = aar("res/raw/message.txt" to "example".toByteArray())
        val unsupported = assertFailsWith<IllegalArgumentException> { loader.load(resourceOnly) }
        assertEquals("AAR input requires a root classes.jar: $resourceOnly", unsupported.message)
        val missing = aar("libs/$helper" to jar("sample/simple/"))
        val failure = assertFailsWith<IllegalArgumentException> { loader.load(missing) }
        assertEquals("AAR input requires a root classes.jar: $missing", failure.message)
        val empty = aar("classes.jar" to jar("sample/missing/"))
        val noClasses = assertFailsWith<IllegalArgumentException> { loader.load(empty) }
        assertEquals("AAR classes.jar contains no readable classes", noClasses.message)
    }

    @Test
    fun `APK mapping is rejected for AAR and standalone DEX before reading the mapping or SDK`() {
        val config = LoaderConfig(mappingFile = root.resolve("missing-mapping.txt"))
        val loader = JavaProjectLoader(config, useMmapBuilder = false)
        val aar = aar("classes.jar" to jar("sample/simple/"))
        val dex = Files.write(root.resolve("standalone.dex"), fixtureDex())
        for (input in listOf(aar, dex)) {
            val error = assertFailsWith<IllegalArgumentException> { loader.load(input) }
            assertEquals("--mapping requires an APK input: $input", error.message)
        }
    }

    @Test
    fun `bare DEX reads the original bytes with no siblings and the highest complete Android platform`() {
        val bytes = fixtureDex()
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
            assertFailsWith<IOException> { resources.open("classes2.dex") }
        }
    }

    @Test
    fun `bare DEX with a valid header and no class definitions fails before graph construction`() {
        val store = MemoryDataStore()
        DexPool.writeTo(store, ImmutableDexFile(Opcodes.getDefault(), emptyList()))
        val bytes = store.data
        val decoded = DexBackedDexFile.fromInputStream(null, bytes.inputStream())
        assertTrue(decoded.classes.isEmpty())
        val dex = Files.write(root.resolve("empty.dex"), bytes)
        val loader = dexLoader()
        val error = assertFailsWith<IllegalArgumentException> { loader.load(dex) }
        assertEquals("DEX input contains no class definitions: $dex", error.message)
    }

    @Test
    fun `bare DEX truncated one byte before the end of the header identifies the input`() {
        val dex = Files.write(root.resolve("short.dex"), fixtureDex().copyOf(HeaderItem.ITEM_SIZE - 1))
        val loader = dexLoader()
        val error = assertFailsWith<IllegalArgumentException> { loader.load(dex) }
        assertEquals("Truncated DEX header: $dex", error.message)
    }

    @Test
    fun `bare DEX cannot select a preview platform without an API number`() {
        val dex = Files.write(root.resolve("standalone.dex"), fixtureDex())
        val loader = dexLoader("android-preview")
        val error = assertFailsWith<IllegalArgumentException> { loader.load(dex) }
        val platforms = root.toAbsolutePath().normalize().resolve("platforms")
        assertEquals("DEX input requires a numbered Android SDK platform: $platforms", error.message)
    }

    @Test
    fun `a ZIP renamed to DEX fails bytecode validation`() {
        val dex = Files.write(root.resolve("invalid.dex"), jar("sample/simple/"))
        val loader = dexLoader()
        val error = assertFailsWith<DexBackedDexFile.NotADexFile> { loader.load(dex) }
        assertTrue(error.message.orEmpty().startsWith("Not a valid dex magic value:"), error.toString())
    }

    private fun fixtureDex(): ByteArray {
        val apk = Path.of(requireNotNull(System.getProperty("frontend.correctness.android")))
        return ZipFile(apk.toFile()).use { zip -> zip.getInputStream(zip.getEntry("classes.dex")).use { it.readBytes() } }
    }

    private fun dexLoader(platform: String = "android-21"): JavaProjectLoader {
        val directory = Files.createDirectories(root.resolve("platforms/$platform"))
        ZipOutputStream(Files.newOutputStream(directory.resolve("android.jar"))).use { }
        return JavaProjectLoader(LoaderConfig(androidSdk = root), useMmapBuilder = false)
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
