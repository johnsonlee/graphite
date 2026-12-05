package io.johnsonlee.graphite.schema

import com.google.gson.Gson
import com.google.gson.JsonParser
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class KotlinFactGoldenTest {
    @Test
    fun kotlinProducerEmitsTheItemsCheckedByTheRustReader() {
        val golden = requireNotNull(javaClass.getResourceAsStream("/kotlin_fact_producer.jsonl"))
            .bufferedReader(Charsets.UTF_8).use { it.readLines().map(JsonParser::parseString) }
        val id = DefinitionId("graphite.test", "mixed", "1")
        val definition = FactDefinition(id, "Cross-language exact scalars", mapOf(
            "u" to FactRole(FactType.Scalar.U64, true),
            "n" to FactRole(FactType.Scalar.I64, true),
            "zero" to FactRole(FactType.Scalar.F32, true),
            "nan" to FactRole(FactType.Scalar.F64, true),
            "maybe" to FactRole(FactType.Nullable(FactType.Scalar.STRING), false),
            "next" to FactRole(FactType.RecordRef(id), false)
        ))
        val ref = RecordRef("native-golden", id, "1")
        val record = FactRecord(ref, mapOf(
            "u" to FactValue.U64(ULong.MAX_VALUE),
            "n" to FactValue.I64(Long.MIN_VALUE),
            "zero" to FactValue.F32(0x80000000u),
            "nan" to FactValue.F64(0x7ff8000000000001uL),
            "maybe" to FactValue.Null,
            "next" to FactValue.Ref(ref)
        ))
        val invalid = record.copy(roles = record.roles - "u")
        val registry = FactRegistry(listOf(definition))
        registry.validate(record)
        assertFailsWith<IllegalArgumentException> { registry.validate(invalid) }
        val items = listOf(FactWire.definition(definition), FactWire.record(record), FactWire.record(invalid))
        val gson = Gson()
        assertEquals(golden, items.map(gson::toJsonTree))
    }
}
