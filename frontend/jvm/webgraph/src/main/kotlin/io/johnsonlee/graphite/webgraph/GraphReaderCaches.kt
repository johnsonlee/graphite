package io.johnsonlee.graphite.webgraph

import com.sun.jna.Memory
import com.sun.jna.NativeLibrary
import com.sun.jna.Platform
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.SecureDirectoryStream
import java.nio.file.attribute.BasicFileAttributeView
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/** Only derived indexes can be published through a handle pinned to the original source directory. */
internal object GraphReaderCaches {
    private data class Source(val dir: Path, val key: Any?, val factBearing: Boolean, val darwin: DarwinDirectoryId?)
    private val owners = ConcurrentHashMap<Path, Source>()
    private val derived = setOf(
        NODE_INDEX_FILE, TYPE_INDEX_FILE, GraphStore.CALL_SITE_STRING_INDEX_FILE,
        BACKWARD_DATA, BACKWARD_PROPERTIES, BACKWARD_OFFSETS
    )

    fun derived(name: Path): Boolean = name.nameCount == 1 && name.toString() in derived

    fun register(view: Path, source: Path, key: Any?, factBearing: Boolean) {
        val native = if (Platform.isMac() && key != null) DarwinDirectoryId.read(source, key) else null
        owners[view] = Source(source, key, factBearing, native)
    }

    fun forget(view: Path) { owners.remove(view) }

    fun publish(dir: Path, vararg names: String): Boolean {
        val origin = owners[dir] ?: return true
        require(names.all { it in derived || it == NODE_OFFSETS_FILE })
        // Adding offsets would change the immutable base binding of a v2 fact catalogue.
        return origin.key != null && !(origin.factBearing && NODE_OFFSETS_FILE in names) && try {
            val darwin = origin.darwin
            if (darwin != null) darwin.publish(origin.dir, dir, names) else publishSecure(origin, dir, names)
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
                        withCacheLink(dir, name) { from -> source.move(from.fileName, output, Path.of(name)); true }
                    }
                }
        }
}

private fun withCacheLink(dir: Path, name: String, move: (Path) -> Boolean): Boolean {
    val link = Files.createLink(dir.resolve(".graphite-cache-${UUID.randomUUID()}"), dir.resolve(name))
    return try { move(link) } finally { Files.deleteIfExists(link) }
}

/** The macOS JDK does not expose SecureDirectoryStream. Use the same handle-relative rename via Darwin's 64-bit inode ABI. */
private data class DarwinDirectoryId(val device: Int, val inode: Long) {
    fun publish(target: Path, dir: Path, names: Array<out String>): Boolean {
        val libc = NativeLibrary.getInstance("c")
        val fd = libc.getFunction("open").invokeInt(arrayOf(target.toString(), 0))
        if (fd < 0) return false
        return try {
            Memory(STAT64_SIZE).use { stat ->
                val symbol = if (Platform.isIntel()) "fstat\$INODE64" else "fstat"
                libc.getFunction(symbol).invokeInt(arrayOf(fd, stat)) == 0 &&
                    stat.getInt(0) == device && stat.getLong(INODE_OFFSET) == inode && names.all { name ->
                        withCacheLink(dir, name) { from ->
                            libc.getFunction("renameat").invokeInt(arrayOf(AT_FDCWD, from.toString(), fd, name)) == 0
                        }
                    }
            }
        } finally {
            libc.getFunction("close").invokeInt(arrayOf(fd))
        }
    }

    companion object {
        private const val STAT64_SIZE = 144L
        private const val INODE_OFFSET = 8L
        private const val AT_FDCWD = -2

        fun read(path: Path, key: Any): DarwinDirectoryId {
            val attrs = Files.readAttributes(path, "unix:fileKey,dev,ino")
            require(attrs["fileKey"] == key) { "Graph directory changed while pinning its cache destination" }
            return DarwinDirectoryId((attrs.getValue("dev") as Number).toInt(), (attrs.getValue("ino") as Number).toLong())
        }
    }
}
