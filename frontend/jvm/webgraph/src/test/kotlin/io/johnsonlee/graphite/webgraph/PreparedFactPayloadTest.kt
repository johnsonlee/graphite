package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.RecordRef
import java.io.DataInputStream
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class PreparedFactPayloadTest {
    private val id = DefinitionId("vendor", "declaration", "1")
    private val definition = FactDefinition(id, "Declaration", mapOf(
        "owner" to FactRole(FactType.RecordRef(id), true), "text" to FactRole(FactType.Scalar.STRING, true)
    ), dependencies = setOf(id))

    @Test
    fun directPublicationMatchesGenericReplayAndRejectsSameLengthScratchMutation() = withDirectory { root ->
        val direct = root.resolve("direct")
        val generic = root.resolve("generic")
        val damaged = root.resolve("damaged")
        val graph = DefaultGraph.Builder().build()
        for (stage in listOf(direct, generic, damaged)) GraphStore.save(graph, stage)

        val spool = Files.createDirectory(root.resolve("spool"))
        SpoolingFactBuildSession(spool).use { session ->
            session.declare(definition)
            session.expect(id, 1u)
            val first = row(session.scope, "first", "😀\u0000\n")
            val outside = first.reference.copy(scope = "other-session")
            assertFailsWith<IllegalArgumentException> { session.emit(first.copy(reference = outside)) }
            assertFailsWith<IllegalArgumentException> {
                session.emit(first.copy(roles = first.roles + ("owner" to FactValue.Ref(outside))))
            }
            session.emit(first)
            val binding = factBaseBinding(direct)
            val dataset = session.finish(binding)
            val facade = object : FactDataset by dataset {}
            assertNull(facade.copyPreparedPayload(facade.inventory.single(), binding, root.resolve("unused")))
            writeFactDataset(direct, dataset, null)
            writeFactDataset(generic, facade, null)
            for (name in listOf("graph.facts.00000000", "graph.facts.catalog.json", "graph.facts.catalog.sha256")) {
                assertContentEquals(Files.readAllBytes(generic.resolve(name)), Files.readAllBytes(direct.resolve(name)))
            }

            val copied = root.resolve("copied")
            assertNotNull(dataset.copyPreparedPayload(dataset.inventory.single(), binding, copied))
            val original = Files.readAllBytes(copied)
            val prefix = original.copyOfRange(0, Int.SIZE_BYTES)
            val json = original.copyOfRange(Int.SIZE_BYTES, original.size).toString(Charsets.UTF_8)
            val altered = prefix + json.replace("first", "other").toByteArray(Charsets.UTF_8)
            assertEquals(original.size, altered.size)
            Files.write(spool.resolve("0"), altered)
            assertContentEquals(original, Files.readAllBytes(copied))
            assertContentEquals(original, Files.readAllBytes(direct.resolve("graph.facts.00000000")))
            val failure = assertFailsWith<IllegalArgumentException> { writeFactDataset(damaged, dataset, null) }
            assertEquals("Fact payload digest, length or count mismatch", failure.message)
        }
    }

    @Test
    fun oneOversizedCompactFrameMakesTheWholeFamilyReplayWithFinalScope() = withDirectory { root ->
        val stage = root.resolve("stage")
        GraphStore.save(DefaultGraph.Builder().build(), stage)
        GraphStore.newFactSession().use { session ->
            session.declare(definition)
            session.expect(id, 2u)
            session.emit(row(session.scope, "first", "first"))
            val finalScope = "graphite-output-v1:" + "0".repeat(64)
            val overhead = FactWire.encodeRecord(row(finalScope, "second", ""), FactJson::bytes).size
            session.emit(row(session.scope, "second", "a".repeat(FACT_ITEM_BYTES - overhead)))
            val binding = factBaseBinding(stage)
            val dataset = session.finish(binding)
            assertNull(dataset.copyPreparedPayload(dataset.inventory.single(), binding, root.resolve("unused")))
            val rows = dataset.records(id).toList()
            assertEquals(rows, dataset.records(id).toList())
            writeFactDataset(stage, dataset, null)
            assertEquals(rows, FactDatasetFiles.open(stage).records(id).toList())
            DataInputStream(Files.newInputStream(stage.resolve("graph.facts.00000000"))).use { input ->
                val first = input.readNBytes(input.readInt()).toString(Charsets.UTF_8)
                assertTrue(first.startsWith("{\"id\":"))
                val second = input.readNBytes(input.readInt()).toString(Charsets.UTF_8)
                assertTrue(second.startsWith("{\"reference\":"))
                assertTrue(second.contains(dataset.scope))
            }
        }
    }

    @Test
    fun reentrantRoleMapDoesNotChangeEitherCapturedRecord() = withDirectory { root ->
        val stage = root.resolve("stage")
        GraphStore.save(DefaultGraph.Builder().build(), stage)
        GraphStore.newFactSession().use { session ->
            session.declare(definition)
            session.expect(id, 2u)
            val outer = row(session.scope, "outer", "outer text")
            val inner = row(session.scope, "inner", "inner text")
            var emittedInner = false
            val roles = object : Map<String, FactValue> by outer.roles {
                override val entries = object : AbstractSet<Map.Entry<String, FactValue>>() {
                    override val size = outer.roles.size
                    override fun iterator(): Iterator<Map.Entry<String, FactValue>> =
                        object : Iterator<Map.Entry<String, FactValue>> {
                            private val source = outer.roles.entries.iterator()
                            private var seenFirst = false
                            override fun hasNext() = source.hasNext()
                            override fun next(): Map.Entry<String, FactValue> {
                                if (!source.hasNext()) throw NoSuchElementException()
                                return source.next().also {
                                    if (seenFirst && !emittedInner) {
                                        emittedInner = true
                                        session.emit(inner)
                                    }
                                    seenFirst = true
                                }
                            }
                        }
                }
            }

            session.emit(outer.copy(roles = roles))
            val dataset = session.finish(factBaseBinding(stage))
            writeFactDataset(stage, dataset, null)
            val rows = FactDatasetFiles.open(stage).records(id).toList()
            assertEquals(listOf("inner", "outer"), rows.map { it.reference.id })
            assertEquals(listOf(FactValue.Text("inner text"), FactValue.Text("outer text")), rows.map { it.roles["text"] })
            assertTrue(rows.all { it.roles["owner"] == FactValue.Ref(it.reference) })
        }
    }

    private fun row(scope: String, key: String, text: String): FactRecord {
        val reference = RecordRef(scope, id, key)
        return FactRecord(reference, mapOf("text" to FactValue.Text(text), "owner" to FactValue.Ref(reference)))
    }

    private fun withDirectory(block: (Path) -> Unit) {
        val root = Files.createTempDirectory("prepared-fact-payload")
        try {
            block(root)
        } finally {
            root.toFile().deleteRecursively()
        }
    }
}
