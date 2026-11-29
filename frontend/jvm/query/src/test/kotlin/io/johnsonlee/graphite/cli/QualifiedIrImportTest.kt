package io.johnsonlee.graphite.cli

import com.google.protobuf.ByteString
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.ir.IR_EXTENDED_DATASET_CAPABILITY
import io.johnsonlee.graphite.ir.IR_EXTENDED_DATASET_VERSION
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.DatasetSpec
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.Node
import io.johnsonlee.graphite.ir.v1.NodeBatch
import io.johnsonlee.graphite.ir.v1.Trailer
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.qualification.DomainKey
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

class QualifiedIrImportTest {
    @Test
    fun bindsQualificationAnchorsAndKeepsTheOriginalRunsAndInventory() {
        val root = Files.createTempDirectory("ir-v3")
        try {
            val input = root.resolve("sample.ir")
            write(input)
            val scopes = listOf("A", "B").map { name ->
                val output = root.resolve(name)
                assertEquals(0, ImportCommand().apply { this.input = input; this.output = output }.call())
                GraphStore.openDataset(output).use { snapshot ->
                    val facts = assertNotNull(snapshot.facts)
                    assertTrue(facts.inventory.isEmpty())
                    assertEquals(2, facts.runs.size)
                    assertEquals("producer", facts.runs.first().producer)
                    assertEquals(mapOf("header.schema_version" to "3", "header.language" to "test", "source.kind" to "source",
                        "source.path" to "input", "source.digest" to "original", "option.source.digest" to "frontend option"),
                        facts.runs.last().options)
                    val observed = facts.qualificationItems().filterIsInstance<Item.Domain>().last()
                    assertEquals(DomainKey.Node(FactValue.NodeRef(facts.baseBinding, 1u)), observed.key)
                    val statement = facts.projectionApplicability.single()
                    assertEquals(facts.scope, statement.scope)
                    assertEquals(facts.projections.single().id, statement.projection)
                    assertTrue(snapshot.project(statement.projection).none())
                    val parameters = facts.projections.single().bindings.single().plan.parameters as FactValue.Record
                    assertEquals(FactValue.NodeRef(facts.baseBinding, 1u), parameters.fields["node"])
                    assertEquals(FactValue.Text("producer:N"), parameters.fields["text"])
                    assertTrue(snapshot.graph.node(NodeId(1)) is NullConstant)
                    assertNotNull(snapshot.snapshot)
                }
            }
            assertEquals(scopes.first(), scopes.last())
            write(input, qualificationCount = 1)
            val invalid = root.resolve("invalid")
            assertEquals(1, ImportCommand().apply { this.input = input; output = invalid }.call())
            assertTrue(Files.notExists(invalid))
        } finally { root.toFile().deleteRecursively() }
    }

    private fun write(path: Path, qualificationCount: Long = 2) {
        fun json(s: String) = ByteString.copyFromUtf8(s)
        val future = """{"id":{"namespace":"test","name":"future","revision":"1"},"meaning":"future parameters","fields":{},
            "dependencies":[],"bindings":[{"id":"b","source":{"namespace":"test","name":"future","version":"1"},
            "required":[],"plan":{"operation":{"namespace":"future","name":"x","version":"1"},"parameters":{"kind":"record","value":{
            "node":{"kind":"node_ref","value":{"scope":"producer:N","id":0}},"text":{"kind":"string","value":"producer:N"}}}}}]}"""
        val metadata = """{"scope":"producer:R","base_binding":"producer:N","families":[],"runs":[{"producer":"producer"}],"coverage":[],
            "projections":[$future],"projection_applicability":[{"projection":{"namespace":"test","name":"future","revision":"1"},
            "scope":"producer:R","bindings":{"b":{"status":"inapplicable","reason":"other frontend"}}}],"qualification":{"version":1,"counts":{"runs":0,"bases":0,"batches":0,"batch_members":0,
            "assignments":0,"domains":2,"claims":0}}}"""
        val header = Header.newBuilder().setSchemaVersion(IR_EXTENDED_DATASET_VERSION)
            .setLanguage("test").putOptions("source.digest", "frontend option")
            .setSource(io.johnsonlee.graphite.ir.v1.Source.newBuilder().setKind("source").setPath("input").setDigest("original"))
            .addRequiredCapabilities(IR_EXTENDED_DATASET_CAPABILITY)
        val spec = DatasetSpec.newBuilder().setSpecJson(json(metadata))
            .setProducerRecordScope("producer:R").setProducerNodeScope("producer:N")
        val root = json("""{"kind":"domain","id":"all","key":{"kind":"scope"}}""")
        val located = json("""{"kind":"domain","id":"node","parent":"all",
            "key":{"kind":"node","reference":{"scope":"producer:N","id":0}}}""")
        val nodes = NodeBatch.newBuilder().addNodes(Node.newBuilder().setId(0)
            .setNullConstant(io.johnsonlee.graphite.ir.v1.NullConstant.getDefaultInstance()))
        val trailer = Trailer.newBuilder().setNodeCount(1).setFactCount(0).setQualificationCount(qualificationCount)
        val chunks = listOf(Chunk.newBuilder().setHeader(header), Chunk.newBuilder().setDataset(spec),
            Chunk.newBuilder().setQualificationItem(root), Chunk.newBuilder().setQualificationItem(located),
            Chunk.newBuilder().setNodes(nodes), Chunk.newBuilder().setTrailer(trailer))
        Files.newOutputStream(path).use { out -> chunks.forEach { it.build().writeDelimitedTo(out) } }
    }
}
