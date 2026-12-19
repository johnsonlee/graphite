package io.johnsonlee.graphite.webgraph

import java.io.DataInputStream
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest

private const val INDEX_ENTRY_BYTES = NODE_HEADER_BYTES + Long.SIZE_BYTES

/** Replay NodeDataWriter's binding in physical record order. Never deserialize graph.strings during inspection. */
internal fun checkLegacyIdentities(dir: Path) {
    val strings = dir.resolve(StringTable.CONTENT_IDENTITY_FILE_NAME)
    val calls = dir.resolve(CALL_SITE_STRING_CONTENT_IDENTITY_FILE)
    require(Files.size(strings) == NodeSerializer.DIGEST_BYTES.toLong() && Files.size(calls) == Files.size(strings))
    val digest = MessageDigest.getInstance(NodeSerializer.DIGEST_ALGORITHM)
    digest.update(Files.readAllBytes(strings))
    val count = visitCallSites(dir) { _, _ -> }
    digest.updateContentInt(count)
    RandomAccessFile(dir.resolve(GraphStore.NODE_DATA_FILE).toFile(), "r").use { data ->
        visitCallSites(dir) { id, offset ->
            data.seek(offset)
            require(data.readInt() == id && data.readUnsignedByte() == NodeSerializer.TAG_CALL_SITE_NODE)
            digest.updateContentInt(id)
            digest.updateContentLong(offset)
            digest.updateContentInt(data.readInt())
            digest.updateContentInt(data.readInt())
            val parameters = data.readInt()
            require(parameters >= 0)
            data.seek(offset + NODE_HEADER_BYTES + (METHOD_DESCRIPTOR_FIXED_INTS.toLong() + parameters) * Int.SIZE_BYTES)
            digest.updateContentInt(data.readInt())
            digest.updateContentInt(data.readInt())
        }
    }
    require(digest.digest().contentEquals(Files.readAllBytes(calls))) { "Unbound graph identities in $dir" }
}

internal fun checkNodeIndex(dir: Path, input: DataInputStream): Int {
    NodeSerializer.readHeader(input, NodeSerializer.MAGIC_NODEINDEX)
    val count = input.readInt()
    require(count == readGraphNodeDataHeader(dir).second)
    require(Files.size(dir.resolve(NODE_INDEX_FILE)) == 2L * Int.SIZE_BYTES + count.toLong() * INDEX_ENTRY_BYTES)
    return count
}

private fun visitCallSites(dir: Path, visit: (Int, Long) -> Unit): Int {
    var calls = 0
    DataInputStream(Files.newInputStream(dir.resolve(NODE_INDEX_FILE)).buffered()).use { input ->
        repeat(checkNodeIndex(dir, input)) {
            val id = input.readInt()
            val tag = input.readUnsignedByte()
            val offset = input.readLong()
            if (tag == NodeSerializer.TAG_CALL_SITE_NODE) {
                calls++
                visit(id, offset)
            }
        }
    }
    return calls
}
