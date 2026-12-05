package io.johnsonlee.graphite.webgraph

import com.sun.jna.Library
import com.sun.jna.Memory
import com.sun.jna.Native
import com.sun.jna.Platform
import com.sun.jna.Pointer
import java.nio.channels.FileChannel
import java.nio.file.FileSystems
import java.nio.file.Path

/** Reuse one streaming buffer and one CommonCrypto context for a complete base binding. */
internal fun <T> withFactFileSeals(block: ((Path) -> FactSeal) -> T): T {
    val sealer = DarwinFactFileSeals.open() ?: return block(::factSeal)
    return sealer.use { block(it::seal) }
}

internal fun <T> loadOptionalCommonCrypto(load: () -> T): T? = try {
    load()
} catch (_: LinkageError) {
    null
} catch (_: SecurityException) {
    null
}

private class DarwinFactFileSeals private constructor(private val api: CommonCrypto) : AutoCloseable {
    private val memory = Memory((CONTEXT_BYTES + BUFFER_BYTES).toLong())
    private val data = memory.share(CONTEXT_BYTES.toLong(), BUFFER_BYTES.toLong())
    private val buffer = data.getByteBuffer(0, BUFFER_BYTES.toLong())
    private val digest = ByteArray(SHA256_BYTES)

    fun seal(path: Path): FactSeal {
        if (path.fileSystem !== FileSystems.getDefault()) return factSeal(path)
        start()
        var size = 0L
        FileChannel.open(path).use { input ->
            var count = input.read(buffer.clear())
            while (count >= 0) {
                update(count)
                size += count
                count = input.read(buffer.clear())
            }
        }
        return FactSeal(size, finish())
    }

    private fun start() = check(api.CC_SHA256_Init(memory) == SUCCESS) { "CommonCrypto SHA-256 initialization failed" }

    private fun update(count: Int) =
        check(api.CC_SHA256_Update(memory, data, count) == SUCCESS) { "CommonCrypto SHA-256 update failed" }

    private fun finish(): String {
        check(api.CC_SHA256_Final(digest, memory) == SUCCESS) { "CommonCrypto SHA-256 finalization failed" }
        return digest.factHex()
    }

    private fun supportsSha256(): Boolean {
        val input = "abc".toByteArray()
        buffer.clear().put(input)
        val completed = api.CC_SHA256_Init(memory) == SUCCESS &&
            api.CC_SHA256_Update(memory, data, input.size) == SUCCESS &&
            api.CC_SHA256_Final(digest, memory) == SUCCESS
        return completed && digest.factHex() == SHA256_ABC
    }

    override fun close() = memory.close()

    @Suppress("FunctionNaming") // Public CommonCrypto C symbols.
    private interface CommonCrypto : Library {
        fun CC_SHA256_Init(context: Pointer): Int
        fun CC_SHA256_Update(context: Pointer, bytes: Pointer, count: Int): Int
        fun CC_SHA256_Final(output: ByteArray, context: Pointer): Int
    }

    companion object {
        private const val BUFFER_BYTES = 128 * 1024
        private const val SHA256_BYTES = 32
        // CommonDigest.h defines CC_SHA256_CTX as 2 + 8 + 16 CC_LONG (uint32_t) words.
        private const val CONTEXT_BYTES = 26 * Int.SIZE_BYTES
        private const val SUCCESS = 1
        private const val SHA256_ABC = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"

        private val commonCrypto: CommonCrypto? by lazy {
            if (Platform.isMac() && Platform.is64Bit() && Platform.isARM()) {
                loadOptionalCommonCrypto {
                    val api = Native.load("System", CommonCrypto::class.java)
                    api.takeIf { DarwinFactFileSeals(it).use(DarwinFactFileSeals::supportsSha256) }
                }
            } else null
        }

        fun open(): DarwinFactFileSeals? = commonCrypto?.let(::DarwinFactFileSeals)
    }
}
