package io.johnsonlee.graphite.schema

import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import kotlin.io.path.isDirectory

/**
 * The SHA-256 of a build input, which a resolved `select` rule records as the input its keys were
 * read from. A file (a jar, a war, an APK) is hashed as its bytes. A class directory is hashed as
 * its regular files in the order of their relative paths, `/`-separated, each as its path, a NUL,
 * its size and its bytes, so a renamed, added, removed or edited class changes the digest and the
 * directory's location and the file system's listing order do not.
 */
object InputContentDigest {
    private const val BUFFER = 1 shl 16

    fun sha256(input: Path): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(BUFFER)
        if (input.isDirectory()) {
            val files = Files.walk(input).use { paths ->
                paths.filter(Files::isRegularFile).map { input.relativize(it).joinToString("/") to it }.toList()
            }
            files.sortedBy { it.first }.forEach { (relative, file) ->
                digest.update(relative.toByteArray(Charsets.UTF_8))
                digest.update(0)
                digest.update(Files.size(file).toString().toByteArray(Charsets.US_ASCII))
                digest.update(0)
                update(digest, file, buffer)
            }
        } else {
            update(digest, input, buffer)
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    private fun update(digest: MessageDigest, file: Path, buffer: ByteArray) {
        Files.newInputStream(file).use { stream ->
            while (true) {
                val read = stream.read(buffer)
                if (read < 0) break
                digest.update(buffer, 0, read)
            }
        }
    }
}
