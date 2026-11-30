package io.johnsonlee.graphite.webgraph

import com.sun.jna.Function
import com.sun.jna.Memory
import com.sun.jna.Native
import com.sun.jna.NativeLibrary
import com.sun.jna.Platform
import com.sun.jna.Pointer
import com.sun.jna.WString
import java.io.Closeable
import java.io.IOException
import java.nio.file.FileSystems
import java.nio.file.Path
import java.util.concurrent.atomic.AtomicBoolean

/** FILE_ID_INFO identifies an object on its volume while a handle keeps the object alive. */
internal data class WindowsFileId(val volume: Long, val low: Long, val high: Long)

internal interface WindowsIdentityHandle : Closeable {
    val id: WindowsFileId
}

internal interface WindowsIdentityCalls {
    fun open(path: Path): Pointer
    fun identify(handle: Pointer, directory: Boolean): WindowsFileId
    fun close(handle: Pointer)
}

internal object WindowsIdentity {
    fun supported(path: Path) = Platform.isWindows() && path.fileSystem === FileSystems.getDefault()

    fun pin(path: Path, directory: Boolean, calls: WindowsIdentityCalls = KernelFileIdentity): WindowsIdentityHandle {
        val handle = calls.open(path)
        try {
            val actual = calls.identify(handle, directory)
            return object : WindowsIdentityHandle {
                private val closed = AtomicBoolean()
                override val id = actual
                override fun close() {
                    if (closed.compareAndSet(false, true)) calls.close(handle)
                }
            }
        } catch (failure: Throwable) {
            try {
                calls.close(handle)
            } catch (closeFailure: IOException) {
                failure.addSuppressed(closeFailure)
            }
            throw failure
        }
    }
}

private object KernelFileIdentity : WindowsIdentityCalls {
    private const val FILE_READ_ATTRIBUTES = 0x80
    private const val SHARE_READ_WRITE_DELETE = 7
    private const val OPEN_EXISTING = 3
    private const val BACKUP_SEMANTICS = 0x02000000
    private const val OPEN_REPARSE_POINT = 0x00200000
    private const val FILE_ATTRIBUTE_TAG_INFO = 9
    private const val FILE_ID_INFO = 18
    private const val DIRECTORY = 0x10
    private const val REPARSE_POINT = 0x400
    private const val TAG_INFO_BYTES = 8L
    private const val ID_INFO_BYTES = 24L
    private const val ID_LOW_OFFSET = 8L
    private const val ID_HIGH_OFFSET = 16L
    private val kernel = NativeLibrary.getInstance("kernel32")
    private fun call(name: String) = kernel.getFunction(name, Function.ALT_CONVENTION)
    private fun error(operation: String) = IOException("$operation failed (Win32 error ${Native.getLastError()})")

    override fun open(path: Path): Pointer {
        val absolute = path.toAbsolutePath().normalize().toString()
        val name = when {
            absolute.startsWith("\\\\?\\") -> absolute
            absolute.startsWith("\\\\") -> "\\\\?\\UNC\\" + absolute.removePrefix("\\\\")
            else -> "\\\\?\\" + absolute
        }
        val result = call("CreateFileW").invokePointer(arrayOf(
            WString(name), FILE_READ_ATTRIBUTES, SHARE_READ_WRITE_DELETE, null, OPEN_EXISTING,
            BACKUP_SEMANTICS or OPEN_REPARSE_POINT, null
        ))
        val invalid32 = Native.POINTER_SIZE == Int.SIZE_BYTES && Pointer.nativeValue(result).toInt() == -1
        if (result == null || result == Pointer.createConstant(-1L) || invalid32) throw error("CreateFileW($path)")
        return result
    }

    private fun info(handle: Pointer, kind: Int, out: Memory) {
        if (call("GetFileInformationByHandleEx").invokeInt(arrayOf(handle, kind, out, out.size().toInt())) == 0) {
            throw error("GetFileInformationByHandleEx")
        }
    }

    override fun identify(handle: Pointer, directory: Boolean): WindowsFileId {
        Memory(TAG_INFO_BYTES).use { bytes ->
            info(handle, FILE_ATTRIBUTE_TAG_INFO, bytes)
            val flags = bytes.getInt(0)
            if (flags and REPARSE_POINT != 0 || (flags and DIRECTORY != 0) != directory) {
                throw IOException("Unexpected file type while verifying graph identity")
            }
        }
        return Memory(ID_INFO_BYTES).use { bytes ->
            info(handle, FILE_ID_INFO, bytes)
            WindowsFileId(bytes.getLong(0), bytes.getLong(ID_LOW_OFFSET), bytes.getLong(ID_HIGH_OFFSET))
        }
    }

    override fun close(handle: Pointer) {
        if (call("CloseHandle").invokeInt(arrayOf(handle)) == 0) throw error("CloseHandle")
    }
}
