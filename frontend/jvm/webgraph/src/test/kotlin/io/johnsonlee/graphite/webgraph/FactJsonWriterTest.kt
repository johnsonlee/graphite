package io.johnsonlee.graphite.webgraph

import com.google.gson.GsonBuilder
import java.io.ByteArrayOutputStream
import java.io.OutputStreamWriter
import java.nio.charset.MalformedInputException
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class FactJsonWriterTest {
    @Test
    fun preservesIndependentUnicodeAndEscapingBytesAndThePreviousWriter() {
        val value = linkedMapOf("text" to "ASCII é 中 😀 \" \\ \n <>&", "null" to null, "items" to listOf(1, true))
        val expected = """{"text":"ASCII é 中 😀 \" \\ \n <>&","null":null,"items":[1,true]}""".toByteArray()
        assertContentEquals(expected, FactJson.bytes(value))
        val original = ByteArrayOutputStream()
        OutputStreamWriter(original, Charsets.UTF_8.newEncoder()).use {
            GsonBuilder().serializeNulls().disableHtmlEscaping().create().toJson(value, it)
        }
        assertContentEquals(original.toByteArray(), FactJson.bytes(value))
        assertEquals("ASCII é 中 😀 \" \\ \n <>&", FactJson.read(expected).asJsonObject["text"].asString)
    }

    @Test
    fun acceptsExactByteLimitAndRefusesOneMoreByteForAsciiAndMultibyteText() {
        for (value in listOf("x".repeat(FACT_ITEM_BYTES - 2), "é".repeat((FACT_ITEM_BYTES - 2) / 2))) {
            val bytes = FactJson.bytes(value)
            assertEquals(FACT_ITEM_BYTES, bytes.size)
            assertEquals(value, FactJson.read(bytes).asString)
            assertFailsWith<IllegalArgumentException> { FactJson.bytes(value + "x") }
        }
    }

    @Test
    fun rejectsMalformedSurrogatesWithoutReplacementAndCanEncodeTheNextRecord() {
        for (text in listOf("\uD800", "\uDC00", "x\uD800y", "\uD800\uD800")) {
            assertFailsWith<MalformedInputException> { FactJson.bytes(mapOf("text" to text)) }
        }
        assertContentEquals("\"😀\"".toByteArray(), FactJson.bytes("😀"))
    }

    @Test
    fun tokenWritesRetainSlicesAndSplitSurrogatesWithoutTruncation() {
        val writer = FactJsonWriter()
        writer.write('A'.code)
        writer.write(charArrayOf('x', '\uD83D', 'x'), 1, 1)
        writer.write("x\uDE00B", 1, 2)
        writer.flush()
        writer.close()
        assertContentEquals("A😀B".toByteArray(), writer.bytes())
        assertFailsWith<IndexOutOfBoundsException> { writer.write("x", 1, 1) }
        assertFailsWith<IndexOutOfBoundsException> { writer.write(charArrayOf('x'), -1, 1) }
        assertContentEquals(byteArrayOf(), FactJsonWriter().bytes())
        assertContentEquals("中".toByteArray(), FactJsonWriter().apply { write("中") }.bytes())
    }
}
