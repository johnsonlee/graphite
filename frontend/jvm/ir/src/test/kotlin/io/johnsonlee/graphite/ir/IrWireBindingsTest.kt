package io.johnsonlee.graphite.ir

import com.google.protobuf.ByteString
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.DatasetSpec
import io.johnsonlee.graphite.ir.v1.Trailer
import java.nio.file.Files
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

    private fun datasetStream(declare: Boolean = true, version: Int = IR_DATASET_VERSION): IrStream {
        val stream = IrStream().header(version = version)
        val capability = if (version == IR_EXTENDED_DATASET_VERSION) IR_EXTENDED_DATASET_CAPABILITY else IR_DATASET_CAPABILITY
        val header = stream.chunks.first().header.toBuilder().addRequiredCapabilities(capability)
        stream.chunks[0] = Chunk.newBuilder().setHeader(header).build()
        if (declare) {
            val spec = DatasetSpec.newBuilder().setProducerRecordScope("producer:records").setProducerNodeScope("producer:nodes")
                .setSpecJson(ByteString.copyFromUtf8("{}"))
            stream.chunk(Chunk.newBuilder().setDataset(spec).build())
        }
        return stream
    }

    @Test
    fun `path reader streams records through the supplied sink and resolves forward node IDs`() {
        val bytes = ByteString.copyFromUtf8("""{"request":"C7"}""")
        val stream = datasetStream().chunk(Chunk.newBuilder().setFactRecord(bytes).build())
            .node(0) { mergeFrom(byteArrayOf(0x42, 0)) } // NullConstant, reached by a forward reference in the payload.
        val sink = object : IrDatasetSink {
            val seen = mutableListOf<String>()
            override fun begin(recordScope: String, nodeScope: String, spec: ByteArray) {
                seen += "$recordScope/$nodeScope/${spec.decodeToString()}"
            }
            override fun record(bytes: ByteArray, savedNodeId: (UInt) -> UInt) {
                seen += "${bytes.decodeToString()}/${savedNodeId(0u)}"
            }
        }
        val trailer = Trailer.newBuilder().setNodeCount(1).setFactCount(1).build()
        val file = Files.createTempFile("graphite-fact-transport", ".ir")
        try {
            Files.write(file, stream.bytes(trailer))
            val (_, summary) = IrReader().read(file, sink)
            assertEquals(1L, summary.nodeCount)
            assertEquals(listOf("producer:records/producer:nodes/{}", """{"request":"C7"}/1"""), sink.seen)
        } finally {
            Files.deleteIfExists(file)
        }
    }

    @Test
    fun `qualified frames require a v3 declaration and resolve forward node anchors`() {
        val frame = Chunk.newBuilder().setQualificationItem(ByteString.copyFromUtf8("""{"anchor":0}""")).build()
        val stream = datasetStream(version = IR_EXTENDED_DATASET_VERSION).chunk(frame).node(0) { mergeFrom(byteArrayOf(0x42, 0)) }
        val sink = object : IrExtendedDatasetSink {
            var seen: Pair<String, UInt>? = null
            override fun begin(recordScope: String, nodeScope: String, spec: ByteArray) = Unit
            override fun beginExtended(recordScope: String, nodeScope: String, spec: ByteArray, savedNodeId: (UInt) -> UInt) = Unit
            override fun record(bytes: ByteArray, savedNodeId: (UInt) -> UInt) = error("Unexpected fact record")
            override fun qualification(bytes: ByteArray, savedNodeId: (UInt) -> UInt) {
                seen = bytes.decodeToString() to savedNodeId(0u)
            }
        }
        val trailer = Trailer.newBuilder().setNodeCount(1).setFactCount(0).setQualificationCount(1)
        IrReader().read(stream.bytes(trailer.build()).inputStream(), sink)
        assertEquals("""{"anchor":0}""" to 1u, sink.seen)
        assertEquals("Inconsistent IR qualification count", assertFailsWith<IrFormatException> {
            IrReader().read(stream.bytes(trailer.setQualificationCount(2).build()).inputStream(), sink)
        }.message)
        for (bad in listOf(datasetStream(), datasetStream(declare = false, version = IR_EXTENDED_DATASET_VERSION))) {
            assertEquals("Unexpected IR qualification", assertFailsWith<IrFormatException> {
                IrReader().read(bad.chunk(frame).bytes().inputStream(), sink)
            }.message)
        }
    }

    @Test
    fun `invalid or undeclared fact frames fail before invoking the record consumer`() {
        val sink = object : IrDatasetSink {
            override fun begin(recordScope: String, nodeScope: String, spec: ByteArray) = Unit
            override fun record(bytes: ByteArray, savedNodeId: (UInt) -> UInt) = error("invalid frame reached the consumer")
        }
        for ((declared, payload, message) in listOf(
            Triple(false, ByteString.copyFromUtf8("{}"), "IR fact record without dataset declaration"),
            Triple(true, ByteString.EMPTY, "Invalid IR dataset JSON item length"))) {
            val stream = datasetStream(declared).chunk(Chunk.newBuilder().setFactRecord(payload).build())
            val error = assertFailsWith<IrFormatException> { IrReader().read(stream.bytes().inputStream(), sink) }
            assertEquals(message, error.message)
        }
    }

    @Test
    fun `historical extension field numbers decode exact values and presence`() {
        val stream = datasetStream()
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
