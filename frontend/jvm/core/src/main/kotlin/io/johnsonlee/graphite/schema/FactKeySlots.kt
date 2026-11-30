package io.johnsonlee.graphite.schema

import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.StandardOpenOption.DELETE_ON_CLOSE
import java.nio.file.StandardOpenOption.READ
import java.nio.file.StandardOpenOption.WRITE

/** Bounded cache for the private exact-key index's fixed-width slots, not the keys themselves. */
internal class FactKeySlots(private val capacity: Long, private val maxPages: Int = MAX_PAGES) : AutoCloseable {
    private val file: FileChannel
    private val pages = LinkedHashMap<Long, Page>(INITIAL_PAGES, LOAD_FACTOR, true)

    init {
        require(capacity > 0 && maxPages in 1..MAX_PAGES)
        val bytes = Math.multiplyExact(capacity, SLOT_BYTES.toLong())
        file = FileChannel.open(Files.createTempFile("graphite-fact-slots-", ".tmp"), READ, WRITE, DELETE_ON_CLOSE)
        var initialized = false
        try {
            writeFully(bytes - 1, ByteBuffer.wrap(byteArrayOf(0)))
            initialized = true
        } finally {
            if (!initialized) file.close()
        }
    }

    fun read(index: Long, target: ByteBuffer) {
        require(index in 0 until capacity && target.remaining() == SLOT_BYTES)
        val page = page(index / SLOTS_PER_PAGE)
        target.put(page.bytes, (index % SLOTS_PER_PAGE).toInt() * SLOT_BYTES, SLOT_BYTES)
        target.flip()
    }

    fun write(index: Long, source: ByteBuffer) {
        require(index in 0 until capacity && source.remaining() == SLOT_BYTES)
        val page = page(index / SLOTS_PER_PAGE)
        source.get(page.bytes, (index % SLOTS_PER_PAGE).toInt() * SLOT_BYTES, SLOT_BYTES)
        page.dirty = true
    }

    private fun page(number: Long): Page = pages[number] ?: run {
        val reused = if (pages.size == maxPages) {
            val iterator = pages.entries.iterator()
            val oldest = iterator.next()
            if (oldest.value.dirty) writeFully(oldest.key * PAGE_BYTES, oldest.value.buffer())
            iterator.remove()
            oldest.value
        } else Page()
        val at = number * PAGE_BYTES
        val length = minOf(PAGE_BYTES.toLong(), capacity * SLOT_BYTES - at).toInt()
        val buffer = ByteBuffer.wrap(reused.bytes, 0, length)
        var offset = at
        while (buffer.hasRemaining()) {
            val read = file.read(buffer, offset)
            require(read > 0) { "Truncated temporary key slot table" }
            offset += read
        }
        reused.length = length
        reused.dirty = false
        pages[number] = reused
        reused
    }

    private fun writeFully(at: Long, bytes: ByteBuffer) {
        var offset = at
        while (bytes.hasRemaining()) {
            val written = file.write(bytes, offset)
            check(written > 0) { "Cannot write temporary key slot table" }
            offset += written
        }
    }

    // The table is private scratch space. Dropping it never publishes dirty pages.
    override fun close() {
        try { file.close() } finally { pages.clear() }
    }

    private class Page {
        val bytes = ByteArray(PAGE_BYTES)
        var length = 0
        var dirty = false
        fun buffer(): ByteBuffer = ByteBuffer.wrap(bytes, 0, length)
    }

    companion object {
        const val MAX_PAGES = 1024
        private const val INITIAL_PAGES = 16
        private const val LOAD_FACTOR = 0.75f
        private const val PAGE_BYTES = 4096
        private const val SLOT_BYTES = 2 * Long.SIZE_BYTES
        private const val SLOTS_PER_PAGE = PAGE_BYTES / SLOT_BYTES
    }
}
