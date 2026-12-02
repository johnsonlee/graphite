package io.johnsonlee.graphite.ir

import com.google.protobuf.ByteString
import io.johnsonlee.graphite.ir.v1.DatasetSpec
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.Trailer

const val IR_DATASET_VERSION = 2
const val IR_EXTENDED_DATASET_VERSION = 3
const val IR_EXTENDED_DATASET_CAPABILITY = "graphite.dataset/2"
const val IR_DATASET_CAPABILITY = "graphite.dataset/1"
private const val MAX_SCOPE_BYTES = 4096
private const val MAX_WIRE_BYTES = 4 * 1024 * 1024

/** Consumers must accept the whole independent inventory and all its records, or fail the import. */
interface IrDatasetSink {
    fun begin(recordScope: String, nodeScope: String, spec: ByteArray)
    fun record(bytes: ByteArray, savedNodeId: (UInt) -> UInt)
}

/** Opt in to v3. Older consumers cannot silently read a partial inventory. */
interface IrExtendedDatasetSink : IrDatasetSink {
    fun beginExtended(recordScope: String, nodeScope: String, spec: ByteArray, savedNodeId: (UInt) -> UInt)
    fun qualification(bytes: ByteArray, savedNodeId: (UInt) -> UInt)
}

private const val LEGACY_FACT_COUNT_FIELD = 4

internal class IrDatasetTransport(private val sink: IrDatasetSink?) {
    private var enabled = false
    private var extended = false
    private var qualifications = 0L
    private var started = false
    private var records = 0L

    fun header(header: Header) {
        when (header.schemaVersion) {
            IR_SCHEMA_VERSION -> ensure(header.requiredCapabilitiesCount == 0, "Legacy IR cannot require dataset capabilities")
            IR_DATASET_VERSION, IR_EXTENDED_DATASET_VERSION -> {
                extended = header.schemaVersion == IR_EXTENDED_DATASET_VERSION
                val capability = if (extended) IR_EXTENDED_DATASET_CAPABILITY else IR_DATASET_CAPABILITY
                ensure(header.requiredCapabilitiesList == listOf(capability), "Unsupported IR dataset capabilities")
                ensure(!extended || sink is IrExtendedDatasetSink, "IR v3 requires an extended dataset consumer")
                ensure(sink != null, "IR v2 requires a dataset consumer")
                enabled = true
            }
            else -> throw IrFormatException("Unsupported IR schema version ${header.schemaVersion}")
        }
    }

    fun begin(spec: DatasetSpec, savedNodeId: (UInt) -> UInt) {
        ensure(enabled && !started, "Unexpected IR dataset declaration")
        val scopes = listOf(spec.producerRecordScope, spec.producerNodeScope)
        ensure(scopes.distinct().size == scopes.size && scopes.all(::validScope),
            "IR requires distinct explicit producer record and node scopes")
        if (extended) (sink as IrExtendedDatasetSink).beginExtended(scopes[0], scopes[1], item(spec.specJson), savedNodeId)
        else checkNotNull(sink).begin(scopes[0], scopes[1], item(spec.specJson))
        started = true
    }

    fun record(bytes: ByteString, savedNodeId: (UInt) -> UInt) {
        ensure(started, "IR fact record without dataset declaration")
        checkNotNull(sink).record(item(bytes), savedNodeId)
        records = Math.addExact(records, 1)
    }

    fun qualification(bytes: ByteString, savedNodeId: (UInt) -> UInt) {
        ensure(extended && started, "Unexpected IR qualification")
        (sink as IrExtendedDatasetSink).qualification(item(bytes), savedNodeId)
        qualifications = Math.addExact(qualifications, 1)
    }

    fun trailer(trailer: Trailer) {
        ensure(if (extended) trailer.hasQualificationCount() && trailer.qualificationCount == qualifications
            else !trailer.hasQualificationCount(), "Inconsistent IR qualification count")
        // Before completeness joined the IR, dataset writers used field 4 VARINT.
        // The generated parser retains that wire type as unknown beside field 4's message.
        // Preserve protobuf singular-scalar semantics: the last legacy occurrence wins.
        val legacy = trailer.unknownFields.getField(LEGACY_FACT_COUNT_FIELD).varintList.lastOrNull()
        val canonical = trailer.factCount.takeIf { trailer.hasFactCount() }
        ensure(legacy == null || canonical == null || legacy == canonical, "Conflicting IR trailer fact counts")
        val facts = canonical ?: legacy
        ensure(if (enabled) started && facts != null && facts == records else facts == null,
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
