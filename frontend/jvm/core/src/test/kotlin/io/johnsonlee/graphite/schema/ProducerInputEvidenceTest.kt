package io.johnsonlee.graphite.schema

import io.johnsonlee.graphite.input.FoldRule
import io.johnsonlee.graphite.input.document
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals

class ProducerInputEvidenceTest {
    @Test
    fun directoryHashesAreIndependentOfListingOrderAndBindRelativeNamesAndBytes() {
        val root = Files.createTempDirectory("input-evidence")
        try {
            val a = Files.createDirectory(root.resolve("a"))
            val b = Files.createDirectory(root.resolve("b"))
            fun write(names: List<String>, dir: java.nio.file.Path) =
                names.forEach { Files.writeString(dir.resolve(it), "content of $it") }
            write(listOf("one", "two"), a)
            write(listOf("two", "one"), b)
            assertEquals(InputContentDigest.sha256(a), InputContentDigest.sha256(b))
            assertEquals(InputContentDigest.sha256(a.resolve("one")), InputContentDigest.sha256(b.resolve("one")))
            Files.move(b.resolve("two"), b.resolve("three"))
            assertNotEquals(InputContentDigest.sha256(a), InputContentDigest.sha256(b))
        } finally { root.toFile().deleteRecursively() }
    }

    @Test
    fun effectiveFoldRulesRetainArgumentsAndSelectedBodies() {
        val cases = listOf(
            mapOf("match" to mapOf("CallSite" to mapOf("callee_name" to "feature")),
                "args" to mapOf("0" to "flag"), "value" to false),
            mapOf("select" to "MATCH (n:CallSite) RETURN n", "args" to mapOf("1" to "x"),
                "receiver_args" to mapOf("0" to "receiver"), "value" to false))
        for (rule in cases) {
            val first = FoldRule.parse(rule)
            val document = first.document()
            assertEquals(document, FoldRule.parse(document.filterValues { it != null }).document())
        }
    }
}
