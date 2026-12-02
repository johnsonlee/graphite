package io.johnsonlee.graphite.ir

import com.google.protobuf.ByteString
import com.google.protobuf.CodedOutputStream
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.Completeness
import io.johnsonlee.graphite.ir.v1.DatasetSpec
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.Trailer
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull

/** Both pre-merge trailer dialects remain inputs; new writers use an unambiguous field 6. */
class IrTrailerCompatibilityTest {
    private class Sink : IrExtendedDatasetSink {
        var records = 0
        var qualifications = 0
        override fun begin(recordScope: String, nodeScope: String, spec: ByteArray) = Unit
        override fun beginExtended(recordScope: String, nodeScope: String, spec: ByteArray, savedNodeId: (UInt) -> UInt) = Unit
        override fun record(bytes: ByteArray, savedNodeId: (UInt) -> UInt) { records++ }
        override fun qualification(bytes: ByteArray, savedNodeId: (UInt) -> UInt) { qualifications++ }
    }

    private fun trailer(legacy: List<Long> = emptyList(), canonical: List<Long> = emptyList(), completeness: Boolean = false,
                        qualifications: Long? = null): Trailer {
        val bytes = ByteArrayOutputStream()
        val wire = CodedOutputStream.newInstance(bytes)
        legacy.forEach { wire.writeUInt64(4, it) }
        if (completeness) wire.writeMessage(4, Completeness.getDefaultInstance())
        qualifications?.let { wire.writeUInt64(5, it) }
        canonical.forEach { wire.writeUInt64(6, it) }
        wire.flush()
        return Trailer.parseFrom(bytes.toByteArray())
    }

    private fun read(tail: Trailer, version: Int = 3, records: Int = 0, qualifications: Int = 0): Sink {
        val out = ByteArrayOutputStream()
        val header = Header.newBuilder().setLanguage("test").setSchemaVersion(version)
        if (version > 1) header.addRequiredCapabilities(if (version == 3) IR_EXTENDED_DATASET_CAPABILITY else IR_DATASET_CAPABILITY)
        Chunk.newBuilder().setHeader(header).build().writeDelimitedTo(out)
        if (version > 1) {
            Chunk.newBuilder().setDataset(DatasetSpec.newBuilder().setProducerRecordScope("producer:records")
                .setProducerNodeScope("producer:nodes").setSpecJson(ByteString.copyFromUtf8("{}"))).build().writeDelimitedTo(out)
            repeat(records) { Chunk.newBuilder().setFactRecord(ByteString.copyFromUtf8("{}")).build().writeDelimitedTo(out) }
            repeat(qualifications) { Chunk.newBuilder().setQualificationItem(ByteString.copyFromUtf8("{}")).build().writeDelimitedTo(out) }
        }
        Chunk.newBuilder().setTrailer(tail).build().writeDelimitedTo(out)
        val sink = Sink()
        val (graph, _) = IrReader().read(ByteArrayInputStream(out.toByteArray()), sink)
        if (tail.hasCompleteness()) assertNotNull(graph.analysisCompleteness())
        assertEquals(records, sink.records)
        assertEquals(qualifications, sink.qualifications)
        return sink
    }

    @Test
    fun legacyAndCanonicalCountsCoexistWithMainCompleteness() {
        read(trailer(completeness = true), version = 1)
        for (version in listOf(2, 3)) {
            val qualifications = if (version == 3) 1L else null
            for (count in listOf(0L, 1L)) {
                val tails = listOf(
                    trailer(legacy = listOf(count), completeness = true, qualifications = qualifications),
                    trailer(canonical = listOf(count), completeness = true, qualifications = qualifications),
                    trailer(legacy = listOf(count), canonical = listOf(count), completeness = true, qualifications = qualifications))
                for (tail in tails) read(tail, version, count.toInt(), qualifications?.toInt() ?: 0)
            }
        }
    }

    @Test
    fun repeatedSingularCountsKeepLastValueButConflictingAliasesFail() {
        read(trailer(legacy = listOf(7, 0), qualifications = 0))
        read(trailer(canonical = listOf(7, 0), qualifications = 0))
        assertFailsWith<IrFormatException> { read(trailer(legacy = listOf(1), canonical = listOf(0), qualifications = 0)) }
        assertFailsWith<IrFormatException> { read(trailer(legacy = listOf(0), canonical = listOf(1), qualifications = 0)) }
    }

    @Test
    fun explicitZeroIsRequiredAndLegacyStreamsCannotCarryFacts() {
        assertFailsWith<IrFormatException> { read(trailer(qualifications = 0)) }
        assertFailsWith<IrFormatException> { read(trailer(legacy = listOf(0)), version = 1) }
        assertFailsWith<IrFormatException> { read(trailer(canonical = listOf(0)), version = 1) }
        assertFailsWith<IrFormatException> { read(trailer(canonical = listOf(0), qualifications = 0), records = 1) }
    }
}
