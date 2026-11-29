package io.johnsonlee.graphite.ir

import com.google.protobuf.ByteString
import io.johnsonlee.graphite.ir.v1.DatasetSpec
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.Trailer

const val IR_DATASET_VERSION = 2
const val IR_DATASET_CAPABILITY = "graphite.dataset/1"
private const val MAX_SCOPE_BYTES = 4096
private const val MAX_WIRE_BYTES = 4 * 1024 * 1024

/** Consumers must accept the whole independent inventory and all its records, or fail the import. */
interface IrDatasetSink {
    fun begin(recordScope: String, nodeScope: String, spec: ByteArray)
    fun record(bytes: ByteArray, savedNodeId: (UInt) -> UInt)
}

internal class IrDatasetTransport(private val sink: IrDatasetSink?) {
    private var enabled = false
    private var started = false
    private var records = 0L

    fun header(header: Header) {
        when (header.schemaVersion) {
            IR_SCHEMA_VERSION -> ensure(header.requiredCapabilitiesCount == 0, "Legacy IR cannot require dataset capabilities")
            IR_DATASET_VERSION -> {
                ensure(header.requiredCapabilitiesList == listOf(IR_DATASET_CAPABILITY), "Unsupported IR dataset capabilities")
                ensure(sink != null, "IR v2 requires a dataset consumer")
                enabled = true
            }
            else -> throw IrFormatException("Unsupported IR schema version ${header.schemaVersion}")
        }
    }

    fun begin(spec: DatasetSpec) {
        ensure(enabled && !started, "Unexpected IR dataset declaration")
        val scopes = listOf(spec.producerRecordScope, spec.producerNodeScope)
        ensure(scopes.distinct().size == scopes.size && scopes.all(::validScope),
            "IR requires distinct explicit producer record and node scopes")
        checkNotNull(sink).begin(scopes[0], scopes[1], item(spec.specJson))
        started = true
    }

    fun record(bytes: ByteString, savedNodeId: (UInt) -> UInt) {
        ensure(started, "IR fact record without dataset declaration")
        checkNotNull(sink).record(item(bytes), savedNodeId)
        records = Math.addExact(records, 1)
    }

    fun trailer(trailer: Trailer) {
        ensure(if (enabled) started && trailer.hasFactCount() && trailer.factCount == records else !trailer.hasFactCount(),
            "Missing dataset or inconsistent IR trailer fact count")
    }

    private fun validScope(scope: String) = scope.startsWith("producer:") && scope.length > "producer:".length &&
        scope.toByteArray(Charsets.UTF_8).size <= MAX_SCOPE_BYTES && scope.none(Char::isISOControl)

    private fun item(bytes: ByteString): ByteArray {
        ensure(bytes.size() in 1..MAX_WIRE_BYTES, "Invalid IR dataset JSON item length")
        return bytes.toByteArray()
    }

    private fun ensure(condition: Boolean, message: String) {
        if (!condition) throw IrFormatException(message)
    }
}
