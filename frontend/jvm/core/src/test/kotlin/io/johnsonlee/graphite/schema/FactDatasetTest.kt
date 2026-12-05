package io.johnsonlee.graphite.schema

import preservation.abi.OldApiCalls
import java.nio.channels.ClosedByInterruptException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class FactDatasetTest {
    private val scope = "snapshot-A"
    private val binding = "sha256:" + "a".repeat(64)
    private val id = DefinitionId("graphite.test", "fields", "1")
    private val ref = RecordRef(scope, id, "7")
    private val empty = FactDefinition(DefinitionId("graphite.test", "declarations", "1"), "Independent declarations", emptyMap())

    private class Dataset(
        override val scope: String,
        override val baseBinding: String,
        override val inventory: List<FamilyInventory>,
        override val coverage: Collection<CoverageClaim>,
        private val records: List<FactRecord>
    ) : FactDataset {
        override val runs = listOf(RunProvenance())
        override fun records(family: DefinitionId): Sequence<FactRecord> =
            records.asSequence().filter { it.reference.definition == family }
    }

    private fun dataset(
        definition: FactDefinition,
        records: List<FactRecord>,
        count: ULong = records.size.toULong(),
        claims: List<CoverageClaim> = emptyList()
    ) = Dataset(
        scope, binding, listOf(FamilyInventory(definition, count), FamilyInventory(empty, 0uL)), claims, records
    )

    @Test fun verifiedMembershipUsesExactScopeFamilyAndOccurrence() {
        val data = dataset(FactDefinition(id, "row", emptyMap()), listOf(FactRecord(ref, emptyMap())))
        OldApiCalls.verifyAbsentMetadata(data)
        withValidatedFactRecords(listOf(data), { _, _ -> false }) { contains ->
            assertTrue(contains(ref))
            assertFalse(contains(ref.copy(scope = "other")))
            assertFalse(contains(ref.copy(definition = empty.id)))
            assertFalse(contains(ref.copy(id = "07")))
        }
    }

    @Test fun repeatedFamilyViewKeepsItsOccurrenceIndexSeparateFromTheNextFamily() {
        val shared = Dataset(scope, binding, listOf(FamilyInventory(empty, 0uL)), emptyList(), emptyList())
        val nextDefinition = FactDefinition(id, "New scope", emptyMap())
        val nextRef = ref.copy(scope = "snapshot-B")
        val next = Dataset(nextRef.scope, binding, listOf(FamilyInventory(nextDefinition, 1uL)),
            emptyList(), listOf(FactRecord(nextRef, emptyMap())))

        withValidatedFactRecords(listOf(shared, shared, next), { _, _ -> false }) { contains ->
            assertTrue(contains(nextRef))
            assertFalse(contains(nextRef.copy(scope = scope, definition = empty.id)))
        }
    }

    @Test fun semanticIdentityReferencesKeepTheirDependencyScopes() {
        val firstTarget = RecordRef("dependency-A", empty.id, "same-id")
        val secondTarget = firstTarget.copy(scope = "dependency-B")
        fun source(target: RecordRef) = Dataset(target.scope, binding, listOf(FamilyInventory(empty, 1uL)),
            emptyList(), listOf(FactRecord(target, emptyMap())))
        val definition = FactDefinition(id, "Declaration", mapOf("owner" to FactRole(FactType.RecordRef(empty.id), true)),
            identity = listOf("owner"), dependencies = setOf(empty.id))
        fun owner(secondOwner: RecordRef): FactDataset {
            val input = dataset(definition, listOf(
                FactRecord(ref, mapOf("owner" to FactValue.Ref(firstTarget))),
                FactRecord(ref.copy(id = "8"), mapOf("owner" to FactValue.Ref(secondOwner)))
            ))
            return object : FactDataset by input {
                override val dependencies = listOf(firstTarget, secondTarget).map { target ->
                    SnapshotDependency(target.scope, binding, "f".repeat(64))
                }
            }
        }

        validateFactRecords(listOf(owner(secondTarget), source(firstTarget), source(secondTarget))) { _, _ -> false }
        assertFailsWith<IllegalArgumentException> {
            validateFactRecords(listOf(owner(firstTarget), source(firstTarget), source(secondTarget))) { _, _ -> false }
        }
    }

    @Test fun repeatedTargetsStillRequireAnOccurrenceAndHonorInterruption() {
        val target = ref.copy(id = "later")
        val definition = FactDefinition(id, "Declaration", mapOf("owner" to FactRole(FactType.RecordRef(id), true)),
            dependencies = setOf(id))
        val rows = listOf(
            FactRecord(ref, mapOf("owner" to FactValue.Ref(target))),
            FactRecord(ref.copy(id = "8"), mapOf("owner" to FactValue.Ref(target.copy())))
        )
        val missing = dataset(definition, rows)
        assertEquals("Missing record in submitted inventory",
            assertFailsWith<IllegalArgumentException> { missing.validate { false } }.message)
        // The matching occurrence still may appear after both references.
        dataset(definition, rows + FactRecord(target, mapOf("owner" to FactValue.Ref(target)))).validate { false }

        val interrupted = object : FactDataset by missing {
            override fun records(family: DefinitionId): Sequence<FactRecord> = sequence {
                if (family == id) {
                    yield(rows[0])
                    Thread.currentThread().interrupt()
                    yield(rows[1])
                }
            }
        }
        try {
            assertFailsWith<ClosedByInterruptException> { interrupted.validate { false } }
        } finally {
            Thread.interrupted()
        }
    }

    @Test fun identifierValidationPreservesAsciiAndUnicodeLimitsAndErrorPrecedence() {
        for (name in listOf("!", "a b ~", "x".repeat(4096), "é".repeat(2048), "😀", "\u00a0x")) {
            checkName(name)
        }
        val invalid = listOf(
            "" to "Invalid schema identifier",
            "   " to "Invalid schema identifier",
            "\u00a0" to "Invalid schema identifier",
            "x\t" to "Invalid schema identifier",
            "x\u007f" to "Invalid schema identifier",
            "\u0000" + "x".repeat(4096) to "Invalid schema identifier",
            "x".repeat(4097) to "Schema text exceeds byte limit",
            "é".repeat(2049) to "Schema text exceeds byte limit",
            "\uD800" to "Unpaired UTF-16 surrogate"
        )
        for ((name, message) in invalid) {
            assertEquals(message, assertFailsWith<IllegalArgumentException> { checkName(name) }.message)
        }
    }

    @Test fun frozenTreePreservesNestedRecordFieldsAfterSourceMutation() {
        val fields = mutableMapOf<String, FactValue>("label" to FactValue.Text("observed"))
        val leaf = TreeToken.Leaf("observation", FactValue.Record(fields))
        val tokens = mutableListOf(TreeToken.BeginList, leaf, TreeToken.EndList)
        val snapshot = FactValue.ListTree(tokens).frozenValue()
        fields.clear()
        tokens.clear()
        val expected = TreeToken.Leaf("observation", FactValue.Record(mapOf("label" to FactValue.Text("observed"))))
        assertEquals(FactValue.ListTree(listOf(TreeToken.BeginList, expected, TreeToken.EndList)), snapshot)
    }

    @Test
    fun typedWireMatchesRustWidthAndPresenceContract() {
        val roles = mapOf(
            "integer" to FactRole(FactType.Scalar.I64, true),
            "unsigned" to FactRole(FactType.Scalar.U64, true),
            "z" to FactRole(FactType.Scalar.F32, true),
            "nan" to FactRole(FactType.Scalar.F64, true),
            "maybe" to FactRole(FactType.Nullable(FactType.Scalar.STRING), false),
            "absent" to FactRole(FactType.Scalar.STRING, false)
        )
        val definition = FactDefinition(id, "Exact scalars", roles)
        val values = mapOf(
            "integer" to FactValue.I64(Long.MIN_VALUE),
            "unsigned" to FactValue.U64(ULong.MAX_VALUE),
            "z" to FactValue.F32(0x80000000u),
            "nan" to FactValue.F64(0x7ff8000000000001uL),
            "maybe" to FactValue.Null
        )
        val record = FactRecord(ref, values)
        dataset(definition, listOf(record)).validate { false }
        assertEquals(
            mapOf(
                "integer" to mapOf("kind" to "i64", "value" to "-9223372036854775808"),
                "unsigned" to mapOf("kind" to "u64", "value" to "18446744073709551615"),
                "z" to mapOf("kind" to "f32", "value" to "80000000"),
                "nan" to mapOf("kind" to "f64", "value" to "7ff8000000000001"),
                "maybe" to mapOf("kind" to "null")
            ),
            FactWire.record(record)["roles"]
        )
        val fields = FactWire.definition(definition)["roles"] as Map<*, *>
        assertEquals(
            mapOf("required" to false, "value_type" to mapOf("kind" to "nullable", "inner" to mapOf("kind" to "string"))),
            fields["maybe"]
        )
        val registry = FactRegistry(listOf(definition))
        assertFailsWith<IllegalArgumentException> { registry.validate(record.copy(roles = values - "integer")) }
        assertFailsWith<IllegalArgumentException> { registry.validate(record.copy(roles = values + ("integer" to FactValue.Null))) }
    }

    @Test
    fun independentInventorySupportsForwardRefsRepeatedArgumentsAndDeclaredEmptyFamilies() {
        val definition = FactDefinition(
            id, "Request", mapOf(
                "next" to FactRole(FactType.RecordRef(id), false),
                "arguments" to FactRole(FactType.ListOf(FactType.Scalar.NODE_REF, true, true), true)
            )
        )
        val later = ref.copy(id = "8")
        val node = FactValue.NodeRef(binding, 7u)
        val args = FactValue.ListValue(listOf(node, node))
        val records = listOf(
            FactRecord(ref, mapOf("arguments" to args, "next" to FactValue.Ref(later))),
            FactRecord(later, mapOf("arguments" to FactValue.ListValue(emptyList()), "next" to FactValue.Ref(ref)))
        )
        val claim = CoverageClaim(scope, empty.id, "public", mapOf("mode" to "all"), FactCoverage.Complete)
        val dataset = dataset(definition, records, claims = listOf(claim))
        var submitted = false
        FactSink {
            it.validate { nodeId -> nodeId == 7u }
            submitted = true
        }.submit(dataset)
        assertTrue(submitted)
        val families = FactWire.spec(dataset)["families"] as List<*>
        assertEquals(mapOf("definition" to FactWire.definition(empty), "count" to 0.toBigInteger()), families.last())
        assertEquals(mapOf("kind" to "complete"), FactWire.coverage(claim)["coverage"])
        assertFailsWith<IllegalArgumentException> { dataset.validate { false } }
        assertFailsWith<IllegalArgumentException> { dataset(definition, records.take(1)).validate { true } }
        assertFailsWith<IllegalArgumentException> { dataset(definition, records, count = 3uL).validate { true } }
        val foreignNode = FactValue.NodeRef(scope, 7u)
        val wrongScope = records.first().copy(roles = mapOf("arguments" to FactValue.ListValue(listOf(foreignNode))))
        assertFailsWith<IllegalArgumentException> { dataset(definition, listOf(wrongScope)).validate { true } }
        val foreignRecord = records.first().copy(roles = mapOf("arguments" to args, "next" to FactValue.Ref(ref.copy(scope = "other"))))
        assertFailsWith<IllegalArgumentException> { dataset(definition, listOf(foreignRecord)).validate { true } }
        assertFailsWith<IllegalArgumentException> {
            dataset(definition, records, claims = listOf(claim, claim.copy(coverage = FactCoverage.Unknown))).validate { true }
        }
        assertFalse(FactWire.coverage(claim.copy(coverage = FactCoverage.Unknown)) == FactWire.coverage(claim))
    }

    @Test
    fun identityComparisonNormalizesNestedUnorderedCollectionsWithoutChangingTheirWireOrder() {
        val listType = FactType.ListOf(FactType.Scalar.I32, ordered = false, allowDuplicates = true)
        val fieldType = FactType.Record(mapOf("values" to FactRole(listType, true)))
        val definition = FactDefinition(id, "Nested keys", mapOf("key" to FactRole(fieldType, true)), listOf("key"))
        fun key(vararg values: Int) = FactValue.Record(mapOf("values" to FactValue.ListValue(values.map { FactValue.I32(it) })))
        val first = FactRecord(ref, mapOf("key" to key(2, 1, 2)))
        val second = FactRecord(ref.copy(id = "8"), mapOf("key" to key(2, 2, 1)))
        assertFalse(FactWire.record(first)["roles"] == FactWire.record(second)["roles"])
        assertFailsWith<IllegalArgumentException> { dataset(definition, listOf(first, second)).validate { false } }
        dataset(definition, listOf(first, second.copy(roles = mapOf("key" to key(1, 2))))).validate { false }
        val noDuplicates = definition.copy(roles = mapOf("key" to FactRole(FactType.ListOf(fieldType, true, false), true)))
        val duplicateElements = FactRecord(ref, mapOf("key" to FactValue.ListValue(listOf(key(1, 2), key(2, 1)))))
        assertFailsWith<IllegalArgumentException> { dataset(noDuplicates, listOf(duplicateElements)).validate { false } }
    }

    @Test
    fun nestedValuesRetainTheirOpaqueGrammarAndPartialCoverage() {
        val fields = mapOf(
            "ready" to FactRole(FactType.Scalar.BOOL, true),
            "ordinal" to FactRole(FactType.Scalar.U32, true),
            "descriptor" to FactRole(FactType.Opaque("jvm-type"), true),
            "note" to FactRole(FactType.Nullable(FactType.Scalar.STRING), false)
        )
        val definition = FactDefinition(id, "Native observation", mapOf("input" to FactRole(FactType.Record(fields), true)))
        val values = mapOf(
            "ready" to FactValue.Bool(false),
            "ordinal" to FactValue.U32(UInt.MAX_VALUE),
            "descriptor" to FactValue.Opaque("jvm-type", "[[B"),
            "note" to FactValue.Text("採集 😀")
        )
        val record = FactRecord(ref, mapOf("input" to FactValue.Record(values)))
        val claim = CoverageClaim(scope, id, "index", emptyMap(), FactCoverage.Partial(listOf("missing module")))
        val input = dataset(definition, listOf(record), claims = listOf(claim))
        input.validate { false }
        val recordRoles = FactWire.record(record)["roles"] as Map<*, *>
        val nested = (recordRoles["input"] as Map<*, *>)["value"]
        assertEquals(mapOf(
            "ready" to mapOf("kind" to "bool", "value" to false),
            "ordinal" to mapOf("kind" to "u32", "value" to 4294967295L),
            "descriptor" to mapOf("kind" to "opaque", "value" to mapOf("grammar" to "jvm-type", "text" to "[[B")),
            "note" to mapOf("kind" to "string", "value" to "採集 😀")
        ), nested)
        assertEquals(mapOf("kind" to "partial", "gaps" to listOf("missing module")), FactWire.coverage(claim)["coverage"])
        val wireRoles = FactWire.definition(definition)["roles"] as Map<*, *>
        val inputType = (wireRoles["input"] as Map<*, *>)["value_type"] as Map<*, *>
        assertEquals("record", inputType["kind"])
        fun validateChange(key: String, value: FactValue) {
            val changed = record.copy(roles = mapOf("input" to FactValue.Record(values + (key to value))))
            FactRegistry(listOf(definition)).validate(changed)
        }
        assertFailsWith<IllegalArgumentException> { validateChange("ready", FactValue.ListValue(emptyList())) }
        assertFailsWith<IllegalArgumentException> { validateChange("descriptor", FactValue.Opaque("other", "[[B")) }
        val misrouted = object : FactDataset by input {
            override fun records(family: DefinitionId) = sequenceOf(record.copy(reference = ref.copy(scope = "other")))
        }
        assertFailsWith<IllegalArgumentException> { misrouted.validate { true } }
    }

    @Test
    fun rejectsConflictingDefinitionsUndeclaredDependenciesAndInvalidCoverage() {
        val def = FactDefinition(id, "Fields", emptyMap())
        FactRegistry(listOf(def, def))
        assertFailsWith<IllegalArgumentException> { FactRegistry(listOf(def, def.copy(meaning = "Other"))) }
        val dep = def.copy(roles = mapOf("other" to FactRole(FactType.RecordRef(empty.id), false)))
        assertFailsWith<IllegalArgumentException> { FactRegistry(listOf(dep, empty)) }
        val declared = dep.copy(dependencies = setOf(empty.id))
        assertFailsWith<IllegalArgumentException> { FactRegistry(listOf(declared)) }
        FactRegistry(listOf(declared, empty))
        val claim = CoverageClaim(scope, id, "domain", emptyMap(), FactCoverage.Partial(emptyList()))
        assertFailsWith<IllegalArgumentException> {
            dataset(def, emptyList(), claims = listOf(claim)).validate { false }
        }
        val nested = (1..32).fold<_, FactType>(FactType.Scalar.I32) { inner, _ -> FactType.Nullable(inner) }
        assertFailsWith<IllegalArgumentException> { FactRegistry(listOf(def.copy(roles = mapOf("deep" to FactRole(nested, false))))) }
        assertFailsWith<IllegalArgumentException> { FactRegistry(listOf(def.copy(id = id.copy(name = "\u0000")))) }
        val registry = FactRegistry(listOf(def.copy(roles = mapOf("text" to FactRole(FactType.Scalar.STRING, true)))))
        assertFailsWith<IllegalArgumentException> { registry.validate(FactRecord(ref, mapOf("text" to FactValue.Text("\uD800")))) }
    }

    @Test
    fun snapshotDependenciesRetainExactBindingsAndRequireExplicitFederation() {
        val local = dataset(FactDefinition(id, "Local family", emptyMap()), emptyList())
        val input = SnapshotDependency("upstream", "sha256:" + "b".repeat(64), "c".repeat(64))
        fun withDependencies(values: List<SnapshotDependency>) = object : FactDataset by local {
            override val dependencies = values
        }
        val dependent = withDependencies(listOf(input))
        dependent.validateInventory()
        assertEquals(listOf(mapOf(
            "scope" to "upstream", "base_binding" to "sha256:" + "b".repeat(64),
            "catalog_sha256" to "c".repeat(64))), FactWire.spec(dependent)["dependencies"])
        assertFailsWith<UnsupportedOperationException> { dependent.validate { false } }
        assertFalse(FactWire.spec(local).containsKey("dependencies"))
        val invalid = listOf(
            listOf(input.copy(scope = "")), listOf(input.copy(scope = scope)), listOf(input, input),
            listOf(input.copy(baseBinding = "sha256:" + "B".repeat(64))),
            listOf(input.copy(catalogSha256 = "c".repeat(63))))
        for (dependencies in invalid) {
            assertFailsWith<IllegalArgumentException> { withDependencies(dependencies).validateInventory() }
        }
    }

}
