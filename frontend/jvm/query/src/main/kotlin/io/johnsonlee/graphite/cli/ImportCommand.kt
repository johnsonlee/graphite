package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.ir.IR_EXTENDED_DATASET_VERSION
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.schema.RunProvenance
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
                // In v3 the producer inventory is complete. Adding a header row would inherit the producer's scope evidence.
                val completeInventory = summary.header.schemaVersion == IR_EXTENDED_DATASET_VERSION
                val headerFamilies = if (completeInventory) {
                    emptyList()
                } else provenance.inventory
                for (family in headerFamilies) {
                    session.declare(family.definition)
                    session.expect(family.definition.id, family.count)
                    provenance.records(family.definition.id).forEach(session::emit)
                }
                for (run in provenance.runs) {
                    session.addRun(if (completeInventory) run.withEnvelope(summary.header) else run)
                }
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

/** In v3 the envelope has no synthetic row. Keep its observed fields in the appended run without claiming producer facts. */
private fun RunProvenance.withEnvelope(header: Header): RunProvenance = copy(options = buildMap {
    put("header.schema_version", header.schemaVersion.toString())
    put("header.language", header.language)
    for ((name, value) in header.optionsMap) put("option.$name", value)
    if (header.source.kind.isNotEmpty()) put("source.kind", header.source.kind)
    if (header.source.path.isNotEmpty()) put("source.path", header.source.path)
    if (header.source.digest.isNotEmpty()) put("source.digest", header.source.digest)
})
