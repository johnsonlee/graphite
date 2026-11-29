package io.johnsonlee.graphite.ir

import com.google.protobuf.ByteString
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.DatasetSpec
import io.johnsonlee.graphite.ir.v1.Trailer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/** Hardcoded tags are a wire oracle independent of the catalogue and generated protobuf builders. */
class IrWireBindingsTest {
    private val descriptor = "Lsample/A;"
    // Node.class_constant = 18, ClassConstant.descriptor_string = 1 (string id zero).
    private val classLiteral = byteArrayOf(0x92.toByte(), 0x01, 0x02, 0x08, 0x00)
    // Node.call_site = 16, empty message. Ordinal and origin are genuinely absent.
    private val bareCall = byteArrayOf(0x82.toByte(), 0x01, 0x00)
    // CallSite.ordinal = 6, sint32 -2 (zigzag 3). Explicit origin = 7, node id zero.
    private val derived = byteArrayOf(0x82.toByte(), 0x01, 0x04, 0x30, 0x03, 0x38, 0x00)

    @Test
    fun `historical extension field numbers decode exact values and presence`() {
        val stream = IrStream().header(version = 2)
        val h = stream.chunks[0].header.toBuilder().addRequiredCapabilities(IR_DATASET_CAPABILITY)
        stream.chunks[0] = Chunk.newBuilder().setHeader(h).build()
        stream.chunk(Chunk.newBuilder().setDataset(DatasetSpec.newBuilder()
            .setProducerRecordScope("producer:records").setProducerNodeScope("producer:nodes")
            .setSpecJson(ByteString.copyFromUtf8("{}"))).build())
        stream.str(descriptor)
        stream.node(0) { mergeFrom(bareCall) }.node(1) { mergeFrom(derived) }.node(2) { mergeFrom(classLiteral) }
        val sink = object : IrDatasetSink {
            override fun begin(recordScope: String, nodeScope: String, spec: ByteArray) = Unit
            override fun record(bytes: ByteArray, savedNodeId: (UInt) -> UInt) = error("no fact frames in fixture")
        }
        val trailer = Trailer.newBuilder().setNodeCount(3).setStringCount(1).setFactCount(0).build()
        val graph = IrReader().read(stream.bytes(trailer).inputStream(), sink).first
        assertEquals(null, (graph.node(NodeId(1)) as CallSiteNode).ordinal)
        val site = graph.node(NodeId(2)) as CallSiteNode
        assertEquals(-2, site.ordinal)
        assertEquals(NodeId(1), site.origin)
        assertEquals(descriptor, (graph.node(NodeId(3)) as ClassConstant).value)
    }

    @Test
    fun `v1 refuses either extension before resolving its payload`() {
        for (wire in listOf(classLiteral, derived)) {
            val bytes = IrStream().header().node(0) { mergeFrom(wire) }.bytes()
            val error = assertFailsWith<IrFormatException> { IrReader().read(bytes.inputStream()) }
            assertEquals("Extended node fields require IR v2", error.message)
        }
    }
}
