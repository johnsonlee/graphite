package io.johnsonlee.graphite.webgraph

import com.sun.jna.Native
import com.sun.jna.NativeLibrary
import com.sun.jna.Platform
import java.io.IOException
import java.nio.file.Path
import java.nio.file.NoSuchFileException

/** Linux/BSD flock belongs to this open file description. Another channel closing this inode cannot unlock it. */
internal class LeaseFileLock private constructor(private var fd: Int) : AutoCloseable {
    @Synchronized override fun close() {
        if (fd < 0) return
        val owned = fd
        fd = -1
        // Explicit unlock also releases an inherited copy of the same open file description.
        try { libc.getFunction("flock").invokeInt(arrayOf(owned, LOCK_UN)) }
        finally { libc.getFunction("close").invokeInt(arrayOf(owned)) }
    }

    companion object {
        private const val LOCK_UN = 8
        private const val LOCK_EX = 2
        private const val LOCK_NB = 4
        private const val O_RDWR = 2
        private const val ENOENT = 2
        private const val DARWIN_O_CLOEXEC = 0x01000000
        private const val DARWIN_O_NOFOLLOW = 0x0100
        private const val LINUX_O_CLOEXEC = 0x00080000
        private const val LINUX_X86_O_NOFOLLOW = 0x20000
        private const val LINUX_ARM_O_NOFOLLOW = 0x8000
        private const val DARWIN_EWOULDBLOCK = 35
        private const val LINUX_EWOULDBLOCK = 11
        private val libc by lazy { NativeLibrary.getInstance("c") }

        fun effectiveUid(): Int = libc.getFunction("geteuid").invokeInt(emptyArray())

        fun tryAcquire(path: Path): LeaseFileLock? {
            val flags = if (Platform.isMac()) {
                DARWIN_O_CLOEXEC or DARWIN_O_NOFOLLOW
            } else {
                val noFollow = if (Platform.isARM()) LINUX_ARM_O_NOFOLLOW else LINUX_X86_O_NOFOLLOW
                LINUX_O_CLOEXEC or noFollow
            }
            val fd = libc.getFunction("open").invokeInt(arrayOf(path.toString(), flags or O_RDWR))
            if (fd < 0) {
                val errno = Native.getLastError()
                throw if (errno == ENOENT) NoSuchFileException(path.toString())
                else IOException("Cannot open lease lock $path (errno $errno)")
            }
            val lock = LeaseFileLock(fd)
            if (libc.getFunction("flock").invokeInt(arrayOf(fd, LOCK_EX or LOCK_NB)) == 0) return lock
            val errno = Native.getLastError()
            libc.getFunction("close").invokeInt(arrayOf(fd)) // This descriptor never acquired the lock.
            if (errno == (if (Platform.isMac()) DARWIN_EWOULDBLOCK else LINUX_EWOULDBLOCK)) return null // EWOULDBLOCK
            throw IOException("Cannot lock $path (errno $errno)")
        }
    }
}
