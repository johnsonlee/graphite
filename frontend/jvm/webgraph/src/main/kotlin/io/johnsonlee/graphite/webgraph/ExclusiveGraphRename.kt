package io.johnsonlee.graphite.webgraph

import com.sun.jna.Function
import com.sun.jna.Native
import com.sun.jna.NativeLibrary
import com.sun.jna.Platform
import com.sun.jna.WString
import java.io.IOException
import java.nio.file.Path

/** Same-filesystem rename that cannot replace even an existing empty directory. */
internal enum class ExclusiveGraphRename(private val library: String, private val function: String) {
    MAC("c", "renamex_np"),
    LINUX("c", "renameat2"),
    WINDOWS("kernel32", "MoveFileExW");

    fun move(source: Path, target: Path) {
        val call = NativeLibrary.getInstance(library).getFunction(function, convention())
        val result = call.invokeInt(arguments(source.toString(), target.toString()))
        if (!succeeded(result)) {
            throw IOException("Exclusive graph publication failed: $source -> $target (OS error ${Native.getLastError()})")
        }
    }

    fun exchange(source: Path, target: Path) {
        require(this != WINDOWS) { "Atomic graph directory exchange unavailable" }
        val args = arguments(source.toString(), target.toString())
        args[args.lastIndex] = RENAME_EXCHANGE
        val call = NativeLibrary.getInstance(library).getFunction(function, convention())
        if (!succeeded(call.invokeInt(args))) throw IOException("Cannot exchange graph directories (OS error ${Native.getLastError()})")
    }

    internal fun convention(): Int = if (this == WINDOWS) Function.ALT_CONVENTION else Function.C_CONVENTION

    internal fun succeeded(result: Int) = if (this == WINDOWS) result != 0 else result == 0

    internal fun arguments(source: String, target: String): Array<Any> = when (this) {
        MAC -> arrayOf(source, target, DARWIN_RENAME_EXCL)
        LINUX -> arrayOf(AT_FDCWD, source, AT_FDCWD, target, LINUX_RENAME_NOREPLACE)
        WINDOWS -> arrayOf(WString(source), WString(target), 0)
    }

    companion object {
        private const val RENAME_EXCHANGE = 2
        private const val AT_FDCWD = -100
        private const val DARWIN_RENAME_EXCL = 4
        private const val LINUX_RENAME_NOREPLACE = 1

        fun current(os: Int = Platform.getOSType()): ExclusiveGraphRename = when (os) {
            Platform.MAC -> MAC
            Platform.LINUX, Platform.ANDROID -> LINUX
            Platform.WINDOWS -> WINDOWS
            else -> throw UnsupportedOperationException("Exclusive graph publication is unavailable on this operating system")
        }
    }
}
