package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.ir.IR_SCHEMA_VERSION
import io.johnsonlee.graphite.ir.v1.CallSite
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.DataFlowEdge as IrDataFlowEdge
import io.johnsonlee.graphite.ir.v1.Edge
import io.johnsonlee.graphite.ir.v1.EdgeBatch
import io.johnsonlee.graphite.ir.v1.Frontend
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.MethodBatch
import io.johnsonlee.graphite.ir.v1.MethodRef
import io.johnsonlee.graphite.ir.v1.Node
import io.johnsonlee.graphite.ir.v1.NodeBatch
import io.johnsonlee.graphite.ir.v1.StringBatch
import io.johnsonlee.graphite.ir.v1.Source
import io.johnsonlee.graphite.ir.v1.StringConstant as IrStringConstant
import io.johnsonlee.graphite.ir.v1.Trailer
import io.johnsonlee.graphite.ir.v1.TypeRef
import io.johnsonlee.graphite.webgraph.GraphStore
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactValue
import java.io.ByteArrayOutputStream
import java.io.PrintStream
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import kotlin.test.assertNotNull
import picocli.CommandLine

class ImportCommandTest {

    @Test
    fun `missing producer evidence remains unknown after importing a legacy header`() {
        val dataset = IrProvenanceDataset(Header.newBuilder().setSchemaVersion(IR_SCHEMA_VERSION).build(), "test", "test:nodes")
        val run = dataset.runs.single()
        assertEquals(null, run.runId)
        assertEquals(null, run.producer)
        assertEquals(null, run.version)
        assertEquals(null, run.inputs)
        assertEquals(null, run.options)
        assertEquals(emptyList(), dataset.coverage.toList())
        val record = dataset.records(dataset.inventory.single().definition.id).single()
        assertEquals(setOf("schema_version"), record.roles.keys)
    }

    private fun run(vararg args: String): Pair<String, Int> {
        val err = ByteArrayOutputStream()
        val oldErr = System.err
        System.setErr(PrintStream(err))
        val code = try {
            CommandLine(GraphiteCommand()).execute("import", *args)
        } finally {
            System.setErr(oldErr)
        }
        return err.toString() to code
    }

    /** A two-node Swift graph: `"checkout"` flows into `CartService.track(String)`. */
    private fun writeIr(dir: Path): Path {
        val strings = listOf("AcmeShop.CartService", "checkout", "Swift.String", "Swift.Void", "track")
        fun type(name: String) = TypeRef.newBuilder().setName(strings.indexOf(name))
        fun method(name: String, vararg params: String) = MethodRef.newBuilder()
            .setDeclaringClass(type("AcmeShop.CartService")).setName(strings.indexOf(name))
            .addAllParameterTypes(params.map { type(it).build() }).setReturnType(type("Swift.Void"))
        val chunks = listOf(
            Chunk.newBuilder().setHeader(
                Header.newBuilder().setSchemaVersion(IR_SCHEMA_VERSION).setLanguage("swift")
                    .setFrontend(Frontend.newBuilder().setName("graphite-frontend-apple").setVersion("0.1.0"))
                    .setSource(Source.newBuilder().setKind("swiftpm").setPath("/src/AcmeShop").setDigest("producer-digest"))
                    .putOptions("configuration", "release")
            ),
            Chunk.newBuilder().setStrings(StringBatch.newBuilder().addAllValues(strings)),
            Chunk.newBuilder().setNodes(
                NodeBatch.newBuilder()
                    .addNodes(
                        Node.newBuilder().setId(0)
                            .setStringConstant(IrStringConstant.newBuilder().setValue(strings.indexOf("checkout")))
                    )
                    .addNodes(
                        Node.newBuilder().setId(1).setCallSite(
                            CallSite.newBuilder().setCaller(method("checkout")).setCallee(method("track", "Swift.String"))
                                .setLine(12).addArguments(0)
                        )
                    )
            ),
            Chunk.newBuilder().setEdges(
                EdgeBatch.newBuilder().addEdges(
                    Edge.newBuilder().setFrom(0).setTo(1)
                        .setDataFlow(IrDataFlowEdge.newBuilder().setKind(io.johnsonlee.graphite.ir.v1.DataFlowKind.PARAMETER_PASS))
                )
            ),
            Chunk.newBuilder().setMethods(MethodBatch.newBuilder().addMethods(method("checkout"))),
            Chunk.newBuilder().setTrailer(Trailer.newBuilder().setNodeCount(2).setEdgeCount(1).setStringCount(strings.size.toLong()))
        )
        val file = dir.resolve("acme.graphite-ir")
        Files.newOutputStream(file).use { out -> chunks.forEach { it.build().writeDelimitedTo(out) } }
        return file
    }

    @Test
    fun `import saves a graph the store can load back`() {
        val dir = Files.createTempDirectory("import-cmd-test")
        try {
            val ir = writeIr(dir)
            val out = dir.resolve("graph")
            val (err, code) = run(ir.toString(), "-o", out.toString())
            assertEquals(0, code, err)
            assertTrue(err.contains("graphite-frontend-apple 0.1.0 (swift): 2 nodes, 1 edges, 5 strings"), err)

            val graph = GraphStore.load(out)
            assertEquals("checkout", (graph.node(NodeId(1)) as StringConstant).value)
            val call = graph.node(NodeId(2)) as CallSiteNode
            assertEquals("AcmeShop.CartService.track(Swift.String)", call.callee.signature)
            assertEquals(12, call.lineNumber)
            assertEquals(listOf(NodeId(1)), call.arguments)
            val edge = graph.outgoing(NodeId(1)).single() as DataFlowEdge
            assertEquals(DataFlowKind.PARAMETER_PASS, edge.kind)
            assertEquals(1, graph.methods(io.johnsonlee.graphite.graph.MethodPattern()).count())
            assertTrue(Files.isRegularFile(out.resolve("graph.callsite-string-index")))
            GraphStore.openDataset(out).use { snapshot ->
                val facts = assertNotNull(snapshot.facts)
                val run = facts.runs.single()
                assertEquals("graphite-frontend-apple", run.producer)
                assertEquals("0.1.0", run.version)
                assertEquals(listOf("/src/AcmeShop"), run.inputs)
                assertEquals(mapOf("configuration" to "release"), run.options)
                assertEquals(emptyList(), facts.coverage.toList())
                val definition = DefinitionId("graphite.frontend.ir", "ImportProvenance", "1")
                val row = facts.records(definition).single()
                assertEquals(FactValue.Text("swift"), row.roles["language"])
                assertEquals(FactValue.Text("swiftpm"), row.roles["input_kind"])
                assertEquals(FactValue.Text("producer-digest"), row.roles["input_digest"])
                assertEquals(FactValue.U32(IR_SCHEMA_VERSION.toUInt()), row.roles["schema_version"])
                val resaved = dir.resolve("resaved")
                GraphStore.save(snapshot.graph, resaved)
                GraphStore.openDataset(resaved).use { reopened ->
                    assertEquals(row, assertNotNull(reopened.facts).records(definition).single())
                    assertEquals(facts.runs, reopened.facts?.runs)
                }
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `repeated imports preserve fact identity independently of transport and output paths`() {
        val dir = Files.createTempDirectory("import-repeat-test")
        try {
            val input = writeIr(dir)
            val copy = Files.copy(input, dir.resolve("copy.graphite-ir"))
            val first = dir.resolve("first")
            val second = dir.resolve("second")
            for ((source, output) in listOf(input to first, copy to second)) {
                val (error, code) = run(source.toString(), "-o", output.toString())
                assertEquals(0, code, error)
            }
            fun evidence(path: Path) = GraphStore.openDataset(path).use { snapshot ->
                val facts = assertNotNull(snapshot.facts)
                assertEquals(null, facts.runs.single().runId)
                listOf(facts.scope, facts.baseBinding, facts.inventory, facts.runs,
                    facts.inventory.map { facts.records(it.definition.id).toList() })
            }
            assertEquals(evidence(first), evidence(second))
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `import parses its input, output and verbose flag`() {
        val command = ImportCommand()
        CommandLine(command).parseArgs("/src/acme.graphite-ir", "-o", "/out/acme", "-v")
        assertEquals(Path.of("/src/acme.graphite-ir"), command.input)
        assertEquals(Path.of("/out/acme"), command.output)
        assertTrue(command.verbose)
        assertEquals(false, ImportCommand().verbose)
        assertFailsWith<UninitializedPropertyAccessException> { ImportCommand().input }
        assertFailsWith<UninitializedPropertyAccessException> { ImportCommand().output }
        val direct = ImportCommand()
        direct.input = Path.of("/nonexistent/acme.graphite-ir")
        direct.output = Path.of("/nonexistent/out")
        val oldErr = System.err
        System.setErr(PrintStream(ByteArrayOutputStream()))
        try {
            assertEquals(1, direct.call())
        } finally {
            System.setErr(oldErr)
        }
    }

    @Test
    fun `import rejects a missing input`() {
        val dir = Files.createTempDirectory("import-cmd-test")
        try {
            val (err, code) = run(dir.resolve("nope.graphite-ir").toString(), "-o", dir.resolve("graph").toString())
            assertEquals(1, code)
            assertTrue(err.contains("Input is not a file"), err)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `import rejects a malformed stream`() {
        val dir = Files.createTempDirectory("import-cmd-test")
        try {
            val ir = dir.resolve("empty.graphite-ir")
            Files.write(ir, ByteArray(0))
            val (err, code) = run(ir.toString(), "-o", dir.resolve("graph").toString())
            assertEquals(1, code)
            assertTrue(err.contains("Error: IR stream is empty"), err)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `truncated protobuf chunk reports a decoding IO error without publishing a graph`() {
        val dir = Files.createTempDirectory("import-truncated-ir")
        try {
            val input = dir.resolve("truncated.graphite-ir")
            val output = dir.resolve("graph")
            // Delimited Chunk announces a four-byte payload. Its header submessage is cut short.
            Files.write(input, byteArrayOf(4, 10, 2, 8))
            val (err, code) = run(input.toString(), "-o", output.toString(), "-v")
            assertEquals(1, code)
            assertTrue(err.contains("InvalidProtocolBufferException"), err)
            assertTrue(Files.notExists(output))
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `import reports an unwritable output`() {
        val dir = Files.createTempDirectory("import-cmd-test")
        try {
            val ir = writeIr(dir)
            val blocked = dir.resolve("blocked")
            Files.write(blocked, byteArrayOf(1))
            val (err, code) = run(ir.toString(), "-o", blocked.resolve("graph").toString(), "-v")
            assertEquals(1, code)
            assertTrue(err.contains("Error:"), err)
            assertTrue(err.contains("IOException") || err.contains("at "), err)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }
}
