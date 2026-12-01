package io.johnsonlee.graphite.webgraph

import com.sun.jna.NativeLibrary
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.channels.OverlappingFileLockException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.StandardOpenOption.READ
import java.nio.file.StandardOpenOption.WRITE
import java.nio.file.attribute.BasicFileAttributes

/** The persistent inode serializes writers to this output. A reader never locks it. */
internal object DirectoryWriterLock {
    const val NAME = ".graphite-write.lock"
    private val marker = "graphite.directory-writer/1\n".toByteArray(Charsets.US_ASCII)

    private const val WINDOWS_LOCK_OFFSET = 1L shl 32
    private const val LOCK_EXCLUSIVE_NONBLOCKING = 6
    private const val BUSY = "Another publisher owns "

    fun <T> withLock(root: Path, action: (Path?, Any?) -> T): T {
        if (WindowsIdentity.supported(root)) return withWindowsLock(root, action)
        val libc = NativeLibrary.getInstance("c")
        val fd = libc.getFunction("open").invokeInt(arrayOf(root.toString(), 0))
        if (fd < 0) throw IOException("Could not open output directory $root")
        try {
            if (libc.getFunction("flock").invokeInt(arrayOf(fd, LOCK_EXCLUSIVE_NONBLOCKING)) != 0) {
                throw IOException(BUSY + root)
            }
            // A flat input may carry a valid control created by a prior local Windows publisher.
            val oldControl = existingKey(root)
            return action(oldControl?.let { root.resolve(NAME) }, oldControl)
        } finally {
            libc.getFunction("close").invokeInt(arrayOf(fd))
        }
    }

    private fun <T> withWindowsLock(root: Path, action: (Path, Any) -> T): T {
        val path = root.resolve(NAME)
        if (Files.notExists(path, NOFOLLOW_LINKS)) install(root)
        val key = fileKey(path, false)
        return FileChannel.open(path, READ, WRITE, NOFOLLOW_LINKS).use { channel ->
            val lock = try {
                channel.tryLock(WINDOWS_LOCK_OFFSET, 1, false)
            } catch (busy: OverlappingFileLockException) {
                throw IOException(BUSY + root, busy)
            } ?: throw IOException(BUSY + root)
            lock.use {
                verify(channel)
                require(key == fileKey(path, false)) { "Graph writer lock changed: $path" }
                action(path, key)
            }
        }
    }

    fun existingKey(root: Path): Any? {
        val path = root.resolve(NAME)
        if (Files.notExists(path, NOFOLLOW_LINKS)) return null
        val key = fileKey(path, false)
        FileChannel.open(path, READ, NOFOLLOW_LINKS).use(::verify)
        require(key == fileKey(path, false)) { "Graph writer lock changed: $path" }
        return key
    }

    private fun verify(file: FileChannel) {
        val value = ByteBuffer.allocate(marker.size)
        while (value.hasRemaining() && file.read(value) > 0) { /* regular file */ }
        require(file.size() == marker.size.toLong() && marker.contentEquals(value.array())) { "Invalid graph writer lock" }
    }

    internal fun install(root: Path) {
        val path = root.resolve(NAME)
        val temp = Files.createTempFile(path.parent, ".graphite-writer-", ".tmp")
        val key = fileKey(temp, false)
        try {
            FileChannel.open(temp, WRITE).use { channel ->
                val bytes = ByteBuffer.wrap(marker)
                while (bytes.hasRemaining()) channel.write(bytes)
                channel.force(true)
            }
            try {
                ExclusiveGraphRename.current().move(temp, path)
            } catch (failure: IOException) {
                if (Files.notExists(path, NOFOLLOW_LINKS)) throw failure
                // A racing install must still pass handle content and object-identity checks under its lock.
            }
        } finally {
            if (Files.exists(temp, NOFOLLOW_LINKS) && fileKey(temp, false) == key) Files.delete(temp)
        }
    }

    fun fileKey(path: Path, directory: Boolean): Any {
        val attr = Files.readAttributes(path, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
        require(if (directory) attr.isDirectory else attr.isRegularFile) { "Unexpected graph publication object: $path" }
        return attr.fileKey() ?: run {
            require(WindowsIdentity.supported(path)) { "Provider cannot identify publication object: $path" }
            WindowsIdentity.pin(path, directory).use { it.id }
        }
    }
}
