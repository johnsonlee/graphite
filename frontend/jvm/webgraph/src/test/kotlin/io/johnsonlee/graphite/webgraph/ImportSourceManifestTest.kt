package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.ir.v1.Frontend
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.Source
import java.nio.file.Files
import java.nio.file.Path
import java.util.Base64
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull

/**
 * What a saved graph says of the stream it was imported from travels in the manifest the save seals, beside what the writer
 * says of itself, and a graph loaded from such a directory keeps it when it is saved again. A graph that was not imported,
 * and every graph saved before, says nothing and is saved as it was.
 */
class ImportSourceManifestTest {
    /** A header as the Apple frontend writes one, with a value that holds a line break: an import accepts it. */
    private val header: Header =
        Header.newBuilder()
            .setSchemaVersion(1)
            .setLanguage("swift")
            .setFrontend(Frontend.newBuilder().setName("graphite-frontend-apple").setVersion("0.1.0\n"))
            .setSource(Source.newBuilder().setKind("swiftpm").setPath("/Users/someone/AcmeShop").setDigest("opaque:0af3"))
            .putOptions("index_store", "/Users/someone/AcmeShop/.build/index/store")
            .putOptions("source_dataflow", "bound-parameters,direct-call-returns")
            .build()

    /** What the manifest holds of [header], written out by hand. */
    private val portable: Header =
        Header.newBuilder()
            .setSchemaVersion(1)
            .setLanguage("swift")
            .setFrontend(Frontend.newBuilder().setName("graphite-frontend-apple").setVersion("0.1.0\n"))
            .setSource(Source.newBuilder().setKind("swiftpm").setDigest("opaque:0af3"))
            .putOptions("source_dataflow", "bound-parameters,direct-call-returns")
            .build()

    private val writer = listOf(
        GraphManifest.PRODUCER, GraphManifest.STORAGE_FORMAT, "section.graph.nodedata", "section.graph.metadata"
    )

    private fun graph(): Graph = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(1), 7)) }.build()

    private fun inDirectory(block: (Path) -> Unit) {
        val dir = Files.createTempDirectory("webgraph-import-source")
        try {
            block(dir)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    private fun attributes(dir: Path) = GraphManifest.read(dir)!!.attributes

    /** The header the manifest holds, decoded with the type the frontends write it with, or null when it holds none. */
    private fun imported(dir: Path): Header? =
        attributes(dir)[GraphManifest.IMPORT_HEADER]?.let { Header.parseFrom(Base64.getDecoder().decode(it)) }

    private fun saveImported(dir: Path, from: Header = header) =
        GraphStore.save(graph(), dir, prepareCallSiteStringIndex = false, importedFrom = from)

    @Test
    fun `a save records the portable header after the writer's own attributes, and the sealed graph reads back`() =
        inDirectory { root ->
            val dir = root.resolve("imported")
            saveImported(dir)
            assertEquals(writer + GraphManifest.IMPORT_HEADER, attributes(dir).keys.toList())
            // The writer of the files is still the producer.
            assertEquals(GraphManifest.producer, attributes(dir)[GraphManifest.PRODUCER])
            // Every kept value as written, the line break and the opaque digest included; the path and the other option gone.
            assertEquals(portable, imported(dir))
            val manifest = Files.readString(dir.resolve(GraphManifest.FILE_NAME))
            assertFalse("someone" in manifest)
            assertFalse("someone" in String(Base64.getDecoder().decode(attributes(dir).getValue(GraphManifest.IMPORT_HEADER))))
            assertEquals(emptyList(), GraphStore.verify(dir))
            assertEquals(7, (GraphStore.load(dir).node(NodeId(1)) as IntConstant).value)
        }

    @Test
    fun `a graph loaded from an imported directory keeps it when it is saved again, in every load mode`() = inDirectory { root ->
        val original = root.resolve("imported")
        saveImported(original)
        val loads: Map<String, () -> Graph> =
            mapOf(
                "eager" to { GraphStore.load(original, GraphStore.LoadMode.EAGER) },
                "mapped" to { GraphStore.load(original, GraphStore.LoadMode.MAPPED) },
                "auto" to { GraphStore.load(original) },
                "loadMapped" to { GraphStore.loadMapped(original) })
        for ((name, load) in loads) {
            val loaded = load()
            val resaved = root.resolve("resaved-$name")
            try {
                GraphStore.save(loaded, resaved)
            } finally {
                (loaded as? AutoCloseable)?.close()
            }
            assertEquals(portable, imported(resaved), name)
            assertEquals(
                attributes(original)[GraphManifest.IMPORT_HEADER], attributes(resaved)[GraphManifest.IMPORT_HEADER], name)
            assertEquals(GraphManifest.producer, attributes(resaved)[GraphManifest.PRODUCER], name)
            assertEquals(emptyList(), GraphStore.verify(resaved), name)
        }
        // What a save is given is what it records, whatever the loaded graph carried.
        val other = Header.newBuilder().setLanguage("objc").build()
        val loaded = GraphStore.load(original, GraphStore.LoadMode.EAGER)
        val replaced = root.resolve("replaced")
        GraphStore.save(loaded, replaced, compressionThreads = 1, prepareCallSiteStringIndex = false, importedFrom = other)
        assertEquals(other, imported(replaced))
    }

    @Test
    fun `a graph that was not imported says nothing, saved or saved again, and no other attribute is carried`() =
        inDirectory { root ->
            val built = root.resolve("built")
            GraphStore.save(graph(), built)
            assertEquals(writer, attributes(built).keys.toList())
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                val loaded = GraphStore.load(built, mode)
                val resaved = root.resolve("resaved-$mode")
                try {
                    GraphStore.save(loaded, resaved)
                } finally {
                    (loaded as? AutoCloseable)?.close()
                }
                assertEquals(writer, attributes(resaved).keys.toList(), "$mode")
            }
            // An attribute another writer left in a manifest is that writer's: a save of the loaded graph does not repeat it.
            val annotated = root.resolve("annotated")
            saveImported(annotated)
            val held = attributes(annotated).getValue(GraphManifest.IMPORT_HEADER)
            GraphManifest.write(annotated, mapOf("note" to "kept by nobody", GraphManifest.IMPORT_HEADER to held))
            val carried = root.resolve("carried")
            GraphStore.save(GraphStore.load(annotated, GraphStore.LoadMode.EAGER), carried)
            assertEquals(writer + GraphManifest.IMPORT_HEADER, attributes(carried).keys.toList())
            assertEquals(portable, imported(carried))
            // A directory written before manifests existed: nothing to carry.
            unsealGraph(built)
            GraphStore.save(GraphStore.load(built, GraphStore.LoadMode.EAGER), root.resolve("from-legacy"))
            assertNull(imported(root.resolve("from-legacy")))
        }
}
