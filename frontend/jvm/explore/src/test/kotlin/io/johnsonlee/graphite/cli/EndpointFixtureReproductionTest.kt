package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.LegacyStorageFormat
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.webgraph.GraphStore
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import java.util.HexFormat
import java.util.zip.ZipFile
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** Original JVM fixture construction from 9e566034; archives remain the independent byte oracle. */
internal class EndpointFixtureReproductionTest : ExploreCommandTestSupport() {
    @Test
    fun `regenerate endpoint dependency fixtures`() {
        val requested = System.getenv("GRAPHITE_ENDPOINT_FIXTURE_OUTPUT")?.let(Path::of)
        val root = requested?.let { Files.createDirectory(it.toAbsolutePath()) }
            ?: Files.createTempDirectory("endpoint-fixture-reproduction")
        val archives = generateSequence(Path.of("").toAbsolutePath()) { it.parent }
            .map { it.resolve("backend/explore/tests/fixtures/endpoint-dependencies") }
            .first { Files.isDirectory(it) }
        try {
            for (variant in listOf("good", "sid", "missing", "frame", "isolated")) {
                val dir = root.resolve(variant)
                produce(variant, dir)
                compareComponents(archives.resolve("$variant.graphite"), dir, variant)
            }
        } finally {
            if (requested == null) root.toFile().deleteRecursively()
        }
    }

    private fun compareComponents(archivePath: Path, dir: Path, variant: String) {
        ZipFile(archivePath.toFile()).use { archive ->
            val entries = archive.entries().asSequence()
                .filter { !it.isDirectory && it.name != "META-INF/graphite.manifest" }.toList()
            assertEquals(17, entries.size, variant)
            val actual = Files.list(dir).use { files -> files.map { it.fileName.toString() }.toList().toSet() }
            assertEquals(entries.map { it.name }.toSet(), actual, variant)
            for (entry in entries) assertContentEquals(
                archive.getInputStream(entry).use { it.readBytes() },
                Files.readAllBytes(dir.resolve(entry.name)), "$variant/${entry.name}"
            )
        }
    }

    private fun restoreHistoricalFormat(dir: Path) {
        // These archives predate format 4. Assemble their format-3 fixture before
        // corrupting endpoints; keep their independent byte oracle unchanged.
        fun layoutDigest() = HexFormat.of().formatHex(
            MessageDigest.getInstance("SHA-256").digest(Files.readAllBytes(dir.resolve("graph.nodedata")))
        )
        val propertiesPath = dir.resolve("forward.properties")
        val properties = Files.readString(propertiesPath)
        val currentBinding = "graphite.nodeLayout.sha256=${layoutDigest()}"
        assertEquals(1, properties.lineSequence().count { it == currentBinding })
        val headers = mapOf(
            "metadata" to 'M', "nodedata" to 'N', "nodeindex" to 'I', "nodeoffsets" to 'L',
            "typeindex" to 'T', "comparisons" to 'C', "classoverview" to 'O'
        )
        for ((name, magic) in headers) {
            val path = dir.resolve("graph.$name")
            val bytes = Files.readAllBytes(path)
            assertContentEquals(
                byteArrayOf('G'.code.toByte(), 'R'.code.toByte(), magic.code.toByte(), LegacyStorageFormat.CURRENT_VERSION.toByte()),
                bytes.copyOfRange(0, 4), name
            )
            bytes[3] = 3
            Files.write(path, bytes)
        }
        Files.writeString(propertiesPath, properties.replace(currentBinding, "graphite.nodeLayout.sha256=${layoutDigest()}"))
    }

    private fun produce(variant: String, dir: Path) {
        val data = DefaultGraph.Builder().apply {
            addNode(IntConstant(NodeId(0), 7))
            addNode(StringConstant(NodeId(1), "valid"))
            when (variant) {
                "frame" -> addNode(CallSiteNode(NodeId(2), bazMethod, bazMethod, null, null, emptyList()))
                "missing" -> addNode(IntConstant(NodeId(3), 9))
                else -> addNode(StringConstant(NodeId(2), "tested"))
            }
            addEdge(DataFlowEdge(NodeId(0), NodeId(1), DataFlowKind.ASSIGN))
            if (variant != "isolated") addEdge(CallEdge(NodeId(0), NodeId(2), isVirtual = false))
        }.build()
        GraphStore.save(data, dir)
        // Reproduce the historical unsealed layout exactly before injecting its endpoint faults.
        Files.delete(dir.resolve("graph.manifest"))
        restoreHistoricalFormat(dir)
        if (variant in setOf("frame", "sid", "isolated")) {
            val offset = ByteBuffer.wrap(Files.readAllBytes(dir.resolve("graph.nodeoffsets")))
                .getLong(8 + 2 * Long.SIZE_BYTES) - 1
            RandomAccessFile(dir.resolve("graph.nodedata").toFile(), "rw").use {
                it.seek(offset + if (variant == "frame") 45 else 5)
                val original = it.readInt()
                if (variant == "frame") assertEquals(0, original) else assertTrue(original in 0 until 1000)
                it.seek(it.filePointer - Int.SIZE_BYTES)
                it.writeInt(Int.MAX_VALUE)
            }
        }
    }
}
