package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.webgraph.GraphExtension
import io.johnsonlee.graphite.webgraph.GraphField
import io.johnsonlee.graphite.webgraph.GraphFieldKey
import io.johnsonlee.graphite.webgraph.GraphManifest
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertTrue

internal fun assertRebuildRefused(output: Path, fields: Boolean, run: () -> Pair<String, Int>) {
    val graph = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), 7)) }.build()
    val payload = byteArrayOf(0, -1, 42)
    if (fields) {
        GraphStore.saveWithFields(graph, output, listOf(GraphField.bytes(GraphFieldKey(3, 0, 65536), 2, payload)))
    } else {
        val extension = object : GraphExtension {
            override val id = "future"
            override val version = 1
            override fun openStream() = payload.inputStream()
        }
        GraphStore.saveWithExtensions(graph, output, listOf(extension))
    }
    val manifest = output.resolve("graph.manifest")
    val before = Files.readAllBytes(manifest)
    val (err, code) = run()
    assertTrue(code != 0, err)
    assertTrue("Refusing to overwrite extensions" in err, err)
    assertTrue("Loading bytecode" !in err && "Reading IR" !in err && "Saving to" !in err, err)
    assertContentEquals(before, Files.readAllBytes(manifest))
    assertEquals(emptyList(), GraphManifest.verify(output))
}
