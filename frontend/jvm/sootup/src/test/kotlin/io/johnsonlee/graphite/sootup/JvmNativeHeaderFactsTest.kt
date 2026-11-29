package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.input.DependencyBodyScope
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.InputContentDigest
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.sootup.testfixture.minimalAndroidSdk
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
        val context = GraphiteContext({ error("unexpected method lookup") }, {})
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
            GraphStore.newFactSession().use { facts -> GraphStore.save(JavaProjectLoader(config).loadFacts(apk, facts), facts, graph) }
            GraphStore.openDataset(graph).use { view ->
                val dataset = assertNotNull(view.facts)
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
}
