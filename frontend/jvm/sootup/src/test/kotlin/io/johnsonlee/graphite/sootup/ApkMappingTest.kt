package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.FieldDescriptor
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MemberTypeKey
import io.johnsonlee.graphite.graph.MethodPattern
import io.johnsonlee.graphite.graph.analysisStatus
import io.johnsonlee.graphite.graph.incoming
import io.johnsonlee.graphite.graph.nodes
import io.johnsonlee.graphite.graph.outgoing
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.sootup.testfixture.minimalAndroidSdk
import org.jf.dexlib2.DexFileFactory
import org.jf.dexlib2.Opcodes
import org.jf.dexlib2.immutable.ImmutableDexFile
import org.jf.dexlib2.writer.io.MemoryDataStore
import org.jf.dexlib2.writer.pool.DexPool
import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

class ApkMappingTest {
    private val apk = Path.of(requireNotNull(System.getProperty("frontend.correctness.android")))
    private val sdk = minimalAndroidSdk("apk-mapping", apiLevel = 21)
    private val mapping = sdk.resolve("mapping.txt")
    private val dexClass = "fixture.frontend.android.AndroidCases"
    private val original = "sample.release.Entry"

    @AfterTest
    fun cleanup() {
        sdk.toFile().deleteRecursively()
    }

    private fun mappedConfig(): LoaderConfig = LoaderConfig(
        androidSdk = sdk,
        mappingFile = mapping,
        includePackages = listOf("sample.release"),
        excludePackages = listOf("sample.release.internal")
    )

    private fun withApk(config: LoaderConfig, input: Path = apk, verify: (Graph) -> Unit) {
        val graph = JavaProjectLoader(config, useMmapBuilder = false).load(input)
        (graph.resources as? AutoCloseable).use { verify(graph) }
    }

    @Test
    fun `original names select APK bodies and bind overloaded calls and field accesses only for the mapped build`() {
        // Treat the names in the D8 fixture as the obfuscated side of a release mapping.
        Files.writeString(mapping, """
            # compiler: R8
            # {"id":"com.android.tools.r8.mapping","version":"2.2"}
            $original -> $dexClass:
                int count -> stored
                1:1:java.lang.String run():17:17 -> staticArguments
                2:3:java.lang.String describe(java.lang.String,int):22:23 -> sink
                int normalize(int) -> sink
            sample.release.Renderer -> $dexClass${'$'}Formatter:
                java.lang.String render(java.lang.String) -> format
            sample.release.Printer -> $dexClass${'$'}Worker:
                java.lang.String render(java.lang.String) -> format
            sample.release.internal.Storage -> $dexClass${'$'}Box:
        """.trimIndent())

        withApk(mappedConfig()) { graph ->
            val evidence = assertNotNull(graph.analysisCompleteness())
            assertEquals(apk.fileName.toString(), evidence.classes.getValue(original).origin)
            assertEquals(AnalysisStatus.ANALYZED, evidence.classStatus(original))
            assertEquals(AnalysisStatus.EXCLUDED_BY_SCOPE, evidence.classStatus("sample.release.internal.Storage"))
            assertFalse(dexClass in evidence.classes)
            val dexHeader = "dex\n"
            assertEquals(dexHeader, graph.resources.open("classes.dex").use { it.readNBytes(dexHeader.length).decodeToString() })

            val methods = graph.methods(MethodPattern(declaringClass = original)).map { it.identity }.toSet()
            val describe = "$original.describe(Ljava/lang/String;I)Ljava/lang/String;"
            assertTrue(describe in methods)
            assertTrue("$original.normalize(I)I" in methods)
            assertFalse(graph.methods(MethodPattern(declaringClass = original, name = "sink")).any())
            val calls = graph.nodes<CallSiteNode>().toList()
            assertEquals(describe, calls.single { it.caller.signature == "$original.run()" }.callee.identity)
            val printer = "sample.release.Printer"
            val renderer = "sample.release.Renderer"
            assertTrue(calls.any { it.caller.signature == "$printer.render(java.lang.String)" && it.callee.identity == describe })
            val target = calls.single { it.caller.name == "interfaceCall" && it.callee.declaringClass.className == renderer }.callee
            assertEquals("$renderer.render(java.lang.String)", target.signature)
            assertEquals(AnalysisStatus.ABSTRACT, graph.analysisStatus(target))
            assertTrue(TypeDescriptor(renderer) in graph.supertypes(TypeDescriptor(printer)))

            val count = graph.nodes<FieldNode>().single {
                it.descriptor == FieldDescriptor(TypeDescriptor(original), "count", TypeDescriptor("int"))
            }
            assertTrue(count.isStatic)
            assertTrue(graph.incoming<DataFlowEdge>(count.id).any { it.kind == DataFlowKind.FIELD_STORE })
            assertTrue(graph.outgoing<DataFlowEdge>(count.id).any { it.kind == DataFlowKind.FIELD_LOAD })
            val literals = graph.nodes<ClassConstant>().map { it.typeName }.toSet()
            assertTrue(original in literals && "$original[]" in literals, "Class literals were $literals")
        }

        withApk(LoaderConfig(androidSdk = sdk)) { graph ->
            val call = graph.nodes<CallSiteNode>().single { it.caller.signature == "$dexClass.staticArguments()" }
            assertEquals("$dexClass.sink(java.lang.String,int)", call.callee.signature)
            assertFalse(graph.methods(MethodPattern(declaringClass = original)).any())
        }
    }

    @Test
    fun `mapped calls resolve in both directions between primary and secondary DEX files`() {
        val worker = "$dexClass\$Worker"
        val workerType = "L${worker.replace('.', '/')};"
        val source = DexFileFactory.loadDexFile(apk.toFile(), Opcodes.getDefault())
        val (secondary, primary) = source.classes.partition { it.type == workerType }
        assertEquals(workerType, secondary.single().type)
        val multi = sdk.resolve("multidex.apk")
        ZipOutputStream(Files.newOutputStream(multi)).use { output ->
            for ((name, classes) in listOf("classes.dex" to primary, "classes2.dex" to secondary)) {
                val store = MemoryDataStore()
                DexPool.writeTo(store, ImmutableDexFile(source.opcodes, classes))
                output.putNextEntry(ZipEntry(name))
                output.write(store.data)
                output.closeEntry()
            }
        }
        Files.writeString(mapping, """
            $original -> $dexClass:
                java.lang.String launch(java.lang.String) -> virtualCall
                java.lang.String describe(java.lang.String,int) -> sink
            sample.release.Printer -> $worker:
                java.lang.String render(java.lang.String) -> format
        """.trimIndent())

        withApk(mappedConfig(), multi) { graph ->
            val calls = graph.nodes<CallSiteNode>().toList()
            val render = calls.single { it.caller.signature == "$original.launch(java.lang.String)" && it.callee.name == "render" }.callee
            assertEquals("sample.release.Printer.render(Ljava/lang/String;)Ljava/lang/String;", render.identity)
            assertEquals(AnalysisStatus.ANALYZED, graph.analysisStatus(render))
            val describe = calls.single { it.caller.identity == render.identity && it.callee.declaringClass.className == original }.callee
            assertEquals("$original.describe(Ljava/lang/String;I)Ljava/lang/String;", describe.identity)
            assertEquals(AnalysisStatus.ANALYZED, graph.analysisStatus(describe))
        }
    }

    @Test
    fun `a partial mapping cannot merge a renamed class with an unmapped class`() {
        Files.writeString(mapping, "$dexClass -> $dexClass\$Worker:")
        val error = assertFailsWith<IllegalArgumentException> { withApk(mappedConfig()) {} }
        assertTrue(dexClass in error.message.orEmpty(), error.message)
    }

    @Test
    fun `a partial mapping cannot merge a renamed method with an unmapped method of the same descriptor`() {
        Files.writeString(mapping, """
            $original -> $dexClass:
                java.lang.String lower() -> upper
        """.trimIndent())
        val error = assertFailsWith<IllegalArgumentException> { withApk(mappedConfig()) {} }
        assertTrue("lower" in error.message.orEmpty(), error.message)
    }

    @Test
    fun `mapped member descriptors and generic signatures follow a class declared later in the mapping`() {
        Files.writeString(mapping, """
            sample.release.Box -> $dexClass${'$'}GenericBox:
                sample.release.Pair content -> field
                sample.release.Pair transform(sample.release.Pair) -> convert
            sample.release.Pair -> $dexClass${'$'}GenericPair:
        """.trimIndent())

        withApk(mappedConfig()) { graph ->
            val box = "sample.release.Box"
            val pair = "Lsample/release/Pair;"
            val descriptor = "($pair)$pair"
            val method = graph.methods(MethodPattern(declaringClass = box, name = "transform")).single()
            assertEquals(descriptor, method.descriptor)
            val types = graph.declaredTypes()
            val field = assertNotNull(types.fields[MemberTypeKey(box, "content", pair)])
            assertEquals("sample.release.Pair<java.lang.String, ? extends T[]>", types.render(field))
            val declaration = assertNotNull(types.methods[MemberTypeKey(box, "transform", descriptor)])
            assertEquals("sample.release.Pair<? extends T, R>", types.render(declaration.parameterTypes.single()))
            assertEquals("sample.release.Pair<T, ? super R[]>", types.render(declaration.returnType))
        }
    }

    @Test
    fun `missing empty and malformed mappings fail instead of loading raw names`() {
        fun expectRejection(reason: String) {
            assertFailsWith<IllegalArgumentException>(reason) { JavaProjectLoader(mappedConfig()).load(apk) }
        }
        expectRejection("missing mapping")
        Files.writeString(mapping, "")
        expectRejection("empty mapping")
        Files.writeString(mapping, "$original -> $dexClass:\n    broken member")
        expectRejection("malformed member after a valid class")
    }

    @Test
    fun `mapping a non APK input is rejected`() {
        val jar = Path.of(requireNotNull(System.getProperty("frontend.correctness.java")))
        Files.writeString(mapping, "$original -> $dexClass:")
        assertFailsWith<IllegalArgumentException> { JavaProjectLoader(mappedConfig()).load(jar) }
    }
}
