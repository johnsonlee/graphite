package io.johnsonlee.graphite.bytecode

import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class ProguardMappingTest {
    private fun read(text: String): ProguardMapping {
        val file = Files.createTempFile("proguard-", ".txt")
        try {
            Files.writeString(file, text.trimIndent())
            return ProguardMapping.read(file)
        } finally {
            Files.deleteIfExists(file)
        }
    }

    @Test
    fun `overloads sharing a line range resolve by the complete DEX signature`() {
        val mapping = read("""
            demo.Example -> a:
                1:1:int first(int):10:10 -> b
                1:1:int second(long):11:11 -> b
                demo.Result[] transform(demo.Result[][], boolean) -> b
                demo.Result[] values -> b
            demo.Result -> c:
        """)
        assertEquals("first", mapping.originalMember("La;", "b", "(I)I"))
        assertEquals("second", mapping.originalMember("La;", "b", "(J)I"))
        assertEquals("transform", mapping.originalMember("La;", "b", "([[Lc;Z)[Lc;"))
        assertEquals("values", mapping.originalMember("La;", "b", "[Lc;"))
        assertEquals("b", mapping.originalMember("La;", "b", "(J)Z"))
        assertEquals("b", mapping.originalMember("Lc;", "b", "(J)I"))
    }

    @Test
    fun `R8 residual signatures and outermost inline frame name the surviving DEX members`() {
        val mapping = read("""
            # {"id":"com.android.tools.r8.mapping","version":"2.2"}
            demo.Example -> a:
                demo.State state -> b
                  # {"id":"com.android.tools.r8.residualsignature","signature":"I"}
                0:3:void demo.Other.helper():22:23 -> b
                0:3:void intermediate():11 -> b
                0:3:void demo.Original.run(demo.State,boolean):4 -> b
                  # {"id":"com.android.tools.r8.residualsignature","signature":"(Z)V"}
                4:5:void demo.Original.run(demo.State,boolean):5:6 -> b
            demo.State -> c:
        """)
        assertEquals("state", mapping.originalMember("La;", "b", "I"))
        assertEquals("run", mapping.originalMember("La;", "b", "(Z)V"))
        assertEquals("b", mapping.originalMember("La;", "b", "()V"))
        assertEquals("b", mapping.originalMember("La;", "b", "(Lc;Z)V"))
        assertEquals("b", mapping.originalMember("La;", "b", "Lc;"))
    }

    @Test
    fun `ambiguous members retain the DEX name`() {
        val mapping = read("""
            demo.Example -> a:
                1:2:void left():1:2 -> b
                3:4:void right():1:2 -> b
        """)
        assertEquals("b", mapping.originalMember("La;", "b", "()V"))
    }

    @Test
    fun `R8 removing parameters cannot merge surviving overloads`() {
        val mapping = read("""
            demo.Example -> a:
                void submit(int) -> b
                void submit(int,boolean) -> c
                  # {"id":"com.android.tools.r8.residualsignature","signature":"(I)V"}
                void b(int) -> d
                void close() -> e
        """)
        for (name in listOf("b", "c", "d")) {
            assertEquals(name, mapping.originalMember("La;", name, "(I)V"))
        }
        assertEquals("close", mapping.originalMember("La;", "e", "()V"))
    }

    @Test
    fun `conflicting mappings identify the offending line`() {
        for (conflict in listOf("demo.Other -> a:", "demo.Example -> b:")) {
            val error = assertFailsWith<IllegalArgumentException> { read("demo.Example -> a:\n$conflict") }
            assertTrue("line 2" in error.message.orEmpty())
        }
    }

    @Test
    fun `malformed R8 metadata or a field signature on a method identifies the offending line`() {
        val id = "com.android.tools.r8.residualsignature"
        for ((metadata, reason) in listOf(
            """{"id":"$id","signature":""" to "invalid R8 residual signature",
            """{"id":"$id"}""" to "missing residual signature",
            """{"id":"$id","signature":"I"}""" to "invalid residual signature for submit"
        )) {
            val error = assertFailsWith<IllegalArgumentException> {
                read("""
                    demo.Example -> a:
                        void submit(int) -> b
                          # $metadata
                """)
            }
            assertTrue(error.message.orEmpty().endsWith("at line 3: $reason"), error.message)
        }
    }

    @Test
    fun `invalid member types are rejected before indexing their descriptors`() {
        for (type in listOf("void", "void[]", "int[")) {
            val error = assertFailsWith<IllegalArgumentException> {
                read("demo.Example -> a:\n    void submit($type) -> b")
            }
            assertTrue(error.message.orEmpty().endsWith("at line 2: invalid type '$type'"), error.message)
        }
    }
}
