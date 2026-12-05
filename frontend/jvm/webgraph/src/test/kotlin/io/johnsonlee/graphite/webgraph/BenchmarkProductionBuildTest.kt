package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonParser
import io.johnsonlee.graphite.graph.MethodPattern
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import java.util.jar.JarEntry
import java.util.jar.JarOutputStream
import javax.tools.ToolProvider
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class BenchmarkProductionBuildTest {
    @Test
    fun trustedHarnessBuildsTheSameBytecodeAndChecksTheShippedWriter() {
        val dir = Files.createTempDirectory("trusted-writer")
        try {
            val jar = sampleJar(dir)
            val digest = MessageDigest.getInstance("SHA-256").digest(Files.readAllBytes(jar)).joinToString("") { "%02x".format(it) }
            val output = dir.resolve("graph")
            val factCheck = LargeCorpusValidation.ProductionBuild(jar, digest).use { build ->
                val graph = build.load()
                try { assertTrue(build.save(graph, output)) } finally { (graph as? AutoCloseable)?.close() }
                build.expectedFacts(output)
            }
            assertTrue(Files.size(output.resolve("graph.callsite-string-index")) > 0)
            val reopened = GraphStore.loadMapped(output)
            try {
                val names = reopened.methods(MethodPattern(declaringClass = "Sample")).map { it.name }.toSet()
                assertEquals(setOf("<init>", "id"), names)
            } finally { (reopened as? AutoCloseable)?.close() }
            // Matched pre-schema and fact-enabled product checks can pin their expectation independently.
            val expected = System.getenv("GRAPHITE_EXPECT_HARNESS_FACTS")?.toBooleanStrict()
                ?: (javaClass.classLoader.getResource("io/johnsonlee/graphite/schema/FactEmitter.class") != null)
            val catalog = output.resolve("graph.facts.catalog.json")
            assertEquals(expected, Files.exists(catalog))
            Files.delete(jar)
            factCheck.verify()
            if (expected) {
                verifySampleFamilies(catalog)
                kotlin.test.assertFailsWith<IllegalStateException> { factCheck.copy(inputHash = "wrong").verify() }
            }
        } finally { dir.toFile().deleteRecursively() }
    }

    @Test
    fun factChecksRequireTheOriginalShardAndEveryPromisedOutputEvenAfterDeletion() {
        val dir = Files.createTempDirectory("trusted-post-save-facts")
        try {
            val expected = LargeCorpusValidation.SavedFacts(dir.resolve("removed.jar"), "original", dir, true)
            kotlin.test.assertFailsWith<java.nio.file.NoSuchFileException> { expected.verify() }
            val families = listOf("ResolutionContext", "ResolutionInput", "ClassDeclaration", "MethodDeclaration")
                .joinToString(",") { """{"definition":{"id":{"namespace":"graphite.jvm","name":"$it"}},"count":1}""" }
            val run = """{"producer":"graphite-sootup","options":{"primary_input_sha256":"original"},"inputs":["sha256:original"]}"""
            val bytes = """{"spec":{"families":[$families],"runs":[$run]}}""".toByteArray()
            val seal = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
            Files.write(dir.resolve("graph.facts.catalog.json"), bytes)
            Files.writeString(dir.resolve("graph.facts.catalog.sha256"), "$seal\n")
            expected.verify()
            kotlin.test.assertFailsWith<IllegalStateException> { expected.copy(inputHash = "other").verify() }
            kotlin.test.assertFailsWith<IllegalStateException> { expected.copy(expected = false).verify() }
            Files.writeString(dir.resolve("graph.facts.catalog.sha256"), "wrong\n")
            kotlin.test.assertFailsWith<IllegalStateException> { expected.verify() }
        } finally { dir.toFile().deleteRecursively() }
    }

    private fun verifySampleFamilies(catalog: Path) {
        val spec = JsonParser.parseString(Files.readString(catalog)).asJsonObject.getAsJsonObject("spec")
        val counts = spec.getAsJsonArray("families").map { it.asJsonObject }.associate {
            val id = it.getAsJsonObject("definition").getAsJsonObject("id")
            listOf(id["namespace"].asString, id["name"].asString, id["version"].asString) to it["count"].asLong
        }
        for ((name, expected) in mapOf("ClassDeclaration" to 1L, "MethodDeclaration" to 2L,
            "ResolutionContext" to 1L, "ResolutionInput" to 1L)) {
            assertEquals(expected, counts[listOf("graphite.jvm", name, "1")], name)
        }
    }

    private fun sampleJar(dir: Path): Path {
        val source = Files.writeString(dir.resolve("Sample.java"), "public class Sample { public int id() { return 7; } }")
        assertEquals(0, ToolProvider.getSystemJavaCompiler().run(null, null, null, source.toString()))
        val jar = dir.resolve("sample.jar")
        JarOutputStream(Files.newOutputStream(jar)).use { output ->
            output.putNextEntry(JarEntry("Sample.class"))
            Files.copy(dir.resolve("Sample.class"), output)
            output.closeEntry()
        }
        return jar
    }
}
