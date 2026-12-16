package io.johnsonlee.graphite.webgraph

import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.DataOutputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

/** Verifies graph data input. */
class GraphDataInputTest : GraphStoreTestFixture() {

    @Test
    fun `readFully validates the destination before consuming any bytes`() {
        val source = ByteBuffer.wrap(byteArrayOf(10, 20, 30))
        val input = ByteBufferDataInput(source, 0)
        assertEquals(10, input.readUnsignedByte())
        val out = ByteArray(3)
        for ((off, len) in listOf(-1 to 1, 0 to -1, 4 to 0, 2 to 2, 1 to Int.MAX_VALUE)) {
            assertFailsWith<IndexOutOfBoundsException> { input.readFully(out, off, len) }
        }
        assertFailsWith<EOFException> { input.readFully(out) }
        assertEquals(listOf(0, 0, 0), out.map { it.toInt() })
        input.readFully(out, out.size, 0)
        input.readFully(out, 1, 2)
        assertEquals(listOf(0, 20, 30), out.map { it.toInt() })
        assertEquals(0, source.position())
    }

    @Test
    fun `byte buffer data input reads primitives and counting output stream flush delegate correctly`() {
        val source = ByteBuffer.wrap(byteArrayOf(0, 0, 0, 7, 1, 2, 3))
        val input = ByteBufferDataInput(source, 0)

        assertEquals(7, input.readInt())
        assertTrue(input.readBoolean())
        assertEquals(2, input.readUnsignedByte())
        val buffer = ByteArray(1)
        input.readFully(buffer)
        assertEquals(byteArrayOf(3).toList(), buffer.toList())
        assertFailsWith<EOFException> { input.readByte() }
        assertEquals(0, source.position())

        val offsetInput = ByteBufferDataInput(source, 4)
        assertTrue(offsetInput.readBoolean())
        assertEquals(0, offsetInput.skipBytes(-1))

        val skipInput = ByteBufferDataInput(ByteBuffer.wrap(byteArrayOf(1, 2, 3)), 0)
        assertEquals(2, skipInput.skipBytes(2))
        assertEquals(3, skipInput.readUnsignedByte())
        assertEquals(0, skipInput.skipBytes(1))

        val primitives = ByteBuffer.allocate(Short.SIZE_BYTES + Char.SIZE_BYTES + Long.SIZE_BYTES + Float.SIZE_BYTES + Double.SIZE_BYTES)
        primitives.putShort(7)
        primitives.putChar('g')
        primitives.putLong(11L)
        primitives.putFloat(1.25f)
        primitives.putDouble(2.5)
        primitives.flip()
        val primitiveInput = ByteBufferDataInput(primitives, 0)
        assertEquals(7, primitiveInput.readShort().toInt())
        assertEquals('g', primitiveInput.readChar())
        assertEquals(11L, primitiveInput.readLong())
        assertEquals(1.25f, primitiveInput.readFloat())
        assertEquals(2.5, primitiveInput.readDouble())

        val utfOut = ByteArrayOutputStream()
        DataOutputStream(utfOut).use { it.writeUTF("ok") }
        val utfInput = ByteBufferDataInput(ByteBuffer.wrap(utfOut.toByteArray()), 0)
        assertEquals("ok", utfInput.readUTF())
        assertFailsWith<UnsupportedOperationException> { utfInput.readLine() }

        val flushed = mutableListOf<Boolean>()
        val delegate =
            object : OutputStream() {
                override fun write(b: Int) = Unit

                override fun flush() {
                    flushed += true
                }
            }
        val output = CountingOutputStream(delegate)
        output.write(byteArrayOf(1, 2, 3))
        output.flush()
        assertEquals(3L, output.bytesWritten)
        assertEquals(listOf(true), flushed)
    }
}
