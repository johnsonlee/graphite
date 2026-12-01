package io.johnsonlee.graphite.schema.qualification

import com.google.gson.GsonBuilder
import com.google.gson.JsonParser
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import preservation.abi.OldApiCalls
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class QualificationTest {
    private val family = DefinitionId("test", "occurrence", "1")
    private val conditions = mapOf("env" to "prod")
    private val registry = FactRegistry(listOf(
        FactDefinition(family, "Occurrence", mapOf("text" to FactRole(FactType.Scalar.STRING, true)))
    ))
    private fun ref(id: String) = RecordRef("S", family, id)
    private fun key(id: String) = Key("S", id)
    private fun typed(value: String) = TypedRoles(family, mapOf("text" to FactValue.Text(value)))
    private val references = setOf("direct", "empty", "batched", "derived", "cycle").map(::ref).toSet()
    private val local = object : Resolver {
        override fun hasRecord(reference: RecordRef) = reference in references
        override fun hasNode(scope: String, id: UInt) = false
    }
    private val inputs = Inputs("S", registry, emptyList(), emptyList(), local)
    private fun compile(data: List<Item>, source: Inputs = inputs) = Qualification.compile(source, data.asSequence(), Work())
    private fun Qualification.cover(id: String) = effectiveCoverage(family, id, conditions, Work())
    private fun Qualification.evidence(id: String) = qualifyRecord(ref(id), Work())
    private fun assign(target: Target, mode: Mode, vararg ids: String) = Item.Assignment(target, mode, ids.map(::key))
    private fun derived(id: String, vararg records: String) =
        Item.Evidence(id, Basis.Derived(family, records.map { Premise.Record(ref(it)) }, typed("env")))

    private fun domains(): List<Item.Domain> = listOf(Item.Domain("all", DomainKey.Scope)) + listOf("left", "right").map {
        Item.Domain(it, DomainKey.Named(typed(it)), "all", Split(family, it))
    }
    private val whole = Item.Claim("scope-complete", family, "all", conditions, FactCoverage.Complete, listOf(key("A")))
    private val partial = whole.copy(
        id = "method-partial", domain = "left", coverage = FactCoverage.Partial(listOf("parser")), bases = listOf(key("B"))
    )
    private val member = Item.BatchMember("batch", ref("batched"))
    private val runs = listOf("run-a", "run-b").map {
        Item.Run(it, RunSource.Inline(RunProvenance(producer = it, inputs = listOf("source"))))
    }
    private val direct = listOf("A" to "run-a", "B" to "run-b").map { (id, run) ->
        Item.Evidence(id, Basis.Direct(key(run), Locator(Subject.RunInput(0u), typed("line:1"))))
    }
    private fun fixture(): List<Item> = runs + direct + listOf(
        derived("AND", "direct", "empty"), derived("LOOP", "cycle"), Item.Batch("batch", family),
        assign(Target.Scope, Mode.APPEND, "A"), assign(Target.Family(family), Mode.APPEND, "B"),
        assign(Target.Batch("batch"), Mode.REPLACE, "B"), assign(Target.Record(ref("batched")), Mode.APPEND, "A"),
        assign(Target.Record(ref("empty")), Mode.REPLACE), assign(Target.Record(ref("derived")), Mode.REPLACE, "AND"),
        assign(Target.Record(ref("cycle")), Mode.REPLACE, "LOOP")
    ) + domains() + listOf(whole, member, partial)

    private fun golden(file: String, items: List<Item>) {
        val expected = requireNotNull(javaClass.getResourceAsStream("/$file.jsonl")).bufferedReader().use {
            it.readLines().map(JsonParser::parseString)
        }
        val json = GsonBuilder().serializeNulls().create()
        assertEquals(expected, items.map { json.toJsonTree(QualificationWire.item(it)) })
    }

    @Test fun sharedWireAndVerifiedBatchMembership() {
        val data = fixture()
        golden("qualification_v1", data)
        val q = compile(data)
        assertEquals(setOf(key("A"), key("B")), q.evidence("direct").bases)
        assertEquals(Support.GROUNDED, q.evidence("direct").support)
        val batch = q.evidence("batched")
        assertEquals(4, batch.layers.size)
        assertEquals(Mode.REPLACE, batch.layers[2].mode)
        assertEquals(q.evidence("direct").bases, batch.bases)
        assertEquals(emptySet(), q.evidence("empty").bases)
        for (bad in listOf(member, member.copy(batchId = "missing"), member.copy(record = ref("absent")),
            member.copy(record = ref("batched").copy(scope = "elsewhere")))) {
            assertFailsWith<IllegalArgumentException> { compile(if (bad == member) data + bad else data - member + bad) }
        }
    }

    @Test fun andPremisesCyclesAndIndependentAlternatives() {
        val data = fixture()
        val q = compile(data)
        assertEquals(Support.UNKNOWN, q.evidence("derived").support)
        assertEquals(Support.CYCLIC, q.evidence("cycle").support)
        val grounded = compile(data.map {
            if (it is Item.Assignment && it.target in setOf(Target.Record(ref("empty")), Target.Record(ref("cycle")))) {
                it.copy(bases = it.bases + key("A"))
            } else it
        })
        assertEquals(Support.GROUNDED, grounded.evidence("derived").support)
        assertEquals(Support.GROUNDED, grounded.evidence("cycle").support)
        val viaClaim = Item.Evidence("AND", Basis.Derived(family, listOf(Premise.Coverage(key("method-partial"))), typed("env")))
        val claims = data.filterNot { it is Item.Evidence && it.id == "AND" } + viaClaim
        assertEquals(Support.GROUNDED, compile(claims).evidence("derived").support)
        assertEquals(Support.UNKNOWN, compile(claims - partial + partial.copy(bases = emptyList())).evidence("derived").support)
        assertFailsWith<IllegalArgumentException> { compile(claims - partial) }
    }

    @Test fun closureUsesExplicitConditionsAndPartitionEvidence() {
        val data = fixture()
        val q = compile(data)
        assertEquals(listOf(key("method-partial")), q.cover("all").exceptions)
        assertFalse(q.cover("all").closed)
        assertTrue(q.cover("right").closed)
        assertEquals(partial.coverage, q.cover("left").state)
        assertEquals(FactCoverage.Unknown, q.effectiveCoverage(family, "right", emptyMap(), Work()).state)
        val left = domains()[1]
        val overlap = compile(data - left + left.copy(split = null)).cover("right")
        assertFalse(overlap.closed)
        assertEquals(listOf(key("method-partial")), overlap.overlaps)
        val conflict = compile(data + partial.copy(id = "conflict", coverage = FactCoverage.Complete)).cover("left")
        assertEquals(listOf(key("conflict"), key("method-partial")), conflict.conflicts)
        assertFalse(conflict.closed)
        assertEquals(FactCoverage.Unknown, compile(data - whole + whole.copy(bases = emptyList())).cover("right").state)
        assertEquals(Support.UNKNOWN, compile(emptyList()).evidence("direct").support)
    }

    @Test fun legacyIndicesRequireExactOriginalFieldsAndOneDomainMapping() {
        val spelling = "producer-v0/all-methods"
        val old = CoverageClaim("S", family, spelling, conditions, FactCoverage.Complete)
        val src = inputs.copy(runs = listOf(RunProvenance()), coverage = listOf(old))
        val bridge = whole.copy(bases = emptyList(), legacyIndex = 0u, legacyDomain = spelling)
        val data = domains() + listOf(bridge, Item.Run("legacy", RunSource.LegacyIndex(0u)))
        golden("qualification_legacy", data)
        val q = compile(data, src)
        assertTrue(q.cover("all").closed)
        assertEquals(Support.UNKNOWN, q.claimSupport(bridge.id, Work()))
        assertNull(q.run(key("legacy"))?.producer)
        for (bad in listOf(bridge.copy(legacyIndex = null), bridge.copy(legacyDomain = "other"), bridge.copy(legacyDomain = null))) {
            assertFailsWith<IllegalArgumentException> { compile(data - bridge + bad, src) }
        }
        assertFailsWith<IllegalArgumentException> { compile(data + bridge.copy(id = "duplicate", domain = "left"), src) }
    }

    @Test fun wrongShapesMissingInputsCyclesFrameAndCancellationFail() {
        val d = domains()[1]
        val data = fixture()
        val base = direct.first()
        val b = base.source as Basis.Direct
        val locator = requireNotNull(b.locator)
        val bad = listOf(
            base.copy(source = b.copy(run = Key("foreign", "run-a"))),
            base.copy(source = b.copy(locator = locator.copy(subject = Subject.RunInput(1u)))),
            base.copy(source = b.copy(locator = locator.copy(details = TypedRoles(family, mapOf("text" to FactValue.Bool(true)))))),
            base.copy(source = b.copy(locator = locator.copy(details = typed("x".repeat(4 * 1024 * 1024)))))
        )
        bad.forEach { assertFailsWith<IllegalArgumentException> { compile(data - base + it) } }
        assertFailsWith<IllegalArgumentException> { compile(data - d + d.copy(parent = d.id)) }
        assertFailsWith<IllegalArgumentException> { compile(data + base) }
        assertFailsWith<IllegalStateException> { compile(data).qualifyRecord(ref("direct"), Work { error("cancelled") }) }
    }

    @Test fun typedNodeAndRecordLocatorsUseTheSameBoundIdentitiesAsCoverageDomains() {
        val node = FactValue.NodeRef("saved-base", UInt.MAX_VALUE)
        val record = ref("direct")
        val resolver = object : Resolver by local {
            override fun hasNode(scope: String, id: UInt) = scope == node.scope && id == node.id
        }
        val anchors = listOf(Subject.Node(node) to DomainKey.Node(node), Subject.Record(record) to DomainKey.Record(record))
        val expected = listOf(
            mapOf("kind" to "node", "reference" to mapOf("scope" to "saved-base", "id" to 4294967295L)),
            mapOf("kind" to "record", "reference" to mapOf("scope" to "S", "id" to "direct",
                "definition" to mapOf("namespace" to "test", "name" to "occurrence", "version" to "1")))
        )
        for ((index, anchor) in anchors.withIndex()) {
            val basis = Item.Evidence("observation", Basis.Direct(key("run-a"), Locator(anchor.first, typed("where"))))
            val domain = Item.Domain("origin", anchor.second, "all")
            val data = runs + listOf(basis, domains().first(), domain, whole.copy(domain = "origin", bases = listOf(key(basis.id))))
            val q = compile(data, inputs.copy(resolver = resolver))
            val json = GsonBuilder().serializeNulls().create()
            val source = json.toJsonTree(QualificationWire.item(basis)).asJsonObject["source"].asJsonObject
            assertEquals(json.toJsonTree(expected[index]), source["locator"].asJsonObject["subject"])
            assertEquals(expected[index], QualificationWire.item(domain)["key"])
            assertEquals(Support.GROUNDED, q.basisSupport(basis.id, Work()))
            assertNull(q.basisSupport("absent", Work()))
            assertTrue(q.cover("origin").closed)
            val rejecting = object : Resolver {
                override fun hasNode(scope: String, id: UInt) = false
                override fun hasRecord(reference: RecordRef) = false
            }
            assertFailsWith<IllegalArgumentException> { compile(data, inputs.copy(resolver = rejecting)) }
        }
    }

    @Test fun foreignPremisesRequireVerifiedSupportAndShareTheQueryBudget() {
        val r = ref("direct").copy(scope = "other")
        val claim = Key("other", "inventory")
        val basis = Item.Evidence("derived", Basis.Derived(family, listOf(Premise.Record(r), Premise.Coverage(claim)), typed("env")))
        val default = object : Resolver {
            override fun hasNode(scope: String, id: UInt) = false
            override fun hasRecord(reference: RecordRef) = reference == r
        }
        assertEquals(Support.UNKNOWN, OldApiCalls.recordSupport(default, r, Work()))
        assertFalse(OldApiCalls.hasClaim(default, claim))
        assertFalse(OldApiCalls.hasBasis(default, claim))
        assertNull(OldApiCalls.run(default, claim))
        assertEquals("Missing external basis", assertFailsWith<IllegalStateException> {
            OldApiCalls.basisSupport(default, claim, Work())
        }.message)
        assertEquals("Missing external claim", assertFailsWith<IllegalStateException> {
            OldApiCalls.claimSupport(default, claim, Work())
        }.message)
        assertFalse(default.hasExternalBasis(claim))
        assertFailsWith<IllegalStateException> { default.externalBasisSupport(claim, Work()) }
        assertFailsWith<IllegalArgumentException> { compile(listOf(basis), inputs.copy(resolver = default)) }
        val admitted = object : Resolver by default {
            override fun hasExternalClaim(key: Key) = key == claim
        }
        val q = compile(listOf(basis), inputs.copy(resolver = admitted))
        assertFailsWith<IllegalStateException> { q.basisSupport("derived", Work()) }
        val evaluatorWork = Work()
        var recordSupport = Support.UNKNOWN
        val verified = object : Resolver by admitted {
            override fun externalRecordSupport(reference: RecordRef, work: Work): Support {
                assertEquals(r, reference)
                assertTrue(work === evaluatorWork)
                return if (recordSupport == Support.UNKNOWN) default.externalRecordSupport(reference, work) else recordSupport
            }
            override fun externalClaimSupport(key: Key, work: Work): Support {
                assertEquals(claim, key)
                assertTrue(work === evaluatorWork)
                return Support.GROUNDED
            }
        }
        val evaluated = compile(listOf(basis), inputs.copy(resolver = verified))
        assertEquals(Support.UNKNOWN, evaluated.basisSupport("derived", evaluatorWork))
        recordSupport = Support.GROUNDED
        assertEquals(Support.GROUNDED, evaluated.basisSupport("derived", evaluatorWork))
    }

    @Test fun frameBudgetCountsCompactUtf8ExactlyAndRejectsUnsupportedWireValues() {
        val item = listOf("é", "漢", "😀")
        val expected = """["é","漢","😀"]""".toByteArray(Charsets.UTF_8).size
        assertEquals(expected, validateFrame(item))
        assertFailsWith<IllegalStateException> { validateFrame(setOf("not a JSON array")) }
    }

    @Test fun externalBasisEvaluationSharesTheCallersWork() {
        val dependencyKey = Key("dependency", "basis")
        var actual: Work? = null
        val resolver = object : Resolver by local {
            override fun hasExternalBasis(key: Key) = key == dependencyKey
            override fun externalBasisSupport(key: Key, work: Work): Support {
                require(key == dependencyKey)
                actual = work
                work.tick()
                return Support.GROUNDED
            }
        }
        val q = compile(listOf(Item.Assignment(Target.Scope, Mode.APPEND, listOf(dependencyKey))), inputs.copy(resolver = resolver))
        val work = Work()
        assertEquals(Support.GROUNDED, q.qualifyRecord(ref("direct"), work).support)
        assertTrue(actual === work)
    }

    @Test fun namedAnchorsNormalizeDeclaredMultisetsAndRejectDuplicates() {
        val family = DefinitionId("test", "bag", "1")
        val type = FactType.ListOf(FactType.Scalar.STRING, ordered = false, allowDuplicates = true)
        val registry = FactRegistry(listOf(FactDefinition(family, "Bag", mapOf("bag" to FactRole(type, true)))))
        fun anchor(vararg values: String) = DomainKey.Named(TypedRoles(family, mapOf(
            "bag" to FactValue.ListValue(values.map(FactValue::Text))
        )))
        val domain = Item.Domain("bag", anchor("x", "x", "y"), "all")
        val data = listOf(Item.Domain("all", DomainKey.Scope), domain)
        val src = inputs.copy(registry = registry)
        val q = compile(data, src)
        assertEquals("bag", q.domainId(anchor("y", "x", "x")))
        assertNull(q.domainId(anchor("x", "y")))
        assertFailsWith<IllegalArgumentException> { compile(data + domain.copy(id = "other", key = anchor("y", "x", "x")), src) }
    }

    @Test fun validatedItemsAreIndependentOfCallerMutation() {
        val basisIds = mutableListOf(key("A"))
        val data = fixture().filterNot { it is Item.Assignment && it.target == Target.Record(ref("empty")) } +
            Item.Assignment(Target.Record(ref("empty")), Mode.REPLACE, basisIds)
        val q = compile(data)
        basisIds.clear()
        assertEquals(Support.GROUNDED, q.evidence("empty").support)
    }
}
