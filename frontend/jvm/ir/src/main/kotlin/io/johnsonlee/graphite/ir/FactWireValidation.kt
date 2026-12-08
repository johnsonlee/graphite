package io.johnsonlee.graphite.ir

import com.google.protobuf.CodedInputStream
import com.google.protobuf.Descriptors.Descriptor
import com.google.protobuf.Descriptors.FieldDescriptor.JavaType
import com.google.protobuf.WireFormat
import io.johnsonlee.graphite.graph.GraphWorkBatchConsumer
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.FactInventory
import java.io.InputStream

private const val FACT_RECURSION_LIMIT = 100

/** Check the wire before oneof decoding can discard an earlier member's unknown fields. */
internal fun checkFactWire(bytes: ByteArray, work: GraphWorkBatchConsumer?) =
    checkFactMessage(CodedInputStream.newInstance(bytes), FactInventory.getDescriptor(), work, 0)

/** Only fact payloads are strict. Other fields retain the Graph IR compatibility rules. */
internal fun readFactAwareChunk(stream: InputStream): Chunk? {
    val bytes = readChunkFrame(stream) ?: return null
    val input = CodedInputStream.newInstance(bytes)
    while (!input.isAtEnd) {
        val tag = input.readTag()
        if (WireFormat.getTagFieldNumber(tag) == Chunk.FACTS_FIELD_NUMBER &&
            WireFormat.getTagWireType(tag) == WireFormat.WIRETYPE_LENGTH_DELIMITED) {
            val limit = input.pushLimit(input.readRawVarint32())
            try {
                checkFactMessage(input, FactInventory.getDescriptor(), null, 0)
            } catch (error: FactInventoryException) {
                throw IrFormatException("IR fact inventory: ${error.message}", error)
            } finally {
                input.popLimit(limit)
            }
        } else if (!input.skipField(tag)) {
            throw IrFormatException("IR chunk has an unexpected end-group")
        }
    }
    return Chunk.parseFrom(bytes)
}

private fun readChunkFrame(stream: InputStream): ByteArray? {
    val first = stream.read()
    if (first < 0) return null
    val length = CodedInputStream.readRawVarint32(first, stream)
    if (length < 0) throw IrFormatException("IR chunk declares a negative size")
    val bytes = stream.readNBytes(length)
    if (bytes.size != length) throw IrFormatException("IR chunk is truncated")
    return bytes
}

private fun checkFactMessage(
    input: CodedInputStream,
    descriptor: Descriptor,
    work: GraphWorkBatchConsumer?,
    depth: Int
) {
    checkFactNesting(depth)
    while (!input.isAtEnd) {
        checkFactReadInterrupted()
        work?.consume()
        val tag = input.readTag()
        val number = WireFormat.getTagFieldNumber(tag)
        val field = descriptor.findFieldByNumber(number)
            ?: throw FactInventoryException("${descriptor.name} carries fields the fact contract does not define: $number")
        val wireType = WireFormat.getTagWireType(tag)
        if (wireType != field.liteType.wireType) {
            throw FactInventoryException("${field.fullName} carries an invalid wire type")
        }
        if (field.javaType == JavaType.MESSAGE) {
            val limit = input.pushLimit(input.readRawVarint32())
            checkFactMessage(input, field.messageType, work, depth + 1)
            input.popLimit(limit)
        } else {
            input.skipField(tag)
        }
    }
}

private fun checkFactNesting(depth: Int) {
    if (depth > FACT_RECURSION_LIMIT) throw FactInventoryException("The fact inventory exceeds the message nesting limit")
}

internal fun checkFactReadInterrupted() {
    if (Thread.currentThread().isInterrupted) throw InterruptedException("Fact inventory read interrupted")
}
