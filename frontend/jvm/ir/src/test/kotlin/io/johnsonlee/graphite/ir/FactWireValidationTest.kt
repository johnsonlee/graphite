package io.johnsonlee.graphite.ir

import com.google.protobuf.UnknownFieldSet
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactList
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue

class FactWireValidationTest {
    @Test
    fun `a decoded inventory still rejects unknown fields`() {
        val fields = UnknownFieldSet.newBuilder()
            .addField(99, UnknownFieldSet.Field.newBuilder().addVarint(1).build())
            .build()
        val inventory = FactInventory.newBuilder().setUnknownFields(fields).build()
        val error = assertFailsWith<FactInventoryException> { FactInventories.check(inventory) { true } }
        assertTrue("fields [99]" in error.message.orEmpty())
    }

    @Test
    fun `the budget aware adapter preserves derived records`() {
        val graph = DefaultGraph.Builder().build()
        val identity = FactInventories.ENUM_DECLARATION
        assertEquals(
            FactInventories.derivedFamily(graph, identity),
            FactInventories.derivedFamily(graph, identity, null, null))
    }

    @Test
    fun `an overwritten oneof arm must not hide unknown wire fields`() {
        fun wire(write: com.google.protobuf.CodedOutputStream.() -> Unit): ByteArray {
            val buffer = java.io.ByteArrayOutputStream()
            val stream = com.google.protobuf.CodedOutputStream.newInstance(buffer)
            stream.write()
            stream.flush()
            return buffer.toByteArray()
        }
        val unknown = UnknownFieldSet.newBuilder().addField(99, UnknownFieldSet.Field.newBuilder().addVarint(1).build()).build()
        val value = wire {
            writeMessage(10, FactList.newBuilder().setUnknownFields(unknown).build())
            writeString(7, "kept")
        }
        val field = wire { writeByteArray(2, value) }
        val record = wire { writeByteArray(1, field) }
        val family = wire {
            writeMessage(1, FactIdentity.newBuilder().setNamespace("sample").setName("event").setVersion(1).build())
            writeMessage(2, FactRole.newBuilder().setName("value").setType(FactType.FACT_TYPE_VALUE).build())
            writeByteArray(5, record)
        }
        val inventory = wire {
            writeUInt32(1, 1)
            writeByteArray(2, family)
        }
        val error = assertFailsWith<FactInventoryException> { FactInventories.parse(inventory) { true } }
        assertTrue("fields" in error.message.orEmpty())

        val chunk = wire { writeByteArray(Chunk.FACTS_FIELD_NUMBER, inventory) }
        val frame = wire {
            writeUInt32NoTag(chunk.size)
            writeRawBytes(chunk)
        }
        val header = IrStream().header(version = 2).chunks.single()
        val stream = wire { writeMessageNoTag(header) } + frame
        val rejected = assertFailsWith<IrFormatException> { IrReader().read(stream.inputStream()) }
        assertTrue("fields" in rejected.message.orEmpty())
    }

    @Test
    fun `the wire check rejects invalid fields and malformed frames`() {
        val wrongContractVersionType = byteArrayOf(10, 0)
        val invalidWireType = assertFailsWith<FactInventoryException> {
            FactInventories.parse(wrongContractVersionType) { true }
        }
        assertTrue("wire type" in invalidWireType.message.orEmpty())

        val endGroupFrame = byteArrayOf(1, 12)
        val truncatedFrame = byteArrayOf(4, 8, 1)
        val negativeFrameSize = byteArrayOf(-1, -1, -1, -1, 15)
        for (frame in listOf(endGroupFrame, truncatedFrame, negativeFrameSize)) {
            assertFailsWith<IrFormatException> { readFactAwareChunk(frame.inputStream()) }
        }
        assertNull(readFactAwareChunk(byteArrayOf().inputStream()))
    }
}
