package io.johnsonlee.graphite.webgraph

import com.sun.jna.Function
import com.sun.jna.Native
import com.sun.jna.NativeLibrary
import com.sun.jna.Platform
import java.io.IOException
import java.nio.file.Path

/** Java's ATOMIC_MOVE cannot exchange two nonempty directories. Both native calls swap their names atomically. */
internal object DirectoryExchange {
    private const val RENAME_EXCHANGE = 2
    private const val RENAME_SWAP = 2
    private const val AT_FDCWD = -100

    fun exchange(target: Path, stage: Path) = exchange(target, stage, Platform.getOSType()) { name, args ->
        // JNA's default charset can be ASCII even when the JVM uses UTF-8 for filesystem paths.
        val encoding = System.getProperty("sun.jnu.encoding", "UTF-8")
        NativeLibrary.getInstance(Platform.C_LIBRARY_NAME).getFunction(name, Function.C_CONVENTION, encoding).invokeInt(args)
    }

    internal fun exchange(target: Path, stage: Path, os: Int, invoke: (String, Array<Any>) -> Int) {
        val old = target.toAbsolutePath().toString()
        val replacement = stage.toAbsolutePath().toString()
        require(Path.of(old) == target.toAbsolutePath() && Path.of(replacement) == stage.toAbsolutePath()) {
            "Cannot exchange paths that do not round-trip through the native filesystem encoding"
        }
        val (name, args) = when (os) {
            Platform.MAC -> "renamex_np" to arrayOf<Any>(old, replacement, RENAME_SWAP)
            Platform.LINUX -> "renameat2" to arrayOf<Any>(AT_FDCWD, old, AT_FDCWD, replacement, RENAME_EXCHANGE)
            else -> throw IOException("Atomic directory exchange is unavailable on this platform")
        }
        call(name, args, invoke)
    }

    private fun call(name: String, args: Array<Any>, invoke: (String, Array<Any>) -> Int) {
        val result = try {
            invoke(name, args)
        } catch (missing: LinkageError) {
            throw IOException("Atomic directory exchange is unavailable", missing)
        }
        if (result != 0) throw IOException("Directory exchange via $name failed (errno ${Native.getLastError()})")
    }
}
