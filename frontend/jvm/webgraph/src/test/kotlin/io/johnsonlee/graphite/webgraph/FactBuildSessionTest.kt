package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.TreeToken
import java.util.concurrent.CompletableFuture
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue

class FactBuildSessionTest {
    private val binding = "sha256:" + "01".repeat(32)
    private val main = DefinitionId("test", "main", "1")
    private val empty = FactDefinition(DefinitionId("test", "empty", "1"), "Independent zero inventory", emptyMap())
    private val fields = mapOf("node" to FactRole(FactType.Scalar.NODE_REF, true), "rows" to FactRole(
        FactType.ListOf(FactType.RecordRef(main), true, true), true))
    private val definition = FactDefinition(main, "Scoped nested references and untouched producer text", mapOf(
        "tree" to FactRole(FactType.ListTree(mapOf("record" to FactType.Record(fields))), true),
        "text" to FactRole(FactType.Opaque("external"), true)), dependencies = setOf(main))

    private fun session(reverse: Boolean, text: String): String = GraphStore.newFactSession().use { sink ->
        val ordered = if (reverse) listOf(empty, definition) else listOf(definition, empty)
        ordered.forEach(sink::declare)
        val ref = RecordRef(sink.scope, main, "identity")
        val record = FactValue.Record(mapOf("node" to FactValue.NodeRef(sink.nodeScope, 7u),
            "rows" to FactValue.ListValue(listOf(FactValue.Ref(ref), FactValue.Ref(ref)))))
        val tree = FactValue.ListTree(listOf(TreeToken.BeginList, TreeToken.Leaf("record", record), TreeToken.EndList))
        val roles = mapOf("text" to FactValue.Opaque("external", text), "tree" to tree)
        sink.expect(main, 1u)
        sink.emit(FactRecord(ref, if (reverse) roles.toSortedMap(reverseOrder()) else roles))
        sink.claim(CoverageClaim(sink.scope, empty.id, "declarations", emptyMap(), FactCoverage.Complete))
        sink.addRun(RunProvenance(inputs = listOf("input")))
        val data = sink.finish(binding)
        assertNotEquals(sink.scope, data.scope)
        assertEquals(data.scope, data.coverage.single().scope)
        assertEquals(0uL, data.inventory.single { it.definition == empty }.count)
        val read = data.records(main).single()
        assertEquals(roles["text"], read.roles["text"])
        val leaf = ((read.roles["tree"] as FactValue.ListTree).tokens[1] as TreeToken.Leaf).value as FactValue.Record
        assertEquals(FactValue.NodeRef(binding, 7u), leaf.fields["node"])
        assertEquals(List(2) { FactValue.Ref(read.reference) }, (leaf.fields["rows"] as FactValue.ListValue).values)
        data.scope
    }

    @Test
    fun finalScopeIsStableAcrossProvisionalIdsAndMapOrderingAndBindsActualContent() {
        assertEquals(session(false, "literal"), session(true, "literal"))
        assertNotEquals(session(false, "literal"), session(false, "different"))
    }

    @Test
    fun refusesForeignReferencesIncompleteInventoriesAndCrossThreadSubmission() {
        GraphStore.newFactSession().use { sink ->
            sink.declare(empty)
            sink.declare(empty)
            assertFails { sink.declare(empty.copy(meaning = "new definition")) }
            assertFails { sink.claim(CoverageClaim("elsewhere", empty.id, "all", emptyMap())) }
            assertFails { sink.finish("not an immutable base") }
            assertTrue(CompletableFuture.supplyAsync { runCatching { sink.declare(empty) }.isFailure }.join())
            assertFails { sink.emit(FactRecord(RecordRef(sink.scope, empty.id, "unplanned"), emptyMap())) }
            sink.expect(empty.id, ULong.MAX_VALUE)
            assertFails { sink.expect(empty.id, 1u) }
            assertFails { sink.emit(FactRecord(RecordRef("another", empty.id, "ref"), emptyMap())) }
            assertFails { sink.finish(binding) }
            assertFails { sink.declare(empty) }
        }
    }

    @Test
    fun aFailedSpoolWriteAbortsAndCleansTheWholeSubmission() {
        val directory = java.nio.file.Files.createTempDirectory("failed-spool")
        SpoolingFactBuildSession(directory).use { sink ->
            sink.declare(empty)
            sink.expect(empty.id, 1u)
            java.nio.file.Files.delete(directory.resolve("0"))
            assertFails { sink.emit(FactRecord(RecordRef(sink.scope, empty.id, "row"), emptyMap())) }
            assertFails { sink.finish(binding) }
            assertTrue(java.nio.file.Files.notExists(directory))
        }
    }

    @Test
    fun limitsOpenSpoolsAndRetainsAllFamiliesAcrossReopening() {
        GraphStore.newFactSession().use { sink ->
            val families = (1..20).map { empty.copy(id = empty.id.copy(name = "family$it")) }
            families.forEach { sink.declare(it); sink.expect(it.id, 2u) }
            repeat(2) { phase -> families.forEach { family ->
                sink.emit(FactRecord(RecordRef(sink.scope, family.id, phase.toString()), emptyMap()))
            } }
            val data = sink.finish(binding)
            families.forEach { family -> assertEquals(listOf("0", "1"), data.records(family.id).map { it.reference.id }.toList()) }
        }
    }
}
