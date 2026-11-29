package io.johnsonlee.graphite.schema

import com.google.gson.Gson
import com.google.gson.JsonParser
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals

class ListTreeTest {
    private val id = DefinitionId("graphite.test", "literal", "1")
    private val ref = RecordRef("native-golden", id, "r")
    private val begin = TreeToken.BeginList
    private val end = TreeToken.EndList
    private val nullLeaf = TreeToken.Leaf("null", FactValue.Null)
    private val name = FactRole(FactType.Scalar.STRING, true)
    private val variants = mapOf(
        "null" to FactType.Scalar.NULL, "bits" to FactType.Scalar.F32, "ref" to FactType.RecordRef(id),
        "enum" to FactType.Record(mapOf("class" to name, "name" to name))
    )

    private fun definition(type: FactType = FactType.ListTree(variants)) =
        FactDefinition(id, "Recursive literal with exact leaves", mapOf("data" to FactRole(type, true)))

    private fun record(tokens: List<TreeToken>) = FactRecord(ref, mapOf("data" to FactValue.ListTree(tokens)))

    @Test
    fun kotlinProducerAndRustReaderShareAnExplicitlyTaggedRecursiveValue() {
        val enum = TreeToken.Leaf("enum", FactValue.Record(mapOf("class" to FactValue.Text("C"), "name" to FactValue.Text("ONE"))))
        val record = record(listOf(
            begin, nullLeaf, begin, begin, end, enum, enum, end, TreeToken.Leaf("bits", FactValue.F32(0x80000000u)),
            TreeToken.Leaf("ref", FactValue.Ref(ref)), end
        ))
        val invalid = record(listOf(TreeToken.Leaf("other", FactValue.Null)))
        val registry = FactRegistry(listOf(definition()))
        val resolver = object : FactReferenceResolver {
            override fun hasNode(scope: String, id: UInt) = false
            override fun hasRecord(reference: RecordRef) = reference == ref
        }
        registry.validate(record, resolver)
        assertFailsWith<IllegalArgumentException> { registry.validate(invalid) }
        val items = listOf(FactWire.definition(definition()), FactWire.record(record), FactWire.record(invalid))
        val golden = requireNotNull(javaClass.getResourceAsStream("/list_tree_producer.jsonl"))
            .bufferedReader(Charsets.UTF_8).use { it.readLines().map(JsonParser::parseString) }
        assertEquals(golden, items.map(Gson()::toJsonTree))
    }

    @Test
    fun treesHaveOneRootAndSupportTheLegacyLogicalNestingBoundary() {
        fun tokens(depth: Int): List<TreeToken> = List(depth) { begin } + nullLeaf + List(depth) { end }
        val registry = FactRegistry(listOf(definition()))
        for (valid in listOf(tokens(0), tokens(128), listOf(begin, end))) {
            registry.validate(record(valid))
            FactWire.record(record(valid))
        }
        val invalid = listOf(
            emptyList(), listOf(begin), listOf(end), listOf(nullLeaf, nullLeaf), tokens(129), List(65_537) { begin }
        )
        for (tree in invalid) {
            assertFailsWith<IllegalArgumentException> { registry.validate(record(tree)) }
            assertFailsWith<IllegalArgumentException> { FactWire.record(record(tree)) }
        }
        assertFailsWith<IllegalArgumentException> { FactRegistry(listOf(definition(FactType.ListTree(emptyMap())))) }
        assertFailsWith<IllegalArgumentException> { registry.validate(record(listOf(TreeToken.Leaf("bits", FactValue.I32(0))))) }
    }

    @Test
    fun encodedRecordsRespectBothRawWireLimits() {
        val gson = Gson()
        fun bytes(value: FactValue) = FactWire.encodeRecord(FactRecord(ref, mapOf("data" to value))) {
            gson.toJson(it).toByteArray(Charsets.UTF_8)
        }
        fun nested(leaf: FactValue): FactValue = (1..31).fold(leaf) { value, _ ->
            FactValue.ListTree(listOf(TreeToken.Leaf("data", value)))
        }
        bytes(nested(FactValue.Null))
        assertFailsWith<IllegalArgumentException> { bytes(nested(FactValue.Ref(ref))) }
        assertFailsWith<IllegalArgumentException> { bytes(FactValue.Text("x".repeat(4 * 1024 * 1024))) }
    }

    @Test
    fun leafValuesRespectTheirOwnEqualityRulesWhileTreeOrderAndBranchIdentityRemainSignificant() {
        val bag = FactType.ListOf(FactType.Scalar.I32, ordered = false, allowDuplicates = true)
        val tree = FactType.ListTree(mapOf("bag" to bag, "alternate" to bag))
        val registry = FactRegistry(listOf(definition(tree).copy(identity = listOf("data"))))
        fun leaf(name: String, vararg ints: Int) = TreeToken.Leaf(name, FactValue.ListValue(ints.map { FactValue.I32(it) }))
        fun key(vararg tokens: TreeToken): List<Any>? {
            val record = record(tokens.toList())
            registry.validate(record)
            return registry.identity(record)
        }
        val one = leaf("bag", 1, 2, 1)
        val same = leaf("bag", 2, 1, 1)
        val different = leaf("alternate", 2, 1, 1)
        assertEquals(key(one), key(same))
        assertNotEquals(key(one), key(different))
        assertNotEquals(key(begin, one, different, end), key(begin, different, one, end))
    }
}
