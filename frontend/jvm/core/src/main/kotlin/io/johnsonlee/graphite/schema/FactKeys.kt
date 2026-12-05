package io.johnsonlee.graphite.schema

import java.io.BufferedInputStream
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.channels.Channels
import java.nio.channels.ClosedByInterruptException
import java.nio.channels.ClosedChannelException
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.StandardOpenOption.DELETE_ON_CLOSE
import java.nio.file.StandardOpenOption.READ
import java.nio.file.StandardOpenOption.WRITE
import java.security.SecureRandom
import java.util.Arrays

private const val TRUNCATED_KEY_INDEX = "Truncated temporary key index"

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
        require(n > 0) { TRUNCATED_KEY_INDEX }
        offset += n
    }
    bytes.flip()
}

/** The append tail is readable before it is written to the private key file. */
private class FactKeyFile : AutoCloseable {
    private val file = temporaryFile()
    private val tail = ByteBuffer.allocate(APPEND_BYTES)
    private var written = 0L
    private var size = 0L

    fun append(key: ByteArray, count: ByteBuffer): Long {
        checkOpen()
        val offset = size
        val length = Int.SIZE_BYTES + key.size.toLong()
        val end = Math.addExact(offset, length)
        // Keep each key and its prefix on one side of the file/tail boundary.
        if (length > tail.remaining()) flush()
        if (length <= tail.capacity()) {
            tail.putInt(key.size).put(key)
        } else {
            file.put(offset, count.clear().putInt(key.size).flip())
            file.put(offset + Int.SIZE_BYTES, ByteBuffer.wrap(key))
            written = end
        }
        size = end
        return offset + 1
    }

    fun matches(offset: Long, key: ByteArray, buffer: ByteBuffer): Boolean {
        checkOpen()
        require(offset >= 0 && offset <= size - Int.SIZE_BYTES) { TRUNCATED_KEY_INDEX }
        return if (offset < written) matchesWritten(offset, key, buffer) else matchesTail((offset - written).toInt(), key)
    }

    private fun matchesTail(offset: Int, key: ByteArray): Boolean {
        val start = offset + Int.SIZE_BYTES
        val length = tail.getInt(offset)
        require(length in 0..tail.position() - start) { TRUNCATED_KEY_INDEX }
        return length == key.size && Arrays.equals(tail.array(), start, start + length, key, 0, key.size)
    }

    private fun matchesWritten(offset: Long, key: ByteArray, buffer: ByteBuffer): Boolean {
        val available = written - offset
        require(available >= Int.SIZE_BYTES) { TRUNCATED_KEY_INDEX }
        // A hash collision can name a shorter key. Never read past the persisted extent.
        val firstRead = minOf(available, Int.SIZE_BYTES + key.size.toLong(), buffer.capacity().toLong())
        file.get(offset, buffer.clear().limit(firstRead.toInt()))
        val length = buffer.int
        require(length >= 0 && length <= available - Int.SIZE_BYTES) { TRUNCATED_KEY_INDEX }
        if (length == key.size) {
            var compared = 0
            while (compared < length) {
                val end = compared + buffer.remaining()
                if (!Arrays.equals(buffer.array(), buffer.position(), buffer.limit(), key, compared, end)) return false
                compared = end
                if (compared < length) {
                    buffer.clear().limit(minOf(buffer.capacity(), length - compared))
                    file.get(offset + Int.SIZE_BYTES + compared, buffer)
                }
            }
        }
        return length == key.size
    }

    fun scan(consume: (ByteArray) -> Unit) {
        checkOpen()
        if (written > 0) {
            file.position(0)
            // This stream only borrows the channel. The key file owns its lifetime.
            val input = DataInputStream(BufferedInputStream(Channels.newInputStream(file), APPEND_BYTES))
            scan(input, written, consume)
        }
        val buffered = tail.position()
        if (buffered > 0) {
            val input = DataInputStream(ByteArrayInputStream(tail.array(), 0, buffered))
            scan(input, buffered.toLong(), consume)
        }
    }

    private fun scan(input: DataInputStream, bytes: Long, consume: (ByteArray) -> Unit) {
        var remaining = bytes
        while (remaining > 0) {
            checkOpen()
            val length = input.readInt()
            require(length >= 0 && length <= remaining - Int.SIZE_BYTES) { TRUNCATED_KEY_INDEX }
            consume(ByteArray(length).also(input::readFully))
            remaining -= Int.SIZE_BYTES + length.toLong()
        }
    }

    fun checkOpen() {
        if (!file.isOpen) throw ClosedChannelException()
        // A tail access may avoid the FileChannel call that would close an interrupted channel.
        if (Thread.currentThread().isInterrupted) {
            file.close()
            throw ClosedByInterruptException()
        }
    }

    private fun flush() {
        file.put(written, tail.flip())
        written = size
        tail.clear()
    }

    // Closing discards the private tail along with the scratch file.
    override fun close() = file.close()

    private companion object {
        const val APPEND_BYTES = 64 * 1024
    }
}

/** Exact open-addressed index. Hashes locate candidates, which compare all original key bytes. */
internal class FactKeys(
    private val slotCachePages: Int = FactKeySlots.MAX_PAGES,
    expectedKeys: ULong = 0u,
    private val hash: (ByteArray) -> Long = keyHash()
) : AutoCloseable {
    private var capacity = initialCapacity(expectedKeys, slotCachePages)
    private var slots = FactKeySlots(capacity, slotCachePages)
    private val keys = FactKeyFile()
    private val pending = FactKeyFile()
    private val slot = ByteBuffer.allocate(SLOT_BYTES)
    private val count = ByteBuffer.allocate(Int.SIZE_BYTES)
    private val comparison = ByteBuffer.allocate(COMPARE_BYTES)
    private var size = 0L

    fun add(key: ByteArray): Boolean {
        if (size >= capacity / 2) grow()
        val digest = hash(key)
        val index = find(digest, key)
        if (index < 0) return false
        val address = keys.append(key, count)
        writeSlot(index, digest, address)
        size++
        return true
    }

    fun contains(key: ByteArray): Boolean = find(hash(key), key) < 0

    fun requireTarget(key: ByteArray) { pending.append(key, count) }

    fun checkPendingTargetsOpen() = pending.checkOpen()

    fun verifyTargets() {
        var previous: ByteArray? = null
        pending.scan { bytes ->
            // Replay still reads every pending key. The index is fixed during verification,
            // so an adjacent exact duplicate has the result just established above.
            if (!bytes.contentEquals(previous)) {
                require(find(hash(bytes), bytes) < 0) { "Missing record in submitted inventory" }
                previous = bytes
            }
        }
    }

    private fun find(digest: Long, key: ByteArray?): Long {
        var i = digest and (capacity - 1)
        while (true) {
            slots.read(i, slot.clear())
            val fingerprint = slot.long
            val address = slot.long
            if (address == 0L) return i
            if (key != null && fingerprint == digest && keys.matches(address - 1, key, comparison)) return -1
            i = (i + 1) and (capacity - 1)
        }
    }

    private fun writeSlot(index: Long, digest: Long, address: Long) =
        slots.write(index, slot.clear().putLong(digest).putLong(address).flip())

    private fun grow() {
        val oldCapacity = capacity
        val old = slots
        slots = FactKeySlots(Math.multiplyExact(capacity, 2), slotCachePages)
        old.use {
            capacity = Math.multiplyExact(capacity, 2)
            for (i in 0 until oldCapacity) {
                old.read(i, slot.clear())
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
        private const val COMPARE_BYTES = 4 * 1024
        internal const val MAX_EXPECTED_KEYS = FactKeySlots.MAX_PAGES * FactKeySlots.SLOTS_PER_PAGE / 2

        private fun initialCapacity(expectedKeys: ULong, pages: Int): Long {
            require(pages in 1..FactKeySlots.MAX_PAGES)
            val cacheSlots = java.lang.Long.highestOneBit(pages.toLong() * FactKeySlots.SLOTS_PER_PAGE)
            val boundedKeys = minOf(expectedKeys, (cacheSlots / 2).toULong()).toLong()
            val slots = maxOf(INITIAL_CAPACITY, boundedKeys * 2)
            return java.lang.Long.highestOneBit(slots - 1) shl 1
        }

        private val indexSeeds = SecureRandom()

        private fun keyHash(): (ByteArray) -> Long =
            SipHash24(indexSeeds.nextLong(), indexSeeds.nextLong())::hash
    }
}
