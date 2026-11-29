package io.johnsonlee.graphite.webgraph

import java.io.DataOutputStream
import java.io.OutputStream
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.Path
import java.security.DigestOutputStream
import java.security.MessageDigest
import java.util.HexFormat

internal fun factDigest(): MessageDigest = MessageDigest.getInstance("SHA-256")

internal fun ByteArray.factHex(): String = HexFormat.of().formatHex(this)

internal data class FactSeal(val bytes: Long, val sha256: String) {
    fun wire() = mapOf("bytes" to bytes, "sha256" to sha256)
}

internal fun factSeal(path: Path): FactSeal {
    val digest = factDigest()
    val bytes = Files.newInputStream(path).buffered().use { input ->
        input.copyTo(DigestOutputStream(OutputStream.nullOutputStream(), digest))
    }
    return FactSeal(bytes, digest.digest().factHex())
}

internal fun factBaseBinding(dir: Path): String {
    val components = listOf(
        "forward.graph", ForwardProperties.FILE_NAME, "graph.branchdefs", "graph.callsite-ordinals", "graph.comparisons",
        "graph.completeness", "graph.labels", "graph.metadata", "graph.nodedata", "graph.nodeoffsets",
        "graph.resources", "graph.strings", "graph.types"
    )
    val required = setOf("forward.graph", ForwardProperties.FILE_NAME, "graph.labels", "graph.metadata", "graph.nodedata",
        "graph.strings")
    val digest = factDigest()
    DataOutputStream(DigestOutputStream(OutputStream.nullOutputStream(), digest)).use { output ->
        val version = if (Files.notExists(dir.resolve(NODE_OFFSETS_FILE))) {
            FactNodeDomain(dir).use { it.verify() }
            2
        } else 1
        output.write("graphite.fact-base.v$version\u0000".toByteArray())
        for (name in components) {
            output.writeInt(name.length)
            output.writeBytes(name)
            val path = dir.resolve(name)
            if (Files.notExists(path)) {
                require(name !in required) { "Missing fact base component: $name" }
                output.writeByte(0)
            } else {
                val seal = factSeal(path)
                output.writeByte(1)
                output.writeLong(seal.bytes)
                output.write(HexFormat.of().parseHex(seal.sha256))
            }
        }
    }
    return "sha256:" + digest.digest().factHex()
}


/** A sparse temporary bitmap. Numeric ID and frame-position spaces never allocate a max-ID heap array. */
private class FactBits : AutoCloseable {
    private val path = Files.createTempFile("graphite-fact-domain-", ".bits")
    private val file = RandomAccessFile(path.toFile(), "rw")
    private val scanBuffer = ByteArray(DEFAULT_BUFFER_SIZE)

    fun add(bit: Long) {
        val at = bit / Byte.SIZE_BITS
        val mask = 1 shl (bit % Byte.SIZE_BITS).toInt()
        file.seek(at)
        val flags = if (at >= file.length()) 0 else file.readUnsignedByte()
        require(flags and mask == 0) { "Duplicate fact node identity" }
        file.seek(at)
        file.write(flags or mask)
    }

    fun contains(bit: Long): Boolean {
        val at = bit / Byte.SIZE_BITS
        file.seek(at)
        return at < file.length() && file.readUnsignedByte() and (1 shl (bit % Byte.SIZE_BITS).toInt()) != 0
    }

    fun next(start: Long, limit: Long): Long {
        val first = start / Byte.SIZE_BITS
        file.seek(first)
        var offset = first
        while (offset < file.length()) {
            val read = file.read(scanBuffer)
            require(read > 0) { "Truncated private frame index" }
            for (i in 0 until read) {
                val mask = if (offset + i == first) -1 shl (start % Byte.SIZE_BITS).toInt() else -1
                val flags = scanBuffer[i].toUByte().toInt() and mask
                if (flags != 0) return (offset + i) * Byte.SIZE_BITS + Integer.numberOfTrailingZeros(flags)
            }
            offset += read
        }
        return limit
    }

    override fun close() {
        try {
            file.close()
        } finally {
            Files.deleteIfExists(path)
        }
    }
}

/** Validate v2 physical enumeration or the particular v1 frame selected by an external reference. */
internal class FactNodeDomain(private val dir: Path) : AutoCloseable {
    private val resources = ArrayList<AutoCloseable>()
    private val bits by lazy { FactBits().also(resources::add) }
    private val nodes by lazy { open(GraphStore.NODE_DATA_FILE) }
    private val offsets by lazy { open(NODE_OFFSETS_FILE) }
    private val version by lazy { NodeSerializer.readHeader(nodes, NodeSerializer.MAGIC_NODEDATA) }
    private val frames by lazy { LegacyFrameReader(nodes, version) }
    private val indexed by lazy { !Files.notExists(dir.resolve(NODE_OFFSETS_FILE)) }
    private val capacity by lazy { if (indexed) checkOffsets() else checkUnindexedFrames() }

    private fun open(name: String) = RandomAccessFile(dir.resolve(name).toFile(), "r").also(resources::add)

    override fun close() {
        resources.asReversed().forEach(AutoCloseable::close)
    }

    fun verify() {
        capacity
    }

    fun contains(id: UInt): Boolean {
        val index = id.toLong()
        if (index >= capacity) return false
        return if (indexed) containsFrame(index) else bits.contains(index)
    }

    private fun containsFrame(id: Long): Boolean {
        offsets.seek(NODE_OFFSET_DATA_START + id * Long.SIZE_BYTES)
        val stored = offsets.readLong()
        if (stored == 0L) return false
        nodes.seek(stored - 1)
        require(frames.readNodeId().toLong() == id && nodes.filePointer == bits.next(stored, nodes.length())) {
            "Invalid referenced node frame $id"
        }
        return true
    }

    private fun checkOffsets(): Long {
        NodeSerializer.readHeader(offsets, NodeSerializer.MAGIC_NODEOFFSETS)
        val slots = offsets.readInt()
        require(slots >= 0 && offsets.length() == NODE_OFFSET_DATA_START + slots.toLong() * Long.SIZE_BYTES) { "Invalid offset capacity" }
        version
        val records = nodes.readInt()
        var occupied = 0
        repeat(slots) { id ->
            val stored = offsets.readLong()
            if (stored != 0L) {
                require(stored > NODE_OFFSET_DATA_START && stored <= nodes.length() - Int.SIZE_BYTES) { "Invalid node offset" }
                val start = stored - 1
                nodes.seek(start)
                require(nodes.readInt() == id) { "Offset points to a different node" }
                bits.add(start)
                occupied++
            }
        }
        require(records == occupied) { "Node offset count mismatch" }
        require(if (occupied == 0) nodes.length() == NODE_OFFSET_DATA_START.toLong() else bits.contains(NODE_OFFSET_DATA_START.toLong())) {
            "Invalid first node frame"
        }
        return slots.toLong()
    }

    private fun checkUnindexedFrames(): Long {
        val slots = historicalCapacity()
        version
        val count = nodes.readInt()
        require(count in 0..slots) { "Invalid node count" }
        repeat(count) {
            val id = frames.readNodeId()
            require(id in 0 until slots) { "Node outside forward capacity" }
            bits.add(id.toLong())
        }
        require(nodes.filePointer == nodes.length()) { "Trailing node record data" }
        return slots.toLong()
    }

    private fun historicalCapacity(): Int {
        val properties = Files.newInputStream(dir.resolve(ForwardProperties.FILE_NAME)).use { it.readNBytes(FACT_ITEM_BYTES + 1) }
        require(properties.size <= FACT_ITEM_BYTES) { "Oversize forward.properties" }
        val lines = Charsets.UTF_8.newDecoder().decode(java.nio.ByteBuffer.wrap(properties)).toString().lineSequence()
        val value = lines.mapNotNull { line ->
            val property = line.trim()
            val equals = property.indexOf('=').takeIf { it >= 0 } ?: property.indexOf(':')
            if (equals < 0 || property.substring(0, equals).trim() != "nodes") null else property.substring(equals + 1).trim()
        }.single()
        require(value.all { it in '0'..'9' }) { "Invalid forward node capacity" }
        return value.toInt()
    }
}
