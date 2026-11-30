package io.johnsonlee.graphite.webgraph

import com.sun.jna.Native
import com.sun.jna.NativeLibrary
import com.sun.jna.Platform
import java.io.IOException
import java.nio.file.Path

/** Linux/BSD flock belongs to this open file description. Another channel closing this inode cannot unlock it. */
internal class LeaseFileLock private constructor(private var fd: Int) : AutoCloseable {
    @Synchronized override fun close() {
        if (fd < 0) return
        val owned = fd
        fd = -1
        // Explicit unlock also releases an inherited copy of the same open file description.
        try { libc.getFunction("flock").invokeInt(arrayOf(owned, 8)) } // LOCK_UN
        finally { libc.getFunction("close").invokeInt(arrayOf(owned)) }
    }

    companion object {
        private val libc by lazy { NativeLibrary.getInstance("c") }

        fun effectiveUid(): Int = libc.getFunction("geteuid").invokeInt(emptyArray())

        fun tryAcquire(path: Path): LeaseFileLock? {
            val flags = if (Platform.isMac()) {
                0x01000000 or 0x0100 // O_CLOEXEC | O_NOFOLLOW (Darwin)
            } else {
                0x00080000 or 0x20000 // O_CLOEXEC | O_NOFOLLOW (Linux)
            }
            val fd = libc.getFunction("open").invokeInt(arrayOf(path.toString(), flags or 2)) // O_RDWR
            if (fd < 0) throw IOException("Cannot open lease lock $path (errno ${Native.getLastError()})")
            val lock = LeaseFileLock(fd)
            if (libc.getFunction("flock").invokeInt(arrayOf(fd, 2 or 4)) == 0) return lock // LOCK_EX | LOCK_NB
            val errno = Native.getLastError()
            libc.getFunction("close").invokeInt(arrayOf(fd)) // This descriptor never acquired the lock.
            if (errno == (if (Platform.isMac()) 35 else 11)) return null // EWOULDBLOCK
            throw IOException("Cannot lock $path (errno $errno)")
        }
    }
}
