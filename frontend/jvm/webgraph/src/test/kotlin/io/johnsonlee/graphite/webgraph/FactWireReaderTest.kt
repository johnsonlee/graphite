package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails

class FactWireReaderTest {
    private val id = DefinitionId("tests", "all-fields", "1")
    private val ref = RecordRef("s", id, "0")

    @Test
    fun transportHeaderRetainsSnapshotsAndRejectsDuplicateScope() {
        val bytes = """{"scope":"s","base_binding":"b","families":[],"runs":[],"coverage":[],
            "dependencies":[{"scope":"upstream","base_binding":"source","catalog_sha256":"seal"}]}"""
        val result = FactTransportCodec.spec(bytes.toByteArray())
        assertEquals("s", result.scope)
        assertEquals("upstream", result.dependencies.single().scope)
        assertEquals("seal", result.dependencies.single().catalogSha256)
        val duplicateScope = bytes.replaceFirst("{", """{"scope":"other",""")
        assertFails { FactTransportCodec.spec(duplicateScope.toByteArray()) }
    }

    @Test
    fun allDefinitionAndValueVariantsRetainTheirTypesAndWidths() {
        val types = FactType.Scalar.entries.associate { it.name to FactRole(it, true) } + mapOf(
            "nullable" to FactRole(FactType.Nullable(FactType.Scalar.STRING), false),
            "opaque" to FactRole(FactType.Opaque("grammar"), true), "ref" to FactRole(FactType.RecordRef(id), true),
            "list" to FactRole(FactType.ListOf(FactType.Scalar.NULL, ordered = true, allowDuplicates = true), false),
            "fields" to FactRole(FactType.Record(mapOf("x" to FactRole(FactType.Scalar.BOOL, false))), true)
        )
        val definition = FactDefinition(id, "all types", types, dependencies = setOf(id))
        assertEquals(definition, FactWireReader.definition(FactJson.read(FactJson.bytes(FactWire.definition(definition)))))
        val record = FactRecord(ref, mapOf(
            "bool" to FactValue.Bool(false), "u32" to FactValue.U32(UInt.MAX_VALUE),
            "i32" to FactValue.I32(Int.MIN_VALUE), "u64" to FactValue.U64(ULong.MAX_VALUE), "i64" to FactValue.I64(Long.MIN_VALUE),
            "f32" to FactValue.F32(0x7fc01234u), "f64" to FactValue.F64(0x8000000000000000uL),
            "opaque" to FactValue.Opaque("grammar", "data"), "ref" to FactValue.Ref(ref),
            "list" to FactValue.ListValue(listOf(FactValue.Null, FactValue.Null)),
            "fields" to FactValue.Record(mapOf("emoji" to FactValue.Text("🙂")))
        ))
        assertEquals(record, FactWireReader.record(FactJson.read(FactJson.bytes(FactWire.record(record)))))
        for (status in listOf(FactCoverage.Partial(listOf("gap")), FactCoverage.Unknown)) {
            val claim = CoverageClaim("s", id, "input", mapOf("k" to "v"), status)
            assertEquals(claim, FactWireReader.coverage(FactJson.read(FactJson.bytes(FactWire.coverage(claim)))))
        }
        val run = RunProvenance("r", "p", "v", listOf("a"), mapOf("x" to "y"))
        assertEquals(run, FactWireReader.run(FactJson.read(FactJson.bytes(FactWire.provenance(run)))))
    }

    @Test
    fun malformedInputsRejectUnknownFieldsDuplicateNamesAndInvalidExactValues() {
        for (raw in listOf("""{"a":0,"a":1}""", "[]true", "1.2", "-0", "1".repeat(24), "[".repeat(97),
            """"\uD800"""", """{"\uDC00":0}""", "")) {
            assertFails { FactJson.read(raw.toByteArray()) }
        }
        assertFails { FactJson.read(byteArrayOf(0xff.toByte())) }
        assertFails { FactJson.bytes(mapOf("oversize" to "x".repeat(FACT_ITEM_BYTES))) }
        for (bad in listOf(
            """{"kind":"u64","value":"01"}""", """{"kind":"u32","value":4294967296}""", """{"kind":"i64","value":1}""",
            """{"kind":"f64","value":"ABCDEF"}""", """{"kind":"i32","value":"0"}""",
            """{"kind":"u32","value":0,"extra":2}""", """{"kind":"bool","value":"false"}""",
            """{"kind":"null","value":true}""", """{"kind":"unknown"}""", """{"kind":"unknown","value":"x"}""",
            """{"kind":"list_tree","value":[{"op":"bad"}]}"""
        )) {
            val row = FactJson.read(FactJson.bytes(FactWire.record(FactRecord(ref, emptyMap())))).asJsonObject
            row["roles"].asJsonObject.add("v", FactJson.read(bad.toByteArray()))
            assertFails { FactWireReader.record(row) }
        }
        val claim = FactWire.coverage(CoverageClaim("s", id, "input", emptyMap()))
        val unknown = FactJson.read(FactJson.bytes(claim)).asJsonObject
        val omitted = unknown.deepCopy().also { it.remove("coverage") }
        assertEquals(FactCoverage.Unknown, FactWireReader.coverage(omitted).coverage)
        unknown["coverage"].asJsonObject.addProperty("kind", "other")
        assertFails { FactWireReader.coverage(unknown) }
    }
}
