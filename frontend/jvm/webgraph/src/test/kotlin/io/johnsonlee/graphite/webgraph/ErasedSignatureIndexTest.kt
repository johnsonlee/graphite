package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.DeclaredType
import java.nio.ByteBuffer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse

class ErasedSignatureIndexTest {
    @Test
    fun `distinct hashes and aliases preserve descriptor equality`() {
        val names = listOf("Aa", "Ai", "Aq", "Ay")
        val descriptors = names.map { "()L$it;" }
        assertEquals(4, descriptors.map(String::hashCode).distinct().size)
        assertEquals(setOf(7), descriptors.map { WireIo.hashSlot(it.hashCode(), 8) }.toSet())
        val context = readReturns(names)
        assertEquals(descriptors, names.indices.map(context::method))
        assertDuplicate { readReturns(listOf("Aa", "Ai", "BB", "BB")) }
    }

    @Test
    fun `equal descriptor hashes keep every shape and reject aliases`() {
        val names = List(128) { id ->
            buildString {
                repeat(7) { bit -> append(if (id and (1 shl bit) == 0) "Aa" else "BB") }
            }
        }
        val descriptors = names.map { "()L$it;" }
        assertEquals(1, descriptors.map(String::hashCode).distinct().size)
        val context = readReturns(names)
        assertEquals(descriptors, names.indices.map(context::method))
        for (alias in listOf(names.first(), names.last())) assertDuplicate { readReturns(names + alias) }
    }

    @Test
    fun `method equality distinguishes arity primitive kind and array dimensions`() {
        val rows = listOf(
            DeclaredType("primitive", "int"), DeclaredType("class", "int"),
            DeclaredType("array", component = 0), DeclaredType("array", component = 2)
        )
        val input = ByteBuffer.allocate(12 * Int.SIZE_BYTES).apply {
            putInt(5)
            for (id in rows.indices) putInt(0).putInt(id)
            putInt(1).putInt(0).putInt(0)
            flip()
        }
        val context = ErasedDeclaredTypeContext.read(input, ErasedDeclaredTypes(rows.size, type = rows::get))
        assertFalse(context.equivalent(0, 1, method = true))
        assertFalse(context.equivalent(2, 3, method = true))
        assertFalse(context.equivalent(0, 4, method = true))
        assertEquals(listOf("()I", "()Lint;", "()[I", "()[[I", "(I)I"), (0..4).map(context::method))
    }

    private fun readReturns(names: List<String>): ErasedDeclaredTypeContext {
        val rows = names.map { DeclaredType("class", it) }
        val input = ByteBuffer.allocate((1 + names.size * 2) * Int.SIZE_BYTES).apply {
            putInt(names.size)
            for (id in names.indices) putInt(0).putInt(id)
            flip()
        }
        return ErasedDeclaredTypeContext.read(input, ErasedDeclaredTypes(rows.size, type = rows::get))
    }

    private fun assertDuplicate(block: () -> Unit) {
        assertEquals("Duplicate erased method signature", assertFailsWith<IllegalArgumentException>(block = block).message)
    }
}
