package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.graph.ArtifactRole
import io.johnsonlee.graphite.graph.nodes
import io.johnsonlee.graphite.input.ConstantFold
import io.johnsonlee.graphite.input.DependencyBodyScope
import io.johnsonlee.graphite.input.FoldPlan
import io.johnsonlee.graphite.input.FoldReport
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.webgraph.GraphStore
import java.lang.management.ManagementFactory
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

class AndroidPlatformFoldingContractTest : DependencyScopeFixture() {
    @Test
    fun `platform library bodies apply folding and keep their platform provenance`() {
        val apk = Path.of(requireNotNull(System.getProperty("frontend.correctness.android")))
        val sdk = Files.createTempDirectory("fold-platform-sdk").also(temporaryRoots::add)
        val platform = Files.createDirectories(sdk.resolve("platforms/android-21"))
        val classes = compile(mapOf(
            "AndroidCases.java" to "package fixture.frontend.android; public class AndroidCases { public void platformOnly() {} }",
            "Flags.java" to "package android.review; public class Flags { public static boolean enabled() { return true; } }",
            "Probe.java" to """
                package android.review;
                public class Probe {
                    public static int size() { return Flags.enabled() ? 1 : 2; }
                }
            """.trimIndent()
        ), "platform-fold")
        val androidJar = jar(platform.resolve("android.jar"), classes, "")
        assertFailsWith<IllegalArgumentException> {
            selectedClassHeader(classes.resolve("android/review/Probe.class"), "android.review.Flags")
        }
        assertEquals(null, selectedClassHeader(classes.resolve("missing.class"), "missing"))
        val reports = mutableListOf<FoldReport>()
        val rule = ConstantFold.parse(mapOf(
            "match" to mapOf("CallSite" to mapOf("caller_class" to "android.review.Probe", "callee_name" to "enabled")),
            "value" to false
        ))
        val config = LoaderConfig(
            includePackages = listOf("fixture.frontend.android"), includeLibraries = true,
            buildCallGraph = false, androidSdk = sdk,
            dependencyBodies = DependencyBodyScope.Declared(artifacts = listOf("android.jar")),
            folding = FoldPlan(listOf(rule), reports::add)
        )
        assertEquals(androidJar, androidPlatformJar(apk, config))
        val threadInfo = ManagementFactory.getThreadMXBean()
        val caller = longArrayOf(Thread.currentThread().id)
        fun callerLocks() = threadInfo.getThreadInfo(caller, true, true).single().lockedSynchronizers
            .map { it.className to it.identityHashCode }.toSet()
        val locksBefore = callerLocks()
        val legacy = load(apk, config)
        (legacy as java.io.Closeable).use { checkFoldedGraph(legacy, reports) }
        assertEquals(locksBefore, callerLocks(), "Loading an APK must not leave a cache lock held by the caller")
        reports.clear()
        val saved = sdk.resolve("graph")
        GraphStore.newFactSession().use { session ->
            val built = JavaProjectLoader(config).loadFacts(apk, session)
            (built as java.io.Closeable).use { GraphStore.save(built, session, saved) }
        }
        GraphStore.openDataset(saved).use { snapshot ->
            val facts = assertNotNull(snapshot.facts)
            val platformInput = facts.records(JvmDeclarations.input.id).single { it.roles["role"] == FactValue.Text("PLATFORM") }
            val appInput = facts.records(JvmDeclarations.input.id).single { it.roles["role"] == FactValue.Text("APPLICATION") }
            val headers = facts.records(JvmDeclarations.clazz.id).associateBy { it.roles.getValue("binary_name") }
            val app = headers.getValue(FactValue.Text("fixture.frontend.android.AndroidCases"))
            assertEquals(FactValue.Ref(appInput.reference), app.roles["origin"])
            assertEquals(FactValue.Text("dex"), app.roles["header_format"])
            val methods = facts.records(JvmDeclarations.method.id).toList()
            assertFalse(methods.any { it.roles["name"] == FactValue.Text("platformOnly") })
            for ((type, name, descriptor) in listOf(Triple("Flags", "enabled", "()Z"), Triple("Probe", "size", "()I"))) {
                val header = headers.getValue(FactValue.Text("android.review.$type"))
                assertEquals(FactValue.Ref(platformInput.reference), header.roles["origin"])
                assertEquals(FactValue.Text("jvm-classfile"), header.roles["header_format"])
                assertTrue(methods.any { it.roles["owner"] == FactValue.Ref(header.reference) &&
                    it.roles["name"] == FactValue.Text(name) && it.roles["descriptor"] == FactValue.Text(descriptor) })
            }
            for (family in listOf(JvmDeclarations.clazz.id, JvmDeclarations.method.id)) {
                assertEquals(FactCoverage.Complete, facts.coverage.single { it.definition == family }.coverage)
            }
            checkFoldedGraph(snapshot.graph, reports)
        }
        assertEquals(locksBefore, callerLocks(), "Loading an APK must not leave a cache lock held by the caller")
    }

    private fun checkFoldedGraph(graph: io.johnsonlee.graphite.graph.Graph, reports: List<FoldReport>) {
        val outcome = reports.single().outcomes.single()
        assertEquals(1, outcome.matched)
        assertTrue(outcome.unsupported.isEmpty())
        assertEquals(listOf("android.review.Probe.size()"), reports.single().methods.map { it.method })
        assertFalse(graph.nodes<CallSiteNode>().any {
            it.caller.declaringClass.className == "android.review.Probe" && it.callee.name == "enabled"
        }, "The folded platform call must be removed from the final graph")
        val completeness = assertNotNull(graph.analysisCompleteness())
        assertEquals(ArtifactRole.PLATFORM, completeness.artifacts.getValue("android-21/android.jar").role)
        assertEquals("android-21/android.jar", completeness.classes.getValue("android.review.Probe").origin)
    }
}
