package io.johnsonlee.graphite.webgraph

import com.sun.jna.Memory
import com.sun.jna.NativeLibrary
import com.sun.jna.Platform
import java.io.IOException
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.SecureDirectoryStream
import java.nio.file.attribute.BasicFileAttributeView
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/** Only derived indexes can be published through a handle pinned to the original source directory. */
internal object GraphReaderCaches {
    private data class Source(val dir: Path, val key: Any?, val factBearing: Boolean, val native: PosixDirectoryId?)
    private val owners = ConcurrentHashMap<Path, Source>()
    private val derived = setOf(
        NODE_INDEX_FILE, TYPE_INDEX_FILE, GraphStore.CALL_SITE_STRING_INDEX_FILE,
        BACKWARD_DATA, BACKWARD_PROPERTIES, BACKWARD_OFFSETS
    )

    fun derived(name: Path): Boolean = name.nameCount == 1 && name.toString() in derived

    fun register(view: Path, source: Path, key: Any?, factBearing: Boolean) {
        val nativeDirectory = Platform.isMac() && source.fileSystem == FileSystems.getDefault()
        val native = if (nativeDirectory && key != null) PosixDirectoryId.read(source, key) else null
        owners[view] = Source(source, key, factBearing, native)
    }

    fun isPinnedView(view: Path): Boolean = owners.containsKey(view)

    fun forget(view: Path) { owners.remove(view) }

    fun publish(dir: Path, vararg names: String): Boolean {
        val origin = owners[dir] ?: return true
        require(names.all { it in derived || it == NODE_OFFSETS_FILE })
        // Adding offsets would change the immutable base binding of a v2 fact catalogue.
        return origin.key != null && !(origin.factBearing && NODE_OFFSETS_FILE in names) && try {
            val native = origin.native
            if (native != null) native.publish(origin.dir, dir, names) else publishSecure(origin, dir, names)
        } catch (_: IOException) {
            false
        }
    }

    /** An inverse built after opening the reader may only fill absent source names. */
    fun publishNewBackward(view: Path): Boolean {
        val source = owners[view] ?: return true
        val nativePlatform = Platform.is64Bit() && (Platform.isMac() || Platform.isLinux())
        val nativeDirectory = nativePlatform && source.dir.fileSystem == FileSystems.getDefault()
        return nativeDirectory && source.key != null && try {
            val id = source.native ?: PosixDirectoryId.read(source.dir, source.key)
            id.publish(source.dir, view, arrayOf(BACKWARD_DATA, BACKWARD_OFFSETS, BACKWARD_PROPERTIES), onlyAbsent = true)
        } catch (_: IOException) {
            false
        }
    }

    private fun publishSecure(origin: Source, dir: Path, names: Array<out String>): Boolean =
        Files.newDirectoryStream(origin.dir).use { output ->
            output is SecureDirectoryStream<Path> &&
                output.getFileAttributeView(BasicFileAttributeView::class.java).readAttributes().fileKey() == origin.key &&
                Files.newDirectoryStream(dir).use { source ->
                    source is SecureDirectoryStream<Path> && names.all { name ->
                        withCacheLink(dir, name) { from -> source.move(from.fileName, output, origin.dir.fileSystem.getPath(name)); true }
                    }
                }
        }
}

private fun withCacheLink(dir: Path, name: String, move: (Path) -> Boolean): Boolean {
    val link = Files.createLink(dir.resolve(".graphite-cache-${UUID.randomUUID()}"), dir.resolve(name))
    return try { move(link) } finally { Files.deleteIfExists(link) }
}

/** Handle-relative rename on 64-bit Darwin/Linux. The macOS JDK does not expose SecureDirectoryStream. */
internal data class PosixDirectoryId(val device: Long, val inode: Long) {
    fun publish(target: Path, dir: Path, names: Array<out String>, onlyAbsent: Boolean = false): Boolean {
        val libc = NativeLibrary.getInstance("c")
        val fd = libc.getFunction("open").invokeInt(arrayOf(target.toString(), 0))
        if (fd < 0) return false
        return try {
            Memory(STAT64_SIZE).use { stat ->
                val symbol = if (Platform.isMac() && Platform.isIntel()) "fstat\$INODE64" else "fstat"
                libc.getFunction(symbol).invokeInt(arrayOf(fd, stat)) == 0 &&
                    matchesDevice(stat) && stat.getLong(INODE_OFFSET) == inode && names.all { name ->
                        if (onlyAbsent) {
                            val from = dir.resolve(name).toAbsolutePath().toString()
                            libc.getFunction("linkat").invokeInt(arrayOf(fd, from, fd, name, 0)) == 0
                        } else withCacheLink(dir, name) { from ->
                            libc.getFunction("renameat").invokeInt(arrayOf(fd, from.toAbsolutePath().toString(), fd, name)) == 0
                        }
                    }
            }
        } finally {
            libc.getFunction("close").invokeInt(arrayOf(fd))
        }
    }

    private fun matchesDevice(stat: Memory) = if (Platform.isMac()) stat.getInt(0) == device.toInt() else stat.getLong(0) == device

    companion object {
        private const val STAT64_SIZE = 144L
        private const val INODE_OFFSET = 8L

        fun read(path: Path, key: Any): PosixDirectoryId {
            val attrs = Files.readAttributes(path, "unix:fileKey,dev,ino")
            require(attrs["fileKey"] == key) { "Graph directory changed while pinning its cache destination" }
            return PosixDirectoryId((attrs.getValue("dev") as Number).toLong(), (attrs.getValue("ino") as Number).toLong())
        }
    }
}
