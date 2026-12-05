package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.input.DependencyBodyScope
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.TreeToken
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.InputContentDigest
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.sootup.testfixture.minimalAndroidSdk
import io.johnsonlee.graphite.webgraph.FactBuildSession
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

internal class JvmNativeHeaderFactsTest : AdapterTestFixtures() {
    @Test
    fun unavailableHeaderLeavesBothDeclarationsPartialAndKeepsRequestedReachability() {
        val context = GraphiteContext(
            { error("unexpected method lookup") }, {},
            annotations = { _, _, _, _ -> error("unexpected extension annotation") })
        assertEquals(null, context.facts)
        assertEquals(null, context.resolutionContext)
        val input = Files.createTempFile("incomplete-header", ".class")
        try {
            GraphStore.newFactSession().use { facts ->
                val scope = DependencyBodyScope.Reachable(7, listOf("app.Main"))
                val config = LoaderConfig(includeLibraries = true, dependencyBodies = scope)
                val producer = JvmProducerFacts(facts, input, InputLocations(emptyList(), emptyMap()), config, null, null)
                producer.begin(emptyList())
                val clazz = FakeSootClass(identifierFactory.getClassType("malformed.Missing"))
                producer.header(clazz, null, "dex", false)
                producer.finishHeaders()
                val dataset = facts.finish("sha256:" + "0".repeat(64))
                assertEquals("7", requireNotNull(dataset.runs.single().options)["dependency_reachable"])
                assertEquals("""["app.Main"]""", requireNotNull(dataset.runs.single().options)["dependency_roots"])
                for (id in listOf(JvmDeclarations.clazz.id, JvmDeclarations.method.id)) {
                    val claim = dataset.coverage.single { it.definition == id }
                    assertEquals(FactCoverage.Partial(listOf("1 unavailable class headers")), claim.coverage)
                    val qualified = dataset.qualificationItems().filterIsInstance<Item.Claim>().single { it.definition == id }
                    assertEquals(claim.coverage, qualified.coverage)
                    assertEquals(claim.domain, qualified.legacyDomain)
                    assertEquals(claim, dataset.coverage.elementAt(requireNotNull(qualified.legacyIndex).toInt()))
                    assertTrue(dataset.records(id).none())
                }
            }
        } finally { Files.delete(input) }
    }

    @Test
    fun dexHeadersRetainNativeDescriptorsAndTheOrderedApkPlatformInputs() {
        val apk = Path.of(requireNotNull(System.getProperty("frontend.correctness.android")))
        val sdk = minimalAndroidSdk("facts-sdk")
        val temp = Files.createTempDirectory("dex-header-inventory")
        try {
            val config = LoaderConfig(includePackages = listOf("fixture.frontend.android"), includeLibraries = true, androidSdk = sdk)
            val graph = temp.resolve("graph")
            val submitted = captureAndSave(apk, config, graph)
            GraphStore.openDataset(graph).use { view ->
                val dataset = assertNotNull(view.facts)
                submitted.assertSaved(dataset)
                val inputs = dataset.records(JvmDeclarations.input.id).toList()
                assertEquals(listOf("APPLICATION", "PLATFORM").map(FactValue::Text), inputs.map { it.roles["role"] })
                val paths = listOf(apk, sdk.resolve("platforms/android-1/android.jar"))
                assertEquals(paths.map { "sha256:" + InputContentDigest.sha256(it) }, dataset.runs.single().inputs)
                val declarations = dataset.records(JvmDeclarations.clazz.id)
                val clazz = declarations.single { it.roles["descriptor"] == FactValue.Text("Lfixture/frontend/android/AndroidCases;") }
                assertEquals(FactValue.Text("dex"), clazz.roles["header_format"])
                assertEquals(FactValue.Ref(inputs.first().reference), clazz.roles["origin"])
                val methods = dataset.records(JvmDeclarations.method.id)
                    .filter { it.roles["owner"] == FactValue.Ref(clazz.reference) && it.roles["name"] == FactValue.Text("sink") }
                assertEquals(setOf("(I)I", "(Ljava/lang/String;I)Ljava/lang/String;").map(FactValue::Text).toSet(),
                    methods.map { it.roles["descriptor"] }.toSet())
                assertTrue(dataset.coverage.any { it.definition == JvmDeclarations.method.id && it.coverage == FactCoverage.Complete })
            }
        } finally {
            sdk.toFile().deleteRecursively()
            temp.toFile().deleteRecursively()
        }
    }

    @Test
    fun classfileFactsPreserveTheCompletePreSaveSubmission() {
        val jar = Path.of(requireNotNull(System.getProperty("frontend.correctness.java")))
        val temp = Files.createTempDirectory("classfile-fact-submission")
        try {
            val config = LoaderConfig(includePackages = listOf("fixture.frontend.java"), includeLibraries = false)
            val graph = temp.resolve("graph")
            val submitted = captureAndSave(jar, config, graph)
            GraphStore.openDataset(graph).use { view -> submitted.assertSaved(assertNotNull(view.facts)) }
        } finally { temp.toFile().deleteRecursively() }
    }

    private fun captureAndSave(input: Path, config: LoaderConfig, output: Path): SubmittedFacts =
        GraphStore.newFactSession().use { session ->
            val capture = CapturingSession(session)
            val graph = JavaProjectLoader(config).loadFacts(input, capture)
            // Freeze the independent producer oracle BEFORE the first save/finish/readback.
            val submitted = capture.snapshot()
            assertTrue(submitted.records.values.any { it.isNotEmpty() })
            GraphStore.save(graph, capture, output)
            submitted
        }

    private class CapturingSession(private val delegate: FactBuildSession) : FactBuildSession by delegate {
        private val definitions = linkedMapOf<DefinitionId, FactDefinition>()
        private val expected = linkedMapOf<DefinitionId, ULong>()
        private val records = linkedMapOf<DefinitionId, MutableList<FactRecord>>()

        override fun declare(definition: FactDefinition) {
            delegate.declare(definition)
            definitions[definition.id] = definition.copy(
                roles = definition.roles.toMap(), identity = definition.identity.toList(),
                dependencies = definition.dependencies.toSet())
            expected.putIfAbsent(definition.id, 0uL)
            records.putIfAbsent(definition.id, mutableListOf())
        }

        override fun expect(family: DefinitionId, additionalRecords: ULong) {
            delegate.expect(family, additionalRecords)
            expected[family] = expected.getValue(family) + additionalRecords
        }

        override fun emit(record: FactRecord) {
            // Freeze at submission, including ordered lists and nested references.
            val captured = normalize(record, scope, nodeScope)
            delegate.emit(record)
            records.getValue(record.reference.definition).add(captured)
        }

        fun snapshot() = SubmittedFacts(definitions.toMap(), expected.toMap(), records.mapValues { it.value.toList() })
    }

    private data class SubmittedFacts(
        val definitions: Map<DefinitionId, FactDefinition>,
        val expected: Map<DefinitionId, ULong>,
        val records: Map<DefinitionId, List<FactRecord>>
    ) {
        fun assertSaved(dataset: FactDataset) {
            assertTrue(dataset.scope.startsWith("graphite-output-v1:"))
            assertTrue(dataset.baseBinding.startsWith("sha256:"))
            assertEquals(definitions.size, dataset.inventory.size)
            assertEquals(definitions, dataset.inventory.associate { it.definition.id to it.definition })
            assertEquals(expected, dataset.inventory.associate { it.definition.id to it.count })
            for ((family, rows) in records) {
                assertEquals(expected.getValue(family), rows.size.toULong(), "producer count: $family")
                // Only the two documented local scope bindings may change. IDs, role values,
                // reference targets, list order, duplicates and per-family row order must not.
                assertEquals(rows, dataset.records(family).map {
                    normalize(it, dataset.scope, dataset.baseBinding)
                }.toList(), "saved family: $family")
            }
        }
    }

    private companion object {
        fun normalize(record: FactRecord, recordScope: String, nodeScope: String): FactRecord {
            assertEquals(recordScope, record.reference.scope)
            return record.copy(reference = record.reference.copy(scope = "records"), roles = record.roles.mapValues {
                normalizeValue(it.value, recordScope, nodeScope)
            })
        }

        fun normalizeValue(value: FactValue, recordScope: String, nodeScope: String): FactValue = when (value) {
            is FactValue.Ref -> {
                assertEquals(recordScope, value.reference.scope)
                value.copy(reference = value.reference.copy(scope = "records"))
            }
            is FactValue.NodeRef -> {
                assertEquals(nodeScope, value.scope)
                value.copy(scope = "nodes")
            }
            is FactValue.ListValue -> FactValue.ListValue(value.values.map { normalizeValue(it, recordScope, nodeScope) })
            is FactValue.Record -> FactValue.Record(value.fields.mapValues { normalizeValue(it.value, recordScope, nodeScope) })
            is FactValue.ListTree -> FactValue.ListTree(value.tokens.map {
                if (it is TreeToken.Leaf) it.copy(value = normalizeValue(it.value, recordScope, nodeScope)) else it
            })
            else -> value
        }
    }

}
