package io.johnsonlee.graphite.cli

import com.google.protobuf.ByteString
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.ir.IrFormatException
import io.johnsonlee.graphite.ir.IrReader
import io.johnsonlee.graphite.ir.v1.CallSite
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.DatasetSpec
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.MethodRef
import io.johnsonlee.graphite.ir.v1.Node
import io.johnsonlee.graphite.ir.v1.NodeBatch
import io.johnsonlee.graphite.ir.v1.StringBatch
import io.johnsonlee.graphite.ir.v1.Trailer
import io.johnsonlee.graphite.ir.v1.TypeRef
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.TreeToken
import io.johnsonlee.graphite.webgraph.GraphStore
import java.io.DataInputStream
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

class IrDatasetImportTest {
    private val id = """{"namespace":"third.party","name":"NativeUse","version":"1"}"""
    private val emptyId = id.replace("NativeUse", "Unused")
    private val nodes = "producer:zero-based"
    private val records = "producer:ir-records"
    private val ref = """{"scope":"$records","definition":$id,"id":"one"}"""
    private val list = """{"kind":"list_tree","variants":{"site":{"kind":"node_ref"}}}"""
    private val roles = """{"targets":{"required":true,"value_type":$list},"again":{"required":true,
        "value_type":{"kind":"record_ref","definition":$id}},"text":{"required":true,"value_type":{"kind":"string"}}}"""
    private val definition = """{"id":$id,"meaning":"Third-party use","roles":$roles,"identity":[],"dependencies":[]}"""
    private val empty = """{"id":$emptyId,"meaning":"Unused family","roles":{},"identity":[],"dependencies":[]}"""
    private val spec = """{"scope":"$records","base_binding":"$nodes","families":[{"definition":$definition,"count":1},
        {"definition":$empty,"count":0}],"runs":[],"coverage":[{"scope":"$records","definition":$emptyId,
        "domain":"test","conditions":{},"coverage":{"kind":"complete"}}]}"""
    private val leaf = """{"op":"leaf","variant":"site","value":{"kind":"node_ref","value":{"scope":"$nodes","id":0}}}"""
    private val row = """{"reference":$ref,"roles":{"targets":{"kind":"list_tree","value":[{"op":"begin_list"},
        $leaf,$leaf,{"op":"end_list"}]},"again":{"kind":"record_ref","value":$ref},"text":{"kind":"string","value":"$nodes"}}}"""

    private fun chunks(): List<Chunk> {
        val type = TypeRef.newBuilder().setName(1)
        val method = MethodRef.newBuilder().setDeclaringClass(type).setName(2).setReturnType(type)
        val call = CallSite.newBuilder().setCaller(method).setCallee(method)
        val clazz = io.johnsonlee.graphite.ir.v1.ClassConstant.newBuilder().setDescriptorString(0)
        val base = NodeBatch.newBuilder()
            .addNodes(Node.newBuilder().setId(0).setClassConstant(clazz))
            .addNodes(Node.newBuilder().setId(1).setCallSite(call.setOrdinal(0)))
            .addNodes(Node.newBuilder().setId(2).setCallSite(call.setOrdinal(-1).setOrigin(1)))
        return listOf(
            Chunk.newBuilder().setHeader(Header.newBuilder().setSchemaVersion(2).setLanguage("test")
                .addRequiredCapabilities("graphite.dataset/1")),
            Chunk.newBuilder().setDataset(DatasetSpec.newBuilder().setProducerRecordScope(records).setProducerNodeScope(nodes)
                .setSpecJson(ByteString.copyFromUtf8(spec))),
            Chunk.newBuilder().setFactRecord(ByteString.copyFromUtf8(row)), // node 0 is forward referenced
            Chunk.newBuilder().setStrings(StringBatch.newBuilder().addAllValues(listOf("[I", "C", "f"))),
            Chunk.newBuilder().setNodes(base),
            Chunk.newBuilder().setTrailer(Trailer.newBuilder().setStringCount(3).setNodeCount(3).setFactCount(1))
        ).map { it.build() }
    }

    private fun write(path: Path, payload: List<Chunk>) = Files.newOutputStream(path).use { output ->
        payload.forEach { it.writeDelimitedTo(output) }
    }

    private fun import(input: Path, output: Path) = ImportCommand().also { it.input = input; it.output = output }.call()

    @Test
    fun `unknown inventory and forward scoped references survive IR persistence and stable reimport`() {
        val root = Files.createTempDirectory("ir-v2-test")
        try {
            val input = root.resolve("input")
            write(input, chunks())
            assertFailsWith<IrFormatException> { IrReader().read(input) }
            val first = verifyImport(input, root.resolve("first"))
            assertEquals(first, verifyImport(input, root.resolve("second")))
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private fun verifyImport(input: Path, out: Path): String {
        assertEquals(0, import(input, out))
        DataInputStream(Files.newInputStream(out.resolve("graph.nodedata"))).use { raw ->
            assertEquals(0x47524e03, raw.readInt())
            assertEquals(3, raw.readInt())
            assertEquals(1, raw.readInt())
            assertEquals(16, raw.readUnsignedByte())
        }
        return GraphStore.openDataset(out).use { saved ->
            val facts = assertNotNull(saved.facts)
            assertEquals("[I", (saved.graph.node(NodeId(1)) as ClassConstant).value)
            assertEquals(0, (saved.graph.node(NodeId(2)) as CallSiteNode).ordinal)
            val derived = saved.graph.node(NodeId(3)) as CallSiteNode
            assertEquals(-1, derived.ordinal)
            assertEquals(NodeId(2), derived.origin)
            val record = facts.records(DefinitionId("third.party", "NativeUse", "1")).single()
            assertEquals(facts.scope, record.reference.scope)
            assertEquals(FactValue.Ref(record.reference), record.roles["again"])
            assertEquals(FactValue.Text(nodes), record.roles["text"])
            val leaves = (record.roles["targets"] as FactValue.ListTree).tokens.filterIsInstance<TreeToken.Leaf>()
            assertEquals(List(2) { FactValue.NodeRef(facts.baseBinding, 1u) }, leaves.map { it.value })
            assertTrue(facts.records(DefinitionId("third.party", "Unused", "1")).none())
            assertEquals(facts.scope, facts.coverage.single().scope)
            facts.scope
        }
    }

    @Test
    fun `unsupported capabilities invalid scopes dangling targets and short family counts prevent publication`() {
        val root = Files.createTempDirectory("ir-v2-invalid")
        try {
            val input = root.resolve("input")
            val output = root.resolve("output")
            val valid = chunks()
            val wrongHeader = valid.first().header.toBuilder().clearRequiredCapabilities().addRequiredCapabilities("future")
            val external = """{"scope":"external","base_binding":"${"1".repeat(64)}","catalog_sha256":"${"2".repeat(64)}"}"""
            val badSpecs = listOf(spec.replace("\"count\":1", "\"count\":2"), spec.replace(nodes, "sha256:unsupplied"),
                spec.replace("\"runs\":[]", "\"runs\":{}"), spec.replace("list_tree", "future_primitive"),
                spec.replace("\"runs\":[]", "\"dependencies\":[$external],\"runs\":[]"))
            val badRows = listOf(row.replace("\"id\":0", "\"id\":9"), row.replace(nodes, "foreign"), row.replace(records, "foreign"))
            val badTrailer = valid.last().trailer.toBuilder().clearFactCount()
            val positiveOrigin = valid[4].nodes.toBuilder().apply { getNodesBuilder(2).callSiteBuilder.ordinal = 0 }
            val foreignOrigin = valid[4].nodes.toBuilder().apply { getNodesBuilder(2).callSiteBuilder.origin = 0 }
            val edits = listOf(
                0 to Chunk.newBuilder().setHeader(wrongHeader).build(),
                5 to Chunk.newBuilder().setTrailer(badTrailer).build(),
                4 to Chunk.newBuilder().setNodes(positiveOrigin).build(),
                4 to Chunk.newBuilder().setNodes(foreignOrigin).build()
            ) +
                badSpecs.map {
                    1 to Chunk.newBuilder().setDataset(valid[1].dataset.toBuilder().setSpecJson(ByteString.copyFromUtf8(it))).build()
                } +
                badRows.map { 2 to Chunk.newBuilder().setFactRecord(ByteString.copyFromUtf8(it)).build() }
            for ((at, chunk) in edits) {
                write(input, valid.toMutableList().apply { this[at] = chunk })
                assertEquals(1, import(input, output))
                assertFalse(Files.exists(output))
            }
        } finally {
            root.toFile().deleteRecursively()
        }
    }
}
