package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.EnumValueReference
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals

class LegacyLiteralLayoutTest {
    @Test
    fun `wire tags preserve exact scalar widths and recursive values`() {
        val dir = Files.createTempDirectory("legacy-value-layout")
        try {
            val strings = StringTable.build(listOf("", "x"), dir)
            val cases = requireNotNull(javaClass.getResource("/legacy-literal-values.txt")).readText()
            for (line in cases.lineSequence().filter { it.isNotBlank() && !it.startsWith("#") }) {
                val parts = line.split(" ")
                val bytes = parts.drop(1).joinToString("").chunked(2).map { it.toInt(16).toByte() }.toByteArray()
                val expected = when (parts.first()) {
                    "i32" -> -3
                    "i64" -> 4_294_967_297L
                    "string" -> ""
                    "f32" -> -0.0f
                    "f64" -> Double.POSITIVE_INFINITY
                    "bool" -> true
                    "null" -> null
                    "enum" -> EnumValueReference("", "x")
                    "list" -> listOf(null, emptyList<Any?>(), "x")
                    else -> error(line)
                }
                val frame = Files.write(dir.resolve("literal"), bytes)
                java.io.RandomAccessFile(frame.toFile(), "r").use { file ->
                    LegacyFrameReader(file, 3, strings.size()).value(0)
                    assertEquals(bytes.size.toLong(), file.filePointer, "frame boundary for ${parts.first()}")
                }
                val input = DataInputStream(bytes.inputStream())
                assertEquals(expected, readGraphValue(input, strings, 3))
                assertEquals(0, input.available())
                val output = ByteArrayOutputStream()
                writeGraphValue(DataOutputStream(output), expected, strings)
                assertContentEquals(bytes, output.toByteArray())
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }
}
