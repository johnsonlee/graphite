package io.johnsonlee.graphite.webgraph

import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull

class FactFileSealsTest {
    @Test
    fun optionalCommonCryptoFallsBackOnlyWhenUnavailable() {
        assertNull(loadOptionalCommonCrypto { throw UnsatisfiedLinkError("missing CommonCrypto symbol") })
        assertNull(loadOptionalCommonCrypto { throw SecurityException("native load denied") })
        assertEquals("available", loadOptionalCommonCrypto { "available" })
        assertFailsWith<IllegalStateException> { loadOptionalCommonCrypto { error("unexpected native error") } }
    }

    @Test
    fun streamsExactBytesAndResetsBetweenFiles() {
        val dir = Files.createTempDirectory("fact-file-seals")
        try {
            val data = dir.resolve("multi-block")
            Files.write(data, ByteArray(512 * 1024 + 17) { ((it * 13) xor (it ushr 8)).toByte() })
            val empty = Files.createFile(dir.resolve("empty"))
            val short = Files.writeString(dir.resolve("short"), "Graphite\u0000😀")
            withFactFileSeals { seal ->
                for (path in listOf(data, empty, short, data, empty)) {
                    assertEquals(factSeal(path), seal(path))
                }
            }
        } finally { dir.toFile().deleteRecursively() }
    }
}
