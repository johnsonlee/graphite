package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.FieldDescriptor
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.RandomAccessFile
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails

class LegacyRecordLayoutTest {
    @Test
    fun `legacy frames retain field order values and versioned annotation encoding`() {
        val dir = Files.createTempDirectory("legacy-node-records")
        try {
            val strings = StringTable.build(listOf("a", "b", "c"), dir)
            val records = requireNotNull(javaClass.getResource("/legacy-node-records.txt")).readText()
            for (line in records.lineSequence().filter { it.isNotBlank() && !it.startsWith("#") }) {
                val words = line.split(" ")
                val version = words[0].toInt()
                val tag = words[1].toInt()
                val payload = words.drop(2).joinToString("").chunked(2).map { it.toInt(16).toByte() }.toByteArray()
                val bytes = byteArrayOf(0, 0, 0, 42, tag.toByte()) + payload
                val physical = dir.resolve("frame")
                Files.write(physical, bytes + byteArrayOf(0, 0, 0, 43, 6))
                RandomAccessFile(physical.toFile(), "r").use { file ->
                    val frames = LegacyFrameReader(file, version, strings.size())
                    assertEquals(42, frames.readNodeId())
                    assertEquals(bytes.size.toLong(), file.filePointer)
                    assertEquals(43, frames.readNodeId())
                    assertEquals(file.length(), file.filePointer)
                }
                val input = DataInputStream(bytes.inputStream())
                val expected = expectedNode(tag, version)
                assertEquals(expected, readGraphNode(input, strings, version))
                assertEquals(0, input.available())
                // Version 4 changes admission, not the version-3 record payload.
                if (version == 3) {
                    assertCurrentFrame(expected, bytes, strings, physical)
                }
                if (version == 3) {
                    val output = ByteArrayOutputStream()
                    assertEquals(tag, writeGraphNode(DataOutputStream(output), expected, strings))
                    assertContentEquals(bytes, output.toByteArray(), "tag $tag")
                }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    private fun assertCurrentFrame(expected: Node, bytes: ByteArray, strings: StringTable, physical: java.nio.file.Path) {
        assertEquals(expected, readGraphNode(DataInputStream(bytes.inputStream()), strings, 4))
        RandomAccessFile(physical.toFile(), "r").use { file ->
            assertEquals(42, LegacyFrameReader(file, 4, strings.size()).readNodeId())
            assertEquals(bytes.size.toLong(), file.filePointer)
        }
    }

    @Test
    fun `strict walker rejects corrupt counts tagged values string references and deep lists`() {
        val file = Files.createTempFile("legacy-node-frame", ".bin")
        try {
            val resource = byteArrayOf(0, 0, 0, 42, 14, 0, 0, 0, 0, 0, 0, 0, 0)
            val suffix = byteArrayOf(0, 0, 0, 0, 0)
            val invalid = listOf(
                byteArrayOf(0, 0, 0, 42, 1, 0, 0, 0, 2), // string outside dictionary
                resource + byteArrayOf(99, 0, 0, 0, 0) + suffix, // unknown literal
                resource + byteArrayOf(8, 0x7f, -1, -1, -1) + suffix, // oversized list
                resource + byteArrayOf(8, -1, -1, -1, -1) + suffix,
                resource + ByteArray(5 * 129) { byteArrayOf(8, 0, 0, 0, 1)[it % 5] } + byteArrayOf(6) + suffix
            )
            Files.write(file, invalid.first())
            RandomAccessFile(file.toFile(), "r").use {
                assertEquals(42, LegacyFrameReader(it, 3).readNodeId())
                assertEquals(it.length(), it.filePointer)
            }
            for (record in invalid) {
                Files.write(file, record)
                RandomAccessFile(file.toFile(), "r").use {
                    assertFails { LegacyFrameReader(it, 3, 1).readNodeId() }
                }
            }
        } finally {
            Files.deleteIfExists(file)
        }
    }

    @Suppress("CyclomaticComplexMethod") // Independent examples for every historical record kind.
    private fun expectedNode(tag: Int, version: Int): Node {
        val id = NodeId(42)
        val a = TypeDescriptor("a")
        val c = TypeDescriptor("c")
        val method = MethodDescriptor(a, "b", listOf(c), a)
        return when (tag) {
            0 -> IntConstant(id, -2)
            1 -> StringConstant(id, "c")
            2 -> LongConstant(id, -2L)
            3 -> FloatConstant(id, 1.5f)
            4 -> DoubleConstant(id, 1.5)
            5 -> BooleanConstant(id, true)
            6 -> NullConstant(id)
            7 -> EnumConstant(id, a, "b", listOf(null, listOf("c")))
            8 -> LocalVariable(id, "b", c, method)
            9 -> FieldNode(id, FieldDescriptor(a, "b", c), true)
            10 -> ParameterNode(id, 3, c, method)
            11 -> ReturnNode(id, method, c)
            12 -> CallSiteNode(id, method, MethodDescriptor(a, "b", emptyList(), c), null, NodeId(7), listOf(NodeId(7), NodeId(8)))
            13 -> AnnotationNode(id, "a", "b", "c", mapOf("c" to when (version) {
                1 -> "a"
                2 -> listOf(null, "b")
                else -> EnumValueReference("a", "b")
            }))
            14 -> ResourceValueNode(id, "a", "b", null, "c", null)
            15 -> ResourceFileNode(id, "a", "b", "c", "b")
            16 -> ClassConstant(id, "c")
            else -> error("unrecognized fixture tag $tag")
        }
    }
}
