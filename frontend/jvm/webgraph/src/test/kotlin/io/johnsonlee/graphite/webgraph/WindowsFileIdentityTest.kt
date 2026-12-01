package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import com.sun.jna.Pointer
import org.junit.Assume.assumeTrue
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue

class WindowsFileIdentityTest {
    @Test
    fun acquiredHandleIsReleasedOnceEvenWhenIdentificationFails() {
        var opens = 0
        var closes = 0
        val key = WindowsFileId(1, 2, 3)
        val handle = Pointer.createConstant(17L)
        val path = Path.of("test")
        val calls = object : WindowsIdentityCalls {
            override fun open(path: Path) = handle.also { opens++ }
            override fun identify(handle: Pointer, directory: Boolean): WindowsFileId {
                if (!directory) throw IOException("Unexpected file type")
                return key
            }
            override fun close(handle: Pointer) { closes++ }
        }
        val owner = WindowsIdentity.pin(path, true, calls)
        assertEquals(key, owner.id)
        assertEquals(0, closes)
        owner.close()
        owner.close()
        assertEquals(1, closes)
        assertFailsWith<IOException> { WindowsIdentity.pin(path, false, calls) }
        assertEquals(2, opens)
        assertEquals(2, closes)
    }

    @Test
    fun failedIdentificationRetainsItsCauseWhenCleanupAlsoFails() {
        val identification = IOException("identity unavailable")
        val cleanup = IOException("close failed")
        var closes = 0
        val calls = object : WindowsIdentityCalls {
            override fun open(path: Path) = Pointer.createConstant(17L)
            override fun identify(handle: Pointer, directory: Boolean): WindowsFileId = throw identification
            override fun close(handle: Pointer) {
                closes++
                throw cleanup
            }
        }
        val failure = assertFailsWith<IOException> { WindowsIdentity.pin(Path.of("test"), true, calls) }
        assertEquals(identification, failure)
        assertEquals(listOf(cleanup), failure.suppressed.toList())
        assertEquals(1, closes)
    }

    @Test
    fun missingPathReportsCreateFileFailureWithPathAndWin32Code() {
        assumeTrue("Requires the Windows kernel file-identity API", Platform.isWindows())
        val root = Files.createTempDirectory("windows-missing-identity")
        try {
            val missing = root.resolve("missing")
            val failure = assertFailsWith<IOException> { WindowsIdentity.pin(missing, false).use { it.id } }
            val prefix = Regex.escape("CreateFileW($missing) failed (Win32 error ")
            assertTrue(Regex("${prefix}[1-9][0-9]*\\)").matches(failure.message.orEmpty()), failure.message)
        } finally {
            Files.delete(root)
        }
    }

    @Test
    fun fileRejectedAsDirectoryRetainsContentsAndCanBePinnedAsFile() {
        assumeTrue("Requires the Windows kernel file-identity API", Platform.isWindows())
        val file = Files.createTempFile("windows-file-identity", ".txt")
        try {
            Files.writeString(file, "original graph content")
            val original = WindowsIdentity.pin(file, false).use { it.id }
            val failure = assertFailsWith<IOException> { WindowsIdentity.pin(file, true).use { it.id } }
            assertEquals("Unexpected file type while verifying graph identity", failure.message)
            assertEquals(original, WindowsIdentity.pin(file, false).use { it.id })
            assertEquals("original graph content", Files.readString(file))
        } finally {
            Files.delete(file)
        }
    }

    @Test
    fun sameSourceQualifiedSaveChecksTheDirectoryObjectEvenWhenAllFilesAreHardLinks() {
        assumeTrue("Requires the Windows kernel file-identity API", Platform.isWindows())
        val root = Files.createTempDirectory("windows-source-identity")
        try {
            val path = root.resolve("graph")
            V3Fixture.write(path)
            val twin = Files.createDirectory(root.resolve("twin"))
            Files.list(path).use { entries -> entries.forEach { Files.createLink(twin.resolve(it.fileName), it) } }
            val original = WindowsIdentity.pin(path, true).use { it.id }
            assertNotEquals(original, WindowsIdentity.pin(twin, true).use { it.id })
            GraphStore.openDataset(path).use { snapshot ->
                GraphStore.save(snapshot.graph, path)
                assertFailsWith<IllegalArgumentException> { GraphStore.save(snapshot.graph, twin) }
                assertEquals(original, WindowsIdentity.pin(path, true).use { it.id })
            }
            V3Fixture.check(path)
        } finally {
            deleteFactDirectory(root)
        }
    }
}
