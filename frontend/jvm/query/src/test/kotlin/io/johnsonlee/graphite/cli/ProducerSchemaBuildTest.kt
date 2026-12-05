package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactEmitter
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.sootup.GraphiteContext
import io.johnsonlee.graphite.sootup.GraphiteExtension
import io.johnsonlee.graphite.sootup.GraphiteFactExtension
import io.johnsonlee.graphite.sootup.JavaProjectLoader
import io.johnsonlee.graphite.sootup.jvmResolutionContextId
import io.johnsonlee.graphite.webgraph.GraphStore
import java.net.URLClassLoader
import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import javax.tools.ToolProvider
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import picocli.CommandLine
import sootup.core.model.SootClass

private val extensionFamily = FactDefinition(DefinitionId("fixture.framework", "VisibleClass", "1"),
    "Application classes actually visited by the fixture extension", mapOf("name" to FactRole(FactType.Scalar.STRING, true),
        "context" to FactRole(FactType.RecordRef(jvmResolutionContextId), true)), dependencies = setOf(jvmResolutionContextId))

/** Discovered through an external service descriptor built by the test. */
class FixtureFactExtension : GraphiteFactExtension {
    override fun begin(facts: FactEmitter) = facts.declare(extensionFamily)
    override fun visit(sootClass: SootClass, context: GraphiteContext) {
        val facts = requireNotNull(context.facts)
        val name = sootClass.type.fullyQualifiedName
        facts.expect(extensionFamily.id, 1u)
        facts.emit(FactRecord(RecordRef(facts.scope, extensionFamily.id, name), mapOf("name" to FactValue.Text(name),
            "context" to FactValue.Ref(requireNotNull(context.resolutionContext)))))
    }
    override fun finish(facts: FactEmitter) = facts.claim(CoverageClaim(facts.scope, extensionFamily.id,
        "application class visitor", emptyMap(), FactCoverage.Complete))
}

class FailingFactExtension : GraphiteFactExtension {
    override fun begin(facts: FactEmitter) = facts.declare(extensionFamily)
    override fun visit(sootClass: SootClass, context: GraphiteContext) { error("fixture analyzer failed") }
    override fun finish(facts: FactEmitter) { error("incomplete analysis must never finish") }
}

class ProducerSchemaBuildTest {
    private fun withInput(extension: Class<out GraphiteExtension>, test: (Path, Path) -> Unit) {
        val temp = Files.createTempDirectory("producer-schema")
        val previous = Thread.currentThread().contextClassLoader
        try {
            val classes = Files.createDirectory(temp.resolve("classes"))
            val java = temp.resolve("Observed.java")
            Files.writeString(java, "package fixture; public interface Observed { int f(int a); int f(String a); }")
            assertEquals(0, ToolProvider.getSystemJavaCompiler().run(null, null, null, "-d", classes.toString(), java.toString()))
            val services = Files.createDirectories(temp.resolve("META-INF/services"))
            Files.writeString(services.resolve(GraphiteExtension::class.java.name), extension.name)
            URLClassLoader(arrayOf(temp.toUri().toURL()), previous).use { loader ->
                Thread.currentThread().contextClassLoader = loader
                test(temp, classes)
            }
        } finally {
            Thread.currentThread().contextClassLoader = previous
            temp.toFile().deleteRecursively()
        }
    }

    @Test
    fun nativeAndUnfamiliarFamiliesSurviveActualBuildAndBothBuilders() = withInput(FixtureFactExtension::class.java) { temp, classes ->
        val cli = System.getenv("GRAPHITE_SOOTUP_FACT_FIXTURE_OUT")?.let(Path::of) ?: temp.resolve("cli")
        assertEquals(0, CommandLine(BuildCommand()).execute(classes.toString(), "-o", cli.toString()))
        val eager = temp.resolve("eager")
        GraphStore.newFactSession().use { facts ->
            val graph = JavaProjectLoader(LoaderConfig(), false).loadFacts(classes, facts, "fixture")
            GraphStore.save(graph, facts, eager)
        }
        for (output in listOf(cli, eager)) {
            GraphStore.openDataset(output).use { snapshot ->
                val data = assertNotNull(snapshot.facts)
                fun rows(name: String) = data.records(DefinitionId("graphite.jvm", name, "1")).toList()
                val clazz = rows("ClassDeclaration").single()
                assertEquals(FactValue.Text("Lfixture/Observed;"), clazz.roles["descriptor"])
                val input = rows("ResolutionInput").single()
                assertEquals(FactValue.Ref(input.reference), clazz.roles["origin"])
                val descriptors = rows("MethodDeclaration").map { it.roles["descriptor"] }.toSet()
                assertEquals(setOf(FactValue.Text("(I)I"), FactValue.Text("(Ljava/lang/String;)I")), descriptors)
                val observed = data.records(extensionFamily.id).single()
                assertEquals(FactValue.Text("fixture.Observed"), observed.roles["name"])
                assertEquals(FactValue.Ref(rows("ResolutionContext").single().reference), observed.roles["context"])
                assertTrue(data.coverage.all { it.scope == data.scope && it.coverage == FactCoverage.Complete })
                val run = data.runs.single()
                assertEquals(listOf("sha256:${InputDigest.sha256(classes)}"), run.inputs)
                assertNotNull(run.version)
            }
        }
    }

    @Test
    fun inputsWithTheSameFilenameKeepTheirResolutionOrderAndOrigins() = withInput(FixtureFactExtension::class.java) { temp, classes ->
        val repository = Files.createDirectory(temp.resolve("artifacts"))
        fun jar(subdir: String, name: String) {
            val dir = Files.createDirectories(repository.resolve(subdir))
            val java = temp.resolve("$name.java")
            Files.writeString(java, "package multi; public interface $name { void run(); }")
            assertEquals(0, ToolProvider.getSystemJavaCompiler().run(null, null, null, "-d", classes.toString(), java.toString()))
            ZipOutputStream(Files.newOutputStream(dir.resolve("shared.jar"))).use { zip ->
                zip.putNextEntry(ZipEntry("multi/$name.class"))
                Files.copy(classes.resolve("multi/$name.class"), zip)
                zip.closeEntry()
            }
        }
        jar("b", "Beta")
        jar("a", "Alpha")
        val graph = temp.resolve("multi")
        assertEquals(0, CommandLine(BuildCommand()).execute(repository.toString(), "-o", graph.toString(), "--include", "multi"))
        GraphStore.openDataset(graph).use { snapshot ->
            val data = assertNotNull(snapshot.facts)
            val inputs = data.records(DefinitionId("graphite.jvm", "ResolutionInput", "1")).toList()
            val sources = listOf("a/shared.jar", "b/shared.jar")
            assertEquals(sources.map(FactValue::Text), inputs.map { it.roles["source"] })
            assertEquals(sources.map { "sha256:" + InputDigest.sha256(repository.resolve(it)) }, data.runs.single().inputs)
            val origins = data.records(DefinitionId("graphite.jvm", "ResolutionInputOrigin", "1")).toList()
            assertEquals(sources.map(FactValue::Text), origins.map { it.roles["member_path"] })
            val contents = data.records(DefinitionId("graphite.jvm", "ArtifactContent", "1")).associateBy { FactValue.Ref(it.reference) }
            for ((input, origin) in inputs.zip(origins)) {
                assertEquals(FactValue.Ref(input.reference), origin.roles["input"])
                assertEquals(FactValue.Text("directory-member"), origin.roles["kind"])
                assertEquals(FactValue.Text("file-bytes-v1"), contents.getValue(origin.roles["content"] as FactValue.Ref).roles["domain"])
                val container = contents.getValue(origin.roles["container"] as FactValue.Ref)
                assertEquals(FactValue.Text("jvm-directory-tree-v1"), container.roles["domain"])
                assertEquals(FactValue.Text(InputDigest.sha256(repository)), container.roles["sha256"])
            }
            val context = data.records(DefinitionId("graphite.jvm", "ResolutionContext", "1")).single()
            assertEquals(FactValue.ListValue(inputs.map { FactValue.Ref(it.reference) }), context.roles["inputs"])
            val declarations = data.records(DefinitionId("graphite.jvm", "ClassDeclaration", "1")).associateBy { it.roles["binary_name"] }
            for ((index, name) in listOf("multi.Alpha", "multi.Beta").withIndex()) {
                val roles = declarations.getValue(FactValue.Text(name)).roles
                assertEquals(FactValue.Ref(inputs[index].reference), roles["origin"])
                assertEquals(FactValue.Ref(context.reference), roles["context"])
            }
        }
    }

    @Test
    fun failedExtensionDiscardsProvisionalInventory() = withInput(FailingFactExtension::class.java) { _, classes ->
        GraphStore.newFactSession().use { facts ->
            assertFails { JavaProjectLoader().loadFacts(classes, facts) }
            assertFails { facts.declare(extensionFamily) }
        }
    }
}
