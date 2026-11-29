package io.johnsonlee.graphite.schema

import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.StandardOpenOption.DELETE_ON_CLOSE
import java.nio.file.StandardOpenOption.READ
import java.nio.file.StandardOpenOption.WRITE
import java.security.MessageDigest
import java.util.Arrays

/** Equality encoding within one declared type. Unordered list values are multisets and preserve multiplicities. */
internal fun normalized(value: FactValue, type: FactType): ByteBuffer = ByteBuffer.wrap(keyBytes { encode(value, type) })

internal fun keyBytes(block: DataOutputStream.() -> Unit): ByteArray {
    val bytes = ByteArrayOutputStream()
    DataOutputStream(bytes).use { it.block() }
    return bytes.toByteArray()
}

internal fun DataOutputStream.component(bytes: ByteArray) {
    writeInt(bytes.size)
    write(bytes)
}

private fun DataOutputStream.text(value: String) = component(value.toByteArray())

private fun DataOutputStream.encode(value: FactValue, type: FactType) {
    if (type is FactType.Nullable) {
        writeBoolean(value != FactValue.Null)
        if (value != FactValue.Null) encode(value, type.inner)
        return
    }
    encodePresent(value, type)
}

private fun DataOutputStream.encodeTree(value: FactValue.ListTree, type: FactType.ListTree) {
    writeInt(value.tokens.size)
    for (token in value.tokens) when (token) {
        TreeToken.BeginList -> writeByte(0)
        TreeToken.EndList -> writeByte(1)
        is TreeToken.Leaf -> {
            writeByte(2)
            text(token.variant)
            encode(token.value, type.variants.getValue(token.variant))
        }
    }
}

private fun DataOutputStream.encodeList(value: FactValue.ListValue, type: FactType.ListOf) {
    writeInt(value.values.size)
    if (type.ordered) value.values.forEach { encode(it, type.element) }
    else value.values.map { item -> keyBytes { encode(item, type.element) } }.sortedWith(Arrays::compareUnsigned).forEach(::write)
}

private fun DataOutputStream.encodePresent(value: FactValue, type: FactType) {
    when (value) {
        is FactValue.Record -> {
            val fields = (type as FactType.Record).fields
            writeInt(value.fields.size)
            value.fields.toSortedMap().forEach { (name, item) ->
                text(name)
                encode(item, fields.getValue(name).valueType)
            }
        }
        is FactValue.ListValue -> encodeList(value, type as FactType.ListOf)
        is FactValue.ListTree -> encodeTree(value, type as FactType.ListTree)
        FactValue.Null -> writeByte(0)
        is FactValue.Bool -> writeBoolean(value.value)
        is FactValue.I32 -> writeInt(value.value)
        is FactValue.I64 -> writeLong(value.value)
        is FactValue.U32 -> writeInt(value.value.toInt())
        is FactValue.U64 -> writeLong(value.value.toLong())
        is FactValue.F32 -> writeInt(value.bits.toInt())
        is FactValue.F64 -> writeLong(value.bits.toLong())
        is FactValue.Text -> text(value.value)
        is FactValue.Opaque -> text(value.text)
        is FactValue.Ref -> encodeReference(value.reference)
        is FactValue.NodeRef -> {
            text(value.scope)
            writeInt(value.id.toInt())
        }
    }
}

private fun DataOutputStream.encodeReference(reference: RecordRef) {
    text(reference.scope)
    text(reference.definition.namespace)
    text(reference.definition.name)
    text(reference.definition.version)
    text(reference.id)
}

private fun temporaryFile(): FileChannel =
    FileChannel.open(Files.createTempFile("graphite-fact-keys-", ".tmp"), READ, WRITE, DELETE_ON_CLOSE)

private fun FileChannel.put(at: Long, bytes: ByteBuffer) {
    var offset = at
    while (bytes.hasRemaining()) offset += write(bytes, offset)
}

private fun FileChannel.get(at: Long, bytes: ByteBuffer) {
    var offset = at
    while (bytes.hasRemaining()) {
        val n = read(bytes, offset)
        require(n > 0) { "Truncated temporary key index" }
        offset += n
    }
    bytes.flip()
}

/** Exact open-addressed index. Hashes locate candidates, which compare all original key bytes. */
internal class FactKeys(private val hash: (ByteArray) -> Long = keyHash()) : AutoCloseable {
    private var slots = temporaryFile()
    private val keys = temporaryFile()
    private val pending = temporaryFile()
    private val slot = ByteBuffer.allocate(SLOT_BYTES)
    private val count = ByteBuffer.allocate(Int.SIZE_BYTES)
    private var capacity = INITIAL_CAPACITY
    private var size = 0L

    init { allocate(slots) }

    private fun allocate(file: FileChannel) {
        file.put(Math.multiplyExact(capacity, SLOT_BYTES.toLong()) - 1, ByteBuffer.wrap(byteArrayOf(0)))
    }

    fun add(key: ByteArray): Boolean {
        if (size >= capacity / 2) grow()
        val digest = hash(key)
        val index = find(digest, key)
        if (index < 0) return false
        val address = append(keys, key)
        writeSlot(index, digest, address)
        size++
        return true
    }

    fun contains(key: ByteArray): Boolean = find(hash(key), key) < 0

    fun requireTarget(key: ByteArray) { append(pending, key) }

    fun verifyTargets() {
        var at = 0L
        val end = pending.size()
        while (at < end) {
            val bytes = readKey(pending, at)
            require(find(hash(bytes), bytes) < 0) { "Missing record in submitted inventory" }
            at += Int.SIZE_BYTES + bytes.size.toLong()
        }
    }

    private fun find(digest: Long, key: ByteArray?): Long {
        var i = digest and (capacity - 1)
        while (true) {
            slots.get(i * SLOT_BYTES, slot.clear())
            val fingerprint = slot.long
            val address = slot.long
            if (address == 0L) return i
            if (key != null && fingerprint == digest && readKey(keys, address - 1).contentEquals(key)) return -1
            i = (i + 1) and (capacity - 1)
        }
    }

    private fun readKey(channel: FileChannel, offset: Long): ByteArray {
        channel.get(offset, count.clear())
        val bytes = ByteArray(count.int)
        channel.get(offset + Int.SIZE_BYTES, ByteBuffer.wrap(bytes))
        return bytes
    }

    private fun append(channel: FileChannel, key: ByteArray): Long {
        val at = channel.size()
        channel.put(at, count.clear().putInt(key.size).flip())
        channel.put(at + Int.SIZE_BYTES, ByteBuffer.wrap(key))
        return at + 1
    }

    private fun writeSlot(index: Long, digest: Long, address: Long) =
        slots.put(index * SLOT_BYTES, slot.clear().putLong(digest).putLong(address).flip())

    private fun grow() {
        val oldCapacity = capacity
        val old = slots
        slots = temporaryFile()
        old.use {
            capacity = Math.multiplyExact(capacity, 2)
            allocate(slots)
            for (i in 0 until oldCapacity) {
                old.get(i * SLOT_BYTES, slot.clear())
                val digest = slot.long
                val address = slot.long
                if (address != 0L) writeSlot(find(digest, null), digest, address)
            }
        }
    }

    override fun close() {
        try { slots.close() } finally { try { keys.close() } finally { pending.close() } }
    }

    companion object {
        private const val SLOT_BYTES = 2 * Long.SIZE_BYTES
        private const val INITIAL_CAPACITY = 64L
        private fun keyHash(): (ByteArray) -> Long {
            val digest = MessageDigest.getInstance("SHA-256")
            return { key -> ByteBuffer.wrap(digest.digest(key)).long }
        }
    }
}
