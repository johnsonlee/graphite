package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.analysisStatus
import io.johnsonlee.graphite.input.LoaderConfig
import java.nio.file.Files
import java.nio.file.Path
import org.objectweb.asm.ClassWriter
import org.objectweb.asm.Opcodes
import kotlin.test.Test
import kotlin.test.assertContains
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/**
 * A body the bytecode frontend cannot convert fails its method alone, and a method without code has no body to fail.
 *
 * `AsmMethodSource` gives up on malformed or obfuscated code with a bare `RuntimeException("Failed to convert ...")`, and
 * the method pass caught only an `OutOfMemoryError`: one such method in a jar ended the whole build, on `main` too
 * (`backend/bench/completeness-states-e2e.py` found it with a real jar). The evidence had the status all along.
 */
class UnconvertibleBodyTest {

    @Test
    fun `a method whose body cannot be converted is recorded and the rest of its class is read`() = inTemp { root ->
        writeClass(root)
        val graph = JavaProjectLoader(LoaderConfig(includePackages = listOf("fixture"))).load(root)

        val completeness = assertNotNull(graph.analysisCompleteness())
        val evidence = assertNotNull(completeness.methods[BROKEN.identity], "the unreadable body has a record")
        assertEquals(AnalysisStatus.RESOLUTION_FAILED, evidence.status)
        // SootUp's wrapper names the method; its cause, the fault in the bytecode, is what a reader needs.
        assertContains(assertNotNull(evidence.message), "Failed to convert")
        assertContains(assertNotNull(evidence.message), "Stack underrun")
        assertEquals(AnalysisStatus.RESOLUTION_FAILED, graph.analysisStatus(BROKEN))

        // The method exists in the graph (its declaration was read); only its body is missing.
        assertTrue(graph.hasMethod(BROKEN))
        assertFalse(callees(graph, BROKEN).any(), "no call of a body that was never converted")

        // Its neighbours are analysed, calls included, the call to the unreadable method among them.
        assertEquals(AnalysisStatus.ANALYZED, graph.analysisStatus(INTACT))
        assertEquals(AnalysisStatus.ANALYZED, graph.analysisStatus(HELPER))
        assertEquals(setOf("helper", "broken"), callees(graph, INTACT).map { it.name }.toSet())
        assertEquals(AnalysisStatus.ANALYZED, completeness.classStatus("fixture.Unreadable"))
    }

    @Test
    fun `a method with neither a body nor the flag that excuses one has no body`() = inTemp { root ->
        writeClass(root)
        val graph = JavaProjectLoader(LoaderConfig(includePackages = listOf("fixture"))).load(root)

        // Not a failure to read it: there is nothing to read, and the evidence says so without a message.
        val evidence = assertNotNull(assertNotNull(graph.analysisCompleteness()).methods[HOLLOW.identity])
        assertEquals(AnalysisStatus.NO_BODY, evidence.status)
        assertEquals(null, evidence.message)
        assertEquals(AnalysisStatus.NO_BODY, graph.analysisStatus(HOLLOW))
        assertTrue(graph.hasMethod(HOLLOW))
        assertFalse(callees(graph, HOLLOW).any())
    }

    @Test
    fun `only the frontend's own conversion failure is a method failure`() {
        assertTrue(isBodyConversionFailure(RuntimeException("Failed to convert <fixture.Unreadable: int broken(int)>")))
        // Another bare RuntimeException, a subclass with the same words, and one without a message are not it.
        assertFalse(isBodyConversionFailure(RuntimeException("something else")))
        assertFalse(isBodyConversionFailure(RuntimeException()))
        assertFalse(isBodyConversionFailure(UnsupportedOperationException("Failed to convert <x>")))

        val recorded = mutableListOf<Throwable>()
        val conversion = RuntimeException("Failed to convert <x>", IllegalStateException("Stack underrun"))
        assertEquals("recorded", catchingMethodFailure<String>({ throw conversion }) { recorded += it; "recorded" })
        assertEquals(listOf<Throwable>(conversion), recorded)
        // A defect of this frontend's own keeps failing the build: nothing is recorded for it.
        val defect = assertFailsWith<UnsupportedOperationException> {
            catchingMethodFailure<String>({ throw UnsupportedOperationException("a defect") }) { recorded += it; "recorded" }
        }
        assertEquals("a defect", defect.message)
        assertEquals(1, recorded.size)
    }

    private fun callees(graph: Graph, caller: MethodDescriptor): Sequence<MethodDescriptor> =
        graph.nodes(CallSiteNode::class.java).filter { it.caller == caller }.map { it.callee }

    /**
     * `broken(int)` is `sipush 12345; iadd; ireturn`: the add finds one operand. `intact(int)` calls `helper` and `broken`.
     * `hollow(int)` has no code at all.
     * Written with ASM, not compiled, so no compiler decides what the bytes are.
     */
    private fun writeClass(root: Path) {
        val writer = ClassWriter(0)
        writer.visit(Opcodes.V1_8, Opcodes.ACC_PUBLIC, "fixture/Unreadable", null, "java/lang/Object", null)
        writer.visitMethod(Opcodes.ACC_STATIC, "broken", "(I)I", null, null).apply {
            visitCode()
            visitIntInsn(Opcodes.SIPUSH, 12_345)
            visitInsn(Opcodes.IADD)
            visitInsn(Opcodes.IRETURN)
            visitMaxs(2, 1)
            visitEnd()
        }
        // No visitCode: the method gets no Code attribute, and is neither abstract nor native.
        writer.visitMethod(Opcodes.ACC_STATIC, "hollow", "(I)I", null, null).visitEnd()
        writer.visitMethod(Opcodes.ACC_STATIC, "helper", "(I)I", null, null).apply {
            visitCode()
            visitVarInsn(Opcodes.ILOAD, 0)
            visitInsn(Opcodes.ICONST_2)
            visitInsn(Opcodes.IMUL)
            visitInsn(Opcodes.IRETURN)
            visitMaxs(2, 1)
            visitEnd()
        }
        writer.visitMethod(Opcodes.ACC_STATIC, "intact", "(I)I", null, null).apply {
            visitCode()
            visitVarInsn(Opcodes.ILOAD, 0)
            visitMethodInsn(Opcodes.INVOKESTATIC, "fixture/Unreadable", "helper", "(I)I", false)
            visitMethodInsn(Opcodes.INVOKESTATIC, "fixture/Unreadable", "broken", "(I)I", false)
            visitInsn(Opcodes.IRETURN)
            visitMaxs(1, 1)
            visitEnd()
        }
        writer.visitEnd()
        val file = root.resolve("fixture/Unreadable.class")
        Files.createDirectories(file.parent)
        Files.write(file, writer.toByteArray())
    }

    private inline fun inTemp(block: (Path) -> Unit) {
        val root = Files.createTempDirectory("unconvertible-body")
        try {
            block(root)
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private companion object {
        val OWNER = TypeDescriptor("fixture.Unreadable")
        val INT = TypeDescriptor("int")
        val BROKEN = MethodDescriptor(OWNER, "broken", listOf(INT), INT)
        val INTACT = MethodDescriptor(OWNER, "intact", listOf(INT), INT)
        val HELPER = MethodDescriptor(OWNER, "helper", listOf(INT), INT)
        val HOLLOW = MethodDescriptor(OWNER, "hollow", listOf(INT), INT)
    }
}
