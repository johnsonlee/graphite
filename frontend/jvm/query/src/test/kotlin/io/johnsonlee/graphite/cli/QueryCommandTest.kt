package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.webgraph.GraphStore
import java.io.ByteArrayOutputStream
import java.io.PrintStream
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import org.junit.AfterClass
import org.junit.BeforeClass
import picocli.CommandLine

class QueryCommandTest {

    companion object {
        private lateinit var graphDir: Path

        @BeforeClass @JvmStatic
        fun setup() {
            graphDir = Files.createTempDirectory("query-cmd-test")
            val builder = DefaultGraph.Builder()

            val fooType = TypeDescriptor("com.example.Foo")
            val method = MethodDescriptor(fooType, "test", emptyList(), TypeDescriptor("void"))
            val constant = IntConstant(NodeId.next(), 42)
            val callSite = CallSiteNode(NodeId.next(), method,
                MethodDescriptor(fooType, "getOption", listOf(TypeDescriptor("int")), TypeDescriptor("void")),
                10, null, listOf(constant.id))

            builder.addNode(constant)
            builder.addNode(callSite)
            builder.addEdge(DataFlowEdge(constant.id, callSite.id, DataFlowKind.PARAMETER_PASS))
            builder.addMethod(method)

            GraphStore.save(builder.build(), graphDir)
        }

        @AfterClass @JvmStatic
        fun teardown() {
            graphDir.toFile().deleteRecursively()
        }
    }

    private fun runCommand(vararg args: String, directory: Path = graphDir): Triple<String, String, Int> {
        val cmd = QueryCommand()
        cmd.graphDir = directory
        cmd.query = args[0]
        if (args.size > 1) cmd.format = args[1]

        val outBaos = ByteArrayOutputStream()
        val errBaos = ByteArrayOutputStream()
        val oldOut = System.out
        val oldErr = System.err
        System.setOut(PrintStream(outBaos, false, Charsets.UTF_8))
        System.setErr(PrintStream(errBaos, false, Charsets.UTF_8))
        val code = try { cmd.call() } finally {
            System.setOut(oldOut)
            System.setErr(oldErr)
        }
        return Triple(outBaos.toString(Charsets.UTF_8), errBaos.toString(Charsets.UTF_8), code)
    }

    @Test
    fun `query parser preserves text format default`() {
        val command = QueryCommand()

        CommandLine(command).parseArgs(graphDir.toString(), "MATCH (n) RETURN n LIMIT 1")

        assertEquals("text", command.format)
    }

    @Test
    fun `query command returns 0 on success`() {
        val (stdout, _, code) = runCommand("MATCH (n) RETURN n.id LIMIT 1")
        assertEquals(0, code)
        assertTrue(stdout.contains("row(s)") || stdout.contains("id"))
    }

    @Test
    fun `query json format`() {
        val (stdout, _, code) = runCommand("MATCH (n:IntConstant) RETURN n.value", "json")
        assertEquals(0, code)
        assertTrue(stdout.contains("42") || stdout.contains("columns"))
    }

    @Test
    fun `query csv format`() {
        val (stdout, _, code) = runCommand("MATCH (n:IntConstant) RETURN n.value", "csv")
        assertEquals(0, code)
    }

    @Test
    fun `queries consume selected fields even when a legacy graph needs its node index rebuilt`() {
        val root = Files.createTempDirectory("query-dependencies")
        try {
            val directory = root.resolve("graph")
            val caller = MethodDescriptor(TypeDescriptor("Owner"), "call", emptyList(), TypeDescriptor("void"))
            val callee = MethodDescriptor(TypeDescriptor("Target"), "run", emptyList(), TypeDescriptor("void"))
            val builder = DefaultGraph.Builder()
            builder.addNode(CallSiteNode(NodeId(0), caller, callee, null, null, emptyList()))
            GraphStore.save(builder.build(), directory)
            val query = "MATCH (n:CallSite) RETURN n.caller_class AS owner, count(*) AS count"
            val control = runCommand(query, "json", directory = directory)
            assertEquals(0, control.third, control.second)
            assertTrue(control.first.contains("Owner"))

            // Unsealed legacy admission. File and node headers precede the caller's four words.
            Files.delete(directory.resolve("graph.manifest"))
            RandomAccessFile(directory.resolve("graph.nodedata").toFile(), "rw").use { file ->
                val calleeClassOffset = (7 * Int.SIZE_BYTES + Byte.SIZE_BYTES).toLong()
                file.seek(calleeClassOffset)
                file.writeInt(-1)
            }
            assertEquals(control, runCommand(query, "json", directory = directory))
            Files.delete(directory.resolve("graph.nodeindex"))
            assertFailsWith<GraphIntegrityException> { GraphStore.ensureNodeIndex(directory) }
            assertEquals(control, runCommand(query, "json", directory = directory))

            for (expression in listOf("n.callee_class", "n", "properties(n)")) {
                val (stdout, stderr, code) = runCommand("MATCH (n:CallSite) RETURN $expression", "json", directory = directory)
                assertEquals(1, code, expression)
                assertTrue(stdout.isBlank(), stdout)
                assertTrue(stderr.contains("String reference -1"), stderr)
            }
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun `query error returns 1`() {
        val cmd = QueryCommand()
        cmd.graphDir = Path.of("/nonexistent")
        cmd.query = "MATCH (n) RETURN n"

        val outBaos = ByteArrayOutputStream()
        val errBaos = ByteArrayOutputStream()
        val oldOut = System.out
        val oldErr = System.err
        System.setOut(PrintStream(outBaos))
        System.setErr(PrintStream(errBaos))
        val code = try { cmd.call() } finally {
            System.setOut(oldOut)
            System.setErr(oldErr)
        }
        assertEquals(1, code)
        assertEquals("Error: No such graph: /nonexistent", errBaos.toString().trim(), "the Rust CLI's words")
    }

    @Test
    fun `verbose flag prints loading messages`() {
        val cmd = QueryCommand()
        cmd.graphDir = graphDir
        cmd.query = "MATCH (n:IntConstant) RETURN n.value"
        cmd.verbose = true

        val outBaos = ByteArrayOutputStream()
        val errBaos = ByteArrayOutputStream()
        val oldOut = System.out
        val oldErr = System.err
        System.setOut(PrintStream(outBaos))
        System.setErr(PrintStream(errBaos))
        val code = try { cmd.call() } finally {
            System.setOut(oldOut)
            System.setErr(oldErr)
        }
        assertEquals(0, code)
        val errStr = errBaos.toString()
        assertTrue(errStr.contains("Loading graph"), "Verbose should print loading message")
        assertTrue(errStr.contains("Executing"), "Verbose should print executing message")
    }

    @Test
    fun `verbose error prints stack trace`() {
        val cmd = QueryCommand()
        cmd.graphDir = Path.of("/nonexistent")
        cmd.query = "MATCH (n) RETURN n"
        cmd.verbose = true

        val outBaos = ByteArrayOutputStream()
        val errBaos = ByteArrayOutputStream()
        val oldOut = System.out
        val oldErr = System.err
        System.setOut(PrintStream(outBaos))
        System.setErr(PrintStream(errBaos))
        val code = try { cmd.call() } finally {
            System.setOut(oldOut)
            System.setErr(oldErr)
        }
        assertEquals(1, code)
        val errStr = errBaos.toString()
        assertTrue(errStr.contains("Error:"), "Should print error message")
    }

    @Test
    fun `text format with empty result`() {
        val (stdout, _, code) = runCommand("MATCH (n:NullConstant)")
        assertEquals(0, code)
        assertTrue(stdout.contains("no results"))
    }

    @Test
    fun `csv format with string values`() {
        val (stdout, _, code) = runCommand(
            "MATCH (n:CallSiteNode) RETURN n.callee_name", "csv"
        )
        assertEquals(0, code)
        assertTrue(stdout.contains("n.callee_name"))
    }

    @Test
    fun `runtime error during execution returns 1`() {
        val cmd = QueryCommand()
        cmd.graphDir = graphDir
        cmd.query = "MATCH (n) RETURN nonexistent_function(n)"

        val outBaos = ByteArrayOutputStream()
        val errBaos = ByteArrayOutputStream()
        val oldOut = System.out
        val oldErr = System.err
        System.setOut(PrintStream(outBaos))
        System.setErr(PrintStream(errBaos))
        val code = try { cmd.call() } finally {
            System.setOut(oldOut)
            System.setErr(oldErr)
        }
        assertEquals(1, code)
        assertTrue(errBaos.toString().contains("Error:"))
    }

    @Test
    fun `not a directory returns 1`() {
        val tempFile = Files.createTempFile("test", ".txt")
        try {
            val cmd = QueryCommand()
            cmd.graphDir = tempFile
            cmd.query = "MATCH (n) RETURN n"

            val outBaos = ByteArrayOutputStream()
            val errBaos = ByteArrayOutputStream()
            val oldOut = System.out
            val oldErr = System.err
            System.setOut(PrintStream(outBaos))
            System.setErr(PrintStream(errBaos))
            val code = try { cmd.call() } finally {
                System.setOut(oldOut)
                System.setErr(oldErr)
            }
            assertEquals(1, code)
            assertTrue(errBaos.toString().contains("Not a directory"))
        } finally {
            Files.deleteIfExists(tempFile)
        }
    }

    @Test
    fun `non-finite numbers are written as the Rust CLI writes them, not a serialisation crash`() {
        val query = "RETURN sqrt(-1) AS nan, exp(1000) AS inf, [-exp(1000), 1.5] AS list, {x: sqrt(-1)} AS map"
        val (stdout, stderr, code) = runCommand(query, "json")
        assertEquals(0, code, stderr)
        val row = com.google.gson.JsonParser.parseString(stdout).asJsonObject.getAsJsonArray("rows")[0].asJsonObject
        assertEquals("NaN", row["nan"].asString)
        assertEquals("Infinity", row["inf"].asString)
        assertEquals("-Infinity", row.getAsJsonArray("list")[0].asString)
        assertEquals(1.5, row.getAsJsonArray("list")[1].asDouble)
        assertEquals("NaN", row.getAsJsonObject("map")["x"].asString)
    }

    @Test
    fun `refused queries fail with one line, as the Rust CLI does`() {
        for ((query, message) in listOf(
            "CREATE (n:Foo) RETURN n" to "Error: An operation is not implemented: CREATE is not supported — graph is immutable",
            "RETURN 'x' =~ '[' AS x" to "Error: Unsupported regex construct in pattern: [",
            "RETURN 9223372036854775807 + 1 AS x" to "Error: long overflow")) {
            val (_, stderr, code) = runCommand(query)
            assertEquals(1, code, query)
            assertEquals(message, stderr.trim(), query)
        }
    }
}
