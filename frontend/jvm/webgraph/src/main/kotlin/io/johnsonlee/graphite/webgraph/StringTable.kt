package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.GraphWorkConsumer
import it.unimi.dsi.fastutil.io.BinIO
import it.unimi.dsi.lang.MutableString
import it.unimi.dsi.util.FrontCodedStringList
import java.io.BufferedOutputStream
import java.io.ObjectOutputStream
import java.security.DigestOutputStream
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReferenceArray

/**
 * A string table backed by [FrontCodedStringList] (LAW/dsiutils).
 *
 * All strings in the graph are collected, sorted, deduplicated, and stored in a
 * front-coded list. Other data structures reference strings by their index in
 * this table, replacing inline UTF strings with 4-byte integer indices.
 *
 * Persistence uses [BinIO.storeObject]/[BinIO.loadObject] which leverages
 * [FrontCodedStringList]'s native Java serialization support (designed by the
 * LAW team for this purpose).
 */
internal class StringTable private constructor(
    private val list: FrontCodedStringList,
    private val indexMap: Map<String, Int>?,
    contentIdentity: ByteArray?,
    serializedDigest: Lazy<ByteArray>?,
    private val recent: RecentStrings? = null
) {

    /** SHA-256 of the serialized file, available when the table was built or loaded for a shared-string type table. */
    private val serializedIdentity = serializedDigest
    internal fun serializedDigest(): ByteArray? = serializedIdentity?.value?.copyOf()

    @Volatile
    private var persistedContentIdentity: ByteArray? = contentIdentity?.copyOf()
    private val contentIdentityLock = Any()

    /**
     * Returns the index of [s] in the string table, or -1 if not found.
     */
    fun indexOf(s: String): Int = indexMap?.get(s) ?: -1

    /**
     * The index a record writer stores for [s]. A string the collection pass never added is refused here, at the
     * save: written as -1 it would seal a graph whose record no reader can decode.
     */
    fun idOf(s: String): Int = indexOf(s).also { id ->
        check(id >= 0) { "graph.strings does not hold \"$s\": the record's string collection missed it" }
    }

    /** Finds an id in both builder and loaded tables; persisted tables remain sorted. */
    @Suppress("ReturnCount")
    internal fun findId(s: String): Int {
        indexMap?.get(s)?.let { return it }
        var low = 0
        var high = list.size - 1
        while (low <= high) {
            val middle = (low + high).ushr(1)
            val comparison = list.get(middle).toString().compareTo(s)
            when {
                comparison < 0 -> low = middle + 1
                comparison > 0 -> high = middle - 1
                else -> return middle
            }
        }
        return -1
    }

    /**
     * Returns the string at the given [index].
     */
    fun get(index: Int): String = recent?.get(index) ?: list.get(index).toString()

    /** One exclusive decoder per mapped point read. Only immutable Strings escape the record. */
    internal class PointReader(private val source: StringTable) {
        // Only a live loan holds the worker. Returning it replaces that marker with the view.
        private val slots = AtomicReferenceArray<Any?>(POINT_READERS)

        @Volatile
        private var shared = false

        internal inline fun <T> read(decode: (StringTable) -> T): T {
            val worker = Thread.currentThread()
            // Serial access, including a change of worker, still starts at the first slot.
            val start = if (shared) preferredSlot.get() else 0
            for (offset in 0 until slots.length()) {
                val i = (start + offset) and (POINT_READERS - 1)
                val cached = slots.get(i)
                if (cached is Thread && cached !== worker && !shared) shared = true
                if (cached is Thread || cached === source || !slots.compareAndSet(i, cached, worker)) continue
                var view = cached as StringTable?
                try {
                    return decode(view ?: source.pointView().also { view = it })
                } finally {
                    slots.compareAndSet(i, worker, view?.takeIf { it.canReusePointView() })
                }
            }
            return decode(source.pointView())
        }

        fun close() {
            // Returning a loan can only replace the borrowed marker, never a closed slot.
            for (i in 0 until slots.length()) slots.set(i, source)
        }
    }

    private fun canReusePointView(): Boolean = checkNotNull(recent?.scratch).array().size <= MAX_POINT_CHARS

    private fun pointView(): StringTable =
        StringTable(list, null, null, null, RecentStrings(list, MutableString()))

    internal val isMixedScan: Boolean get() = recent?.mixed == true

    /** A private view for one iterator. Never store it on the graph or the reusable sequence. */
    internal fun forScan(mixed: Boolean = false): StringTable =
        StringTable(list, indexMap, persistedContentIdentity, serializedIdentity, RecentStrings(list, mixed = mixed))

    /**
     * Scans own their cache for one iterator. An exclusive point decoder may outlive the read, so
     * retain only short immutable strings, at most 4,096 UTF-16 units in addition to its scratch.
     */
    private class RecentStrings(
        private val source: FrontCodedStringList,
        val scratch: MutableString? = null,
        val mixed: Boolean = false
    ) {
        private val ids = IntArray(if (scratch == null) SCAN_SIZE else POINT_SIZE)
        private val values = arrayOfNulls<String>(ids.size)

        fun get(index: Int): String {
            val slot = index and (ids.size - 1)
            val value = values[slot]
            if (value != null && ids[slot] == index) return value
            val decoded = if (scratch == null) {
                source.get(index).toString()
            } else {
                source.get(index, scratch)
                scratch.toString()
            }
            val limit = when {
                mixed -> MIXED_SCAN_MAX_LENGTH
                scratch != null -> MAX_CACHED_POINT_CHARS
                else -> Int.MAX_VALUE
            }
            if (decoded.length <= limit) {
                ids[slot] = index
                values[slot] = decoded
            }
            return decoded
        }
    }

    /** Decodes into a reusable buffer for allocation-sensitive table scans. */
    internal fun get(index: Int, target: MutableString) = list.get(index, target)

    /**
     * Returns the number of strings in the table.
     */
    fun size(): Int = list.size

    /** Stable semantic identity of every ordered string-table entry. */
    internal fun contentIdentity(workConsumer: GraphWorkConsumer? = null): ByteArray {
        persistedContentIdentity?.let { return it.copyOf() }
        return synchronized(contentIdentityLock) {
            persistedContentIdentity?.let { return@synchronized it.copyOf() }
            semanticContentIdentity(list, workConsumer).also { identity ->
                persistedContentIdentity = identity
            }.copyOf()
        }
    }

    companion object {

        private const val MAX_POINT_CHARS = 4096
        private const val POINT_READERS = 4

        // A worker keeps only a slot number shared across graphs. Collisions fall through to the next slot.
        private val nextSlot = AtomicInteger()
        private val preferredSlot = ThreadLocal.withInitial { nextSlot.getAndIncrement() and (POINT_READERS - 1) }
        private const val SCAN_SIZE = 256
        private const val MIXED_SCAN_MAX_LENGTH = 256
        private const val POINT_SIZE = 32
        private const val MAX_CACHED_POINT_CHARS = 128
        private const val DIGEST_ALGORITHM = "SHA-256"
        private const val FILE_NAME = "graph.strings"
        internal const val CONTENT_IDENTITY_FILE_NAME = "graph.strings.identity"
        private const val CONTENT_IDENTITY_BYTES = 32

        /**
         * Build a [StringTable] from a collection of strings and persist it to disk.
         *
         * Strings are sorted and deduplicated before building the front-coded list.
         * The ratio parameter controls the trade-off between compression and
         * random access speed.
         */
        fun build(strings: Collection<String>, dir: Path, captureSerializedDigest: Boolean = false): StringTable {
            val sorted = strings.toSortedSet().toList()
            val fcl = FrontCodedStringList(sorted.iterator(), FRONT_CODED_STRING_RATIO, false)
            val serializedHash = if (captureSerializedDigest) MessageDigest.getInstance(DIGEST_ALGORITHM) else null
            if (serializedHash == null) {
                BinIO.storeObject(fcl, dir.resolve(FILE_NAME).toString())
            } else {
                DigestOutputStream(BufferedOutputStream(Files.newOutputStream(dir.resolve(FILE_NAME))), serializedHash).use { raw ->
                    ObjectOutputStream(raw).use { it.writeObject(fcl) }
                }
            }
            val contentIdentity = semanticContentIdentity(sorted)
            Files.write(dir.resolve(CONTENT_IDENTITY_FILE_NAME), contentIdentity)
            val indexMap = HashMap<String, Int>(sorted.size)
            for (i in sorted.indices) {
                indexMap[sorted[i]] = i
            }
            return StringTable(fcl, indexMap, contentIdentity, serializedHash?.let { lazyOf(it.digest()) })
        }

        /**
         * Load a previously persisted [StringTable] from disk.
         */
        fun load(dir: Path, verifySerializedDigest: Boolean = false): StringTable {
            val path = dir.resolve(FILE_NAME)
            val fcl = Files.newInputStream(path).use { BinIO.loadObject(it) as FrontCodedStringList }
            // The digest binds a shared-string type table to the file this list was decoded
            // from. It is taken when that table is first read, not here: the table is
            // query-only state, and hashing the file (through the deserializer's small reads,
            // or in bulk, which held a second copy of it) charged every graph's load for it.
            // It streams the file through a small buffer: the first read happens inside a
            // query, on a heap that may hold that query's rows, and a 15 MB array for a large
            // dictionary is a humongous allocation there.
            val serializedDigest = if (verifySerializedDigest) lazy { WireIo.digest(path) } else null
            val contentIdentity = dir.resolve(CONTENT_IDENTITY_FILE_NAME).takeIf(Files::isRegularFile)
                ?.let(Files::readAllBytes)
                ?.takeIf { identity -> identity.size == CONTENT_IDENTITY_BYTES }
            return StringTable(fcl, null, contentIdentity, serializedDigest)
        }

        private fun semanticContentIdentity(strings: List<String>): ByteArray {
            val digest = MessageDigest.getInstance(DIGEST_ALGORITHM)
            digest.updateInt(strings.size)
            strings.forEach { value ->
                val bytes = value.toByteArray(StandardCharsets.UTF_8)
                digest.updateInt(bytes.size)
                digest.update(bytes)
            }
            return digest.digest()
        }

        private fun semanticContentIdentity(
            strings: FrontCodedStringList,
            workConsumer: GraphWorkConsumer?
        ): ByteArray {
            val digest = MessageDigest.getInstance(DIGEST_ALGORITHM)
            digest.updateInt(strings.size)
            val reusable = MutableString()
            val accounting = BufferedGraphWorkConsumer(workConsumer)
            try {
                for (index in 0 until strings.size) {
                    accounting.consume()
                    strings.get(index, reusable)
                    val bytes = reusable.toString().toByteArray(StandardCharsets.UTF_8)
                    digest.updateInt(bytes.size)
                    digest.update(bytes)
                }
            } finally {
                accounting.flush()
            }
            return digest.digest()
        }
    }
}

private fun MessageDigest.updateInt(value: Int) {
    for (byteIndex in Int.SIZE_BYTES - 1 downTo 0) {
        update((value ushr (byteIndex * Byte.SIZE_BITS)).toByte())
    }
}
