package io.johnsonlee.graphite.webgraph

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
            LargeCorpusValidation.ProductionBuild(jar, digest).use { build ->
                val graph = build.load()
                try { assertTrue(build.save(graph, output)) } finally { (graph as? AutoCloseable)?.close() }
            }
            assertTrue(Files.size(output.resolve("graph.callsite-string-index")) > 0)
            // This same source is overlaid explicitly for the compatibility check against an unmodified, pre-schema product.
            val expected = System.getenv("GRAPHITE_EXPECT_HARNESS_FACTS")?.toBooleanStrict() ?: true
            assertEquals(expected, Files.exists(output.resolve("graph.facts.catalog.json")))
        } finally { dir.toFile().deleteRecursively() }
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
