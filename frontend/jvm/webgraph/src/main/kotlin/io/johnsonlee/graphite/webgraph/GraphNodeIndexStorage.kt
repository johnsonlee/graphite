package io.johnsonlee.graphite.webgraph

import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption

/**
 * Ensure the `graph.nodeindex` file exists for the given graph directory. If it doesn't exist, scans `graph.nodedata` to build it. This
 * is idempotent. Mapped loading needs the node inventory and leaves value validation to its readers.
 */
internal fun ensureGraphNodeIndex(dir: Path, validateValues: Boolean = true) {
    val indexFile = dir.resolve(NODE_INDEX_FILE)
    if (Files.exists(indexFile)) return
    val stringTable = if (validateValues) StringTable.load(dir) else null
    buildGraphNodeIndex(dir.resolve(GraphStore.NODE_DATA_FILE), indexFile, stringTable)
    GraphReaderCaches.publish(dir, NODE_INDEX_FILE)
}

internal fun buildGraphNodeIndex(nodeDataPath: Path, nodeIndexPath: Path, stringTable: StringTable?) {
    val dir = nodeDataPath.toAbsolutePath().parent
    val temp = Files.createTempFile(nodeIndexPath.toAbsolutePath().parent, "$NODE_INDEX_FILE.", ".tmp")
    try {
        LegacyNodeFile(nodeDataPath).use { file ->
            val version = NodeSerializer.readHeader(file, NodeSerializer.MAGIC_NODEDATA)
            val count = file.readInt()
            val frames = LegacyPhysicalFrames.read(dir, file, version, count)
            writeNodeIndex(temp, frames, file, version, stringTable)
        }
        Files.move(temp, nodeIndexPath, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
    } finally {
        Files.deleteIfExists(temp)
    }
}

private fun writeNodeIndex(path: Path, frames: LegacyPhysicalFrames, file: LegacyNodeFile, version: Int, strings: StringTable?) {
    val member: ((Int) -> Boolean)? = strings?.let { { id -> frames.offset(id) >= 0 } }
    DataOutputStream(BufferedOutputStream(Files.newOutputStream(path))).use { output ->
        NodeSerializer.writeHeader(output, NodeSerializer.MAGIC_NODEINDEX)
        output.writeInt(frames.starts.size)
        for (offset in frames.starts) {
            file.seek(offset)
            val (id, tag) = frames.validate(offset, file, version, strings, member = member)
            output.writeInt(id)
            output.writeByte(tag)
            output.writeLong(offset)
        }
    }
}

internal fun readGraphNodeDataHeader(dir: Path): Pair<Int, Int> {
    val path = dir.resolve(GraphStore.NODE_DATA_FILE)
    val length = Files.size(path)
    integrity(length >= NODE_OFFSET_DATA_START) { "Truncated node data header" }
    return DataInputStream(BufferedInputStream(path.toFile().inputStream())).use { dis ->
        val version = NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_NODEDATA)
        val count = dis.readInt()
        integrity(count >= 0 && count.toLong() <= (length - NODE_OFFSET_DATA_START) / NODE_HEADER_BYTES) { "Invalid node count $count" }
        version to count
    }
}
