package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.FieldDescriptor
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import java.io.ByteArrayInputStream
import java.io.DataInputStream
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals

internal class SpillSchemaCodecTest : MmapGraphBuilderTestSupport() {
    @Test
    fun `all private spill kinds retain independent v1 bytes and provenance`() {
        val id = NodeId(7)
        val type = TypeDescriptor("T")
        val other = TypeDescriptor("U")
        val caller = makeMethod("T", "caller")
        val callee = makeMethod("T", "callee")
        // Literal byte oracles: no catalogue, generated tag constants or codec
        // helpers construct them. UTF-8 is inline; types/methods use local indexes.
        val cases = listOf(
            IntConstant(id, -7) to "00 fffffff9",
            StringConstant(id, "é") to "01 00000002 c3a9",
            LongConstant(id, 2L) to "02 0000000000000002",
            FloatConstant(id, -0.0f) to "03 80000000",
            DoubleConstant(id, -0.0) to "04 8000000000000000",
            BooleanConstant(id, true) to "05 01",
            NullConstant(id) to "06",
            EnumConstant(id, type, "E", listOf(null)) to "07 00000000 00000001 45 00000001 06",
            LocalVariable(id, "x", type, caller) to "08 00000001 78 00000000 00000000",
            FieldNode(id, FieldDescriptor(type, "f", other), false) to "09 00000000 00000001 66 00000001 00",
            ParameterNode(id, 2, type, caller) to "0a 00000002 00000000 00000000",
            ReturnNode(id, caller, type) to "0b 00000000 01 00000000",
            CallSiteNode(id, caller, callee, null, NodeId(5), listOf(NodeId(6), NodeId(6)), -1, NodeId(4)) to
                "0c 00000000 00000001 ffffffff 00000005 00000002 00000006 00000006 ffffffff 00000004",
            AnnotationNode(id, "A", "C", "m", linkedMapOf("k" to null)) to
                "0d 00000001 41 00000001 43 00000001 6d 00000001 00000001 6b 06",
            ResourceValueNode(id, "p", "k", null, "f", null) to "0e 00000001 70 00000001 6b 06 00000001 66 00",
            ResourceFileNode(id, "p", "s", "f", "") to "0f 00000001 70 00000001 73 00000001 66 01 00000000",
            ClassConstant(id, "[I") to "10 00000002 5b49")
        for ((node, payload) in cases) {
            val expected = ("00000007" + payload.replace(" ", "")).chunked(2).map { it.toInt(16).toByte() }.toByteArray()
            val builder = MmapGraphBuilder()
            try {
                assertContentEquals(expected, bytes { builder.writeSpillNode(this, node) }, node.javaClass.simpleName)
                val input = DataInputStream(ByteArrayInputStream(expected))
                assertEquals(node, MmapGraphBuilder.deserializeNode(input, listOf(caller, callee), listOf(type, other)))
                assertEquals(0, input.available(), node.javaClass.simpleName)
            } finally {
                (builder.build() as MmapGraph).close()
            }
        }
    }
}
