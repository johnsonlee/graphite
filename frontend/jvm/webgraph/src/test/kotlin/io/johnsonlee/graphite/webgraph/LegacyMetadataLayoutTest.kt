package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.ComparisonOp
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertEquals

class LegacyMetadataLayoutTest {
    @Test
    fun `shared layout retains independent declarations empty groups and exact field order`() {
        val method = MethodDescriptor(TypeDescriptor("A"), "unused", emptyList(), TypeDescriptor("void"))
        val metadata = GraphMetadata(
            methods = linkedMapOf(method.identity to method),
            supertypes = linkedMapOf("A" to emptySet()),
            subtypes = emptyMap(),
            enumValues = linkedMapOf("A#Choice" to emptyList()),
            classOrigins = linkedMapOf("A" to "app"),
            artifactDependencies = linkedMapOf("app" to linkedMapOf("sdk" to 7)),
            memberAnnotations = linkedMapOf("A#member" to linkedMapOf("Annotation" to linkedMapOf("value" to null, "empty" to ""))),
            branchScopes = listOf(BranchScopeData(0, method, BranchComparison(ComparisonOp.EQ, NodeId(1)), intArrayOf(0, 0), intArrayOf()))
        )
        val words = linkedSetOf<String>()
        collectGraphMetadataStrings(metadata, words)
        assertEquals(setOf("A", "unused", "void", "A#Choice", "app", "sdk", "A#member", "Annotation", "value", "empty", ""), words)
        val directory = Files.createTempDirectory("metadata-layout")
        try {
            val strings = StringTable.build(words, directory)
            val encoded = ByteArrayOutputStream()
            writeGraphMetadata(metadata, DataOutputStream(encoded), strings)
            // Independent wire oracle: literal family order/counts, not generated from the catalogue.
            val expected = ByteArrayOutputStream()
            DataOutputStream(expected).use { out ->
                fun ints(vararg values: Int) = values.forEach(out::writeInt)
                fun id(text: String) = strings.indexOf(text)
                fun method() = ints(id("A"), id("unused"), 0, id("void"))
                ints(0x47524D03, 1)
                method()
                ints(1, id("A"), 0, 0, 1, id("A#Choice"), 0)
                ints(1, id("A"), id("app"), 1, id("app"), 1, id("sdk"), 7)
                ints(1, id("A#member"), 1, id("Annotation"), 2, id("value"))
                out.writeByte(6)
                ints(id("empty"))
                out.writeByte(2)
                ints(id(""), 1, 0)
                method()
                ints(0, 1, 2, 0, 0, 0)
            }
            assertContentEquals(expected.toByteArray(), encoded.toByteArray())
            val input = DataInputStream(encoded.toByteArray().inputStream())
            val decoded = readGraphMetadata(input, strings)
            assertEquals(metadata, decoded)
            assertEquals(0, input.available())
        } finally {
            directory.toFile().deleteRecursively()
        }
    }

    @Test
    fun legacyAnnotationsAndDuplicateHierarchyKeysUseTheHistoricalHostRules() {
        val dir = Files.createTempDirectory("metadata-history")
        try {
            val strings = StringTable.build(listOf("", "A", "B", "C", "member", "ann", "attr"), dir)
            fun id(value: String) = strings.indexOf(value)
            for (version in 1..3) {
                val bytes = wire {
                    ints(0x47524d00 or version, 0, 2, id("A"), 1, id("B"), id("A"), 2, id("C"), id("C"), 0, 0)
                    if (version == 3) ints(0, 0)
                    ints(1, id("member"), 1, id("ann"), 2, id("attr"))
                    if (version > 1) writeByte(2)
                    ints(id("B"), id("attr"))
                    if (version > 1) writeByte(2)
                    ints(id(""), 0, 42)
                }
                val stream = DataInputStream(bytes.inputStream())
                val metadata = readGraphMetadata(stream, strings)
                assertEquals(setOf(TypeDescriptor("C")), metadata.supertypes.getValue("A"))
                val attributes = metadata.memberAnnotations.getValue("member").getValue("ann")
                assertEquals(mapOf("attr" to if (version == 1) null else ""), attributes)
                assertEquals(42, stream.readInt())
                val truncated = DataInputStream(bytes.copyOf(bytes.size - 5).inputStream())
                assertFailsWith<java.io.EOFException> { readGraphMetadata(truncated, strings) }
            }
        } finally { dir.toFile().deleteRecursively() }
    }

    @Test
    fun truncatedDuplicateDigestsClearTheirValueAndIncompleteIdentitiesPreserveTheLastCompletedBlock() {
        val dir = Files.createTempDirectory("metadata-trailers")
        try {
            val strings = StringTable.build(listOf("member"), dir)
            val base = readGraphMetadata(DataInputStream(wire { ints(0x47524d03, 0, 0, 0, 0, 0, 0, 0, 0) }.inputStream()), strings)
            val member = strings.indexOf("member")
            val blocks = wire {
                ints(0x47525301, 2, member)
                write(ByteArray(16))
                ints(member)
                write(ByteArray(16) { 1 })
                ints(0x47524202)
                write(ByteArray(32) { 3 })
                ints(0x47525801)
                write(ByteArray(32) { 4 })
            }
            fun optional(tail: ByteArray) = readGraphMetadataOptionalSections(DataInputStream((blocks + tail).inputStream()), strings, base)
            val partial = optional(wire { ints(0x47525301, 1, member); writeByte(7) })
            assertEquals(2, partial.syntheticIdentities.size)
            assertEquals("01".repeat(16), partial.syntheticIdentities["member"])
            assertContentEquals(ByteArray(32) { 3 }, partial.callSiteOrdinalDigest)
            assertContentEquals(ByteArray(32) { 4 }, partial.branchDefinitionDigest)
            assertNull(optional(wire { ints(0x47524202); writeByte(2) }).callSiteOrdinalDigest)
            assertNull(optional(wire { ints(0x47525801); writeByte(2) }).branchDefinitionDigest)
            val deferred = optional(wire { ints(0x47525301, 1, Int.MAX_VALUE); write(ByteArray(16)) }).syntheticIdentities
            assertEquals(1, deferred.size)
            assertFails { deferred["any"] }
        } finally { dir.toFile().deleteRecursively() }
    }

    private fun wire(body: DataOutputStream.() -> Unit) = ByteArrayOutputStream().let { bytes ->
        DataOutputStream(bytes).use(body)
        bytes.toByteArray()
    }

    private fun DataOutputStream.ints(vararg values: Int) = values.forEach(::writeInt)
}
