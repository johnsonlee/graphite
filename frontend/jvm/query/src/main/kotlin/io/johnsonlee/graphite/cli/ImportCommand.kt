package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.ir.IrFormatException
import io.johnsonlee.graphite.ir.IrReader
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.Callable
import picocli.CommandLine.Command
import picocli.CommandLine.Option
import picocli.CommandLine.Parameters

/**
 * Persist a graph a language frontend handed over as a Graph IR stream (`ir/graphite_ir.proto`), with the writer `build` uses, so `graphite
 * serve` serves it like any other graph.
 */
@Command(name = "import", description = ["Import a Graph IR written by a language frontend and save it to disk"])
class ImportCommand : Callable<Int> {
    @Parameters(index = "0", description = ["The .graphite-ir file a frontend wrote"]) lateinit var input: Path

    @Option(names = ["-o", "--output"], description = ["Output directory for saved graph"], required = true) lateinit var output: Path

    @Option(names = ["-v", "--verbose"], description = ["Enable verbose output"]) var verbose: Boolean = false

    override fun call(): Int {
        if (!Files.isRegularFile(input)) {
            System.err.println("Error: Input is not a file: $input")
            return 1
        }
        return try {
            System.err.println("Reading IR from: $input")
            GraphStore.newFactSession().use { session ->
                val transport = IrFactImport(session)
                val (graph, summary) = IrReader().read(input, transport)
                transport.checkCounts()
                val frontend = summary.header.frontend
                System.err.println(
                    "IR from ${frontend.name} ${frontend.version} (${summary.header.language}): " +
                        "${summary.nodeCount} nodes, ${summary.edgeCount} edges, ${summary.stringCount} strings")
                System.err.println("Saving to: $output")
                val provenance = IrProvenanceDataset(summary.header, session.scope, session.nodeScope)
                for (family in provenance.inventory) {
                    session.declare(family.definition)
                    session.expect(family.definition.id, family.count)
                    provenance.records(family.definition.id).forEach(session::emit)
                }
                provenance.runs.forEach(session::addRun)
                GraphStore.save(graph, session, output, prepareCallSiteStringIndex = true)
            }
            System.err.println("Done.")
            0
        } catch (e: IrFormatException) {
            reportError(e, false)
        } catch (e: java.io.IOException) {
            reportError(e)
        } catch (e: IllegalArgumentException) {
            reportError(e)
        }
    }

    private fun reportError(error: Exception, includeStack: Boolean = verbose): Int {
        System.err.println("Error: ${error.message}")
        if (includeStack) System.err.print(error.stackTraceToString())
        return 1
    }
}
