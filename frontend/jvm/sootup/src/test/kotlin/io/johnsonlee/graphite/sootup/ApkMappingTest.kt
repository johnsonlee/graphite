package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.bytecode.ProguardMapping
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
import org.jf.dexlib2.AccessFlags
import org.jf.dexlib2.DexFileFactory
import org.jf.dexlib2.Opcode
import org.jf.dexlib2.Opcodes
import org.jf.dexlib2.dexbacked.instruction.DexBackedInstruction35c
import org.jf.dexlib2.iface.instruction.Instruction
import org.jf.dexlib2.iface.reference.TypeReference
import org.jf.dexlib2.immutable.ImmutableClassDef
import org.jf.dexlib2.immutable.ImmutableDexFile
import org.jf.dexlib2.immutable.ImmutableField
import org.jf.dexlib2.immutable.ImmutableMethod
import org.jf.dexlib2.immutable.ImmutableMethodImplementation
import org.jf.dexlib2.immutable.debug.ImmutableStartLocal
import org.jf.dexlib2.immutable.instruction.ImmutableInstruction11n
import org.jf.dexlib2.immutable.instruction.ImmutableInstruction11x
import org.jf.dexlib2.immutable.instruction.ImmutableInstruction21c
import org.jf.dexlib2.immutable.instruction.ImmutableInstruction22c
import org.jf.dexlib2.immutable.instruction.ImmutableInstruction35c
import org.jf.dexlib2.immutable.reference.ImmutableFieldReference
import org.jf.dexlib2.immutable.reference.ImmutableMethodReference
import org.jf.dexlib2.immutable.reference.ImmutableTypeReference
import org.jf.dexlib2.rewriter.DexRewriter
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
import kotlin.test.assertIs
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

    private fun writeApk(file: String, vararg entries: Pair<String, ImmutableDexFile>): Path {
        val path = sdk.resolve(file)
        ZipOutputStream(Files.newOutputStream(path)).use { output ->
            for ((name, dex) in entries) {
                val store = MemoryDataStore()
                DexPool.writeTo(store, dex)
                output.putNextEntry(ZipEntry(name))
                output.write(store.data)
                output.closeEntry()
            }
        }
        return path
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
    fun `mapped filled array keeps its DEX registers and restores instruction and local types`() {
        // Entry[] singleton() { Entry[] items = { this }; return items; }
        val arrayType = ImmutableTypeReference("[Lx/a;")
        val instructions = listOf(
            ImmutableInstruction35c(Opcode.FILLED_NEW_ARRAY, 1, 1, 0, 0, 0, 0, arrayType),
            ImmutableInstruction11x(Opcode.MOVE_RESULT_OBJECT, 0),
            ImmutableInstruction11x(Opcode.RETURN_OBJECT, 0)
        )
        val locals = listOf(ImmutableStartLocal(4, 0, "items", arrayType.type, null))
        val access = AccessFlags.PUBLIC.value
        val method = ImmutableMethod(
            "Lx/a;", "a", emptyList(), arrayType.type, access, emptySet(), emptySet(),
            ImmutableMethodImplementation(2, instructions, emptyList(), locals)
        )
        val entry = ImmutableClassDef("Lx/a;", access, "Ljava/lang/Object;", emptyList(), null, emptySet(), emptyList(), listOf(method))
        val input = writeApk("array.apk", "classes.dex" to ImmutableDexFile(Opcodes.getDefault(), listOf(entry)))
        Files.writeString(mapping, "$original -> x.a:\n    $original[] singleton() -> a")
        val raw = DexFileFactory.loadDexFile(input.toFile(), Opcodes.getDefault()).classes.single()
        val rewriter = DexRewriter(MappedDexRewriter(ProguardMapping.read(mapping), mapOf(raw.type to raw)))
        val singleton = rewriter.classDefRewriter.rewrite(raw).methods.single()
        assertEquals("singleton", singleton.name)
        assertEquals("[Lsample/release/Entry;", singleton.returnType)
        val body = assertNotNull(singleton.implementation)
        val array = assertIs<DexBackedInstruction35c>(body.instructions.first())
        assertEquals(Opcode.FILLED_NEW_ARRAY, array.opcode)
        assertEquals(1, array.registerCount)
        assertEquals(1, array.registerC)
        assertEquals(singleton.returnType, assertIs<TypeReference>(array.reference).type)
        val local = assertIs<ImmutableStartLocal>(body.debugItems.single())
        assertEquals("items", local.name)
        assertEquals(singleton.returnType, local.type)
    }

    @Test
    fun `mapped calls resolve in both directions between primary and secondary DEX files`() {
        val worker = "$dexClass\$Worker"
        val workerType = "L${worker.replace('.', '/')};"
        val source = DexFileFactory.loadDexFile(apk.toFile(), Opcodes.getDefault())
        val (secondary, primary) = source.classes.partition { it.type == workerType }
        assertEquals(workerType, secondary.single().type)
        val multi = writeApk(
            "multidex.apk",
            "classes.dex" to ImmutableDexFile(source.opcodes, primary),
            "classes2.dex" to ImmutableDexFile(source.opcodes, secondary)
        )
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
    fun `DEX references through a child resolve the mapped parent method and inherited fields`() {
        val parent = "Lx/a;"
        val child = "Lx/b;"
        val access = AccessFlags.PUBLIC.value
        fun method(owner: String, name: String, vararg instructions: Instruction) = ImmutableMethod(
            owner, name, emptyList(), "I", access, emptySet(), emptySet(),
            ImmutableMethodImplementation(2, instructions.asList(), emptyList(), emptyList())
        )
        val field = ImmutableField(parent, "a", "I", access or AccessFlags.STATIC.value, null, emptySet(), emptySet())
        val instance = ImmutableField(parent, "b", "I", access, null, emptySet(), emptySet())
        val compute = method(parent, "a", ImmutableInstruction11n(Opcode.CONST_4, 0, 1), ImmutableInstruction11x(Opcode.RETURN, 0))
        val base = ImmutableClassDef(
            parent, access, "Ljava/lang/Object;", emptyList(), null, emptySet(), listOf(field, instance), listOf(compute)
        )

        // All references name the child even though the members are declared only by its parent.
        val inherited = ImmutableMethodReference(child, "a", emptyList(), "I")
        val slot = ImmutableFieldReference(child, "a", "I")
        val value = ImmutableFieldReference(child, "b", "I")
        val run = method(
            child, "run",
            ImmutableInstruction35c(Opcode.INVOKE_VIRTUAL, 1, 1, 0, 0, 0, 0, inherited),
            ImmutableInstruction11x(Opcode.MOVE_RESULT, 0),
            ImmutableInstruction22c(Opcode.IPUT, 0, 1, value),
            ImmutableInstruction22c(Opcode.IGET, 0, 1, value),
            ImmutableInstruction21c(Opcode.SPUT, 0, slot),
            ImmutableInstruction21c(Opcode.SGET, 0, slot),
            ImmutableInstruction11x(Opcode.RETURN, 0)
        )
        val derived = ImmutableClassDef(child, access, parent, emptyList(), null, emptySet(), emptyList(), listOf(run))
        val input = writeApk("inherited.apk", "classes.dex" to ImmutableDexFile(Opcodes.getDefault(), listOf(base, derived)))
        Files.writeString(mapping, """
            sample.release.Parent -> x.a:
                int count -> a
                int value -> b
                int compute() -> a
            sample.release.Child -> x.b:
        """.trimIndent())

        withApk(mappedConfig(), input) { graph ->
            val call = graph.nodes<CallSiteNode>().single()
            assertEquals("sample.release.Child.run()I", call.caller.identity)
            assertEquals("sample.release.Parent.compute()I", call.callee.identity)
            assertEquals(AnalysisStatus.ANALYZED, graph.analysisStatus(call.callee))
            val fields = graph.nodes<FieldNode>().toList()
            val count = fields.single { it.isStatic }
            assertEquals(FieldDescriptor(TypeDescriptor("sample.release.Parent"), "count", TypeDescriptor("int")), count.descriptor)
            val alias = fields.single { it.descriptor.declaringClass.className == "sample.release.Child" }
            assertEquals(FieldDescriptor(TypeDescriptor("sample.release.Child"), "value", TypeDescriptor("int")), alias.descriptor)
            assertFalse(alias.isStatic)
            val declared = graph.declaredTypes().fields
            val key = MemberTypeKey("sample.release.Parent", "value", "I")
            assertEquals(declared.getValue(key), declared.getValue(key.copy(owner = "sample.release.Child")))
            for (node in listOf(count, alias)) {
                assertTrue(graph.incoming<DataFlowEdge>(node.id).any { it.kind == DataFlowKind.FIELD_STORE })
                assertTrue(graph.outgoing<DataFlowEdge>(node.id).any { it.kind == DataFlowKind.FIELD_LOAD })
            }
        }
    }

    @Test
    fun `raw interface lookup respects unmapped overrides and hidden fields`() {
        val publicAccess = AccessFlags.PUBLIC.value
        val abstractAccess = publicAccess or AccessFlags.ABSTRACT.value
        val constant = publicAccess or AccessFlags.FINAL.value or AccessFlags.STATIC.value
        fun owner(type: String, flags: Int, interfaces: List<String>, declares: Boolean): ImmutableClassDef =
            ImmutableClassDef(
                type, flags, "Ljava/lang/Object;", interfaces, null, emptySet(),
                if (declares) listOf(ImmutableField(type, "x", "I", constant, null, emptySet(), emptySet())) else emptyList(),
                if (declares) {
                    listOf(ImmutableMethod(type, "b", emptyList(), "V", abstractAccess, emptySet(), emptySet(), null))
                } else {
                    emptyList()
                }
            )
        val contract = owner("Li;", abstractAccess or AccessFlags.INTERFACE.value, emptyList(), true)
        val child = owner("Lc;", abstractAccess, listOf(contract.type), false)
        val shadow = owner("Ls;", abstractAccess, listOf(contract.type), true)
        Files.writeString(mapping, """
            sample.Contract -> i:
                int SIZE -> x
                void run() -> b
        """.trimIndent())
        val classes = listOf(contract, child, shadow).associateBy { it.type }
        val rewriter = DexRewriter(MappedDexRewriter(ProguardMapping.read(mapping), classes))
        fun method(type: String) = rewriter.methodReferenceRewriter.rewrite(ImmutableMethodReference(type, "b", emptyList(), "V"))
        fun field(type: String) = rewriter.fieldReferenceRewriter.rewrite(ImmutableFieldReference(type, "x", "I"))
        assertEquals("run", method(child.type).name)
        assertEquals("SIZE", field(child.type).name)
        assertEquals("b", method(shadow.type).name)
        assertEquals("x", field(shadow.type).name)
        val overload = ImmutableMethodReference(child.type, "b", listOf("I"), "V")
        assertEquals("b", rewriter.methodReferenceRewriter.rewrite(overload).name)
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
