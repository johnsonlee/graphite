package io.johnsonlee.graphite.webgraph

import com.google.gson.GsonBuilder
import java.io.ByteArrayOutputStream
import java.io.OutputStreamWriter
import java.math.BigDecimal
import java.math.BigInteger
import java.nio.charset.MalformedInputException
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertIs
import kotlin.test.assertFailsWith

class CanonicalFactJsonTest {
    @Test
    fun sessionEncoderProducesIndependentCanonicalUtf8Records() {
        val encode = FactJson.canonicalRecordEncoder()
        val records = listOf(
            linkedMapOf("z" to listOf(null, "é😀"), "a" to mapOf("中" to "\n${'$'}")),
            mapOf("v" to "é".repeat(DEFAULT_BUFFER_SIZE + 1)),
            mapOf("null" to null, "v" to "<>&\"\\"),
            emptyMap()
        )
        val encoded = records.map(encode)
        records.zip(encoded).forEach { (record, bytes) -> assertContentEquals(previousBytes(record), bytes) }
    }

    @Test
    fun sessionEncoderRecoversFromIncompleteJsonAndFailedUtf8Encoding() {
        val encode = FactJson.canonicalRecordEncoder()
        val valid = mapOf("v" to listOf(null, "ok", 42))
        val expected = previousBytes(valid)
        assertContentEquals(expected, encode(valid))
        assertFailsWith<IllegalArgumentException> { encode(mapOf("v" to listOf(1, Double.NaN))) }
        assertContentEquals(expected, encode(valid))
        assertFailsWith<MalformedInputException> { encode(mapOf("v" to "\uD800")) }
        assertContentEquals(expected, encode(valid))
    }

    @Test
    fun sessionReaderPreservesStrictUtf8AndDoesNotBorrowReturnedStrings() {
        val read = FactJson.recordReader()
        val small = """{"key":"é😀","number":42}""".toByteArray()
        val large = FactJson.bytes(mapOf("key" to "é".repeat(DEFAULT_BUFFER_SIZE + 1)))
        val first = read(small)
        assertEquals(FactJson.read(large), read(large))
        assertFailsWith<MalformedInputException> { read(byteArrayOf(0xC3.toByte())) }
        assertFails { read("""{"key":1,"key":2}""".toByteArray()) }
        assertFails { read("""{"key":1} {"extra":1}""".toByteArray()) }
        assertEquals(FactJson.read("{}".toByteArray()), read("{}".toByteArray()))
        assertEquals(FactJson.read(small), first)
        assertEquals(first, read(small))
    }

    @Test
    fun nestedObjectsAndListsMatchGoldenBytesRegardlessOfInsertionOrder() {
        val left = linkedMapOf(
            "z" to listOf(null, linkedMapOf("β" to "x", "a" to "<>&='")),
            "a" to linkedMapOf("中" to "é😀\n\"\\", "nil" to null)
        )
        val right = linkedMapOf(
            "a" to linkedMapOf("nil" to null, "中" to "é😀\n\"\\"),
            "z" to listOf(null, linkedMapOf("a" to "<>&='", "β" to "x"))
        )
        val golden = """{"a":{"nil":null,"中":"é😀\n\"\\"},"z":[null,{"a":"<>&='","β":"x"}]}""".toByteArray()
        for (value in listOf(left, right)) {
            assertContentEquals(golden, canonicalBytes(value))
            assertContentEquals(previousBytes(value), canonicalBytes(value))
        }
    }

    @Test
    fun keysUseUtf16OrderAndLeafAdaptersKeepEscapingRules() {
        val value = linkedMapOf(
            "\uE000" to 3,
            "😀" to 2,
            "a" to "\b\t\n\u000C\r\u0000\u2028\u2029<>&"
        )
        val golden = """{"a":"\b\t\n\f\r\u0000\u2028\u2029<>&","😀":2,"":3}""".toByteArray()
        assertContentEquals(golden, canonicalBytes(value))
        assertContentEquals(previousBytes(value), canonicalBytes(value))
    }

    @Test
    fun numbersKeepExactRepresentationsAndNonfiniteRejection() {
        val value = mapOf("v" to listOf(
            BigInteger("18446744073709551615"), Long.MIN_VALUE, Long.MAX_VALUE,
            BigDecimal("1.2300"), BigDecimal("1E+30"), -0.0,
            Float.MIN_VALUE, Double.MIN_VALUE, 1.0f, 1.0
        ))
        val golden = ("""{"v":[18446744073709551615,-9223372036854775808,9223372036854775807,""" +
            """1.2300,1E+30,-0.0,1.4E-45,4.9E-324,1.0,1.0]}""").toByteArray()
        assertContentEquals(golden, canonicalBytes(value))
        assertContentEquals(previousBytes(value), canonicalBytes(value))
        for (number in listOf(Double.NaN, Double.POSITIVE_INFINITY, Double.NEGATIVE_INFINITY)) {
            assertFailsWith<IllegalArgumentException> { previousBytes(mapOf("v" to number)) }
            assertFailsWith<IllegalArgumentException> { canonicalBytes(mapOf("v" to number)) }
        }
    }

    @Test
    fun emptyContainersAndNonIterableArraysRetainPreviousWireBehavior() {
        // The old canonicalizer descends into Iterable, but delegates arrays to Gson.
        val value = linkedMapOf(
            "set" to linkedSetOf("z", "a"),
            "bool" to true,
            "object" to emptyMap<String, Any?>(),
            "list" to emptyList<Any?>(),
            "array" to arrayOf(linkedMapOf("z" to 1, "a" to 2)),
            "null" to null
        )
        val golden = """{"array":[{"z":1,"a":2}],"bool":true,"list":[],"null":null,"object":{},"set":["z","a"]}""".toByteArray()
        assertContentEquals(golden, canonicalBytes(value))
        assertContentEquals(previousBytes(value), canonicalBytes(value))
    }

    @Test
    fun synchronousBytesFreezeMutableNestedInputs() {
        val fields = linkedMapOf<String, Any?>("v" to "before")
        val items = mutableListOf<Any?>(fields)
        val value = linkedMapOf<String, Any?>("items" to items)
        val bytes = canonicalBytes(value)
        fields["v"] = "after"
        items.clear()
        value.clear()
        assertContentEquals("""{"items":[{"v":"before"}]}""".toByteArray(), bytes)
    }

    @Test
    fun exactUtf8LimitAndOneByteOverflowApplyToCanonicalObjects() {
        val overhead = """{"v":""}""".toByteArray().size
        for (text in listOf("x".repeat(FACT_ITEM_BYTES - overhead), "é".repeat((FACT_ITEM_BYTES - overhead) / 2))) {
            val value = mapOf("v" to text)
            val bytes = canonicalBytes(value)
            assertEquals(FACT_ITEM_BYTES, bytes.size)
            assertContentEquals(previousBytes(value), bytes)
            assertFailsWith<IllegalArgumentException> { canonicalBytes(mapOf("v" to text + "x")) }
        }
    }

    @Test
    fun malformedSurrogatesInKeysAndValuesAreNeverReplaced() {
        for (text in listOf("\uD800", "\uDC00", "x\uD800y", "\uD800\uD800")) {
            for (value in listOf(mapOf(text to 1), mapOf("v" to text))) {
                for (encode in listOf(::previousBytes, ::canonicalBytes)) {
                    val failure = assertFails { encode(value) }
                    assertIs<MalformedInputException>(generateSequence(failure) { it.cause }.last())
                }
            }
        }
        assertContentEquals("""{"v":"😀"}""".toByteArray(), canonicalBytes(mapOf("v" to "😀")))
    }

    // Independent oracle: the old recursive canonicalizer and Gson's standard
    // strict UTF-8 stream encoding, not either production writer under test.
    private fun previousBytes(value: Map<String, Any?>): ByteArray {
        val output = ByteArrayOutputStream()
        OutputStreamWriter(output, Charsets.UTF_8.newEncoder()).use { stream ->
            GsonBuilder().serializeNulls().disableHtmlEscaping().create().toJson(previousTree(value), stream)
        }
        return output.toByteArray()
    }

    private fun previousTree(value: Any?): Any? = when (value) {
        is Map<*, *> -> value.entries.associate { (key, item) -> key as String to previousTree(item) }.toSortedMap()
        is Iterable<*> -> value.map(::previousTree)
        else -> value
    }
}
