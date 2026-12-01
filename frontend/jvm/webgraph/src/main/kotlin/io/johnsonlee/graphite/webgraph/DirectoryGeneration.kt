package io.johnsonlee.graphite.webgraph

import java.io.DataInputStream
import java.io.IOException
import java.io.InterruptedIOException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes
import java.util.HexFormat

/** The token is a path selector. Content and fact identity are validated by the flat graph codecs. */
internal class DirectoryGeneration private constructor(val child: String, private val wire: ByteArray) {
    fun write(path: Path) {
        Files.newOutputStream(path).use { it.write(wire) }
    }

    fun locate(root: Path): Path {
        val selected = root.resolve(child)
        val attributes = Files.readAttributes(selected, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
        if (!attributes.isDirectory || attributes.isOther || attributes.isSymbolicLink) {
            throw IOException("Generation is not a regular directory: $selected")
        }
        if (WindowsIdentity.supported(selected)) WindowsIdentity.pin(selected, true).close()
        val version = readFlatHeader(selected.resolve(GraphStore.NODE_DATA_FILE))
        val supported = (NodeSerializer.MAGIC_NODEDATA or NodeSerializer.LEGACY_FORMAT_VERSION)..
            (NodeSerializer.MAGIC_NODEDATA or NodeSerializer.FORMAT_VERSION)
        if (version !in supported) throw IOException("Selected generation has no supported flat node header: $selected")
        return selected
    }

    private fun readFlatHeader(nodeFile: Path): Int {
        val nodeAttributes = Files.readAttributes(nodeFile, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
        if (!nodeAttributes.isRegularFile || nodeAttributes.isOther) {
            throw IOException("Selected generation node data must be a regular file: $nodeFile")
        }
        if (WindowsIdentity.supported(nodeFile)) WindowsIdentity.pin(nodeFile, false).close()
        return DataInputStream(Files.newInputStream(nodeFile, NOFOLLOW_LINKS)).use { input ->
            val magic = input.readInt()
            input.readInt() // A flat header also contains the node count. The graph decoder validates its value.
            magic
        }
    }

    companion object {
        private val header = byteArrayOf(0x47, 0x52, 0x4e, 0xff.toByte(), 0x47, 0x44, 0x49, 0x52, 1)
        private const val NODE_HEADER_BYTES = 4
        internal const val TOKEN_BYTES = 16
        private const val EXTENT = 25
        private const val CHILD_PREFIX = ".graphite-gen-"

        fun fromToken(bytes: ByteArray): DirectoryGeneration {
            require(bytes.size == TOKEN_BYTES)
            return DirectoryGeneration(CHILD_PREFIX + HexFormat.of().formatHex(bytes), header + bytes)
        }

        /** Retry a capture failure once if publication changed the selection during the attempt. */
        fun <T> capture(root: Path, take: (Path) -> T): T {
            val first = read(root)
            fun attempt(selection: DirectoryGeneration?) = take(selection?.locate(root) ?: root)
            fun retry(failure: Exception): T {
                if (Thread.currentThread().isInterrupted) throw failure
                val next = read(root)
                if (first?.child == next?.child) throw failure
                return attempt(next)
            }
            return try {
                attempt(first)
            } catch (failure: InterruptedIOException) {
                throw failure
            } catch (failure: IOException) {
                retry(failure)
            } catch (failure: IllegalArgumentException) {
                retry(failure)
            }
        }

        /** Missing/legacy node files keep the existing flat loader's error and compatibility handling. */
        fun read(root: Path): DirectoryGeneration? {
            val entry = root.resolve(GraphStore.NODE_DATA_FILE)
            val input = try {
                Files.newInputStream(entry)
            } catch (_: NoSuchFileException) {
                return null
            }
            return input.use {
                val prefix = it.readNBytes(NODE_HEADER_BYTES)
                if (!prefix.contentEquals(header.copyOf(NODE_HEADER_BYTES))) return@use null
                val attributes = Files.readAttributes(entry, BasicFileAttributes::class.java, NOFOLLOW_LINKS)
                if (!attributes.isRegularFile || attributes.isOther) throw IOException("Carrier must be a regular file: $entry")
                if (WindowsIdentity.supported(entry)) WindowsIdentity.pin(entry, false).close()
                val rest = it.readNBytes(EXTENT - NODE_HEADER_BYTES + 1)
                if (rest.size != EXTENT - NODE_HEADER_BYTES || !rest.copyOf(header.size - NODE_HEADER_BYTES)
                        .contentEquals(header.copyOfRange(NODE_HEADER_BYTES, header.size))) {
                    throw IOException("Invalid or unsupported graph directory carrier: $entry")
                }
                fromToken(rest.copyOfRange(header.size - NODE_HEADER_BYTES, rest.size))
            }
        }
    }
}
