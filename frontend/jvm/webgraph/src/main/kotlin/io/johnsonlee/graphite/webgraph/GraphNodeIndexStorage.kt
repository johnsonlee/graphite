package io.johnsonlee.graphite.webgraph

import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.attribute.PosixFileAttributeView

/**
 * Ensure the `graph.nodeindex` file exists for the given graph directory. If it doesn't exist, scans `graph.nodedata` to build it. This
 * is idempotent — safe to call on graphs that already have the index.
 */
internal fun ensureGraphNodeIndex(dir: Path) {
    val indexFile = dir.resolve(NODE_INDEX_FILE)
    if (Files.exists(indexFile)) return
    val stringTable = StringTable.load(dir)
    buildGraphNodeIndex(dir.resolve(GraphStore.NODE_DATA_FILE), indexFile, stringTable)
}

internal fun buildGraphNodeIndex(nodeDataPath: Path, nodeIndexPath: Path, stringTable: StringTable) {
    val fields = GraphManifest.read(nodeDataPath.toAbsolutePath().parent)?.fields
    val core = NodeRecordInput(BufferedInputStream(Files.newInputStream(nodeDataPath)), fields?.coreEnd ?: Long.MAX_VALUE)
    DataInputStream(core).use { input ->
        val version = NodeSerializer.readHeader(input, NodeSerializer.MAGIC_NODEDATA, fields != null)
        val count = input.readInt()
        // Publish only a complete index. In particular a truncated final record must not consume the first field.
        // Keep the incomplete index inside a private directory while normal file creation applies the umask.
        val stage = Files.createTempDirectory(nodeIndexPath.toAbsolutePath().parent, ".nodeindex-")
        val staging = stage.resolve(NODE_INDEX_FILE)
        try {
            DataOutputStream(BufferedOutputStream(Files.newOutputStream(staging))).use { output ->
                NodeSerializer.writeHeader(output, NodeSerializer.MAGIC_NODEINDEX)
                output.writeInt(count)
                repeat(count) {
                    val offset = core.position
                    val node = readGraphNode(input, stringTable, version)
                    output.writeInt(node.id.value)
                    output.writeByte(graphNodeTagOf(node))
                    output.writeLong(offset)
                }
            }
            val source = Files.getFileAttributeView(nodeDataPath, PosixFileAttributeView::class.java)
            if (source != null) {
                val allowed = Files.getPosixFilePermissions(staging) intersect source.readAttributes().permissions()
                Files.setPosixFilePermissions(staging, allowed)
            }
            Files.move(staging, nodeIndexPath, StandardCopyOption.ATOMIC_MOVE)
        } finally {
            Files.deleteIfExists(staging)
            Files.deleteIfExists(stage)
        }
    }
}

/** Bound sequential node decoders to the native region and track the exact next offset during reindexing. */
internal class NodeRecordInput(private val source: InputStream, private val end: Long) : InputStream() {
    var position = 0L
        private set

    override fun read(): Int {
        if (position >= end) return -1
        val byte = source.read()
        if (byte >= 0) position++
        return byte
    }

    override fun read(b: ByteArray, off: Int, len: Int): Int {
        if (position >= end && len > 0) return -1
        val n = source.read(b, off, minOf(end - position, len.toLong()).toInt())
        if (n > 0) position += n
        return n
    }

    override fun close() = source.close()
}

internal fun readGraphNodeDataHeader(dir: Path, manifest: GraphManifest.Manifest? = GraphManifest.read(dir)): Pair<Int, Int> {
    return DataInputStream(BufferedInputStream(dir.resolve(GraphStore.NODE_DATA_FILE).toFile().inputStream())).use { dis ->
        val version = NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_NODEDATA, manifest?.fields != null)
        version to dis.readInt()
    }
}
