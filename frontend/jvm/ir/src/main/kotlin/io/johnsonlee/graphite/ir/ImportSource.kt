package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.Source

/**
 * What a saved graph keeps of the Graph IR stream it was imported from. The import used to read the stream's header, print
 * part of it and save a graph that held none of it.
 *
 * It is kept as a `Header` message of the same type, rebuilt from the fields the header records portably, each exactly as
 * the frontend wrote it and present only where the frontend set it: the schema version, the language, the frontend's name
 * and version, the input's kind, the input's digest, and the `source_dataflow` option, which
 * `docs/analysis-completeness.md` tells a consumer to read. Left out are the input's path, every other option and any field
 * this build does not know: the one frontend that writes a stream records paths of the machine it ran on in the first two,
 * and a saved graph is moved between machines.
 *
 * Nothing is added to what was recorded: the digest is the frontend's string, of whatever algorithm and over whatever bytes
 * the frontend chose (empty when it has none), and none of this names a service, a version of the input or another artifact.
 */
object ImportSource {
    /** The one option kept: it says which dataflow the graph holds, and a consumer is told to read it. */
    const val SOURCE_DATAFLOW_OPTION = "source_dataflow"

    /** The portable part of [header]: the same message type, so it reads back with the presence each field had. */
    fun portable(header: Header): Header {
        val kept = Header.newBuilder().setSchemaVersion(header.schemaVersion).setLanguage(header.language)
        // A copy of the frontend's known fields: a field a later frontend adds is not carried.
        if (header.hasFrontend()) {
            kept.frontendBuilder.setName(header.frontend.name).setVersion(header.frontend.version)
        }
        if (header.hasSource()) {
            kept.setSource(Source.newBuilder().setKind(header.source.kind).setDigest(header.source.digest))
        }
        if (header.containsOptions(SOURCE_DATAFLOW_OPTION)) {
            kept.putOptions(SOURCE_DATAFLOW_OPTION, header.getOptionsOrThrow(SOURCE_DATAFLOW_OPTION))
        }
        return kept.build()
    }
}
